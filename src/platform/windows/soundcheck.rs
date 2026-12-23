//! Sound check before a recording: live levels, and a short test that is played in a loop. It uses the
//! same sources, filter and mixer as a recording. The test is only kept in memory.

use super::apps;
use super::audio::{ComMta, Loop, Output, RATE, Tape};
use super::capture::{Sound, levels_of};
use super::clock::Clock;
use super::filter::Filter;
use crate::model::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(10);
/// The levels are not shown more often.
const MEASURE: Duration = Duration::from_millis(30);

#[derive(Default)]
struct Shared {
    end: AtomicBool,
    /// Start (`true`) or stop the test.
    test: Mutex<Option<bool>>,
    config: Mutex<Option<SoundConfig>>,
    volumes: Mutex<Option<Volumes>>,
    state: Mutex<CheckState>,
}

/// Holds microphone and apps only while it exists.
pub struct SoundCheck {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    apps: Vec<AppEntry>,
}

impl SoundCheck {
    pub fn open(cfg: SoundConfig, apps: Vec<AppEntry>) -> Self {
        Self::with(cfg, apps, CHECK_SECONDS as f64)
    }

    fn with(cfg: SoundConfig, apps: Vec<AppEntry>, seconds: f64) -> Self {
        let shared = Arc::new(Shared::default());
        let (s, filter) = (shared.clone(), Arc::new(Filter::new(&apps)));
        let thread = std::thread::spawn(move || run(cfg, &filter, &s, (seconds * RATE as f64) as usize));
        Self { shared, thread: Some(thread), apps }
    }

    /// Other sources. Not while a test is recorded or played.
    pub fn update(&mut self, cfg: SoundConfig) {
        *self.shared.config.lock().unwrap() = Some(cfg);
    }

    pub fn set_volumes(&mut self, v: Volumes) {
        *self.shared.volumes.lock().unwrap() = Some(v);
    }

    /// Records the test, then plays it until `stop`.
    pub fn test(&mut self) {
        *self.shared.test.lock().unwrap() = Some(true);
    }

    pub fn stop(&mut self) {
        *self.shared.test.lock().unwrap() = Some(false);
    }

    pub fn open_app(&mut self, app: usize) {
        if let Err(e) = apps::launch(&self.apps[app]) {
            self.shared.state.lock().unwrap().error = Some(e);
        }
    }

    pub fn state(&self) -> CheckState {
        self.shared.state.lock().unwrap().clone()
    }
}

impl Drop for SoundCheck {
    /// Returns only after every device is closed.
    fn drop(&mut self) {
        self.shared.end.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(mut cfg: SoundConfig, filter: &Arc<Filter>, shared: &Shared, frames: usize) {
    let _com = ComMta::new();
    // Why the last test could not be played.
    let mut problem = None;
    while let Some((tape, levels)) = listen(&mut cfg, filter, shared, frames, &mut problem) {
        problem = play(&mut cfg, tape, &levels, shared).err();
    }
}

/// Shows the levels and records a test when told to. `None`: the sound check is over.
fn listen(cfg: &mut SoundConfig, filter: &Arc<Filter>, shared: &Shared, frames: usize, problem: &mut Option<String>) -> Option<(Tape, Levels)> {
    let clock = Arc::new(Clock::default());
    clock.run(Instant::now());
    let mut sound = Sound::new(cfg, &clock, filter);
    let mut measured: Option<Instant> = None;
    loop {
        if shared.end.load(Ordering::Relaxed) {
            sound.close();
            return None;
        }
        if let Some(new) = shared.config.lock().unwrap().take() {
            sound.change(&new);
            *cfg = new;
        }
        if let Some(v) = shared.volumes.lock().unwrap().take() {
            cfg.volumes = v.clone();
            sound.set_volumes(v);
        }
        match shared.test.lock().unwrap().take() {
            Some(true) => {
                *problem = None;
                sound.mixer.record(frames);
            }
            Some(false) => sound.mixer.discard(),
            None => {}
        }
        // Nothing is written: only levels and the test are of interest.
        sound.next(false);
        if let Some(tape) = sound.mixer.recorded() {
            let levels = sound.levels();
            // From here on nothing is recorded, otherwise the test would record itself.
            sound.close();
            return Some((tape, levels));
        }
        if measured.is_none_or(|t| t.elapsed() > MEASURE) {
            measured = Some(Instant::now());
            let phase = match sound.mixer.missing() {
                Some(n) => CheckPhase::Recording((n as u32).div_ceil(RATE)),
                None => CheckPhase::Live,
            };
            let error = sound.error().or_else(|| problem.clone());
            *shared.state.lock().unwrap() = CheckState { phase, levels: Some(sound.levels()), error };
        }
        std::thread::sleep(TICK);
    }
}

/// Plays the test again and again until it is stopped. `before`: which apps were heard, and how.
fn play(cfg: &mut SoundConfig, tape: Tape, before: &Levels, shared: &Shared) -> Result<(), String> {
    /// Short enough that a moved slider is heard right away.
    const AHEAD: usize = RATE as usize / 20;
    let failed = |e: windows::core::Error| format!("Cannot play the test: {}", e.message());
    let mut output = Output::open().map_err(failed)?;
    let mut sound = Loop::new(tape);
    let mut checked = Instant::now();
    let mut measured: Option<Instant> = None;
    while !shared.end.load(Ordering::Relaxed) {
        if shared.test.lock().unwrap().take() == Some(false) {
            break;
        }
        if let Some(v) = shared.volumes.lock().unwrap().take() {
            cfg.volumes = v;
        }
        // Follow along when headphones are plugged in or the device is gone.
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if output.outdated() {
                output = Output::open().map_err(failed)?;
            }
        }
        if let Ok(free) = output.room(AHEAD)
            && free > 0
        {
            let _ = output.write(&sound.next(free, &cfg.volumes));
        }
        if measured.is_none_or(|t| t.elapsed() > MEASURE) {
            measured = Some(Instant::now());
            // What is heard right now was mixed a little earlier.
            let at = sound.mixer.written.saturating_sub(AHEAD as u64);
            let states = before.apps.iter().map(|(id, (state, _))| (id, state));
            let levels = levels_of(&sound.mixer, states, at, before.all_sound);
            *shared.state.lock().unwrap() = CheckState { phase: CheckPhase::Playing, levels: Some(levels), error: None };
        }
        std::thread::sleep(TICK);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::audio::{Channel, tests::Player};
    use super::*;

    /// Two programs play a tone, one of them is hidden. Runs through a whole sound check with a short test.
    #[test]
    #[ignore]
    fn test_is_recorded_and_played() {
        let app = |folder: &str, window| AppEntry {
            id: folder.into(),
            name: folder.into(),
            target: Some(Player::exe(folder).display().to_string()),
            choice: Choice { window, ..Default::default() },
            ..Default::default()
        };
        let apps = vec![app("check", WindowMode::Open), app("check-hidden", WindowMode::Off)];
        let _players = [Player::start("check", 900, None), Player::start("check-hidden", 1700, None)];
        let cfg = SoundConfig { microphone: None, system_audio: true, sound_from: SoundFrom::Apps, volumes: Volumes::default() };

        // The tape: only the allowed app, at its original volume.
        let (filter, shared) = (Arc::new(Filter::new(&apps)), Shared::default());
        *shared.test.lock().unwrap() = Some(true);
        let mut quiet = cfg.clone();
        quiet.volumes.apps.insert("check".into(), Volume { percent: 10, muted: false });
        let (tape, _) = {
            let _com = ComMta::new();
            listen(&mut quiet, &filter, &shared, RATE as usize * 3 / 2, &mut None).unwrap()
        };
        let sound: Vec<_> = tape.tracks().collect();
        assert!(!sound.is_empty() && sound.iter().all(|(c, _)| **c == Channel::App("check".into())));
        let mut sum = vec![0i16; RATE as usize * 3];
        for (_, pcm) in &sound {
            assert_eq!(pcm.len(), sum.len());
            sum.iter_mut().zip(*pcm).for_each(|(s, v)| *s += v);
        }
        // The second half; the app may have needed a moment.
        let pcm: Vec<u8> = sum[RATE as usize * 3 / 2..].iter().flat_map(|v| v.to_le_bytes()).collect();
        let level = |hz| super::super::audio::tests::level(&pcm, hz);
        println!("{:.1} {:.1}", level(900.0), level(1700.0));
        assert!(level(900.0) > 50.0 && level(1700.0) < 1.0);

        // The whole course from outside.
        let mut check = SoundCheck::with(cfg, apps, 1.0);
        let wait = |check: &SoundCheck, what: &str, ready: &dyn Fn(&CheckState) -> bool| {
            let begin = Instant::now();
            while !ready(&check.state()) {
                assert!(begin.elapsed() < Duration::from_secs(8), "{what}: {:?}", check.state());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let heard = |s: &CheckState| s.levels.as_ref().and_then(|l| l.apps.get("check")).is_some_and(|(state, l)| *state == AppSound::Running && l.peak > 0.001);
        wait(&check, "live", &|s| s.phase == CheckPhase::Live && heard(s));
        assert!(!check.state().levels.unwrap().apps.contains_key("check-hidden"));
        check.test();
        wait(&check, "recording", &|s| matches!(s.phase, CheckPhase::Recording(_)));
        wait(&check, "playing", &|s| s.phase == CheckPhase::Playing && heard(s));
        // The slider has an effect while playing.
        check.set_volumes(Volumes { apps: [("check".into(), Volume { percent: 100, muted: true })].into(), ..Default::default() });
        wait(&check, "muted", &|s| s.levels.as_ref().unwrap().mix.peak == 0.0);
        check.stop();
        wait(&check, "live again", &|s| s.phase == CheckPhase::Live && s.levels.as_ref().is_some_and(|l| !l.apps.is_empty()));
        assert_eq!(check.state().error, None);
        let begin = Instant::now();
        drop(check);
        println!("Closed in {:?}", begin.elapsed());
        assert!(begin.elapsed() < Duration::from_secs(2));
    }
}

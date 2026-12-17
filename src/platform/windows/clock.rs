//! Time in the video. It stands still while the recording is paused.

use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Section {
    from: Instant,
    to: Option<Instant>,
    /// Position in the video at `from`, in seconds.
    video: f64,
}

/// Shared by picture and sound, so both leave out exactly the same pauses.
#[derive(Default)]
pub struct Clock {
    sections: Mutex<Vec<Section>>,
}

impl Clock {
    /// Starts or continues the video.
    pub fn run(&self, now: Instant) {
        let mut s = self.sections.lock().unwrap();
        let video = match s.last() {
            Some(Section { to: None, .. }) => return,
            Some(Section { from, to: Some(to), video }) => video + (*to - *from).as_secs_f64(),
            None => 0.0,
        };
        s.push(Section { from: now, to: None, video });
    }

    pub fn pause(&self, now: Instant) {
        if let Some(s) = self.sections.lock().unwrap().last_mut()
            && s.to.is_none()
        {
            s.to = Some(now.max(s.from));
        }
    }

    /// Position in the video; `None` before the first frame.
    pub fn position(&self, now: Instant) -> Option<f64> {
        let s = self.sections.lock().unwrap();
        let s = s.last()?;
        Some(s.video + s.to.unwrap_or(now).saturating_duration_since(s.from).as_secs_f64())
    }

    /// Where sound captured at `at` belongs; `None` if it was captured before the start or
    /// during a pause. May be slightly before the start of its section.
    pub fn locate(&self, at: Instant, length: Duration) -> Option<f64> {
        let list = self.sections.lock().unwrap();
        let s = list.iter().rev().find(|s| at + length > s.from && s.to.is_none_or(|to| at < to))?;
        Some(match at.checked_duration_since(s.from) {
            Some(d) => s.video + d.as_secs_f64(),
            None => s.video - (s.from - at).as_secs_f64(),
        })
    }

    /// When this position of the running section is due.
    pub fn due(&self, position: f64) -> Option<Instant> {
        let s = self.sections.lock().unwrap();
        let s = s.last()?;
        Some(s.from + Duration::from_secs_f64((position - s.video).max(0.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn pauses_are_left_out() {
        let (c, t) = (Clock::default(), Instant::now() + ms(5000));
        assert_eq!(c.position(t), None);
        c.run(t);
        c.pause(t + ms(1000));
        c.pause(t + ms(1500)); // A second press changes nothing.
        assert_eq!(c.position(t + ms(3000)), Some(1.0));
        c.run(t + ms(4000));
        c.run(t + ms(4100));
        assert_eq!(c.position(t + ms(4500)), Some(1.5));
        assert_eq!(c.due(2.0), Some(t + ms(5000)));
    }

    #[test]
    fn sound_from_a_pause_is_dropped() {
        let (c, t) = (Clock::default(), Instant::now() + ms(5000));
        assert_eq!(c.locate(t, ms(10)), None);
        c.run(t);
        c.pause(t + ms(1000));
        // Arrives late, but was captured before the pause.
        assert_eq!(c.locate(t + ms(990), ms(10)), Some(0.99));
        assert_eq!(c.locate(t + ms(2000), ms(10)), None);
        c.run(t + ms(4000));
        assert_eq!(c.locate(t + ms(2000), ms(10)), None);
        assert_eq!(c.locate(t + ms(4500), ms(10)), Some(1.5));
        assert!((c.locate(t + ms(3995), ms(10)).unwrap() - 0.995).abs() < 1e-9);
        assert_eq!(c.locate(t - ms(100), ms(10)), None);
    }
}

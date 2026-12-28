//! One audio file for the microphone and for each app, in a folder next to the video.
//!
//! A thread of its own creates, writes and finishes the files, so the picture never waits for them. A file is
//! created when its app is heard for the first time. All files start with the video and are equally long.

use super::audio::{BLOCK, Channel, ComMta, Part, RATE};
use super::capture::{audio_file, write_pcm};
use crate::model::clean_file_name;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::Win32::Media::MediaFoundation::IMFSinkWriter;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
use windows::core::HSTRING;

/// The files end when less than this is free on the drive, so that the video has the rest.
const RESERVE: u64 = 1 << 30;

/// A file that is being written.
trait Sink {
    /// Returns whether it worked.
    fn write(&mut self, start: u64, pcm: &[u8]) -> bool;
    fn finish(self: Box<Self>) -> bool;
}

struct Aac(IMFSinkWriter, u32);

impl Sink for Aac {
    fn write(&mut self, start: u64, pcm: &[u8]) -> bool {
        write_pcm(&self.0, self.1, start, pcm).is_ok()
    }
    fn finish(self: Box<Self>) -> bool {
        unsafe { self.0.Finalize() }.is_ok()
    }
}

struct File {
    path: PathBuf,
    /// `None`: it is finished, or there was a problem.
    sink: Option<Box<dyn Sink>>,
    /// In frames.
    written: u64,
    /// How long it should be by now. What is missing and not in `waiting` is silence.
    due: u64,
    /// Sound that comes after the silence, with its position.
    waiting: VecDeque<(u64, Vec<u8>)>,
}

impl File {
    fn missing(&self) -> bool {
        self.sink.is_some() && self.written < self.due
    }

    /// Writes the next piece: sound, or some of the silence before it. An app that is heard for the first time
    /// after an hour needs an hour of silence, and the other files must not wait for that. It is real silence
    /// and not a gap, because editing programs treat gaps differently. Returns whether it worked.
    fn write_piece(&mut self) -> bool {
        const PIECE: u64 = RATE as u64;
        static SILENCE: [u8; PIECE as usize * BLOCK] = [0; PIECE as usize * BLOCK];
        let Some(sink) = &mut self.sink else { return true };
        let until = self.waiting.front().map_or(self.due, |w| w.0);
        let sound = if self.written < until { None } else { self.waiting.pop_front() };
        let pcm = match &sound {
            Some((_, pcm)) => &pcm[..],
            None => &SILENCE[..until.saturating_sub(self.written).min(PIECE) as usize * BLOCK],
        };
        let start = self.written;
        self.written += (pcm.len() / BLOCK) as u64;
        pcm.is_empty() || sink.write(start, pcm)
    }

    /// Without its end a file cannot be played, so it is removed then. Returns whether it can be used.
    fn finish(&mut self) -> bool {
        let Some(sink) = self.sink.take() else { return true };
        let ok = sink.finish();
        if !ok {
            let _ = std::fs::remove_file(&self.path);
        }
        ok
    }

    fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

/// The folder with its files.
struct Folder<'a> {
    path: PathBuf,
    /// Names of the apps by `AppEntry::id`.
    names: BTreeMap<String, String>,
    open: Box<dyn FnMut(&Path) -> Option<Box<dyn Sink>> + 'a>,
    /// Free bytes on the drive.
    free: Box<dyn Fn() -> u64 + 'a>,
    files: BTreeMap<Channel, File>,
    /// Length of the video at the last look at the drive.
    looked: Option<u64>,
    full: bool,
    /// Files that cannot be used, and files that end before the video.
    lost: Vec<String>,
    short: Vec<String>,
}

impl<'a> Folder<'a> {
    fn new(path: PathBuf, names: BTreeMap<String, String>, open: impl FnMut(&Path) -> Option<Box<dyn Sink>> + 'a, free: impl Fn() -> u64 + 'a) -> Self {
        let (open, free) = (Box::new(open), Box::new(free));
        Self { path, names, open, free, files: BTreeMap::new(), looked: None, full: false, lost: Vec::new(), short: Vec::new() }
    }

    /// The next part of all files, from `start` to `end` in frames. Who is not in `parts` is silent. Nothing is
    /// written until `work`.
    fn add(&mut self, start: u64, end: u64, parts: Vec<Part>) {
        if self.full {
            return;
        }
        if self.looked.is_none_or(|at| at + RATE as u64 <= start) {
            self.looked = Some(start);
            if (self.free)() < RESERVE {
                self.full = true;
                let open: Vec<Channel> = self.files.iter().filter(|f| f.1.sink.is_some()).map(|f| f.0.clone()).collect();
                open.iter().for_each(|c| self.give_up(c));
                return;
            }
        }
        for p in parts.iter().filter(|p| p.heard) {
            if !self.files.contains_key(&p.channel) {
                self.create(&p.channel);
            }
        }
        for f in self.files.values_mut() {
            f.due = end;
        }
        for p in parts {
            if let Some(f) = self.files.get_mut(&p.channel).filter(|f| f.sink.is_some()) {
                f.waiting.push_back((start, p.pcm));
            }
        }
    }

    /// Writes a piece of every file that is behind. Returns whether there was one.
    fn work(&mut self) -> bool {
        let behind: Vec<Channel> = self.files.iter().filter(|(_, f)| f.missing()).map(|(c, _)| c.clone()).collect();
        for c in &behind {
            if !self.files.get_mut(c).is_none_or(File::write_piece) {
                self.give_up(c);
            }
        }
        !behind.is_empty()
    }

    /// Two apps can have the same name, so the file belongs to the id.
    fn create(&mut self, channel: &Channel) {
        const RESERVED: [&str; 2] = ["Microphone", "PC sound"];
        let name = match channel {
            Channel::Microphone => RESERVED[0].to_string(),
            Channel::Pc | Channel::Mix => RESERVED[1].to_string(),
            Channel::App(id) => clean_file_name(self.names.get(id).map_or("", |n| n)),
        };
        let name = if name.is_empty() { "App".to_string() } else { name };
        let file = |name: &str| self.path.join(format!("{name}.m4a"));
        let mut taken: Vec<PathBuf> = self.files.values().map(|f| f.path.clone()).collect();
        if matches!(channel, Channel::App(_)) {
            taken.extend(RESERVED.map(file));
        }
        // Windows makes no difference between large and small letters.
        let same = |a: &Path, b: &Path| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
        let mut path = file(&name);
        let mut number = 2;
        while path.exists() || taken.iter().any(|t| same(t, &path)) {
            path = file(&format!("{name} ({number})"));
            number += 1;
        }
        let sink = std::fs::create_dir_all(&self.path).ok().and_then(|_| (self.open)(&path));
        let file = File { path, sink, written: 0, due: 0, waiting: VecDeque::new() };
        if file.sink.is_none() {
            let _ = std::fs::remove_file(&file.path);
            self.lost.push(file.name());
        }
        self.files.insert(channel.clone(), file);
    }

    /// Finishes a file before the end of the video, so that at least the part up to here can be used.
    fn give_up(&mut self, channel: &Channel) {
        if let Some(f) = self.files.get_mut(channel) {
            let ok = f.finish();
            if ok { &mut self.short } else { &mut self.lost }.push(f.name());
        }
    }

    fn finish(&mut self) {
        while self.work() {}
        for f in self.files.values_mut() {
            if !f.finish() {
                self.lost.push(f.name());
            }
        }
        // Only if it is empty.
        let _ = std::fs::remove_dir(&self.path);
    }

    /// Nothing is left: there is no video either.
    fn discard(&mut self) {
        for f in self.files.values_mut() {
            f.sink = None;
            let _ = std::fs::remove_file(&f.path);
        }
        let _ = std::fs::remove_dir(&self.path);
    }

    /// What the user should know, while recording and at the end.
    fn problem(&self) -> Option<String> {
        let mut out = Vec::new();
        if self.full {
            out.push("Less than 1 GB is free, so the audio files end early.".to_string());
        } else if !self.short.is_empty() {
            out.push(format!("These audio files end early: {}.", self.short.join(", ")));
        }
        if !self.lost.is_empty() {
            out.push(format!("Cannot be saved: {}.", self.lost.join(", ")));
        }
        (!out.is_empty()).then(|| out.join(" ") + " The video has all the sound.")
    }
}

/// Free bytes for this user on the drive of a folder that may not exist yet.
fn free_bytes(folder: &Path) -> u64 {
    let mut free = 0;
    let drive = folder.parent().unwrap_or(folder);
    match unsafe { GetDiskFreeSpaceExW(&HSTRING::from(drive.as_os_str()), Some(&mut free), None, None) } {
        Ok(()) => free,
        // Unknown is no reason to stop.
        Err(_) => u64::MAX,
    }
}

/// Hands the sound over to the thread that writes the files.
pub struct AppFiles {
    next: Option<Sender<(u64, u64, Vec<Part>)>>,
    thread: Option<JoinHandle<()>>,
    problem: Arc<Mutex<Option<String>>>,
    discard: Arc<AtomicBool>,
}

impl AppFiles {
    /// `names`: of all apps by id. Nothing is created yet.
    pub fn start(folder: PathBuf, names: BTreeMap<String, String>) -> Self {
        let (next, blocks) = channel::<(u64, u64, Vec<Part>)>();
        let problem = Arc::new(Mutex::new(None));
        let discard = Arc::new(AtomicBool::new(false));
        let (out, unwanted) = (problem.clone(), discard.clone());
        let thread = std::thread::spawn(move || {
            let _com = ComMta::new();
            // The picture comes first.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
            let open = |path: &Path| audio_file(path).ok().map(|(sink, track)| Box::new(Aac(sink, track)) as Box<dyn Sink>);
            let mut files = Folder::new(folder.clone(), names, open, || free_bytes(&folder));
            while let Ok((start, end, parts)) = blocks.recv() {
                files.add(start, end, parts);
                // New sound comes first, then a piece of what is still missing.
                loop {
                    blocks.try_iter().for_each(|(start, end, parts)| files.add(start, end, parts));
                    if !files.work() {
                        break;
                    }
                }
                *out.lock().unwrap() = files.problem();
            }
            if unwanted.load(Ordering::Relaxed) {
                return files.discard();
            }
            files.finish();
            *out.lock().unwrap() = files.problem();
        });
        Self { next: Some(next), thread: Some(thread), problem, discard }
    }

    /// Does not wait.
    pub fn write(&self, start: u64, end: u64, parts: Vec<Part>) {
        if let Some(next) = &self.next {
            let _ = next.send((start, end, parts));
        }
    }

    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }

    /// Nothing more comes; the files are finished in the background.
    pub fn end(&mut self) {
        self.next = None;
    }

    /// The recording has no picture, so there will be no audio files either.
    pub fn discard(self) {
        self.discard.store(true, Ordering::Relaxed);
    }

    /// Waits until all files are finished. Returns what went wrong.
    pub fn finish(mut self) -> Option<String> {
        self.end();
        match self.thread.take().map(JoinHandle::join) {
            Some(Err(_)) => Some("The audio files could not be finished. The video has all the sound.".into()),
            _ => self.problem(),
        }
    }
}

impl Drop for AppFiles {
    fn drop(&mut self) {
        self.end();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::audio::{Mixer, Packet};
    use super::*;
    use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFStartup};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// Finished files with their first channel, by name.
    type Saved = Rc<RefCell<BTreeMap<String, Vec<i16>>>>;

    struct Memory {
        name: String,
        pcm: Vec<i16>,
        /// Length at which writing fails.
        limit: usize,
        saved: Saved,
    }
    impl Sink for Memory {
        fn write(&mut self, start: u64, pcm: &[u8]) -> bool {
            assert_eq!(start as usize, self.pcm.len(), "{}: gap", self.name);
            if self.pcm.len() >= self.limit {
                return false;
            }
            self.pcm.extend(pcm.chunks_exact(BLOCK).map(|b| i16::from_le_bytes([b[0], b[1]])));
            true
        }
        fn finish(self: Box<Self>) -> bool {
            self.saved.borrow_mut().insert(self.name, self.pcm);
            true
        }
    }

    fn app(id: &str) -> Channel {
        Channel::App(id.into())
    }

    fn part(channel: Channel, v: i16, frames: usize) -> Part {
        Part { channel, pcm: v.to_le_bytes().repeat(frames * 2), heard: v > 16 }
    }

    impl Folder<'_> {
        fn write(&mut self, start: u64, end: u64, parts: Vec<Part>) {
            self.add(start, end, parts);
            while self.work() {}
        }
    }

    fn folder<'a>(names: &[(&str, &str)], saved: &Saved, limit: impl Fn(&str) -> usize + 'a, free: &'a Cell<u64>) -> Folder<'a> {
        let path = std::env::temp_dir().join("clean-recorder-test").join(format!("Never {:?}.audio", std::thread::current().id()));
        let names = names.iter().map(|(id, name)| (id.to_string(), name.to_string())).collect();
        let saved = saved.clone();
        let open = move |p: &Path| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let limit = limit(&name);
            (limit > 0).then(|| Box::new(Memory { name, pcm: Vec::new(), limit, saved: saved.clone() }) as Box<dyn Sink>)
        };
        Folder::new(path, names, open, || free.get())
    }

    #[test]
    fn every_app_gets_its_own_file() {
        let (saved, free) = (Saved::default(), Cell::new(u64::MAX));
        let mut f = folder(&[("a", "Chat"), ("b", "Browser"), ("c", "Quiet"), ("d", "Hidden")], &saved, |_| usize::MAX, &free);
        for i in 0..10 {
            let mut parts = vec![part(Channel::Microphone, 100, 480), part(app("a"), 200, 480), part(app("c"), 5, 480)];
            if i >= 5 {
                parts.push(part(app("b"), 300, 480));
            }
            f.write(i * 480, (i + 1) * 480, parts);
        }
        f.finish();
        assert_eq!(f.problem(), None);
        // Apps without sound have no file, and nothing says that there is a hidden one.
        let saved = saved.borrow();
        assert_eq!(saved.keys().collect::<Vec<_>>(), ["Browser.m4a", "Chat.m4a", "Microphone.m4a"]);
        assert!(saved["Chat.m4a"] == [200; 4800] && saved["Microphone.m4a"] == [100; 4800]);
        assert!(saved["Browser.m4a"] == [[0; 2400], [300; 2400]].concat());
        assert!(!f.path.exists());
    }

    #[test]
    fn names_are_clean_and_never_the_same() {
        let (saved, free) = (Saved::default(), Cell::new(u64::MAX));
        let names = [("a", "Chat"), ("b", "chat"), ("c", "microphone"), ("d", "A/B: \"C\"?"), ("e", "..."), ("f", "PC sound"), ("g", "Chat (2)"), ("h", "con")];
        let mut f = folder(&names, &saved, |_| usize::MAX, &free);
        for (i, (id, _)) in names.iter().enumerate() {
            f.write(i as u64 * 10, i as u64 * 10 + 10, vec![part(app(id), 100 + i as i16, 10)]);
        }
        f.write(80, 90, vec![part(Channel::Microphone, 500, 10)]);
        f.finish();
        let saved = saved.borrow();
        // By id: each one has only its own sound.
        let found: BTreeMap<&str, i16> = saved.iter().map(|(name, pcm)| (name.as_str(), *pcm.iter().max().unwrap())).collect();
        let expected = [
            ("Chat.m4a", 100), ("chat (2).m4a", 101), ("microphone (2).m4a", 102), ("A-B- -C--.m4a", 103), ("App.m4a", 104),
            ("PC sound (2).m4a", 105), ("Chat (2) (2).m4a", 106), ("_con.m4a", 107), ("Microphone.m4a", 500),
        ];
        assert_eq!(found, expected.into());
        assert!(saved.values().all(|pcm| pcm.len() == 90));
    }

    #[test]
    fn a_problem_ends_only_its_own_file() {
        let (saved, free) = (Saved::default(), Cell::new(u64::MAX));
        let limit = |name: &str| match name {
            "Broken.m4a" => 20,
            "Never.m4a" => 0,
            _ => usize::MAX,
        };
        let mut f = folder(&[("a", "Good"), ("b", "Broken"), ("c", "Never")], &saved, limit, &free);
        for i in 0..5 {
            f.write(i * 10, i * 10 + 10, ["a", "b", "c"].map(|id| part(app(id), 100, 10)).into());
        }
        assert_eq!(f.problem().unwrap(), "These audio files end early: Broken.m4a. Cannot be saved: Never.m4a. The video has all the sound.");
        // Too little room: all end here, and no new ones are created.
        free.set(RESERVE - 1);
        f.write(RATE as u64, RATE as u64 + 10, vec![part(app("a"), 100, 10), part(Channel::Microphone, 100, 10)]);
        free.set(u64::MAX);
        f.write(RATE as u64 * 9, RATE as u64 * 9 + 10, vec![part(Channel::Microphone, 100, 10)]);
        assert!(f.problem().unwrap().starts_with("Less than 1 GB is free"));
        f.finish();
        let lengths: Vec<_> = saved.borrow().iter().map(|(name, pcm)| (name.clone(), pcm.len())).collect();
        assert_eq!(lengths, [("Broken.m4a".to_string(), 20), ("Good.m4a".to_string(), 50)]);
    }

    /// Apps are heard late, are closed, removed and come back, with a pause in between, through the same mixer
    /// as in a recording. All files start with the video and end with it.
    #[test]
    fn files_stay_as_long_as_the_video() {
        let (saved, free) = (Saved::default(), Cell::new(u64::MAX));
        let mut f = folder(&[("a", "Early"), ("b", "Late")], &saved, |_| usize::MAX, &free);
        let mut m = Mixer::new();
        m.files = true;
        let mut sources: Vec<(usize, Channel, i16)> = Vec::new();
        for step in 0..60u64 {
            let mut start = |m: &mut Mixer, source, channel: Channel, v| {
                m.start(source);
                m.set_channel(source, channel.clone());
                sources.push((source, channel, v));
            };
            match step {
                0 => start(&mut m, 0, Channel::Microphone, 100),
                5 => start(&mut m, 1, app("a"), 200),
                30 => start(&mut m, 2, app("b"), 300),
                // Closed, and later another process of the same app.
                20 => (m.stop(1), sources.retain(|s| s.0 != 1)).1,
                40 => start(&mut m, 3, app("a"), 400),
                50 => (m.stop(2), sources.retain(|s| s.0 != 2)).1,
                _ => {}
            }
            // Nothing arrives during a pause. A little out of step otherwise.
            if !(33..36).contains(&step) {
                for (source, channel, v) in &sources {
                    m.add(*source, &Packet { start: m.written, pcm: v.to_le_bytes().repeat(960 + *source * 74) });
                    m.assign(*source, Some(channel.clone()));
                }
            }
            if let Some(b) = m.take(step == 59, m.written) {
                f.write(b.start, b.end(), b.parts);
            }
        }
        f.finish();
        let saved = saved.borrow();
        assert_eq!(saved.keys().collect::<Vec<_>>(), ["Early.m4a", "Late.m4a", "Microphone.m4a"]);
        assert!(saved.values().all(|pcm| pcm.len() as u64 == m.written));
        // Each step has at least 480 frames, so these are in the middle of each part.
        let parts = |name: &str| {
            let mut parts = saved[name].clone();
            parts.dedup();
            parts
        };
        assert_eq!(parts("Early.m4a"), [0, 200, 0, 400]);
        assert_eq!(parts("Late.m4a"), [0, 300, 0]);
    }

    /// An hour of silence is written in pieces, and the other files go on meanwhile.
    #[test]
    fn others_do_not_wait_for_a_late_app() {
        const HOUR: u64 = 3600 * RATE as u64;
        let (saved, free) = (Saved::default(), Cell::new(u64::MAX));
        let mut f = folder(&[("a", "Early"), ("b", "Late")], &saved, |_| usize::MAX, &free);
        // As if the first one had been there from the start.
        f.write(0, 10, vec![part(app("a"), 100, 10)]);
        let early = f.files.get_mut(&app("a")).unwrap();
        (early.written, early.due) = (HOUR, HOUR);
        early.sink = Some(Box::new(Ignores));
        f.open = Box::new(|_| Some(Box::new(Ignores)));
        for i in 0..10 {
            let at = HOUR + i * 480;
            f.add(at, at + 480, vec![part(app("a"), 100, 480), part(app("b"), 200, 480)]);
            assert!(f.work());
            assert!(!f.files[&app("a")].missing());
            assert_eq!(f.files[&app("b")].written, (i + 1) * RATE as u64);
        }
        let mut pieces = 10;
        while f.work() {
            pieces += 1;
        }
        // An hour in seconds, and the sound that was waiting.
        assert_eq!((pieces, f.files[&app("b")].written), (3600 + 10, HOUR + 4800));
    }

    struct Ignores;
    impl Sink for Ignores {
        fn write(&mut self, _: u64, _: &[u8]) -> bool {
            true
        }
        fn finish(self: Box<Self>) -> bool {
            true
        }
    }

    /// Real files, but without any device.
    #[test]
    #[ignore]
    fn a_folder_without_a_video_is_removed() {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.unwrap();
        let path = std::env::temp_dir().join("clean-recorder-test").join("Discarded.audio");
        for keep in [true, false] {
            let files = AppFiles::start(path.clone(), [("a".to_string(), "Chat".to_string())].into());
            files.write(0, 4800, vec![part(app("a"), 100, 4800)]);
            if keep {
                assert_eq!(files.finish(), None);
                assert!(path.join("Chat.m4a").exists());
                std::fs::remove_dir_all(&path).unwrap();
            } else {
                files.discard();
                assert!(!path.exists());
            }
        }
    }
}

//! Keeps notifications of Windows out of the video, in two ways.
//!
//! 1. `Quiet` turns on "Do not disturb": Windows shows no banners, but keeps every notification in the
//!    notification center. There is no documented way. Registry values such as `ToastEnabled` have no effect
//!    until Windows is restarted, and this interface is the one the Windows settings use themselves.
//! 2. `banners` finds a banner that is shown anyway. The recording then keeps the last clean picture.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, PCWSTR, PWSTR, interface, w};

// ---------- Do not disturb ----------

const QUIET_HOURS: GUID = GUID::from_u128(0xf53321fa_34f8_4b7f_b9a3_361877cb94cf);
/// The strictest profile. With "PriorityOnly" urgent notifications still show a banner.
const SILENT: &str = "Microsoft.QuietHoursProfile.AlarmsOnly";

#[interface("6bff4732-81ec-4ffb-ae67-b6c1bc29631f")]
unsafe trait IQuietHoursSettings: IUnknown {
    fn profile(&self, id: *mut PWSTR) -> HRESULT;
    fn set_profile(&self, id: PCWSTR) -> HRESULT;
}

/// In a thread of its own, because it needs COM and the caller may be of any kind.
fn with_quiet_hours<T: Send + 'static>(f: impl FnOnce(&IQuietHoursSettings) -> Option<T> + Send + 'static) -> Option<T> {
    let (tx, rx) = channel();
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = CoCreateInstance::<_, IQuietHoursSettings>(&QUIET_HOURS, None, CLSCTX_ALL).ok().and_then(|q| f(&q));
        let _ = tx.send(result);
        if com.is_ok() {
            CoUninitialize();
        }
    });
    // Usually a few milliseconds. A service that hangs must not hold up a recording.
    rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
}

fn read(q: &IQuietHoursSettings) -> Option<String> {
    unsafe {
        let mut p = PWSTR::null();
        q.profile(&mut p).ok().ok()?;
        let text = (!p.is_null()).then(|| p.to_string().ok()).flatten();
        CoTaskMemFree(Some(p.0 as *const _));
        text.filter(|t| !t.is_empty())
    }
}

/// The profile of "Do not disturb" that is active now.
pub fn profile() -> Option<String> {
    with_quiet_hours(read)
}

/// Whether Windows has really taken it over: a policy can forbid it. If two changes follow within a few
/// milliseconds, Windows writes the older one again right after the second (measured). So the change counts only
/// if it is still there after a moment.
fn set_profile(id: &str) -> bool {
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    let id = id.to_string();
    with_quiet_hours(move |q| unsafe {
        (0..4).find_map(|_| {
            q.set_profile(PCWSTR(wide.as_ptr())).ok().ok()?;
            std::thread::sleep(Duration::from_millis(40));
            read(q).filter(|now| *now == id)
        })
    })
    .is_some()
}

/// What to do so that no banner is shown. The old profile is written down before anything changes.
#[derive(Clone, PartialEq, Debug)]
pub struct Quiet {
    old: String,
}

impl Quiet {
    /// What has to be put back later. `None`: nothing to change, or not possible.
    pub fn needed() -> Option<Self> {
        #[cfg(feature = "check")]
        if std::env::var_os("CLEAN_RECORDER_NO_QUIET").is_some() {
            return None;
        }
        Self::from(profile()?)
    }

    fn from(now: String) -> Option<Self> {
        (now != SILENT).then_some(Self { old: now })
    }

    pub fn turn_on(&self) -> bool {
        set_profile(SILENT)
    }

    /// Only if it is still as we have set it. Otherwise the user has changed it meanwhile.
    /// `false`: Windows did not do it, so it has to be tried again later.
    #[must_use]
    pub fn restore(&self) -> bool {
        match profile() {
            Some(now) if now == SILENT => set_profile(&self.old),
            now => now.is_some(),
        }
    }

    pub fn to_text(&self) -> String {
        format!("quiet {}", self.old)
    }

    pub fn from_text(line: &str) -> Option<Self> {
        let old = line.trim().strip_prefix("quiet ")?;
        // Only names of Windows: anything else in the file is damaged.
        old.starts_with("Microsoft.QuietHoursProfile.").then(|| Self { old: old.into() })
    }
}

// ---------- Banners ----------

/// Windows shows banners, the notification center and the calendar with the same program and the same kind of
/// window. The title depends on the language, the names inside of the window do not.
const BANNER: PCWSTR = w!("ToastCenterScrollViewer");

/// Answers for one window: a banner or something else. `None`: it is still empty.
type Answer = (isize, Option<bool>);

/// Remembers which windows show banners. Looking into a window takes about 10 ms, but only once for each: Windows
/// keeps them and only hides them.
pub struct Banners {
    known: HashMap<isize, bool>,
    ask: Sender<isize>,
    answers: Receiver<Answer>,
}

impl Banners {
    pub fn new() -> Self {
        let (ask, questions) = channel::<isize>();
        let (tx, answers) = channel();
        // Not in the thread of the pictures: a program that hangs would hold it up.
        std::thread::spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED);
            let automation: Option<IUIAutomation> = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL).ok();
            while let Ok(w) = questions.recv() {
                let answer = automation.as_ref().and_then(|a| look_into(a, HWND(w as *mut _)));
                if tx.send((w, answer)).is_err() {
                    break;
                }
            }
            drop(automation);
            if com.is_ok() {
                CoUninitialize();
            }
        });
        Self { known: HashMap::new(), ask, answers }
    }

    /// Whether this visible window of the shell shows a banner. If in doubt, it does.
    pub fn is_banner(&mut self, w: HWND) -> bool {
        let id = w.0 as isize;
        if let Some(known) = self.known.get(&id) {
            return *known;
        }
        while self.answers.try_recv().is_ok() {}
        if self.ask.send(id).is_err() {
            return true;
        }
        while let Ok((of, answer)) = self.answers.recv_timeout(Duration::from_millis(40)) {
            if of == id {
                if let Some(banner) = answer {
                    self.known.insert(id, banner);
                }
                return answer.unwrap_or(true);
            }
        }
        true
    }

    /// Handles of windows that are gone can be used again.
    pub fn forget_closed(&mut self) {
        self.known.retain(|w, _| unsafe { IsWindow(Some(HWND(*w as *mut _))) }.as_bool());
    }
}

fn look_into(a: &IUIAutomation, w: HWND) -> Option<bool> {
    unsafe {
        let window = a.ElementFromHandle(w).ok()?;
        let named = a.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(windows::core::BSTR::from_wide(BANNER.as_wide()))).ok()?;
        if window.FindFirst(TreeScope_Descendants, &named).is_ok() {
            return Some(true);
        }
        // Something else only if there is something in it already.
        let any = a.CreateTrueCondition().ok()?;
        window.FindFirst(TreeScope_Children, &any).is_ok().then_some(false)
    }
}

/// Windows of this kind, visible or not. `EnumWindows` leaves out those of the shell, `FindWindowEx` does not.
pub fn core_windows() -> Vec<HWND> {
    let mut out: Vec<HWND> = Vec::new();
    // The one before can be closed meanwhile, then the search ends too early.
    for _ in 0..3 {
        out.clear();
        let mut last = None;
        while let Ok(h) = unsafe { FindWindowExW(None, last, w!("Windows.UI.Core.CoreWindow"), None) } {
            if h.is_invalid() || out.len() > 1000 {
                break;
            }
            out.push(h);
            last = Some(h);
        }
        if last.is_none_or(|h| unsafe { IsWindow(Some(h)) }.as_bool()) {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_state_is_written_down_and_read_again() {
        let q = Quiet::from("Microsoft.QuietHoursProfile.Unrestricted".into()).unwrap();
        assert_eq!(Quiet::from_text(&q.to_text()), Some(q));
        // It was on already: nothing to do, so nothing to put back either.
        assert_eq!(Quiet::from(SILENT.into()), None);
        // With "Priority only" urgent ones would still be shown, so it changes and comes back.
        assert!(Quiet::from("Microsoft.QuietHoursProfile.PriorityOnly".into()).is_some());
        for damaged in ["", "2", "quiet ", "quiet something", "1 2 3 4 5 6 7 8"] {
            assert_eq!(Quiet::from_text(damaged), None, "{damaged}");
        }
    }

    /// Turns on "Do not disturb" for a moment: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn do_not_disturb_comes_back() {
        let before = profile().expect("Windows does not tell the state");
        let Some(q) = Quiet::needed() else { panic!("turn off “Do not disturb” first") };
        assert!(q.turn_on());
        assert_eq!(profile().as_deref(), Some(SILENT));
        assert!(q.restore());
        assert_eq!(profile().as_ref(), Some(&before));

        // Changed by the user meanwhile: stays.
        assert!(q.turn_on() && set_profile("Microsoft.QuietHoursProfile.PriorityOnly"));
        assert!(q.restore());
        let kept = profile();
        assert!(set_profile(&before));
        assert_eq!(kept.as_deref(), Some("Microsoft.QuietHoursProfile.PriorityOnly"));

        // On and off again as quickly as possible: Windows writes an older value then, which must not stay.
        for i in 0..10 {
            assert!(q.turn_on() && q.restore(), "{i}");
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(profile().as_ref(), Some(&before));
    }
}

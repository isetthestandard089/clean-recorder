//! Choosing shortcuts: reads the next keys, names them like the keyboard does, and finds out whether another
//! program uses them already.

use crate::model::{Pressed, Shortcut};
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn modifiers(s: &Shortcut) -> HOT_KEY_MODIFIERS {
    [(s.ctrl, MOD_CONTROL), (s.alt, MOD_ALT), (s.shift, MOD_SHIFT)].into_iter().filter(|m| m.0).fold(MOD_NOREPEAT, |a, m| a | m.1)
}

/// Whether no other program uses it. Not while recording: then it is our own.
pub fn shortcut_free(s: &Shortcut) -> bool {
    const PROBE: i32 = 100;
    unsafe {
        let free = RegisterHotKey(None, PROBE, modifiers(s), s.key as u32).is_ok();
        if free {
            let _ = UnregisterHotKey(None, PROBE);
        }
        free
    }
}

/// These have two places on the keyboard, and Windows takes the number pad otherwise.
fn extended(key: u16) -> bool {
    matches!(key, 0x21..=0x28 | 0x2D | 0x2E | 0x6F | 0x90)
}

/// Name of a key on the current keyboard layout, such as "Z", "Ö" or "F9".
pub fn key_name(key: u16) -> String {
    let scan = unsafe { MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC) } & 0xFF;
    let mut buf = [0u16; 64];
    let n = unsafe { GetKeyNameTextW((scan << 16 | (extended(key) as u32) << 24) as i32, &mut buf) };
    let name = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    match name.chars().count() {
        _ if (0x70..=0x87).contains(&key) => format!("F{}", key - 0x6F),
        0 => format!("Key {key}"),
        1 => name.to_uppercase(),
        // Windows has them in capitals, "LEERTASTE" for example.
        _ => name.chars().take(1).chain(name.chars().skip(1).flat_map(char::to_lowercase)).collect(),
    }
}

/// The character it types: Ctrl and Alt together are the same as AltGr.
pub fn types_character(s: &Shortcut) -> Option<String> {
    if !(s.ctrl && s.alt) {
        return None;
    }
    let mut state = [0u8; 256];
    for (on, key) in [(true, VK_CONTROL), (true, VK_MENU), (s.shift, VK_SHIFT)] {
        state[key.0 as usize] = if on { 0x80 } else { 0 };
    }
    let mut buf = [0u16; 8];
    unsafe {
        let scan = MapVirtualKeyW(s.key as u32, MAPVK_VK_TO_VSC);
        // 4: does not change what is typed next.
        let n = ToUnicodeEx(s.key as u32, scan, &state, &mut buf, 4, Some(GetKeyboardLayout(0)));
        let text = String::from_utf16_lossy(&buf[..n.unsigned_abs().min(8) as usize]);
        Some(text).filter(|t| !t.is_empty() && !t.chars().any(char::is_control))
    }
}

/// What happens to the keys while a new shortcut is chosen. Without Windows, so that it can be tested.
#[derive(Default)]
struct Keys {
    /// Held back; the program below never sees that they are released either.
    swallowed: HashSet<u16>,
    /// Were down before. The first of them is the key that has opened this.
    old: HashSet<u16>,
    /// Released since the last key was pressed.
    released: HashSet<u16>,
    /// Something was chosen: only waits until all keys are up.
    done: bool,
}

impl Keys {
    /// Whether to hold the key back, and what it means.
    fn event(&mut self, key: u16, down: bool) -> (bool, Option<Pressed>) {
        if !down {
            if self.old.remove(&key) {
                return (false, None);
            }
            if self.swallowed.remove(&key) {
                self.released.insert(key);
                return (true, None);
            }
            // Released, but never pressed: a shortcut of another program, Windows takes only the pressing away.
            return (false, if self.done { None } else { self.meaning(key) });
        }
        if self.old.contains(&key) {
            return (false, None);
        }
        self.released.clear();
        let again = !self.swallowed.insert(key);
        if again || self.done {
            return (true, None);
        }
        (true, self.meaning(key))
    }

    /// With the keys that are down, or were until just now.
    fn meaning(&self, key: u16) -> Option<Pressed> {
        let held = |keys: &[u16]| keys.iter().any(|k| [&self.swallowed, &self.released, &self.old].iter().any(|s| s.contains(k)));
        let s = Shortcut { key, ctrl: held(&[0x11, 0xA2, 0xA3]), alt: held(&[0x12, 0xA4, 0xA5]), shift: held(&[0x10, 0xA0, 0xA1]) };
        match key {
            0x5B | 0x5C => Some(Pressed::WindowsKey),
            _ if held(&[0x5B, 0x5C]) => Some(Pressed::WindowsKey),
            0x1B if !(s.ctrl || s.alt || s.shift) => Some(Pressed::Cancel),
            _ if Shortcut::is_modifier(key) => None,
            _ => Some(Pressed::Keys(s)),
        }
    }
}

struct Reader {
    keys: Keys,
    tell: Sender<Pressed>,
    ctx: eframe::egui::Context,
    /// When the shortcut was chosen. Afterwards only the keys that are still down are held back.
    ended: Option<Instant>,
}

thread_local! {
    static READER: RefCell<Option<Reader>> = const { RefCell::new(None) };
}

/// Lets the dialog see the keys before the window gets them, Alt+F4 would close it otherwise. These are only the
/// messages of our own window: nothing here reads the keyboard of other programs.
pub fn event_loop() -> Option<eframe::EventLoopBuilderHook> {
    Some(Box::new(|builder| {
        winit::platform::windows::EventLoopBuilderExtWindows::with_msg_hook(builder, |msg| hold_back(unsafe { &*(msg as *const MSG) }));
    }))
}

/// Whether the window must not get this message.
fn hold_back(msg: &MSG) -> bool {
    let down = match msg.message {
        WM_KEYDOWN | WM_SYSKEYDOWN => true,
        WM_KEYUP | WM_SYSKEYUP => false,
        _ => return false,
    };
    let key = msg.wParam.0 as u16;
    // Belongs to an input method or is text without a key.
    if key == VK_PROCESSKEY.0 || key == VK_PACKET.0 {
        return false;
    }
    READER.with_borrow_mut(|reader| {
        // A key that is still down would repeat and press something in the window.
        if reader.as_ref().is_some_and(|r| r.ended.is_some_and(|t| r.keys.swallowed.is_empty() || t.elapsed() > Duration::from_secs(3))) {
            *reader = None;
        }
        let Some(r) = reader else { return false };
        let (hold, pressed) = r.keys.event(key, down);
        if let Some(p) = pressed {
            let _ = r.tell.send(p);
            r.ctx.request_repaint();
        }
        hold
    })
}

/// Reads keys only as long as it exists, and only while our window has the focus. Needs `event_loop`.
pub struct KeyReader {
    pressed: Receiver<Pressed>,
}

impl KeyReader {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let (tell, pressed) = channel();
        let old = (1..=0xFEu16).filter(|k| unsafe { GetKeyState(*k as i32) } < 0).collect();
        READER.set(Some(Reader { keys: Keys { old, ..Default::default() }, tell, ctx, ended: None }));
        Self { pressed }
    }

    pub fn next(&self) -> Option<Pressed> {
        self.pressed.try_recv().ok()
    }
}

impl Drop for KeyReader {
    fn drop(&mut self) {
        READER.with_borrow_mut(|reader| {
            if let Some(r) = reader {
                (r.keys.done, r.ended) = (true, Some(Instant::now()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::WPARAM;

    const CTRL: u16 = 0xA2;
    const SHIFT: u16 = 0xA0;

    fn plain(key: u16) -> Shortcut {
        Shortcut { key, ctrl: false, alt: false, shift: false }
    }

    #[test]
    fn keys_become_a_shortcut_and_reach_nobody_else() {
        let mut k = Keys::default();
        assert_eq!(k.event(CTRL, true), (true, None));
        assert_eq!(k.event(SHIFT, true), (true, None));
        assert_eq!(k.event(0x74, true), (true, Some(Pressed::Keys(Shortcut { ctrl: true, shift: true, ..plain(0x74) }))));
        k.done = true;
        // Held down for longer, and another key before all are released.
        assert_eq!(k.event(0x74, true), (true, None));
        assert_eq!(k.event(0x41, true), (true, None));
        for key in [0x74, 0x41, CTRL, SHIFT] {
            assert!(!k.swallowed.is_empty());
            assert_eq!(k.event(key, false), (true, None));
        }
        assert!(k.swallowed.is_empty());
    }

    #[test]
    fn the_key_that_opened_it_does_not_count() {
        // The space bar on the button, still down.
        let mut k = Keys { old: [0x20].into(), ..Default::default() };
        assert_eq!(k.event(0x20, true), (false, None));
        assert_eq!(k.event(0x20, false), (false, None));
        assert_eq!(k.event(0x20, true), (true, Some(Pressed::Keys(plain(0x20)))));
    }

    #[test]
    fn escape_cancels_and_the_windows_key_is_noticed() {
        assert_eq!(Keys::default().event(0x1B, true), (true, Some(Pressed::Cancel)));
        let mut k = Keys::default();
        assert_eq!(k.event(0x5B, true), (true, Some(Pressed::WindowsKey)));
        assert_eq!(k.event(0x44, true), (true, Some(Pressed::WindowsKey)));
        // AltGr is Ctrl and Alt.
        let mut k = Keys::default();
        assert_eq!((k.event(CTRL, true).1, k.event(0xA5, true).1), (None, None));
        assert_eq!(k.event(0x51, true).1, Some(Pressed::Keys(Shortcut { ctrl: true, alt: true, ..plain(0x51) })));
    }

    #[test]
    fn a_key_another_program_takes_away_is_noticed_when_released() {
        let taken = Some(Pressed::Keys(Shortcut { ctrl: true, shift: true, ..plain(0x7B) }));
        let mut k = Keys::default();
        k.event(0x11, true);
        k.event(0x10, true);
        assert_eq!(k.event(0x7B, false), (false, taken));
        // Ctrl and Shift are released first.
        for key in [0x11, 0x10] {
            assert_eq!(k.event(key, false), (true, None));
        }
        assert_eq!(k.event(0x7B, false), (false, taken));
        // They do not count for the next key any more.
        assert_eq!(k.event(0x74, true), (true, Some(Pressed::Keys(plain(0x74)))));
        k.done = true;
        assert_eq!(k.event(0x7B, false), (false, None));
    }

    #[test]
    fn only_key_messages_are_held_back_and_only_while_reading() {
        let msg = |message: u32, key: u16| MSG { message, wParam: WPARAM(key as usize), ..Default::default() };
        assert!(!hold_back(&msg(WM_KEYDOWN, 0x74)));
        let reader = KeyReader::new(Default::default());
        assert!(!hold_back(&msg(WM_MOUSEMOVE, 0x74)) && !hold_back(&msg(WM_KEYDOWN, VK_PROCESSKEY.0)));
        assert_eq!(reader.next(), None);
        // Alt+F4 must not close the window.
        assert!(hold_back(&msg(WM_SYSKEYDOWN, 0x12)) && hold_back(&msg(WM_SYSKEYDOWN, 0x73)));
        assert_eq!(reader.next(), Some(Pressed::Keys(Shortcut { alt: true, ..plain(0x73) })));
        drop(reader);
        // Still down: held back until released, then everything is as before.
        assert!(hold_back(&msg(WM_SYSKEYDOWN, 0x73)) && hold_back(&msg(WM_SYSKEYUP, 0x73)) && hold_back(&msg(WM_KEYUP, 0x12)));
        assert!(!hold_back(&msg(WM_SYSKEYDOWN, 0x12)) && !hold_back(&msg(WM_SYSKEYDOWN, 0x73)));
    }

    #[test]
    fn keys_have_names() {
        assert_eq!((key_name(0x70), key_name(0x78), key_name(0x87)), ("F1".into(), "F9".into(), "F24".into()));
        assert_eq!(key_name(0x41), "A");
        // Not the one of the number pad.
        assert_ne!(key_name(0x24), key_name(0x67));
        for key in [0x20, 0x21, 0x2D, 0x2E, 0x31, 0x60, 0xBA, 0xDE] {
            assert!(!key_name(key).starts_with("Key "), "{key:x}");
        }
    }

    /// Needs the German and the American keyboard in Windows: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn names_follow_the_keyboard() {
        let q = Shortcut { ctrl: true, alt: true, ..plain(0x51) };
        std::thread::spawn(move || unsafe {
            let mut list = [HKL::default(); 32];
            let n = GetKeyboardLayoutList(Some(&mut list)) as usize;
            let before = GetKeyboardLayout(0);
            for (language, names, typed) in [(0x407, ["Z", "Y", "Ö"], Some("@")), (0x409, ["Z", "Y", "`"], None)] {
                // Never adds a keyboard, that would stay.
                let Some(&layout) = list[..n].iter().find(|l| l.0 as usize >> 16 == language) else {
                    println!("{language:x} is not installed");
                    continue;
                };
                ActivateKeyboardLayout(layout, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0)).unwrap();
                let found = [0x5A, 0x59, 0xC0].map(key_name);
                let character = types_character(&q);
                println!("{language:x}: {found:?} {character:?}");
                ActivateKeyboardLayout(before, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0)).unwrap();
                assert_eq!(found, names);
                assert_eq!(character.as_deref(), typed);
            }
        })
        .join()
        .unwrap();
    }

    /// Uses a shortcut for a moment: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn a_shortcut_of_another_program_is_noticed() {
        let s = Shortcut { ctrl: true, alt: true, shift: true, ..plain(0x86) };
        assert!(shortcut_free(&s) && shortcut_free(&s));
        // Another thread is as good as another program.
        let (tx, rx) = channel();
        let (end, wait) = channel::<()>();
        let other = std::thread::spawn(move || unsafe {
            tx.send(RegisterHotKey(None, 1, modifiers(&s), s.key as u32).is_ok()).unwrap();
            let _ = wait.recv();
            let _ = UnregisterHotKey(None, 1);
        });
        assert!(rx.recv().unwrap());
        assert!(!shortcut_free(&s));
        drop(end);
        other.join().unwrap();
        assert!(shortcut_free(&s));
    }
}

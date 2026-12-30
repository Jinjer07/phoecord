//! Key presses and the pasteboard inside the client on macOS (#1657), for the hooks that finish a
//! click with keys: GifPaste (Cmd+V into the message box), BetterUploadButton (the "+" menu's first
//! item) and NoMaskedUrlPaste (Backspace before Cmd+V).
//!
//! The presses are `NSEvent`s posted to the client's own queue, so they reach its key window as
//! typed ones do and need no accessibility permission, which `CGEventPost` would. In a process
//! without AppKit (the proxy, a test) nothing happens (`objc`).

use super::objc::{Id, Pool, after, application, class, send, string};
use std::ffi::{CStr, c_void};
use std::time::Duration;

/// `NSEventModifierFlagShift`, `...Command`, `...NumericPad`, `...Function`.
const SHIFT: usize = 1 << 17;
const COMMAND: usize = 1 << 20;
const NUMERIC_PAD: usize = 1 << 21;
const FUNCTION: usize = 1 << 23;
/// `NSEventTypeKeyDown`, `NSEventTypeKeyUp`.
const KEY_DOWN: usize = 10;
const KEY_UP: usize = 11;

/// One key as a keyboard sends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// The virtual key code, by the key's place on the keyboard.
    code: u16,
    text: &'static CStr,
    flags: usize,
}

/// Cmd+V.
pub static PASTE: [Key; 1] = [Key {
    code: 9,
    text: c"v",
    flags: COMMAND,
}];
/// Backspace (`NSDeleteCharacter`), then Cmd+V.
pub static CLEAR_PASTE: [Key; 2] = [
    Key {
        code: 51,
        text: c"\u{7f}",
        flags: 0,
    },
    Key {
        code: 9,
        text: c"v",
        flags: COMMAND,
    },
];
/// Down (`NSDownArrowFunctionKey`), then Return.
pub static DOWN_RETURN: [Key; 2] = [
    Key {
        code: 125,
        text: c"\u{f701}",
        flags: NUMERIC_PAD | FUNCTION,
    },
    Key {
        code: 36,
        text: c"\r",
        flags: 0,
    },
];

/// Whether Shift is held now.
pub fn shift_held() -> bool {
    let Some(event) = class(c"NSEvent") else {
        return false;
    };
    // SAFETY: `+modifierFlags` takes nothing and returns the flags.
    (unsafe { send!(event, c"modifierFlags"; usize) }) & SHIFT != 0
}

/// The `NSEvent` of `key` going down or up in window `window`.
///
/// # Safety
/// Under a [`Pool`].
unsafe fn event(key: Key, down: bool, window: isize) -> Option<Id> {
    let class = class(c"NSEvent")?;
    let kind = if down { KEY_DOWN } else { KEY_UP };
    // SAFETY: the method's own signature (`NSPoint` is two doubles), with live strings and no
    // graphics context.
    let made = unsafe {
        let text = string(key.text)?;
        send!(
            class,
            c"keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:",
            kind => usize,
            0.0 => f64,
            0.0 => f64,
            key.flags => usize,
            0.0 => f64,
            window => isize,
            std::ptr::null_mut() => Id,
            text => Id,
            text => Id,
            false => bool,
            key.code => u16;
            Id
        )
    };
    Some(made).filter(|made| !made.is_null())
}

/// Presses `keys`, one after another, in the client's key window after `wait`; nothing when the
/// client is not in front then. Whether they were asked for: not in a process without AppKit.
pub fn press_later(keys: &'static [Key], wait: Duration) -> bool {
    if class(c"NSApplication").is_none() {
        return false;
    }
    // The queue takes one pointer: the slice goes in a box that `press` takes back.
    let context = Box::into_raw(Box::new(keys)).cast();
    // SAFETY: `press` runs once with `context`.
    unsafe { after(wait, context, press) };
    true
}

extern "C" fn press(context: *mut c_void) {
    // SAFETY: the box `press_later` made, given to this call only.
    let keys = *unsafe { Box::from_raw(context.cast::<&'static [Key]>()) };
    let _pool = Pool::new();
    let Some(app) = application() else {
        return;
    };
    // SAFETY: on the main thread; each method with its own signature, and `nil` is checked.
    unsafe {
        if !send!(app, c"isActive"; bool) {
            return;
        }
        let window = send!(app, c"keyWindow"; Id);
        if window.is_null() {
            return;
        }
        let number = send!(window, c"windowNumber"; isize);
        for &key in keys {
            for down in [true, false] {
                if let Some(event) = event(key, down, number) {
                    send!(app, c"postEvent:atStart:", event => Id, false => bool; ());
                }
            }
        }
    }
}

/// The general pasteboard's text, of `max` UTF-16 units at most; `None` when it holds none or a
/// longer one, or in a process without AppKit.
pub fn text(max: usize) -> Option<String> {
    let _pool = Pool::new();
    let class = class(c"NSPasteboard")?;
    // SAFETY: each method with its own signature, `nil` checked; the string and its UTF-8 bytes
    // live until the pool is drained, after the copy.
    unsafe {
        let board = send!(class, c"generalPasteboard"; Id);
        let kind = string(c"public.utf8-plain-text")?;
        let text = send!(board, c"stringForType:", kind => Id; Id);
        if text.is_null() || send!(text, c"length"; usize) > max {
            return None;
        }
        let bytes = send!(text, c"UTF8String"; *const std::ffi::c_char);
        if bytes.is_null() {
            return None;
        }
        Some(CStr::from_ptr(bytes).to_string_lossy().into_owned())
    }
}

/// Puts `text` on the general pasteboard; `false` when it did not take it, or in a process without
/// AppKit.
pub fn copy(text: &CStr) -> bool {
    let _pool = Pool::new();
    let Some(class) = class(c"NSPasteboard") else {
        return false;
    };
    // SAFETY: each method with its own signature; the strings live until the pool is drained, and
    // the pasteboard copies them.
    unsafe {
        let (Some(text), Some(kind)) = (string(text), string(c"public.utf8-plain-text")) else {
            return false;
        };
        let board = send!(class, c"generalPasteboard"; Id);
        if board.is_null() {
            return false;
        }
        let _: isize = send!(board, c"clearContents"; isize);
        send!(board, c"setString:forType:", text => Id, kind => Id; bool)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::objc::{Sel, appkit, objc_msgSend, sel};
    use std::ffi::c_char;

    #[test]
    fn an_event_says_the_key_the_flags_and_the_window() {
        appkit();
        let _pool = Pool::new();
        for (key, down, text) in [
            (PASTE[0], true, "v"),
            (DOWN_RETURN[0], true, "\u{f701}"),
            (DOWN_RETURN[1], false, "\r"),
            (CLEAR_PASTE[0], true, "\u{7f}"),
        ] {
            // SAFETY: under the pool; each getter with its own signature.
            unsafe {
                let event = event(key, down, 42).expect("an event");
                assert_eq!(
                    send!(event, c"type"; usize),
                    if down { KEY_DOWN } else { KEY_UP }
                );
                assert_eq!(send!(event, c"keyCode"; u16), key.code);
                assert_eq!(send!(event, c"modifierFlags"; usize) & key.flags, key.flags);
                assert_eq!(send!(event, c"windowNumber"; isize), 42);
                assert!(!send!(event, c"isARepeat"; bool));
                for getter in [c"characters", c"charactersIgnoringModifiers"] {
                    type Get = unsafe extern "C" fn(Id, Sel) -> Id;
                    let get = std::mem::transmute::<unsafe extern "C" fn(), Get>(objc_msgSend);
                    let said = send!(get(event, sel(getter)), c"UTF8String"; *const c_char);
                    assert_eq!(CStr::from_ptr(said).to_str(), Ok(text));
                }
            }
        }
    }
}

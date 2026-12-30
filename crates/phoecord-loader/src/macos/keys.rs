//! Key presses and the pasteboard inside the client on macOS (#1657), for the hooks that finish a
//! click with keys: GifPaste (Cmd+V into the message box) and BetterUploadButton (the "+" menu's
//! first item).
//!
//! The presses are `NSEvent`s posted to the client's own queue, so they reach its key window as
//! typed ones do and need no accessibility permission, which `CGEventPost` would. AppKit is not
//! linked: its classes are looked up in the process, and in one without them (the proxy, a test)
//! nothing happens.

use std::ffi::{CStr, c_char, c_void};
use std::time::Duration;

type Id = *mut c_void;
type Sel = *const c_void;

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_time(when: u64, delta: i64) -> u64;
    fn dispatch_after_f(
        when: u64,
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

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

/// Drains what a block of calls autoreleased, off the main thread too.
struct Pool(*mut c_void);

impl Pool {
    fn new() -> Pool {
        // SAFETY: a pool may be pushed on any thread; `drop` pops it on the same one.
        Pool(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // SAFETY: the pool `new` pushed; pools are dropped in the reverse order.
        unsafe { objc_autoreleasePoolPop(self.0) }
    }
}

fn class(name: &CStr) -> Option<Id> {
    // SAFETY: a lookup by a NUL-terminated name.
    Some(unsafe { objc_getClass(name.as_ptr()) }).filter(|class| !class.is_null())
}

fn sel(name: &CStr) -> Sel {
    // SAFETY: as above.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// Sends `name` to `to` with the arguments given, as the method's own C signature.
macro_rules! send {
    ($to:expr, $name:literal $(, $arg:expr => $kind:ty)* ; $ret:ty) => {{
        type Method = unsafe extern "C" fn(Id, Sel $(, $kind)*) -> $ret;
        let method = std::mem::transmute::<unsafe extern "C" fn(), Method>(objc_msgSend);
        method($to, sel($name) $(, $arg)*)
    }};
}

/// An autoreleased `NSString`.
///
/// # Safety
/// Under a [`Pool`].
unsafe fn string(text: &CStr) -> Option<Id> {
    let made = class(c"NSString")?;
    // SAFETY: `+stringWithUTF8String:` copies a NUL-terminated string.
    let made = unsafe { send!(made, c"stringWithUTF8String:", text.as_ptr() => *const c_char; Id) };
    Some(made).filter(|made| !made.is_null())
}

/// The application object of a process that has one.
fn application() -> Option<Id> {
    let class = class(c"NSApplication")?;
    // SAFETY: `+sharedApplication` takes nothing; in the client it exists already.
    Some(unsafe { send!(class, c"sharedApplication"; Id) }).filter(|app| !app.is_null())
}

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
    // SAFETY: the main queue lives as long as the process, and `press` runs once with `context`.
    unsafe {
        let when = dispatch_time(0, i64::try_from(wait.as_nanos()).unwrap_or(0));
        dispatch_after_f(when, &raw const _dispatch_main_q, context, press);
    }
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

    /// Loads AppKit into the test, which does not link it.
    fn appkit() {
        unsafe extern "C" {
            fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        }
        let path = c"/System/Library/Frameworks/AppKit.framework/AppKit";
        // SAFETY: a system framework.
        assert!(!unsafe { dlopen(path.as_ptr(), 1) }.is_null());
    }

    #[test]
    fn an_event_says_the_key_the_flags_and_the_window() {
        appkit();
        let _pool = Pool::new();
        for (key, down, text) in [
            (PASTE[0], true, "v"),
            (DOWN_RETURN[0], true, "\u{f701}"),
            (DOWN_RETURN[1], false, "\r"),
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

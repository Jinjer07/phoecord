//! Calling the client's own AppKit on macOS (#1657): `macos::keys`, `macos::video`,
//! `macos::wheel` and `macos::lens`. No framework is linked: classes are looked up in the process,
//! and one without them (the proxy, a test) gets `None`.

use std::ffi::{CStr, c_char, c_void};
use std::time::Duration;

pub(super) type Id = *mut c_void;
pub(super) type Sel = *const c_void;

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    pub(super) fn objc_msgSend();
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
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
}

/// Drains what a block of calls autoreleased, off the main thread too.
pub(super) struct Pool(*mut c_void);

impl Pool {
    pub(super) fn new() -> Pool {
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

pub(super) fn class(name: &CStr) -> Option<Id> {
    // SAFETY: a lookup by a NUL-terminated name.
    Some(unsafe { objc_getClass(name.as_ptr()) }).filter(|class| !class.is_null())
}

pub(super) fn sel(name: &CStr) -> Sel {
    // SAFETY: as above.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// Sends `name` to `to` with the arguments given, as the method's own C signature.
macro_rules! send {
    ($to:expr, $name:literal $(, $arg:expr => $kind:ty)* ; $ret:ty) => {{
        type Method = unsafe extern "C" fn(
            $crate::macos::objc::Id,
            $crate::macos::objc::Sel
            $(, $kind)*
        ) -> $ret;
        let method = std::mem::transmute::<unsafe extern "C" fn(), Method>(
            $crate::macos::objc::objc_msgSend,
        );
        method($to, $crate::macos::objc::sel($name) $(, $arg)*)
    }};
}
pub(super) use send;

/// An autoreleased `NSString`.
///
/// # Safety
/// Under a [`Pool`].
pub(super) unsafe fn string(text: &CStr) -> Option<Id> {
    let made = class(c"NSString")?;
    // SAFETY: `+stringWithUTF8String:` copies a NUL-terminated string.
    let made = unsafe { send!(made, c"stringWithUTF8String:", text.as_ptr() => *const c_char; Id) };
    Some(made).filter(|made| !made.is_null())
}

/// The application object of a process that has one.
pub(super) fn application() -> Option<Id> {
    let class = class(c"NSApplication")?;
    // SAFETY: `+sharedApplication` takes nothing; in the client it exists already.
    Some(unsafe { send!(class, c"sharedApplication"; Id) }).filter(|app| !app.is_null())
}

/// Runs `work` with `context` on the main thread after `wait`.
///
/// # Safety
/// `work` may run with `context` there, once.
pub(super) unsafe fn after(wait: Duration, context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    // SAFETY: the main queue lives as long as the process; the rest is the caller's contract.
    unsafe {
        let when = dispatch_time(0, i64::try_from(wait.as_nanos()).unwrap_or(0));
        dispatch_after_f(when, &raw const _dispatch_main_q, context, work);
    }
}

/// Loads a system framework by its path; whether it is in the process then.
pub(super) fn load(path: &CStr) -> bool {
    const RTLD_LAZY: i32 = 1;
    // SAFETY: a NUL-terminated path; the callers name system frameworks only.
    !unsafe { dlopen(path.as_ptr(), RTLD_LAZY) }.is_null()
}

/// Loads AppKit into a test, which does not link it.
#[cfg(test)]
pub(super) fn appkit() {
    assert!(load(c"/System/Library/Frameworks/AppKit.framework/AppKit"));
}

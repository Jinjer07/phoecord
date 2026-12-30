//! PictureInPicture's window on macOS (#1657): AVKit's player in a small panel over the others, in
//! the client's process. The Windows one is `video_window`'s WebView2 page.
//!
//! The panel is made on the main thread, after the click that asked for it has returned: a window
//! that comes up takes events of the client's own window at once. It stays over other apps and
//! full-screen spaces, takes no keyboard focus from the client until it is clicked, and stops the
//! video when it closes. One at a time: a new video closes the open one.

use super::objc::{Id, Pool, Sel, after, application, class, load, sel, send, string};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_allocateClassPair(parent: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn class_addMethod(class: Id, name: Sel, code: *const c_void, types: *const c_char) -> bool;
    fn objc_msgSendSuper();
}

/// `NSWindowStyleMaskTitled`, `...Closable`, `...Resizable`, `...UtilityWindow`,
/// `...NonactivatingPanel`.
const STYLE: usize = 1 | 1 << 1 | 1 << 3 | 1 << 4 | 1 << 7;
/// `NSBackingStoreBuffered`.
pub(super) const BUFFERED: usize = 2;
/// `NSFloatingWindowLevel`.
const FLOATING: isize = 3;
/// `NSWindowCollectionBehaviorCanJoinAllSpaces`, `...FullScreenAuxiliary`.
pub(super) const EVERY_SPACE: usize = 1 | 1 << 8;
/// Space between the window and the screen's corner.
const MARGIN: f64 = 24.0;

/// `NSRect`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Rect {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

/// `NSSize`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Size {
    width: f64,
    height: f64,
}

/// `struct objc_super`.
#[repr(C)]
struct Super {
    to: Id,
    class: Id,
}

/// What [`open`] was asked for.
struct Wanted {
    url: CString,
    title: CString,
    size: (u32, u32),
    looping: bool,
}

/// The open window, each a reference of ours. Used on the main thread only.
struct Open {
    panel: Id,
    player: Id,
    /// Null for a video played once.
    looper: Id,
}

// SAFETY: the pointers are only used on the main thread, where `show` and `close` run.
unsafe impl Send for Open {}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn opened() -> std::sync::MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether AVFoundation plays the file `url` names: no WebM, which the client itself plays.
fn playable(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "mp4" | "mov" | "m4v")
}

/// Plays `url` in the window, `size` points large, soon; `false` in a process without AppKit, or
/// for a file the system does not play.
pub fn open(url: &str, size: (u32, u32), looping: bool, title: &str) -> bool {
    if !playable(url)
        || class(c"NSApplication").is_none()
        || !load(c"/System/Library/Frameworks/AVKit.framework/AVKit")
    {
        return false;
    }
    let (Ok(url), Ok(title)) = (CString::new(url), CString::new(title)) else {
        return false;
    };
    let wanted = Box::new(Wanted {
        url,
        title,
        size,
        looping,
    });
    // SAFETY: `show` takes the box back, once.
    unsafe { after(Duration::ZERO, Box::into_raw(wanted).cast(), show) };
    true
}

extern "C" fn show(context: *mut c_void) {
    // SAFETY: the box `open` made, given to this call only.
    let wanted = unsafe { Box::from_raw(context.cast::<Wanted>()) };
    let _pool = Pool::new();
    let before = opened().as_ref().map(|open| open.panel);
    // SAFETY: on the main thread, under the pool.
    unsafe {
        if let Some(panel) = before {
            send!(panel, c"close"; ());
        }
        if make(&wanted).is_none() {
            crate::log::Logger::from_env().log("picture in picture: no window");
        }
    }
}

/// The window at the bottom right of `screen`, the part of the screen that is free.
fn place(screen: Rect, (width, height): (u32, u32)) -> Rect {
    let (width, height) = (f64::from(width), f64::from(height));
    Rect {
        x: screen.x + (screen.width - width - MARGIN).max(0.0),
        y: screen.y + MARGIN,
        width,
        height,
    }
}

/// The player for `url` and what makes it loop, a reference of ours on each.
///
/// # Safety
/// On the main thread, under a [`Pool`].
unsafe fn player(url: Id, looping: bool) -> Option<(Id, Id)> {
    let some = |id: Id| Some(id).filter(|id| !id.is_null());
    // SAFETY: each method with its own signature, on classes looked up in the process.
    unsafe {
        let (player, looper) = if looping {
            let item = send!(class(c"AVPlayerItem")?, c"playerItemWithURL:", url => Id; Id);
            let player = some(send!(class(c"AVQueuePlayer")?, c"new"; Id))?;
            let looper = send!(
                class(c"AVPlayerLooper")?,
                c"playerLooperWithPlayer:templateItem:",
                player => Id,
                some(item)? => Id;
                Id
            );
            (player, send!(looper, c"retain"; Id))
        } else {
            let player = send!(class(c"AVPlayer")?, c"playerWithURL:", url => Id; Id);
            (send!(some(player)?, c"retain"; Id), std::ptr::null_mut())
        };
        Some((player, looper))
    }
}

/// Makes the window and starts the video.
///
/// # Safety
/// On the main thread, under a [`Pool`], with no window open.
unsafe fn make(wanted: &Wanted) -> Option<()> {
    let some = |id: Id| Some(id).filter(|id| !id.is_null());
    application()?;
    // SAFETY: each method with its own signature, on classes looked up in the process and on
    // objects checked against `nil` (which a message does nothing to).
    unsafe {
        let link = string(&wanted.url)?;
        let url = some(send!(class(c"NSURL")?, c"URLWithString:", link => Id; Id))?;
        let screen = some(send!(class(c"NSScreen")?, c"mainScreen"; Id))?;
        let frame = place(send!(screen, c"visibleFrame"; Rect), wanted.size);
        let views = class(c"AVPlayerView")?;
        let panels = panel_class()?;
        let (player, looper) = player(url, wanted.looping)?;
        let panel = send!(panels, c"alloc"; Id);
        let panel = send!(
            panel,
            c"initWithContentRect:styleMask:backing:defer:",
            frame => Rect,
            STYLE => usize,
            BUFFERED => usize,
            false => bool;
            Id
        );
        let view = send!(views, c"alloc"; Id);
        let view = send!(view, c"initWithFrame:", frame => Rect; Id);
        // Ours until `close`, which also ends what was made should one of the two be missing.
        *opened() = Some(Open {
            panel,
            player,
            looper,
        });
        send!(panel, c"setReleasedWhenClosed:", false => bool; ());
        // A panel hides with its app else.
        send!(panel, c"setHidesOnDeactivate:", false => bool; ());
        send!(panel, c"setBecomesKeyOnlyIfNeeded:", true => bool; ());
        send!(panel, c"setLevel:", FLOATING => isize; ());
        send!(panel, c"setCollectionBehavior:", EVERY_SPACE => usize; ());
        let shape = Size {
            width: frame.width,
            height: frame.height,
        };
        send!(panel, c"setContentAspectRatio:", shape => Size; ());
        if let Some(title) = string(&wanted.title) {
            send!(panel, c"setTitle:", title => Id; ());
        }
        send!(view, c"setPlayer:", player => Id; ());
        send!(panel, c"setContentView:", view => Id; ());
        send!(view, c"release"; ());
        send!(panel, c"orderFrontRegardless"; ());
        send!(player, c"play"; ());
        some(panel).map(|_| ())
    }
}

/// `NSPanel` with a `close` of our own.
fn panel_class() -> Option<Id> {
    const NAME: &CStr = c"PhoeCordVideoPanel";
    if let Some(made) = class(NAME) {
        return Some(made);
    }
    let parent = class(c"NSPanel")?;
    // SAFETY: a new class with one method of the type `- (void)close`; it is registered once, as
    // the main thread alone comes here.
    unsafe {
        let made = objc_allocateClassPair(parent, NAME.as_ptr(), 0);
        if made.is_null() {
            return None;
        }
        let code = close as extern "C" fn(Id, Sel) as *const c_void;
        class_addMethod(made, sel(c"close"), code, c"v@:".as_ptr());
        objc_registerClassPair(made);
        Some(made)
    }
}

/// `-[PhoeCordVideoPanel close]`: stops the video, closes the window and drops both.
extern "C" fn close(panel: Id, name: Sel) {
    let ours = {
        let mut open = opened();
        if open.as_ref().is_some_and(|open| open.panel == panel) {
            open.take()
        } else {
            None
        }
    };
    // SAFETY: on the main thread, as every message to a window; the objects are the ones `make`
    // kept a reference to, dropped here once. The panel goes with the pool of the event that closed
    // it, as its own code is still running.
    unsafe {
        if let Some(Open { player, looper, .. }) = &ours {
            send!(*player, c"pause"; ());
            send!(*looper, c"disableLooping"; ());
            let view = send!(panel, c"contentView"; Id);
            send!(view, c"setPlayer:", std::ptr::null_mut() => Id; ());
            send!(*looper, c"release"; ());
            send!(*player, c"release"; ());
        }
        if let Some(class) = class(c"NSPanel") {
            type Close = unsafe extern "C" fn(*const Super, Sel);
            let of_parent = std::mem::transmute::<unsafe extern "C" fn(), Close>(objc_msgSendSuper);
            of_parent(&Super { to: panel, class }, name);
        }
        if ours.is_some() {
            send!(panel, c"autorelease"; Id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_sits_at_the_bottom_right_of_the_free_screen() {
        let screen = Rect {
            x: 100.0,
            y: 70.0,
            width: 1440.0,
            height: 800.0,
        };
        let at = place(screen, (480, 270));
        assert_eq!((at.x, at.y), (100.0 + 1440.0 - 480.0 - 24.0, 94.0));
        assert_eq!((at.width, at.height), (480.0, 270.0));
        // Never left of a small screen.
        let small = Rect {
            width: 300.0,
            ..screen
        };
        assert_eq!(place(small, (480, 270)).x, 100.0);
    }

    #[test]
    fn only_what_the_system_plays_gets_a_window() {
        assert!(playable(
            "https://cdn.discordapp.com/a/1/2/Clip.MP4?ex=1&is=2"
        ));
        assert!(playable("https://media.discordapp.net/a/1/2/x.mov"));
        assert!(!playable("https://cdn.discordapp.com/a/1/2/x.webm?ex=.mp4"));
        assert!(!playable("https://cdn.discordapp.com/a/1/2/mp4"));
    }
}

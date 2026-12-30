//! ImageZoom's lens on macOS (#1657): a small panel over the client that follows the cursor and
//! shows the part of the client's window under it, enlarged. The Windows one is `lens_window`'s
//! `win`; what it shows and for which press is decided there.
//!
//! The picture is the window server's of the client's own window, so the panel is never in it and
//! nothing else on the screen is read. `CGWindowListCreateImage` gives it, which newer SDKs no
//! longer declare, so it is looked up at run time. The lens comes only where Screen Recording is
//! allowed for the client already: that is asked with the call that never shows a prompt.
//!
//! A thread takes the pictures, as one takes several milliseconds; the panel is the main thread's.

use super::objc::{Id, Pool, application, class, send};
use super::video::{BUFFERED, EVERY_SPACE, Rect};
use crate::lens_window::{ScreenRect, Spec, at_tick, blit};
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicPtr, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

/// How long the lens shows one picture.
const TICK: Duration = Duration::from_millis(33);
/// `NSWindowStyleMaskNonactivatingPanel`, with no frame.
const STYLE: usize = 1 << 7;
/// `NSStatusWindowLevel`: over the client and its panels.
const LEVEL: isize = 25;
/// `kCGWindowListOptionIncludingWindow`: that window alone.
const ONE_WINDOW: u32 = 1 << 3;
/// `kCGWindowImageBoundsIgnoreFraming`, `...BestResolution`.
const PICTURE: u32 = 1 | 1 << 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

/// CoreGraphics as the client has loaded it.
struct Graphics {
    allowed: unsafe extern "C" fn() -> bool,
    picture: unsafe extern "C" fn(Rect, u32, u32, u32) -> *mut c_void,
    release: unsafe extern "C" fn(*mut c_void),
    event: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    location: unsafe extern "C" fn(*mut c_void) -> Point,
    button: unsafe extern "C" fn(i32, u32) -> bool,
    drop_event: unsafe extern "C" fn(*mut c_void),
}

fn graphics() -> Option<&'static Graphics> {
    static FOUND: OnceLock<Option<Graphics>> = OnceLock::new();
    fn find(name: &CStr) -> Option<*mut c_void> {
        /// `RTLD_DEFAULT`.
        const ANY: *mut c_void = std::ptr::without_provenance_mut(usize::MAX - 1);
        // SAFETY: a lookup by a NUL-terminated name among the loaded images.
        Some(unsafe { dlsym(ANY, name.as_ptr()) }).filter(|at| !at.is_null())
    }
    FOUND
        .get_or_init(|| {
            // SAFETY: each is the system function of that name, given its C signature
            // (`CGRect` and `CGPoint` are doubles, a `CGWindowID` is a `u32`).
            unsafe {
                Some(Graphics {
                    allowed: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn() -> bool,
                    >(find(c"CGPreflightScreenCaptureAccess")?),
                    picture: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(Rect, u32, u32, u32) -> *mut c_void,
                    >(find(c"CGWindowListCreateImage")?),
                    release: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(
                        find(c"CGImageRelease")?,
                    ),
                    event: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*const c_void) -> *mut c_void,
                    >(find(c"CGEventCreate")?),
                    location: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*mut c_void) -> Point,
                    >(find(c"CGEventGetLocation")?),
                    button: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(i32, u32) -> bool,
                    >(find(c"CGEventSourceButtonState")?),
                    drop_event: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(*mut c_void),
                    >(find(c"CFRelease")?),
                })
            }
        })
        .as_ref()
}

fn log(line: &str) {
    crate::log::Logger::from_env().log(line);
}

/// Whether the lens can show anything here, looked at once; says why not in the log.
pub fn ready() -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| {
        let why = match graphics() {
            None => "this macOS gives no picture of a window",
            // SAFETY: takes nothing and asks the user nothing.
            Some(found) if !unsafe { (found.allowed)() } => {
                "Screen Recording is not allowed for Discord"
            }
            Some(_) => return true,
        };
        log(&format!("image zoom: no lens ({why})"));
        false
    })
}

impl Graphics {
    /// Where the cursor is, in points from the main screen's top left.
    fn cursor(&self) -> Option<Point> {
        // SAFETY: an event of no source says where the cursor is now; released here once.
        unsafe {
            let event = (self.event)(std::ptr::null());
            if event.is_null() {
                return None;
            }
            let at = (self.location)(event);
            (self.drop_event)(event);
            Some(at)
        }
    }

    /// Whether the left button is down.
    fn left_down(&self) -> bool {
        const SESSION: i32 = 0;
        const LEFT: u32 = 0;
        // SAFETY: plain values.
        unsafe { (self.button)(SESSION, LEFT) }
    }
}

/// The client's window the lens is over (`NSWindow`'s number), 0 before the first press.
static OVER: AtomicIsize = AtomicIsize::new(0);

/// Whether the left button is held in the client's key window and the lens can show. Called from
/// the viewer's render, on the main thread.
pub fn held() -> bool {
    if !graphics().is_some_and(Graphics::left_down) || !ready() {
        return false;
    }
    let _pool = Pool::new();
    let (Some(app), Some(panels)) = (application(), class(c"NSPanel")) else {
        return false;
    };
    // SAFETY: on the main thread; each method with its own signature, `nil` checked.
    unsafe {
        let window = send!(app, c"keyWindow"; Id);
        if window.is_null() || send!(window, c"isKindOfClass:", panels => Id; bool) {
            return false;
        }
        OVER.store(send!(window, c"windowNumber"; isize), Ordering::Release);
    }
    true
}

/// One picture for the panel, with a reference of ours on it.
struct Shot {
    picture: *mut c_void,
    at: ScreenRect,
    spec: Spec,
}

// SAFETY: an image is not changed once made, and may be used and released on any thread.
unsafe impl Send for Shot {}

impl Drop for Shot {
    fn drop(&mut self) {
        if let Some(graphics) = graphics() {
            // SAFETY: the reference the picture was made with, dropped once.
            unsafe { (graphics.release)(self.picture) };
        }
    }
}

/// What the panel shows next; `None` hides it.
static NEXT: Mutex<Option<Shot>> = Mutex::new(None);
/// Whether the main thread is already asked to look at [`NEXT`].
static ASKED: AtomicBool = AtomicBool::new(false);
/// Whether the thread takes pictures now.
static RUNNING: AtomicBool = AtomicBool::new(false);

fn give(shot: Option<Shot>) {
    *NEXT.lock().unwrap_or_else(PoisonError::into_inner) = shot;
    if !ASKED.swap(true, Ordering::AcqRel) {
        // SAFETY: `present` takes no context; the main queue lives as long as the process.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), present) };
    }
}

/// The picture for `spec` with the cursor where it is now.
fn shoot(graphics: &Graphics, spec: Spec) -> Option<Shot> {
    let cursor = graphics.cursor()?;
    let (at, part) = blit((cursor.x as i32, cursor.y as i32), &spec);
    let window = u32::try_from(OVER.load(Ordering::Acquire)).ok()?;
    let part = Rect {
        x: f64::from(part.x),
        y: f64::from(part.y),
        width: f64::from(part.width),
        height: f64::from(part.height),
    };
    // SAFETY: plain values; the reference is the `Shot`'s.
    let picture = unsafe { (graphics.picture)(part, ONE_WINDOW, window, PICTURE) };
    (!picture.is_null()).then_some(Shot { picture, at, spec })
}

/// Has a thread show the press just armed until the button is let go. A press armed while one
/// still runs is that thread's.
pub fn wake() {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("phoecord-lens".into())
        .spawn(|| {
            let _pool = Pool::new();
            if let Some(graphics) = graphics() {
                while let Some(spec) = at_tick(graphics.left_down()) {
                    give(shoot(graphics, spec));
                    std::thread::sleep(TICK);
                }
            }
            give(None);
            RUNNING.store(false, Ordering::Release);
        });
    if started.is_err() {
        RUNNING.store(false, Ordering::Release);
        log("image zoom: no lens (its thread did not start)");
    }
}

/// The panel's frame for `at`, which counts from the top of a main screen `height` points high:
/// AppKit counts from its bottom.
fn frame(at: ScreenRect, height: f64) -> Rect {
    Rect {
        x: f64::from(at.x),
        y: height - f64::from(at.y) - f64::from(at.height),
        width: f64::from(at.width),
        height: f64::from(at.height),
    }
}

/// Shows [`NEXT`], on the main thread.
extern "C" fn present(_: *mut c_void) {
    ASKED.store(false, Ordering::Release);
    let shot = NEXT.lock().unwrap_or_else(PoisonError::into_inner).take();
    let _pool = Pool::new();
    // SAFETY: on the main thread, under the pool.
    unsafe {
        match (shot, panel()) {
            (Some(shot), Some(panel)) => {
                let _ = show(panel, &shot);
            }
            (None, Some(panel)) => send!(panel, c"orderOut:", std::ptr::null_mut() => Id; ()),
            (_, None) => {}
        }
    }
}

/// The lens's panel, made at the first call and kept.
///
/// # Safety
/// On the main thread, under a [`Pool`].
unsafe fn panel() -> Option<Id> {
    static PANEL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    let made = PANEL.load(Ordering::Acquire);
    if !made.is_null() {
        return Some(made);
    }
    application()?;
    // SAFETY: each method with its own signature, `nil` checked; the panel is never released.
    unsafe {
        let clear = send!(class(c"NSColor")?, c"clearColor"; Id);
        let panel = send!(class(c"NSPanel")?, c"alloc"; Id);
        let panel = send!(
            panel,
            c"initWithContentRect:styleMask:backing:defer:",
            Rect::default() => Rect,
            STYLE => usize,
            BUFFERED => usize,
            false => bool;
            Id
        );
        if panel.is_null() {
            return None;
        }
        send!(panel, c"setReleasedWhenClosed:", false => bool; ());
        send!(panel, c"setIgnoresMouseEvents:", true => bool; ());
        send!(panel, c"setOpaque:", false => bool; ());
        send!(panel, c"setBackgroundColor:", clear => Id; ());
        send!(panel, c"setLevel:", LEVEL => isize; ());
        send!(panel, c"setCollectionBehavior:", EVERY_SPACE => usize; ());
        let view = send!(panel, c"contentView"; Id);
        send!(view, c"setWantsLayer:", true => bool; ());
        PANEL.store(panel, Ordering::Release);
        Some(panel)
    }
}

/// Puts `shot` into the panel and the panel under the cursor.
///
/// # Safety
/// As [`panel`], whose answer `panel` is.
unsafe fn show(panel: Id, shot: &Shot) -> Option<()> {
    // SAFETY: each method with its own signature on live objects, `nil` answers nothing; the
    // layer keeps the picture it is given.
    unsafe {
        let screens = send!(class(c"NSScreen")?, c"screens"; Id);
        let main = send!(screens, c"firstObject"; Id);
        if main.is_null() {
            return None;
        }
        let place = frame(shot.at, send!(main, c"frame"; Rect).height);
        let filter = if shot.spec.nearest {
            c"nearest"
        } else {
            c"linear"
        };
        let filter = super::objc::string(filter)?;
        let radius = if shot.spec.square {
            0.0
        } else {
            place.width / 2.0
        };
        // Without the layer's own fades between two pictures.
        let moves = class(c"CATransaction")?;
        send!(moves, c"begin"; ());
        send!(moves, c"setDisableActions:", true => bool; ());
        let layer = send!(send!(panel, c"contentView"; Id), c"layer"; Id);
        send!(layer, c"setMagnificationFilter:", filter => Id; ());
        send!(layer, c"setMasksToBounds:", true => bool; ());
        send!(layer, c"setCornerRadius:", radius => f64; ());
        send!(layer, c"setContents:", shot.picture => Id; ());
        send!(panel, c"setFrame:display:", place => Rect, false => bool; ());
        send!(moves, c"commit"; ());
        send!(panel, c"orderFrontRegardless"; ());
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_is_placed_from_the_bottom_of_the_main_screen() {
        let at = |x, y| ScreenRect {
            x,
            y,
            width: 100,
            height: 100,
        };
        let placed = frame(at(40, 30), 900.0);
        assert_eq!((placed.x, placed.y), (40.0, 770.0));
        assert_eq!((placed.width, placed.height), (100.0, 100.0));
        // A screen above the main one.
        assert_eq!(frame(at(0, -500), 900.0).y, 1300.0);
    }

    #[test]
    fn the_system_functions_are_there_and_no_press_is_held_without_an_app() {
        crate::macos::objc::appkit();
        let graphics = graphics().expect("CoreGraphics");
        let cursor = graphics.cursor().expect("a cursor");
        assert!(cursor.x.is_finite() && cursor.y.is_finite());
        assert_eq!(OVER.load(Ordering::Acquire), 0);
    }
}

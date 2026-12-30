//! The wheel and the trackpad's scrolling before the client sees them, on macOS (#1657), for
//! ImageZoom in the client's media viewer.
//!
//! AppKit hands every event of this process to its local monitors before a window gets it, and a
//! monitor may keep one: what the `WH_GETMESSAGE` hook does on Windows. It needs no permission, as
//! it sees no other program's events. In a process without AppKit (the proxy) nothing happens
//! (`objc`).

use super::objc::{Id, class, send};
use std::ffi::c_void;
use std::sync::OnceLock;

/// `NSEventMaskScrollWheel`.
const SCROLL: u64 = 1 << 22;
/// The left button in `+[NSEvent pressedMouseButtons]`.
const LEFT_BUTTON: usize = 1;
/// A browser's pixels for one line of a wheel without precise deltas (Chromium's
/// `kScrollbarPixelsPerCocoaTick`).
const LINE: f64 = 40.0;

/// Told a turn as a browser's `deltaY`, and whether the left button is held; `true` keeps it from
/// the client.
pub type Take = fn(f32, bool) -> bool;

static TAKE: OnceLock<Take> = OnceLock::new();

/// One scroll event, as `NSEvent` tells it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scroll {
    x: f64,
    y: f64,
    /// Points (a trackpad, a Magic Mouse) and not lines (a wheel).
    precise: bool,
}

impl Scroll {
    /// A browser's `deltaY` of it, `None` for one that goes sideways: that one is the client's.
    fn delta_y(self) -> Option<f32> {
        let unit = if self.precise { 1.0 } else { LINE };
        let delta = (-self.y * unit) as f32;
        (self.y.abs() >= self.x.abs() && delta != 0.0 && delta.is_finite()).then_some(delta)
    }
}

/// The scrolling of `event`.
///
/// # Safety
/// `event` is a live `NSEvent` of the scroll wheel type.
unsafe fn read(event: Id) -> Scroll {
    // SAFETY: getters with their own signatures, which such an event answers.
    unsafe {
        Scroll {
            x: send!(event, c"scrollingDeltaX"; f64),
            y: send!(event, c"scrollingDeltaY"; f64),
            precise: send!(event, c"hasPreciseScrollingDeltas"; bool),
        }
    }
}

/// Whether [`TAKE`] keeps `event`.
///
/// # Safety
/// As [`read`], on the main thread.
unsafe fn kept(event: Id) -> bool {
    let (Some(take), Some(events), Some(panels)) =
        (TAKE.get(), class(c"NSEvent"), class(c"NSPanel"))
    else {
        return false;
    };
    // SAFETY: the caller's contract; each method with its own signature, `nil` checked.
    unsafe {
        let window = send!(event, c"window"; Id);
        // A panel (PictureInPicture's window) is not where the viewer is.
        if window.is_null() || send!(window, c"isKindOfClass:", panels => Id; bool) {
            return false;
        }
        let buttons = send!(events, c"pressedMouseButtons"; usize);
        buttons & !LEFT_BUTTON == 0
            && read(event)
                .delta_y()
                .is_some_and(|delta| take(delta, buttons & LEFT_BUTTON != 0))
    }
}

/// An Objective-C block that captures nothing, as the compiler lays one out.
#[repr(C)]
struct Block {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: extern "C" fn(*const Block, Id) -> Id,
    descriptor: *const Descriptor,
}

#[repr(C)]
struct Descriptor {
    reserved: usize,
    size: usize,
}

// SAFETY: both are only read.
unsafe impl Sync for Block {}

unsafe extern "C" {
    static _NSConcreteGlobalBlock: c_void;
}

/// `BLOCK_IS_GLOBAL`: a copy is the block itself.
const GLOBAL: i32 = 1 << 28;

static DESCRIPTOR: Descriptor = Descriptor {
    reserved: 0,
    size: size_of::<Block>(),
};

static MONITOR: Block = Block {
    isa: &raw const _NSConcreteGlobalBlock,
    flags: GLOBAL,
    reserved: 0,
    invoke: monitor,
    descriptor: &raw const DESCRIPTOR,
};

/// The monitor: the event, or `nil` for one that is kept.
extern "C" fn monitor(_block: *const Block, event: Id) -> Id {
    // Called by AppKit: a panic must not leave it, and the event stays the client's.
    // SAFETY: AppKit calls it on the main thread with an event of the mask asked for.
    let kept = std::panic::catch_unwind(|| unsafe { kept(event) }).unwrap_or(false);
    if kept { std::ptr::null_mut() } else { event }
}

/// Offers every scroll event of this process to `take`, for as long as it runs. Called once, on
/// the main thread.
pub fn watch(take: Take) -> Result<(), String> {
    let events = class(c"NSEvent").ok_or("no AppKit in this process")?;
    if TAKE.set(take).is_err() {
        return Ok(());
    }
    // SAFETY: the method's own signature; the block is a static. AppKit keeps the monitor it
    // returns until it is removed, which it never is.
    let monitor = unsafe {
        send!(
            events,
            c"addLocalMonitorForEventsMatchingMask:handler:",
            SCROLL => u64,
            &raw const MONITOR => *const Block;
            Id
        )
    };
    if monitor.is_null() {
        return Err("AppKit gave no event monitor".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::objc::{Pool, appkit};

    #[test]
    fn a_turn_is_a_browsers_delta_and_a_sideways_one_stays_the_clients() {
        let scroll = |x, y, precise| Scroll { x, y, precise }.delta_y();
        // Up is positive in AppKit and negative in a browser.
        assert_eq!(scroll(0.0, 1.0, false), Some(-40.0));
        assert_eq!(scroll(3.0, -12.5, true), Some(12.5));
        assert_eq!(scroll(-20.0, 4.0, true), None);
        assert_eq!(scroll(0.0, 0.0, true), None);
        assert_eq!(scroll(0.0, f64::NAN, true), None);
    }

    #[test]
    fn a_real_event_is_read_and_one_without_a_window_is_passed_on() {
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGEventCreateScrollWheelEvent2(
                source: *const c_void,
                unit: u32,
                wheels: u32,
                first: i32,
                second: i32,
                third: i32,
            ) -> *mut c_void;
        }
        const PIXEL: u32 = 0;
        const LINES: u32 = 1;
        appkit();
        let _pool = Pool::new();
        for (unit, precise) in [(PIXEL, true), (LINES, false)] {
            // SAFETY: under the pool; an event made here, which nothing posts, with each method's
            // own signature.
            unsafe {
                let made = CGEventCreateScrollWheelEvent2(std::ptr::null(), unit, 2, 7, -2, 0);
                assert!(!made.is_null());
                let events = class(c"NSEvent").unwrap();
                let event = send!(events, c"eventWithCGEvent:", made => Id; Id);
                let seen = read(event);
                assert_eq!(seen.precise, precise);
                assert!(seen.y > 0.0 && seen.x < 0.0, "{seen:?}");
                assert_eq!((MONITOR.invoke)(&raw const MONITOR, event), event);
            }
        }
    }

    #[test]
    fn the_block_is_one_the_runtime_takes() {
        appkit();
        let _pool = Pool::new();
        let block = (&raw const MONITOR).cast_mut().cast::<c_void>();
        // SAFETY: a global block answers `copy` with itself.
        assert_eq!(unsafe { send!(block, c"copy"; Id) }, block);
    }
}

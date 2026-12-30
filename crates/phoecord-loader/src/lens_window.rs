//! ImageZoom's lens over the client's media viewer (task 2.3.18).
//!
//! Phoenix draws the viewer on the GPU with no element of PhoeCord's own in it, so the lens is a
//! small window of PhoeCord's own: topmost, click-through (`WS_EX_LAYERED | WS_EX_TRANSPARENT`),
//! never activated, and left out of screen capture (`WDA_EXCLUDEFROMCAPTURE`, Windows 10 2004
//! and later). About 60 times a second, while the left button is held, it is centred on the
//! cursor and shows the screen under it enlarged ([`blit`]), round or square, sharp or smoothed.
//! Where the viewer's original picture is had ([`crate::lens_source`]), the lens draws the part of
//! it under the cursor over that, at the picture's own resolution; past the picture's edges, or
//! without it, the screen shows.
//!
//! The viewer's render hook ([`crate::hooks::image_zoom`]) arms it with [`show`] for one press of
//! the left button; the lens hides itself and forgets that press when the button is let go, so a
//! later press elsewhere in the client shows nothing. Its timer runs only while it shows: hiding
//! stops it and the next [`show`] starts it again. Where capture cannot be excluded the lens
//! would show itself, so it is not shown at all (one log line).
//!
//! On macOS the panel and the pictures are `macos::lens`'s.

use std::sync::Mutex;

/// What one press of the left button shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    /// The lens's side, physical px.
    pub side: i32,
    /// How much the part under the cursor is enlarged.
    pub magnification: f32,
    pub square: bool,
    /// Sharp pixels (`nearestNeighbour`) instead of smoothing.
    pub nearest: bool,
    /// The client's window the press is in (an `HWND`) and its DPI, to find the cursor in it.
    pub window: isize,
    pub dpi: u32,
}

/// The left button held in a window of the calling thread: that window and its DPI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub window: isize,
    pub dpi: u32,
}

/// A rectangle on the screen, physical px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Where the lens goes for a cursor at `cursor`, and the part of the screen it shows there.
pub fn blit(cursor: (i32, i32), spec: &Spec) -> (ScreenRect, ScreenRect) {
    let side = spec.side.max(1);
    let magnification = if spec.magnification.is_finite() {
        spec.magnification.max(1.0)
    } else {
        1.0
    };
    let src = ((side as f32 / magnification).round() as i32).max(1);
    let around = |s: i32| ScreenRect {
        x: cursor.0 - s / 2,
        y: cursor.1 - s / 2,
        width: s,
        height: s,
    };
    (around(side), around(src))
}

/// The lens's side in physical px for `logical` px at `dpi` (96 is 100 %).
pub fn physical(logical: f32, dpi: u32) -> i32 {
    let dpi = if dpi == 0 { 96 } else { dpi };
    (logical * dpi as f32 / 96.0).round().max(1.0) as i32
}

/// The press the lens shows, until the button is let go.
static ARMED: Mutex<Option<Spec>> = Mutex::new(None);

/// Shows the lens for the press going on now (the first call starts its window, each one its
/// timer when that is stopped).
pub fn show(spec: Spec) {
    *ARMED.lock().unwrap_or_else(|e| e.into_inner()) = Some(spec);
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win::start_once();
        win::wake();
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    crate::macos::lens::wake();
}

/// macOS: whether the lens can show in this process.
#[cfg(target_os = "macos")]
pub fn ready() -> bool {
    #[cfg(target_arch = "aarch64")]
    {
        crate::macos::lens::ready()
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        false
    }
}

/// Hides the lens and forgets the press.
pub fn hide() {
    *ARMED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// What the lens shows at a tick, with the left button `down` or not. Letting go forgets the
/// press here, under the same lock, so a press armed after this look is never forgotten by it.
#[cfg(any(
    test,
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
pub(crate) fn at_tick(down: bool) -> Option<Spec> {
    let mut armed = ARMED.lock().unwrap_or_else(|e| e.into_inner());
    if !down {
        *armed = None;
    }
    *armed
}

/// Whether the lens's timer runs: only from a [`show`] to the tick that finds nothing to show.
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
#[derive(Default)]
struct Ticking(bool);

#[cfg(any(test, all(windows, target_arch = "x86_64")))]
impl Ticking {
    /// Starts the timer with `start` (whether it started) unless it runs: setting it again at
    /// each render of the viewer would put its next tick off.
    fn wake(&mut self, start: impl FnOnce() -> bool) {
        if !self.0 {
            self.0 = start();
        }
    }

    /// Stops the timer with `stop` when it runs.
    fn rest(&mut self, stop: impl FnOnce()) {
        if std::mem::take(&mut self.0) {
            stop();
        }
    }
}

/// The key code of the physical button that clicks: `GetAsyncKeyState` knows the physical buttons
/// only, and with `swapped` (Windows' "primary button: right") the client's left button is the
/// right one.
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
fn clicking_button(swapped: bool) -> u16 {
    const LEFT: u16 = 0x01;
    const RIGHT: u16 = 0x02;
    if swapped { RIGHT } else { LEFT }
}

/// Whether the left button is held down in a window of the calling thread that has the focus
/// (the client's, when called from its render): that window and its DPI. On macOS a lens counts in
/// points, which are the logical px already: 96. There a press is held only where the lens can
/// show, and the lens keeps the window itself (`macos::lens`).
pub fn left_held_here() -> Option<Held> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win::left_held_here()
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        crate::macos::lens::held().then_some(Held { window: 0, dpi: 96 })
    }
    #[cfg(not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    {
        None
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::{Spec, Ticking, at_tick, blit, clicking_button};
    use crate::log::Logger;
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, ClientToScreen, CreateCompatibleDC,
        CreateDIBSection, CreateEllipticRgn, CreateRectRgn, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GetDC, HALFTONE, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx,
        SetStretchBltMode, SetWindowRgn, StretchBlt,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetForegroundWindow,
        GetMessageW, GetSystemMetrics, GetWindowThreadProcessId, HWND_TOPMOST, KillTimer,
        LWA_ALPHA, MSG, PostMessageW, RegisterClassW, SM_SWAPBUTTON, SW_HIDE, SWP_NOACTIVATE,
        SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
        SetWindowPos, ShowWindow, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_TIMER,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP,
    };

    /// The timer's id and its period in milliseconds.
    const TIMER: usize = 1;
    const TICK_MS: u32 = 16;
    /// Posted to the lens's window by [`wake`].
    const WAKE: u32 = WM_APP + 1;
    /// The lens's window once it is ready; null before, or when there is no lens.
    static WINDOW: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

    fn log(line: &str) {
        Logger::from_env().log(line);
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn left_down() -> bool {
        // SAFETY: no pointers.
        let button = clicking_button(unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0);
        // SAFETY: no pointers.
        (unsafe { GetAsyncKeyState(i32::from(button)) } as u16 & 0x8000) != 0
    }

    pub fn left_held_here() -> Option<super::Held> {
        if !left_down() {
            return None;
        }
        // SAFETY: no pointers but the null out-parameter, which the call allows.
        unsafe {
            let front = GetForegroundWindow();
            if front.is_null()
                || GetWindowThreadProcessId(front, std::ptr::null_mut()) != GetCurrentThreadId()
            {
                return None;
            }
            Some(super::Held {
                window: front as isize,
                dpi: GetDpiForWindow(front),
            })
        }
    }

    /// The lens's window, its state between ticks (this thread only).
    struct Shown {
        hwnd: HWND,
        /// The spec and side the window's shape was last made for.
        shape: Option<(i32, bool)>,
        visible: bool,
        ticking: Ticking,
        /// The original picture's copy the lens draws from, once made.
        copy: Option<PictureCopy>,
    }

    /// A picture in a memory DC of the lens's thread: [`crate::lens_source::Picture::id`], the DC
    /// and the bitmap selected into it, and the one it replaced.
    struct PictureCopy {
        id: u64,
        dc: HDC,
        bitmap: HBITMAP,
        old: HGDIOBJ,
    }

    impl Drop for PictureCopy {
        fn drop(&mut self) {
            // SAFETY: this thread's DC and bitmap, made by `copy_of`.
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bitmap);
                DeleteDC(self.dc);
            }
        }
    }

    /// The picture's copy in a memory DC: the DIB the system makes is filled with its rows.
    fn copy_of(picture: &crate::lens_source::Picture) -> Option<PictureCopy> {
        let width = i32::try_from(picture.width).ok()?;
        let height = i32::try_from(picture.height).ok()?;
        let bytes = picture.bgra.len();
        if bytes != (picture.width as usize) * (picture.height as usize) * 4 {
            return None;
        }
        // SAFETY: a memory DC and a DIB of this thread; `bits` is the DIB's own memory of
        // `bytes` bytes (32 bits a pixel, rows from the top, no padding at 4 bytes a pixel).
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                },
                ..std::mem::zeroed()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            std::ptr::copy_nonoverlapping(picture.bgra.as_ptr(), bits.cast::<u8>(), bytes);
            let old = SelectObject(dc, bitmap);
            Some(PictureCopy {
                id: picture.id,
                dc,
                bitmap,
                old,
            })
        }
    }

    thread_local! {
        static SHOWN: std::cell::RefCell<Option<Shown>> = const { std::cell::RefCell::new(None) };
    }

    fn tick() {
        SHOWN.with(|s| {
            let mut s = s.borrow_mut();
            let Some(shown) = s.as_mut() else { return };
            let Some(spec) = at_tick(left_down()) else {
                let hwnd = shown.hwnd;
                // SAFETY: this thread's window and its timer.
                shown.ticking.rest(|| unsafe {
                    KillTimer(hwnd, TIMER);
                });
                if shown.visible {
                    // SAFETY: this thread's window.
                    unsafe { ShowWindow(shown.hwnd, SW_HIDE) };
                    shown.visible = false;
                }
                // The picture's copy goes with the press; the next one makes it again.
                shown.copy = None;
                return;
            };
            let mut p = POINT { x: 0, y: 0 };
            // SAFETY: `p` is a local.
            if unsafe { GetCursorPos(&mut p) } == 0 {
                return;
            }
            draw(shown, &spec, (p.x, p.y));
        });
    }

    /// Starts the timer unless it runs, on the lens's thread.
    fn start_timer() {
        SHOWN.with(|s| {
            if let Some(shown) = s.borrow_mut().as_mut() {
                let hwnd = shown.hwnd;
                // SAFETY: this thread's window; no callback.
                shown
                    .ticking
                    .wake(|| unsafe { SetTimer(hwnd, TIMER, TICK_MS, None) } != 0);
            }
        });
    }

    /// Has the lens look at the press just armed. Before its window is ready this does nothing:
    /// the window looks by itself once it is.
    pub fn wake() {
        let hwnd = WINDOW.load(Ordering::Acquire);
        if !hwnd.is_null() {
            // SAFETY: a posted message without pointers; the window lives as long as the process.
            unsafe { PostMessageW(hwnd, WAKE, 0, 0) };
        }
    }

    fn draw(shown: &mut Shown, spec: &Spec, cursor: (i32, i32)) {
        let (dst, src) = blit(cursor, spec);
        // SAFETY: this thread's window; the region is handed to the system.
        unsafe {
            if shown.shape != Some((dst.width, spec.square)) {
                let rgn = if spec.square {
                    CreateRectRgn(0, 0, dst.width, dst.height)
                } else {
                    CreateEllipticRgn(0, 0, dst.width + 1, dst.height + 1)
                };
                SetWindowRgn(shown.hwnd, rgn, 1);
                shown.shape = Some((dst.width, spec.square));
            }
            SetWindowPos(
                shown.hwnd,
                HWND_TOPMOST,
                dst.x,
                dst.y,
                dst.width,
                dst.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            shown.visible = true;
            let screen = GetDC(std::ptr::null_mut());
            let own = GetDC(shown.hwnd);
            if !screen.is_null() && !own.is_null() {
                if spec.nearest {
                    SetStretchBltMode(own, COLORONCOLOR);
                } else {
                    SetStretchBltMode(own, HALFTONE);
                    SetBrushOrgEx(own, 0, 0, std::ptr::null_mut());
                }
                StretchBlt(
                    own, 0, 0, dst.width, dst.height, screen, src.x, src.y, src.width, src.height,
                    SRCCOPY,
                );
                original(shown, own, spec, cursor, dst.width, src.width);
            }
            if !own.is_null() {
                ReleaseDC(shown.hwnd, own);
            }
            if !screen.is_null() {
                ReleaseDC(std::ptr::null_mut(), screen);
            }
        }
    }

    /// Draws the original picture's part under `cursor` over the screen's in the lens's DC
    /// `own` (`side` px, showing `seen` px of the screen), where there is one.
    fn original(
        shown: &mut Shown,
        own: HDC,
        spec: &Spec,
        cursor: (i32, i32),
        side: i32,
        seen: i32,
    ) {
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: the client's window, which may be gone: the call then fails; `origin` is a local.
        if spec.window == 0 || unsafe { ClientToScreen(spec.window as HWND, &mut origin) } == 0 {
            return;
        }
        let Some((picture, part)) =
            crate::lens_source::source(cursor, (origin.x, origin.y), spec.dpi, seen)
        else {
            return;
        };
        if shown.copy.as_ref().map(|c| c.id) != Some(picture.id) {
            shown.copy = None;
            shown.copy = copy_of(&picture);
        }
        let Some(copy) = &shown.copy else { return };
        let Some((src, dst)) =
            crate::lens_source::clip_part(part, picture.width, picture.height, side)
        else {
            return;
        };
        // SAFETY: the lens's DC and this thread's memory DC, both live for the call.
        unsafe {
            StretchBlt(
                own, dst[0], dst[1], dst[2], dst[3], copy.dc, src[0], src[1], src[2], src[3],
                SRCCOPY,
            );
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_TIMER {
            tick();
            return 0;
        }
        if msg == WAKE {
            start_timer();
            return 0;
        }
        // SAFETY: the window's own message.
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    fn run() {
        let class = wide("PhoeCordLens");
        // SAFETY: plain Win32 calls on this thread's own window; the strings outlive them.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                log("image zoom: no lens (its window was refused)");
                return;
            }
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                log("image zoom: no lens (this Windows cannot leave a window out of capture)");
                return;
            }
            SHOWN.with(|s| {
                *s.borrow_mut() = Some(Shown {
                    hwnd,
                    shape: None,
                    visible: false,
                    ticking: Ticking::default(),
                    copy: None,
                })
            });
            // Seen by [`wake`] from here on; a press armed before that is looked at now.
            WINDOW.store(hwnd, Ordering::Release);
            start_timer();
            log("image zoom: lens window ready");
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn start_once() {
        static STARTED: AtomicBool = AtomicBool::new(false);
        if STARTED.swap(true, Ordering::AcqRel) {
            return;
        }
        if std::thread::Builder::new()
            .name("phoecord-lens".into())
            .spawn(run)
            .is_err()
        {
            log("image zoom: no lens (its thread did not start)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(side: i32, magnification: f32) -> Spec {
        Spec {
            side,
            magnification,
            square: false,
            nearest: false,
            window: 0,
            dpi: 96,
        }
    }

    #[test]
    fn the_lens_is_centred_on_the_cursor_and_shows_a_part_magnification_times_smaller() {
        let (dst, src) = blit((500, 300), &spec(200, 2.0));
        let rect = |x, y, side| ScreenRect {
            x,
            y,
            width: side,
            height: side,
        };
        assert_eq!(dst, rect(400, 200, 200));
        assert_eq!(src, rect(450, 250, 100));
    }

    #[test]
    fn odd_values_stay_sane() {
        let (_, src) = blit((0, 0), &spec(100, 1000.0));
        assert_eq!(src.width, 1, "never an empty source");
        let (dst, src) = blit((0, 0), &spec(0, f32::NAN));
        assert_eq!((dst.width, src.width), (1, 1));
        let (_, src) = blit((0, 0), &spec(100, 0.5));
        assert_eq!(src.width, 100, "never shrunk");
    }

    #[test]
    fn the_side_follows_the_windows_dpi() {
        assert_eq!(physical(100.0, 96), 100);
        assert_eq!(physical(100.0, 144), 150);
        assert_eq!(physical(100.0, 0), 100);
    }

    #[test]
    fn with_the_buttons_swapped_the_right_one_holds_the_lens() {
        assert_eq!(clicking_button(false), 1);
        assert_eq!(clicking_button(true), 2);
    }

    #[test]
    fn a_hide_forgets_the_press() {
        // Armed as `show` does, without its window (whose own ticks would forget the press).
        let arm = || *ARMED.lock().unwrap() = Some(spec(100, 2.0));
        arm();
        assert_eq!(at_tick(true), Some(spec(100, 2.0)));
        hide();
        assert_eq!(at_tick(true), None);
        // Letting the button go forgets it too: a later press shows nothing by itself.
        arm();
        assert_eq!(at_tick(false), None);
        assert_eq!(at_tick(true), None);
    }

    #[test]
    fn the_timer_runs_only_while_the_lens_shows() {
        let started = std::cell::Cell::new(0);
        let stopped = std::cell::Cell::new(0);
        let start = || {
            started.set(started.get() + 1);
            true
        };
        let stop = || stopped.set(stopped.get() + 1);
        let mut timer = Ticking::default();
        // Many renders of the viewer during one press.
        for _ in 0..50 {
            timer.wake(start);
        }
        assert_eq!((started.get(), stopped.get()), (1, 0));
        // Let go: stopped once, and a tick already on its way changes nothing.
        timer.rest(stop);
        timer.rest(stop);
        assert_eq!((started.get(), stopped.get()), (1, 1));
        // The next press.
        timer.wake(start);
        assert_eq!((started.get(), stopped.get()), (2, 1));
        timer.rest(stop);
        // A timer the system refused is asked for again.
        timer.wake(|| false);
        timer.wake(start);
        assert_eq!(started.get(), 3);
    }
}

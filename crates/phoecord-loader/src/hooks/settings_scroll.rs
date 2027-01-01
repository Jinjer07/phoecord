//! Keeps the settings sidebar where it was when a row of PhoeCord's is clicked (users' bug, seen
//! on Stable 2.0.102170).
//!
//! A row of PhoeCord's navigates by the client's own click to the carrier page
//! ([`super::settings_sidebar::carrier`]). On Stable that is Accessibility, which has sub-pages:
//! the client opens them under its row, above PhoeCord's section, so the rows under the pointer
//! move and the next click at the same spot lands on a row of the client's. The client may also
//! ask its scroll handle to bring its open row into view. Either way the sidebar moves.
//!
//! The sidebar's list is a GPUI `div` tracked by a `ScrollHandle` the client's design system keeps
//! in its host object (the second word, [`HOST_HANDLE`]); the host is what the design system's
//! scroller method gets as its `self`, three slots after the list method the sidebar's render
//! calls ([`SCROLLER_AFTER_LIST`]). [`note_table`] puts a jump of PhoeCord's in that slot, which
//! keeps the host and goes on to the client's method with every register as it was.
//!
//! Around the click ([`before_click`], [`after_click`]) the handle's offset and the list's
//! height (its largest offset) are kept, and after each of the next frames ([`settle`]) the offset
//! is set so that the list's end, where PhoeCord's rows are, stays where it was on screen: the
//! old offset less what the list grew by. A pending "scroll to item" of the client's is dropped.
//! The hold ends once the list has kept its height for a few frames, after [`HOLD_FRAMES`], or
//! when the user scrolls.
//!
//! The handle's layout, read from the client's own `ScrollHandle` methods (`offset`,
//! `set_offset`, `max_offset`, `scroll_to_item`, `new`), the same on Stable 2.0.102170 and Canary
//! 2.0.102344: an `Rc<RefCell<State>>` whose box has the `RefCell`'s flag at `+0x10`, the pending
//! item's tag at `+0x38` (2 is none), the offset's own `Rc<RefCell<Point>>` at `+0x40` (its `y`
//! at `+0x1c`) and the largest offset's height at `+0x64`. [`read`] checks each of them before a
//! word is written.
//!
//! Windows only: Linux's sidebar list is reached by another path that does not see the
//! design system's table, and macOS is left as it is.

use super::abi::Memory;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// In the design system's host: its `Rc` of the sidebar's scroll handle.
pub const HOST_HANDLE: usize = 8;
/// The design system's scroller method, after its list method in its table.
pub const SCROLLER_AFTER_LIST: usize = 0x18;

/// In the handle's box: the `RefCell` flag of its state.
const STATE_BORROW: usize = 0x10;
/// The pending item's tag: 0 and 1 are the two ways to scroll to it, 2 is none.
const ACTIVE_TAG: usize = 0x38;
const ACTIVE_NONE: u8 = 2;
/// The offset's own `Rc<RefCell<Point<Pixels>>>`.
const OFFSET_RC: usize = 0x40;
/// The largest offset, `Size<Pixels>`: its height.
const MAX_HEIGHT: usize = 0x64;
/// In the offset's box: its `RefCell` flag and its `y`.
const CELL_BORROW: usize = 0x10;
const OFFSET_Y: usize = 0x1c;

/// The most frames a hold lasts.
pub const HOLD_FRAMES: u32 = 45;
/// Frames the list's height must keep, at the end of a hold, before it ends.
const STEADY_FRAMES: u32 = 8;
/// Frames after the click in which a moved offset is the client's, not the user's.
const CLIENT_FRAMES: u32 = 3;
/// Pixels that count as the same offset.
const SAME: f32 = 0.5;

/// What the handle holds, read and checked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroll {
    /// The box of the offset's `Rc`.
    pub offset: usize,
    /// The offset's `y`: 0 at the top, down to `-max`.
    pub y: f32,
    /// The largest offset's height: how much taller the list is than its view.
    pub max: f32,
}

fn small(count: usize) -> bool {
    (1..1 << 24).contains(&count)
}

fn f32_at(mem: &dyn Memory, at: usize) -> Option<f32> {
    let mut b = [0u8; 4];
    mem.read(at, &mut b).then(|| f32::from_le_bytes(b))
}

/// The handle whose `Rc` box is at `handle`, where every word looks as the client's `ScrollHandle`
/// keeps it and nothing of it is borrowed.
pub fn read(mem: &dyn Memory, handle: usize) -> Option<Scroll> {
    if handle == 0 || !handle.is_multiple_of(8) {
        return None;
    }
    let strong = mem.word(handle)?;
    let weak = mem.word(handle + 8)?;
    if !small(strong) || !small(weak) || mem.word(handle + STATE_BORROW)? != 0 {
        return None;
    }
    let mut tag = [0u8];
    if !mem.read(handle + ACTIVE_TAG, &mut tag) || tag[0] > ACTIVE_NONE {
        return None;
    }
    let offset = mem.word(handle + OFFSET_RC)?;
    if offset == 0 || !offset.is_multiple_of(8) {
        return None;
    }
    if !small(mem.word(offset)?) || mem.word(offset + CELL_BORROW)? != 0 {
        return None;
    }
    let y = f32_at(mem, offset + OFFSET_Y)?;
    let max = f32_at(mem, handle + MAX_HEIGHT)?;
    let sane = |v: f32| v.is_finite() && v.abs() < 1.0e6;
    (sane(y) && sane(max) && max >= 0.0 && y <= SAME).then_some(Scroll { offset, y, max })
}

/// The offset that keeps the list's end where it was: `kept.y` less what the list grew by since
/// `kept`, within the list's range now (`max`).
pub fn target(kept: Scroll, max: f32) -> f32 {
    (kept.y - (max - kept.max)).clamp(-max, 0.0)
}

/// What a hold does after a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Set the offset to this and draw again; hold on.
    Set(f32),
    /// Nothing to set; hold on.
    Wait,
    /// The hold is over.
    Done,
}

/// A hold: what the handle held before the click, and what the last frame saw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hold {
    pub kept: Scroll,
    /// The offset last set or seen, and the height it was set for.
    pub last_y: f32,
    pub last_max: f32,
    pub frames: u32,
    /// Frames in a row the height kept.
    pub steady: u32,
}

impl Hold {
    pub fn new(kept: Scroll) -> Hold {
        Hold {
            kept,
            last_y: kept.y,
            last_max: kept.max,
            frames: 0,
            steady: 0,
        }
    }

    /// After a frame whose handle holds `now`.
    pub fn step(&mut self, now: Scroll) -> Step {
        self.frames += 1;
        let grew = (now.max - self.last_max).abs() > SAME;
        // The height kept and the offset moved from what was set, after the frames the client's
        // own scroll to its open row may take: the user scrolled.
        if !grew && (now.y - self.last_y).abs() > SAME && self.frames > CLIENT_FRAMES {
            return Step::Done;
        }
        self.steady = if grew { 0 } else { self.steady + 1 };
        let want = target(self.kept, now.max);
        self.last_max = now.max;
        self.last_y = want;
        let step = if (now.y - want).abs() > SAME {
            Step::Set(want)
        } else {
            Step::Wait
        };
        if step == Step::Wait && (self.frames >= HOLD_FRAMES || self.steady >= STEADY_FRAMES) {
            return Step::Done;
        }
        if self.frames > HOLD_FRAMES {
            return Step::Done;
        }
        step
    }
}

/// The offset `y` written into the handle at `handle` (read as `scroll`), and its pending item
/// dropped.
///
/// # Safety
/// `scroll` is [`read`] of `handle` just now, on the client's UI thread outside a draw.
pub unsafe fn write(handle: usize, scroll: Scroll, y: f32) {
    // SAFETY: both `RefCell`s were read unborrowed on this thread, which nothing else touches; the
    // fields are inside the boxes `read` checked.
    unsafe {
        ((scroll.offset + OFFSET_Y) as *mut f32).write(y);
        ((handle + ACTIVE_TAG) as *mut u8).write(ACTIVE_NONE);
    }
}

/// The design system's host the scroller method last got, 0 before it ran.
pub static HOST: AtomicUsize = AtomicUsize::new(0);

/// The sidebar's scroll handle: the host's [`HOST_HANDLE`] word.
pub fn handle(mem: &dyn Memory) -> Option<usize> {
    let host = HOST.load(Ordering::Acquire);
    (host != 0).then(|| mem.word(host + HOST_HANDLE)).flatten()
}

/// The hold in force, and the window its frames are drawn in.
static HOLD: Mutex<Option<(Hold, usize)>> = Mutex::new(None);
/// Whether [`settle`] is on the window's list for the next frame: one chain at a time.
static PENDING: AtomicBool = AtomicBool::new(false);

/// Puts [`settle`] on `window`'s list for after its frame, unless it is there; the hold ends
/// where it cannot be.
///
/// # Safety
/// On the client's UI thread with its own window.
unsafe fn settle_after_draw(window: usize) {
    if PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    // SAFETY: the caller's contract.
    let asked = unsafe { super::frames::run_after_draw(window, settle) };
    if !asked {
        PENDING.store(false, Ordering::Release);
        *hold() = None;
    }
}

fn hold() -> std::sync::MutexGuard<'static, Option<(Hold, usize)>> {
    HOLD.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Before the client's click of a row of PhoeCord's, in `window`: keeps what the handle holds.
pub fn before_click(mem: &dyn Memory, window: usize) {
    let kept = handle(mem).and_then(|h| read(mem, h));
    *hold() = kept.map(|kept| (Hold::new(kept), window));
}

/// Right after the client's click: puts the offset back, if the click moved it, and asks for the
/// frames after it.
///
/// # Safety
/// On the client's UI thread, in the click, outside a draw.
pub unsafe fn after_click(mem: &dyn Memory) {
    let Some((held, window)) = *hold() else {
        return;
    };
    if let Some(h) = handle(mem)
        && let Some(now) = read(mem, h)
    {
        // SAFETY: the caller's contract; `now` was just read.
        unsafe { write(h, now, target(held.kept, now.max)) };
    }
    // SAFETY: the caller's contract.
    unsafe { settle_after_draw(window) };
}

/// After a frame: the hold's [`Hold::step`], then the next frame's, while it lasts.
fn settle(app: usize) {
    PENDING.store(false, Ordering::Release);
    let mem = &super::ProcessMemory;
    let mut guard = hold();
    let Some((held, window)) = guard.as_mut() else {
        return;
    };
    let now = handle(mem).and_then(|h| read(mem, h).map(|s| (h, s)));
    let Some((h, now)) = now else {
        *guard = None;
        return;
    };
    match held.step(now) {
        Step::Done => {
            *guard = None;
            return;
        }
        Step::Set(y) => {
            // SAFETY: after a frame, on the UI thread, outside a draw; `now` was just read.
            unsafe { write(h, now, y) };
            super::settings_page::redraw(app);
        }
        Step::Wait => {}
    }
    let window = *window;
    drop(guard);
    // SAFETY: called back by the client after its frame, on its UI thread, with its window.
    unsafe { settle_after_draw(window) };
}

/// The offset of the list method in the design system's table, read from the list function's
/// code: its one `mov rax, [rax + disp32]` before the `call qword ptr [rip + disp32]` it dispatches
/// through.
pub fn list_method_slot(code: &[u8]) -> Option<usize> {
    let call = code.windows(2).position(|w| w == [0xFF, 0x15])?;
    let mut found = None;
    for (i, w) in code[..call].windows(7).enumerate() {
        if w[..3] == [0x48, 0x8B, 0x80] {
            if found.is_some() {
                return None;
            }
            let disp = u32::from_le_bytes([w[3], w[4], w[5], w[6]]) as usize;
            found = Some((i, disp));
        }
    }
    let (_, disp) = found?;
    (disp.is_multiple_of(8) && disp < 0x1000).then_some(disp)
}

/// The list method's slot of [`list_method_slot`], 0 where it was not read.
static LIST_SLOT: AtomicUsize = AtomicUsize::new(0);

/// Reads the list function at `list_function` for [`LIST_SLOT`].
pub fn prepare(list_function: usize) -> Option<usize> {
    let mut code = [0u8; 0x100];
    if !super::ProcessMemory.read(list_function, &mut code) {
        return None;
    }
    let slot = list_method_slot(&code)?;
    LIST_SLOT.store(slot, Ordering::Release);
    Some(slot)
}

/// The client's scroller method, which [`scroller_entry`] jumps on to.
static SCROLLER_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Where the scroller slot lands: keeps the host (`rdx`, the method's `self`) and jumps to the
/// client's method with the stack and every register as the call left them.
#[unsafe(naked)]
unsafe extern "C" fn scroller_entry() {
    std::arch::naked_asm!(
        "mov qword ptr [rip + {host}], rdx",
        "jmp qword ptr [rip + {original}]",
        host = sym HOST,
        original = sym SCROLLER_ORIGINAL,
    );
}

/// Whether the page at `at` is committed and only readable and writable, and whether it is the
/// client's code; `None` where it cannot be asked.
fn page_of(at: usize) -> Option<(bool, bool)> {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_IMAGE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_READWRITE,
        VirtualQuery,
    };
    // SAFETY: a plain C struct of integers, for which all zeros is a value.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: plain Win32 query into a local of the right size.
    let got = unsafe {
        VirtualQuery(
            at as *const _,
            &mut info,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if got == 0 || info.State != MEM_COMMIT {
        return None;
    }
    Some((
        info.Protect == PAGE_READWRITE,
        info.Type == MEM_IMAGE && info.Protect == PAGE_EXECUTE_READ,
    ))
}

/// At the sidebar list function's entry: `triple` is its second argument, the design system's
/// state, its vtable and its table. Puts [`scroller_entry`] in the table's scroller slot, once the
/// slot holds the client's code and the table is plain writable memory.
pub fn note_table(triple: usize, log: &dyn Fn(&str)) {
    static REFUSED: AtomicBool = AtomicBool::new(false);
    let slot = LIST_SLOT.load(Ordering::Acquire);
    if slot == 0 || triple == 0 || REFUSED.load(Ordering::Relaxed) {
        return;
    }
    let mem = &super::ProcessMemory;
    let Some(table) = mem.word(triple + 0x10) else {
        return;
    };
    let at = table + slot + SCROLLER_AFTER_LIST;
    let ours = scroller_entry as *const () as usize;
    let Some(current) = mem.word(at) else {
        return;
    };
    if current == ours {
        return;
    }
    let list = mem.word(table + slot).unwrap_or(0);
    let fits = table.is_multiple_of(8)
        && page_of(at).is_some_and(|(writable, _)| writable)
        && page_of(current).is_some_and(|(_, code)| code)
        && page_of(list).is_some_and(|(_, code)| code);
    let before = SCROLLER_ORIGINAL.load(Ordering::Acquire);
    if !fits || (before != 0 && before != current) {
        REFUSED.store(true, Ordering::Relaxed);
        log(&format!(
            "settings sidebar: scroll hold off (the design table's slot {:#x} is not a method of \
             the client's)",
            slot + SCROLLER_AFTER_LIST
        ));
        return;
    }
    SCROLLER_ORIGINAL.store(current, Ordering::Release);
    // SAFETY: an aligned word of the client's writable table, on its UI thread, which alone reads
    // it; the jump it now holds goes on to the method it held.
    unsafe {
        (*(at as *const AtomicUsize)).store(ours, Ordering::Release);
    }
    log(&format!(
        "settings sidebar: scroll hold on (design table slot {:#x})",
        slot + SCROLLER_AFTER_LIST
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Fake(HashMap<usize, u8>);

    impl Fake {
        fn new() -> Fake {
            Fake(HashMap::new())
        }
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
        fn put_word(&mut self, at: usize, w: u64) {
            self.put(at, &w.to_le_bytes());
        }
        fn float(&mut self, at: usize, f: f32) {
            self.put(at, &f.to_le_bytes());
        }
    }

    impl Memory for Fake {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            for (i, b) in buf.iter_mut().enumerate() {
                match self.0.get(&(addr + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    const H: usize = 0x1000;
    const O: usize = 0x2000;

    fn handle_with(y: f32, max: f32) -> Fake {
        let mut m = Fake::new();
        for i in (0..0x70).step_by(8) {
            m.put_word(H + i, 0);
        }
        m.put_word(H, 2);
        m.put_word(H + 8, 1);
        m.put(H + ACTIVE_TAG, &[ACTIVE_NONE]);
        m.put_word(H + OFFSET_RC, O as u64);
        m.float(H + MAX_HEIGHT, max);
        for i in (0..0x20).step_by(8) {
            m.put_word(O + i, 0);
        }
        m.put_word(O, 1);
        m.put_word(O + 8, 1);
        m.float(O + OFFSET_Y, y);
        m
    }

    #[test]
    fn a_handle_is_read_as_the_client_keeps_it() {
        let m = handle_with(-120.0, 300.0);
        assert_eq!(
            read(&m, H),
            Some(Scroll {
                offset: O,
                y: -120.0,
                max: 300.0
            })
        );
    }

    #[test]
    fn a_borrowed_or_odd_handle_is_refused() {
        let mut m = handle_with(-120.0, 300.0);
        m.put_word(H + STATE_BORROW, 1);
        assert_eq!(read(&m, H), None);
        let mut m = handle_with(-120.0, 300.0);
        m.put_word(O + CELL_BORROW, u64::MAX);
        assert_eq!(read(&m, H), None);
        let mut m = handle_with(-120.0, 300.0);
        m.put(H + ACTIVE_TAG, &[7]);
        assert_eq!(read(&m, H), None);
        let mut m = handle_with(-120.0, 300.0);
        m.put_word(H, 0);
        assert_eq!(read(&m, H), None);
        // An offset below the top is not one GPUI keeps.
        assert_eq!(read(&handle_with(40.0, 300.0), H), None);
        assert_eq!(read(&handle_with(f32::NAN, 300.0), H), None);
        assert_eq!(read(&handle_with(-1.0, -5.0), H), None);
        assert_eq!(read(&handle_with(-1.0, 5.0), H + 4), None);
    }

    #[test]
    fn the_list_end_stays_where_it_was() {
        let kept = Scroll {
            offset: O,
            y: -400.0,
            max: 400.0,
        };
        // Sub-pages opened above: 96 px more list, the offset goes 96 px further down.
        assert_eq!(target(kept, 496.0), -496.0);
        // Nothing grew: the offset the click had.
        assert_eq!(target(kept, 400.0), -400.0);
        // Within the list's range.
        assert_eq!(target(Scroll { y: -10.0, ..kept }, 100.0), 0.0);
        assert_eq!(target(Scroll { y: -390.0, ..kept }, 0.0), 0.0);
    }

    fn at(y: f32, max: f32) -> Scroll {
        Scroll { offset: O, y, max }
    }

    #[test]
    fn a_hold_follows_the_list_until_it_keeps_its_height() {
        let mut hold = Hold::new(at(-400.0, 400.0));
        // The frame after the click: the client scrolled to the top.
        assert_eq!(hold.step(at(0.0, 400.0)), Step::Set(-400.0));
        // The sub-pages open over three frames.
        assert_eq!(hold.step(at(-400.0, 440.0)), Step::Set(-440.0));
        assert_eq!(hold.step(at(-440.0, 496.0)), Step::Set(-496.0));
        for _ in 0..STEADY_FRAMES - 1 {
            assert_eq!(hold.step(at(-496.0, 496.0)), Step::Wait);
        }
        assert_eq!(hold.step(at(-496.0, 496.0)), Step::Done);
    }

    #[test]
    fn a_hold_ends_when_the_user_scrolls() {
        let mut hold = Hold::new(at(-400.0, 400.0));
        assert_eq!(hold.step(at(-400.0, 496.0)), Step::Set(-496.0));
        // A move in the first frames is the client's own: set back.
        assert_eq!(hold.step(at(-300.0, 496.0)), Step::Set(-496.0));
        assert_eq!(hold.step(at(-496.0, 496.0)), Step::Wait);
        assert_eq!(hold.step(at(-300.0, 496.0)), Step::Done);
    }

    #[test]
    fn a_hold_never_outlasts_its_frames() {
        let mut hold = Hold::new(at(-400.0, 400.0));
        let mut steps = 0;
        let mut max = 400.0;
        while hold.step(at(-400.0, max)) != Step::Done {
            // The list keeps growing and is never steady.
            max += 10.0;
            steps += 1;
            assert!(steps <= HOLD_FRAMES);
        }
    }

    #[test]
    fn the_list_method_slot_is_read_from_the_list_function() {
        // Stable 2.0.102170's list function, from the table's load to the dispatch.
        let code = [
            0x4C, 0x8B, 0x5D, 0x78, // mov r11, [rbp + 0x78]
            0x48, 0x8B, 0x7D, 0x70, // mov rdi, [rbp + 0x70]
            0x48, 0x8B, 0x80, 0x18, 0x01, 0x00, 0x00, // mov rax, [rax + 0x118]
            0x4C, 0x8B, 0x42, 0x08, // mov r8, [rdx + 8]
            0x4C, 0x89, 0xD1, // mov rcx, r10
            0xFF, 0x15, 0xAD, 0xFE, 0xC6, 0x1A, // call [rip + slot]
        ];
        assert_eq!(list_method_slot(&code), Some(0x118));
        // No dispatch, or two loads: not read.
        assert_eq!(list_method_slot(&code[..20]), None);
        let mut two = code[..15].to_vec();
        two.extend_from_slice(&code);
        assert_eq!(list_method_slot(&two), None);
    }
}

//! Marks after the recipient's name in the DM list on Discord 2.0.x, where the
//! DM row is no `DmRowView` but a function building GPUI `Div`s: UserVoiceShow's voice badge,
//! through the member decorations the way Phoenix mods do (`members::install_dm`).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The DM row renderer adds the box built around the recipient's name to the row with one call
//! of `Div::child(sret, div, &name)` (`phoecord_sigs::locate::rows::dm_row`, the call that also
//! loads `dm-status`). That `call rel32` is pointed at a stub that first runs an island,
//! `mov r9, rbp`, so [`install`]'s detour gets the row's frame as a fourth argument, and then
//! jumps to the detour. Linux calls through the GOT (`call [rip + slot]`) and keeps its frame in
//! `rsp`: there the island is `lea rcx, [rsp + 8]`, the caller's stack pointer in System V's fourth
//! register. The detour runs the client's `Div::child`, reads the recipient's
//! `Option<UserId>` from the frame at the decoded offsets ([`recipient`]: a group DM has none and
//! gets nothing), and pushes the marks onto the returned `Div` as one row after the name
//! ([`crate::hooks::name_marks`]).
//!
//! macOS (arm64, #1657) keeps the recipient in the row's props instead, and a `bl` may find no free
//! page in its reach. There [`prepare`] hooks the entries of the row's renderer, which notes the
//! recipient on this thread, and of `Div::child`, where the name's call is told from all others by
//! where it returns to. Who is in voice comes from the proxy (`hooks::voice_feed`).
//!
//! Nothing is redrawn when someone joins or leaves voice: the badge follows at the DM list's next
//! draw (hover, scroll, a new message). The first row drawn and the first marks are logged.

use crate::hooks::abi::Memory;

/// Snowflakes from 2015 on are far above this; anything below is not a user id.
pub const MIN_SNOWFLAKE: u64 = 1 << 40;

/// The DM's recipient from the row's frame (on arm64 its props) at `frame`: the
/// `Option<UserId>`'s tag at `+some`, its id at `+user`. `None` for a group DM (no recipient), an unreadable frame or a word that is
/// no user id.
pub fn recipient(mem: &dyn Memory, frame: usize, some: usize, user: usize) -> Option<u64> {
    if frame == 0 || mem.word(frame.checked_add(some)?)? == 0 {
        return None;
    }
    let id = mem.word(frame.checked_add(user)?)? as u64;
    (id >= MIN_SNOWFLAKE).then_some(id)
}

#[cfg(all(native_hooks, target_arch = "x86_64"))]
pub use install::install;
#[cfg(target_os = "macos")]
pub use install::{Entries, prepare};
#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
pub use install::{Marks, SKIP};

#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
mod install {
    use super::recipient;
    use crate::hook::HookError;
    #[cfg(windows)]
    use crate::hooks::context_menu::redirect_call_through;
    use crate::hooks::element::Builders;
    use crate::hooks::guard::{Breaker, LogFn};
    use crate::hooks::name_marks::{NameMark, push_after};
    #[cfg(target_os = "linux")]
    use crate::linux::detour::redirect_call_through;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// `Div::child` by value, as the DM row adds the name box: `(sret, div, &child) -> sret`.
    type ChildFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;

    /// What to put after the name of a DM with `user`.
    pub type Marks = Box<dyn Fn(u64) -> Vec<NameMark> + Send + Sync>;

    /// The hook's name in `PHOECORD_SKIP` and `skip::NOT_RUN_ON_MAC`.
    pub const SKIP: &str = "dm_name";

    struct State {
        child: ChildFn,
        some: usize,
        user: usize,
        builders: Builders,
        marks: Marks,
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    const LOG_FIRST_ROW: u32 = 1;
    const LOG_FIRST_MARK: u32 = 2;
    const LOG_FIRST_ERROR: u32 = 4;

    fn once(state: &State, bit: u32, line: impl FnOnce() -> String) {
        if LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            (state.log)(&line());
        }
    }

    /// What [`prepare`] hooks, as absolute addresses, and where the row's props name the recipient.
    #[cfg(target_os = "macos")]
    #[derive(Clone, Copy, Debug)]
    pub struct Entries {
        pub row: usize,
        pub child: usize,
        /// The name's call; it returns to the next instruction.
        pub site: usize,
        pub some: usize,
        pub user: usize,
    }

    /// The DM row's renderer: `(slot, view, props, window, cx) -> slot`.
    #[cfg(target_os = "macos")]
    type RowFn = unsafe extern "C" fn(*mut c_void, usize, usize, usize, usize) -> *mut c_void;

    #[cfg(target_os = "macos")]
    struct Row {
        original: RowFn,
        returns: usize,
    }

    #[cfg(target_os = "macos")]
    static ROW: OnceLock<Row> = OnceLock::new();

    #[cfg(target_os = "macos")]
    std::thread_local! {
        /// Whose row is being drawn; 0 outside one and in a group DM's.
        static RECIPIENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// Hooks the DM row's renderer and `Div::child` in `set`; the caller installs it.
    ///
    /// # Safety
    /// `at` must be what the structural locator found in this process (`table::views::DmEntries`),
    /// and `builders` the client's own (with text, styling and layout).
    #[cfg(target_os = "macos")]
    pub unsafe fn prepare(
        set: &mut crate::hook::HookSet,
        at: Entries,
        builders: Builders,
        marks: Marks,
        log: LogFn,
    ) -> Result<(), HookError> {
        use crate::macos::{
            call::{sret_entry, sret_thunk},
            detour::place_code,
        };
        use phoecord_sigs::arm64::sret_callee;
        /// The fourth argument's register, past the slot, the `Div` and the child.
        const RETURN_ARG: u32 = 3;
        let row = sret_entry(row_on_mac as *const () as usize)?;
        let child = place_code(&sret_callee(
            child_on_mac as *const () as usize,
            Some(RETURN_ARG),
        ))?;
        // SAFETY: the caller's contract; both stubs hand the functions' own arguments on.
        let (row, child) = unsafe {
            let row = set.add(at.row as *const (), row as *const ())?.original();
            let child = set
                .add(at.child as *const (), child as *const ())?
                .original();
            (row, child)
        };
        // SAFETY: the relocated originals, which take their slot first through the thunks.
        let (original, child) = unsafe {
            (
                std::mem::transmute::<usize, RowFn>(sret_thunk(row as usize)?),
                std::mem::transmute::<usize, ChildFn>(sret_thunk(child as usize)?),
            )
        };
        let state = State {
            child,
            some: at.some,
            user: at.user,
            builders,
            marks,
            log,
            breaker: Breaker::new(SKIP),
        };
        let row = Row {
            original,
            returns: at.site + 4,
        };
        // The set is installed after this, so no detour runs without its state.
        if STATE.set(state).is_err() || ROW.set(row).is_err() {
            return Err(HookError::Detour("the DM name hook is already in".into()));
        }
        Ok(())
    }

    /// Notes whose row it is for the name's call inside, then runs the renderer.
    #[cfg(target_os = "macos")]
    unsafe extern "C" fn row_on_mac(
        out: *mut c_void,
        view: usize,
        props: usize,
        window: usize,
        cx: usize,
    ) -> *mut c_void {
        let (Some(row), Some(state)) = (ROW.get(), STATE.get()) else {
            return out;
        };
        let user = recipient(&crate::hooks::ProcessMemory, props, state.some, state.user);
        RECIPIENT.set(user.unwrap_or(0));
        // SAFETY: forwards the renderer's own arguments.
        let out = unsafe { (row.original)(out, view, props, window, cx) };
        RECIPIENT.set(0);
        out
    }

    /// Every `Div::child::<AnyElement>` of the client: the DM row's call for the name gets the
    /// marks after it.
    #[cfg(target_os = "macos")]
    unsafe extern "C" fn child_on_mac(
        out: *mut c_void,
        div: *mut c_void,
        child: *mut c_void,
        returns: usize,
    ) -> *mut c_void {
        let (Some(row), Some(state)) = (ROW.get(), STATE.get()) else {
            return out;
        };
        // SAFETY: forwards `Div::child`'s own arguments.
        let done = unsafe { (state.child)(out, div, child) };
        if returns == row.returns && !done.is_null() {
            let user = RECIPIENT.replace(0);
            draw(state, done, || (user != 0).then_some(user));
        }
        done
    }

    /// Points the DM row's name call at `site` (an absolute address) at the detour, through
    /// `island`.
    ///
    /// # Safety
    /// `site` must be the DM row's call of `Div::child(sret, div, &child)`, `island` the code handing
    /// the row's frame over in the fourth argument's register, `some` and `user` the frame offsets of
    /// the recipient's `Option<UserId>`, and `builders` the client's own (with text, styling and
    /// layout).
    #[cfg(target_arch = "x86_64")]
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn install(
        site: usize,
        island: &[u8],
        some: usize,
        user: usize,
        builders: Builders,
        marks: Marks,
        log: LogFn,
    ) -> Result<(), HookError> {
        let target = call_target(site).ok_or_else(|| {
            HookError::Detour(format!("{site:#x} is not the call of the DM name"))
        })?;
        // SAFETY: the caller's contract: the call's own `Div::child`, stored before the call can
        // reach the detour.
        let child = unsafe { std::mem::transmute::<usize, ChildFn>(target) };
        let state = State {
            child,
            some,
            user,
            builders,
            marks,
            log,
            breaker: Breaker::new(SKIP),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("the DM name hook is already in".into()));
        }
        // SAFETY: the call of a three-argument `Div::child` (caller's contract); the island only
        // sets the fourth argument's register, which the call does not pass, and the detour calls the target with the
        // three arguments it came with.
        let old =
            unsafe { redirect_call_through(site, island, child_detour as *const () as usize) }?;
        if old != target {
            return Err(HookError::Detour(format!(
                "{site:#x} called {old:#x}, not {target:#x}"
            )));
        }
        Ok(())
    }

    /// The target of the call at `site`: a `call rel32`, or a call through a GOT slot.
    #[cfg(target_os = "linux")]
    fn call_target(site: usize) -> Option<usize> {
        use crate::hooks::abi::Memory;
        use crate::linux::detour::CallSite;
        let mem = crate::hooks::ProcessMemory;
        let mut code = [0u8; 6];
        if !Memory::read(&mem, site, &mut code) {
            return None;
        }
        match CallSite::decode(&code, site)? {
            CallSite::Direct(target) => Some(target),
            CallSite::Slot(slot) => mem.word(slot),
        }
    }

    /// The target of the `call rel32` at `site`.
    #[cfg(windows)]
    fn call_target(site: usize) -> Option<usize> {
        use crate::hooks::abi::Memory;
        let mut b = [0u8; 5];
        if !crate::hooks::ProcessMemory.read(site, &mut b) || b[0] != 0xE8 {
            return None;
        }
        let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]);
        (site + 5).checked_add_signed(rel as isize)
    }

    /// Runs the client's `Div::child`, then pushes the recipient's marks onto the `Div` it
    /// returned. `frame` is what the island put in the fourth register: the row's frame.
    #[cfg(target_arch = "x86_64")]
    unsafe extern "C" fn child_detour(
        out: *mut c_void,
        div: *mut c_void,
        child: *mut c_void,
        frame: usize,
    ) -> *mut c_void {
        let Some(state) = STATE.get() else {
            return out;
        };
        // SAFETY: forwards `Div::child`'s own arguments.
        let row = unsafe { (state.child)(out, div, child) };
        if !row.is_null() {
            draw(state, row, || {
                recipient(&crate::hooks::ProcessMemory, frame, state.some, state.user)
            });
        }
        row
    }

    /// Pushes the marks of the row's recipient onto `row`, the live `Div` the name's `Div::child`
    /// just returned, inside the DM row's render on the UI thread.
    fn draw(state: &State, row: *mut c_void, recipient: impl FnOnce() -> Option<u64>) {
        once(state, LOG_FIRST_ROW, || {
            "dm name: first DM row built".to_owned()
        });
        state.breaker.guard(
            &state.log,
            || (),
            || {
                let Some(user) = recipient() else {
                    return;
                };
                let marks = (state.marks)(user);
                if marks.is_empty() {
                    return;
                }
                // SAFETY: on the UI thread inside the DM row's render, `row` the live `Div`
                // `Div::child` just returned, not yet an element.
                match unsafe { push_after(&state.builders, row as usize, &marks) } {
                    Ok(_) => once(state, LOG_FIRST_MARK, || {
                        format!("dm name: first marks drawn ({} mark(s))", marks.len())
                    }),
                    Err(e) => once(state, LOG_FIRST_ERROR, || {
                        format!("dm name: marks not drawn ({e:?})")
                    }),
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words at `0x1000`, nothing readable past them.
    struct Frame(Vec<u64>);

    impl Memory for Frame {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let Some(at) = addr.checked_sub(0x1000) else {
                return false;
            };
            let bytes: Vec<u8> = self.0.iter().flat_map(|w| w.to_le_bytes()).collect();
            match bytes.get(at..at + buf.len()) {
                Some(src) => {
                    buf.copy_from_slice(src);
                    true
                }
                None => false,
            }
        }
    }

    const ID: u64 = 1_219_803_151_180_370_021;

    #[test]
    fn a_one_to_one_dm_names_its_recipient() {
        let frame = Frame(vec![0, 1, ID]);
        assert_eq!(recipient(&frame, 0x1000, 8, 16), Some(ID));
    }

    #[test]
    fn a_group_dm_or_a_bad_word_names_nobody() {
        assert_eq!(
            recipient(&Frame(vec![0, 0, ID]), 0x1000, 8, 16),
            None,
            "no tag"
        );
        assert_eq!(
            recipient(&Frame(vec![0, 1, 42]), 0x1000, 8, 16),
            None,
            "no id"
        );
        assert_eq!(
            recipient(&Frame(vec![1]), 0x1000, 0, 64),
            None,
            "unreadable"
        );
        assert_eq!(recipient(&Frame(vec![1, ID]), 0, 0, 8), None, "no frame");
    }

    /// Stand-ins for the client's functions in their arm64 shapes.
    #[cfg(target_os = "macos")]
    mod client {
        use std::sync::Mutex;

        /// A `Div`: returned through `x8`.
        #[repr(C)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Div(pub [usize; 4]);

        pub static CHILDREN: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

        #[inline(never)]
        pub extern "C" fn child(div: usize, child: usize) -> Div {
            CHILDREN.lock().unwrap().push((div, child));
            Div([div, child, 7, 8])
        }

        // The row: three children, the second one the name's box.
        std::arch::global_asm!(
            ".section __TEXT,__text,regular,pure_instructions",
            ".p2align 2",
            "_phoecord_test_dm_row:",
            "stp x29, x30, [sp, #-32]!",
            "mov x29, sp",
            "stp x19, x20, [sp, #16]",
            "mov x19, x8",
            "mov x20, x3",
            "mov x0, #1",
            "mov x1, x2",
            "bl {child}",
            "mov x8, x19",
            "mov x0, #2",
            "mov x1, x20",
            "_phoecord_test_dm_site:",
            "bl {child}",
            "mov x8, x19",
            "mov x0, #3",
            "mov x1, #0",
            "bl {child}",
            "ldp x19, x20, [sp, #16]",
            "ldp x29, x30, [sp], #32",
            "ret",
            child = sym child,
        );

        unsafe extern "C" {
            #[link_name = "phoecord_test_dm_row"]
            pub fn row(view: usize, props: usize, window: usize, cx: usize) -> Div;
            #[link_name = "phoecord_test_dm_site"]
            pub fn site();
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_row_marks_its_recipient_at_the_names_call_alone() {
        use client::{CHILDREN, Div};
        use std::sync::{Arc, Mutex};
        type Row = unsafe extern "C" fn(usize, usize, usize, usize) -> Div;
        let asked = Arc::new(Mutex::new(Vec::new()));
        let entries = Entries {
            row: client::row as *const () as usize,
            child: client::child as *const () as usize,
            site: client::site as *const () as usize,
            some: 0,
            user: 8,
        };
        let marks: Marks = Box::new({
            let asked = asked.clone();
            move |user| {
                asked
                    .lock()
                    .unwrap()
                    .push((user, CHILDREN.lock().unwrap().len()));
                Vec::new()
            }
        });
        let mut set = crate::hook::HookSet::new();
        // SAFETY: the stand-ins have the client's shapes, and with no marks nothing is built.
        set.install_new(|set| unsafe {
            let builders = crate::hooks::element::Builders::at(0x1000, 0x1000, 0x1000);
            prepare(set, entries, builders, marks, Arc::new(|_: &str| {}))
        })
        .unwrap();
        // Called through a pointer the optimizer does not follow, as the client's code would.
        let row = std::hint::black_box(client::row as Row);
        let draw = |props: [u64; 2]| {
            CHILDREN.lock().unwrap().clear();
            // SAFETY: the stand-in reads none of its arguments' memory.
            let out = unsafe { row(9, props.as_ptr() as usize, 20, 30) };
            assert_eq!(out, Div([3, 0, 7, 8]));
            assert_eq!(*CHILDREN.lock().unwrap(), [(1, 20), (2, 30), (3, 0)]);
            std::mem::take(&mut *asked.lock().unwrap())
        };
        // Asked once, right after the second child.
        assert_eq!(draw([1, ID]), [(ID, 2)]);
        // A group DM, also right after somebody's row.
        assert_eq!(draw([0, ID]), []);
        // The same call outside a row.
        client::child(4, 5);
        assert!(asked.lock().unwrap().is_empty());
    }
}

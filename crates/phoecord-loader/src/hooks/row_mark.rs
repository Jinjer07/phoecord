//! A tooltip and a click on a mark PhoeCord adds to a member's row (Discord 2.0.x, Windows
//! and macOS):
//! UserVoiceShow's voice badge, which says where the member is and opens the channel.
//!
//! The rows are the client's UI nodes ([`super::member_nodes`]). The tooltip is the client's own,
//! set by the call the row's crown takes its "Server Owner" from. A click is no closure: a node
//! holds a message, an `Rc<dyn Any>`, which the list reads as its own type and panics on any other
//! (`phoecord_sigs::locate::row_mark`). So PhoeCord's node holds a message of PhoeCord's, with a
//! vtable of its own, and every function that hands a message to that reader is hooked: one of
//! PhoeCord's ends there, any other goes on as it came. The hooks are in before the first such
//! node is made ([`ready`]); without them a badge is a picture.
//!
//! The client counts the references to a message and would free it with its own allocator, so each
//! is made with a reference that is never given back: one small box for a user, for as long as
//! Discord runs.
#![cfg_attr(
    not(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    )),
    allow(dead_code)
)]

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// The references PhoeCord keeps to each message: never reached by the client's own.
const KEPT: usize = 1 << 40;

/// PhoeCord's message as the client's `Rc<dyn Any>` points at it: two counts, then the value.
#[repr(C)]
struct Message {
    strong: usize,
    weak: usize,
    user: u64,
}

/// The vtable of a `dyn Any`: what the client asks of a message.
#[repr(C)]
struct VTable {
    /// Null: nothing to drop.
    drop: usize,
    size: usize,
    align: usize,
    type_id: TypeIdFn,
}

/// `type_id(out, value) -> out`.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
type TypeIdFn = extern "C" fn(*mut [u8; 16], usize) -> *mut [u8; 16];
/// The same with `out` in `x8`, as a C function has it for a struct over two words.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
type TypeIdFn = extern "C" fn(usize) -> ThreeWords;

/// A value returned through `x8`: a `SmolStr`, or the room a `type_id` fills the first two of.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[repr(C)]
struct ThreeWords([std::mem::MaybeUninit<u64>; 3]);

/// A type of nobody's: 16 random bytes, which the client compares with its own types' hashes.
static TYPE: [u8; 16] = [
    0x5e, 0x1b, 0xc7, 0x42, 0x90, 0x3d, 0xf8, 0x6a, 0x27, 0xb4, 0x0c, 0xe9, 0x71, 0xd6, 0x83, 0x3f,
];

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
extern "C" fn type_id(out: *mut [u8; 16], _: usize) -> *mut [u8; 16] {
    // SAFETY: the caller's room for the 16 bytes a `type_id` returns.
    unsafe { out.write_unaligned(TYPE) };
    out
}

/// Writes the 16 bytes only: the client gives no room for more.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[unsafe(naked)]
extern "C" fn type_id(_: usize) -> ThreeWords {
    std::arch::naked_asm!(
        "adrp x9, {id}@PAGE",
        "add x9, x9, {id}@PAGEOFF",
        "ldp x9, x10, [x9]",
        "stp x9, x10, [x8]",
        "ret",
        id = sym TYPE,
    )
}

static VTABLE: VTable = VTable {
    drop: 0,
    size: size_of::<u64>(),
    align: align_of::<u64>(),
    type_id,
};

/// The two words of a message about `user`, with one more reference for the node that gets them.
fn message(user: u64) -> [usize; 2] {
    static MADE: Mutex<Option<HashMap<u64, usize>>> = Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    let at = *made.get_or_insert_default().entry(user).or_insert_with(|| {
        Box::into_raw(Box::new(Message {
            strong: KEPT,
            weak: 1,
            user,
        })) as usize
    });
    // SAFETY: a box made above and never freed; the client counts on this same thread, the one
    // that builds and drops its nodes.
    unsafe {
        let strong = &raw mut (*(at as *mut Message)).strong;
        strong.write(strong.read() + 1);
    }
    [at, (&raw const VTABLE) as usize]
}

/// The user of the message whose two words are at `message`; `None` for one of the client's.
///
/// # Safety
/// `message` must be null or point at the two words of a live `Rc<dyn Any>`.
unsafe fn user_of(message: usize) -> Option<u64> {
    if message == 0 || !message.is_multiple_of(8) {
        return None;
    }
    // SAFETY: the caller's contract; only PhoeCord's messages have PhoeCord's vtable.
    unsafe {
        let [at, vtable] = (message as *const [usize; 2]).read();
        (vtable == (&raw const VTABLE) as usize).then(|| (*(at as *const Message)).user)
    }
}

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
pub use install::{dress, prepare, ready};

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
mod install {
    use super::{message, user_of};
    use crate::hook::{HookError, HookSet};
    use phoecord_sigs::locate::row_mark::RowMark;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// `tooltip(node, &text, 0, 0, 0) -> node`, moving the text.
    type TooltipFn =
        unsafe extern "C" fn(*mut c_void, *const [u8; 24], u8, usize, u32) -> *mut c_void;
    /// `string(ptr, len)`, returned through `x8`.
    #[cfg(target_os = "macos")]
    type StringFn = unsafe extern "C" fn(*const u8, usize) -> super::ThreeWords;
    /// `string(out, ptr, len) -> out`.
    #[cfg(windows)]
    type StringFn = unsafe extern "C" fn(*mut [u8; 24], *const u8, usize) -> *mut [u8; 24];
    /// `node_mut(&mut node) -> *mut Node`.
    type NodeMutFn = unsafe extern "C" fn(*mut *mut c_void) -> *mut u8;
    /// A function that takes a message: four registers, nothing on the stack.
    type TakerFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
    /// What a click on `user`'s mark does.
    type Clicked = Box<dyn Fn(u64) + Send + Sync>;

    /// The most functions hooked (Stable 2.0.102170 has three).
    const MAX: usize = 4;
    static ORIGINALS: [AtomicUsize; MAX] = [const { AtomicUsize::new(0) }; MAX];
    static STATE: OnceLock<State> = OnceLock::new();
    static READY: AtomicBool = AtomicBool::new(false);

    struct State {
        tooltip: TooltipFn,
        string: StringFn,
        node_mut: NodeMutFn,
        /// Where a node keeps its message.
        message: usize,
        /// Which argument of each hooked function is the message.
        args: [usize; MAX],
        clicked: Clicked,
    }

    /// Prepares the hooks over the functions that take a message; the caller installs the set and
    /// then says [`ready`].
    ///
    /// # Safety
    /// `mark` must be [`phoecord_sigs::locate::row_mark::row_mark`]'s answer for this process, as
    /// absolute addresses.
    pub unsafe fn prepare(
        set: &mut HookSet,
        mark: &RowMark,
        clicked: Clicked,
    ) -> Result<(), HookError> {
        if mark.clicks.is_empty() || mark.clicks.len() > MAX {
            return Err(HookError::Detour(format!(
                "{} functions take a click: more than the hook has room for, or none",
                mark.clicks.len()
            )));
        }
        let mut args = [0; MAX];
        for (arg, taker) in args.iter_mut().zip(&mark.clicks) {
            *arg = taker.arg;
        }
        // SAFETY: the caller's contract for each address and signature.
        let state = unsafe {
            State {
                tooltip: std::mem::transmute::<usize, TooltipFn>(mark.tooltip),
                string: std::mem::transmute::<usize, StringFn>(mark.string),
                node_mut: std::mem::transmute::<usize, NodeMutFn>(mark.node_mut),
                message: mark.message,
                args,
                clicked,
            }
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("row marks already prepared".into()));
        }
        let detours: [TakerFn; MAX] = [detour::<0>, detour::<1>, detour::<2>, detour::<3>];
        for (i, taker) in mark.clicks.iter().enumerate() {
            // SAFETY: what the caller promises; the detour has the target's ABI.
            let hook = unsafe { set.add(taker.func as *const (), detours[i] as *const ()) }?;
            ORIGINALS[i].store(hook.original() as usize, Ordering::Release);
        }
        Ok(())
    }

    /// Every hook is in: marks may get a click.
    pub fn ready() {
        READY.store(true, Ordering::Release);
    }

    /// Gives the node PhoeCord just made `text` as its tooltip and a click about `user`. The node
    /// as it was where the hooks are not in.
    ///
    /// # Safety
    /// `node` must be a live node handle of PhoeCord's own, on the render thread while the client
    /// builds its nodes.
    pub unsafe fn dress(mut node: *mut c_void, text: &str, user: u64) -> *mut c_void {
        let Some(state) = STATE.get().filter(|_| READY.load(Ordering::Acquire)) else {
            return node;
        };
        #[cfg(windows)]
        let mut words = [0u8; 24];
        // SAFETY: the caller's contract; the string is the client's own, which the tooltip takes
        // over, and the message goes into the empty field of a node nobody else holds yet.
        unsafe {
            #[cfg(windows)]
            (state.string)(&raw mut words, text.as_ptr(), text.len());
            #[cfg(target_os = "macos")]
            let words = (state.string)(text.as_ptr(), text.len());
            node = (state.tooltip)(node, (&raw const words).cast(), 0, 0, 0);
            if node.is_null() {
                return node;
            }
            let inner = (state.node_mut)(&raw mut node);
            if !inner.is_null() {
                let field = inner.add(state.message).cast::<[usize; 2]>();
                if (*field)[0] == 0 {
                    field.write(message(user));
                }
            }
        }
        node
    }

    unsafe extern "C-unwind" fn detour<const I: usize>(
        a: usize,
        b: usize,
        c: usize,
        d: usize,
    ) -> usize {
        // A panic must not reach the client, nor PhoeCord's message.
        let ours = std::panic::catch_unwind(|| {
            let state = STATE.get()?;
            // SAFETY: the argument the locator found the message in, an `&Rc<dyn Any>`.
            unsafe { user_of([a, b, c, d][state.args[I]]) }
        })
        .unwrap_or(None);
        if let Some(user) = ours {
            let _ = std::panic::catch_unwind(|| {
                if let Some(state) = STATE.get() {
                    (state.clicked)(user);
                }
            });
            return 0;
        }
        // SAFETY: stored before the hook was enabled, so it is the trampoline.
        let original: TakerFn =
            unsafe { std::mem::transmute(ORIGINALS[I].load(Ordering::Acquire)) };
        // SAFETY: the client's own arguments, unchanged.
        unsafe { original(a, b, c, d) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the client does with a message: asks its type, clones and drops it.
    #[test]
    fn the_client_can_hold_and_drop_a_message_and_never_frees_it() {
        let first = message(7);
        let again = message(7);
        assert_eq!(first, again, "one box for a user");
        assert_ne!(message(8)[0], first[0]);
        // SAFETY: boxes of this module, on this thread.
        unsafe {
            let held = &mut *(first[0] as *mut Message);
            assert_eq!(held.strong, KEPT + 2);
            held.strong -= 2;
            assert!(held.strong >= KEPT, "never the last one");
            assert_eq!(held.weak, 1);
            let vtable = &*(first[1] as *const VTable);
            assert_eq!((vtable.drop, vtable.size, vtable.align), (0, 8, 8));
            #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
            {
                let mut id = [0u8; 16];
                let out = &raw mut id;
                assert_eq!((vtable.type_id)(out, first[0] + 16), out);
                assert_eq!(id, TYPE);
            }
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            {
                let id = (vtable.type_id)(first[0] + 16).0;
                let id = [id[0], id[1]].map(|half| half.assume_init().to_le_bytes());
                assert_eq!(id.concat(), TYPE);
            }
        }
    }

    #[test]
    fn only_phoecords_own_message_is_taken() {
        let ours = message(42);
        let other = [0usize; 4];
        let theirs = [ours[0], (&raw const other) as usize];
        // SAFETY: both point at two words; the second has another vtable.
        unsafe {
            assert_eq!(user_of((&raw const ours) as usize), Some(42));
            assert_eq!(user_of((&raw const theirs) as usize), None);
            assert_eq!(user_of(0), None);
            assert_eq!(user_of(3), None, "no pointer");
        }
    }
}

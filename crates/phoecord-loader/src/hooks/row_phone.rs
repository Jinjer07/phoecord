//! PlatformIndicators' phone on the avatars of the member list, in every status, and
//! ForceOwnerCrown's crown (Discord 2.0.x, Windows; the crown alone on macOS, #1657): a detour on
//! the member list's row renderers.
//!
//! A renderer gets the row's item as its second argument, by value: a copy made for this call. One
//! of its flags is whether the member is on a phone, which the client sets for "online" only; the
//! avatar draws it in every status once `phoecord_sigs::locate::phone_mark` is patched. The detour
//! sets it before the renderer runs and never clears it. Another flag is whether the member owns
//! the server, which the client leaves out on large ones; set the same way, the row has the
//! client's own crown with its "Server Owner" tooltip. The offsets are read from the renderers'
//! code (`phoecord_sigs::locate::rows::row_phones`; on macOS arm64 `row_owners`, where the return
//! slot is in `x8` and the item in `x0`).
#![cfg_attr(
    not(any(all(windows, target_arch = "x86_64"), target_os = "macos")),
    allow(dead_code)
)]

use phoecord_plugins::platform_indicators::{Indicator, Platform, Status};
use phoecord_sigs::locate::rows::{RowOwner, RowPhone};

/// Whether something is so of a user; asked on the UI thread, for every row.
pub type Know = Box<dyn Fn(u64) -> bool + Send + Sync>;

/// Who gets which flag; `None` where the plugin is off.
#[derive(Default)]
pub struct Flags {
    /// The user is on a phone ([`on_phone`]).
    pub phone: Option<Know>,
    /// The user owns the server whose list is shown.
    pub owner: Option<Know>,
}

/// One renderer (an RVA) and where its item keeps what the detour reads and sets.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    func: usize,
    user: usize,
    mobile: Option<usize>,
    owner: Option<usize>,
}

impl From<RowPhone> for Row {
    fn from(row: RowPhone) -> Row {
        Row {
            func: row.func,
            user: row.user,
            mobile: Some(row.mobile),
            owner: row.owner,
        }
    }
}

impl From<RowOwner> for Row {
    fn from(row: RowOwner) -> Row {
        Row {
            func: row.func,
            user: row.user,
            mobile: None,
            owner: Some(row.owner),
        }
    }
}

/// Whether `platforms` are a phone's, as Vencord's `colorMobileIndicator` has it: on a phone,
/// whatever the status, and not online on a desktop.
pub fn on_phone(platforms: &[Indicator]) -> bool {
    let at = |platform| platforms.iter().find(|i| i.platform == platform);
    at(Platform::Mobile).is_some()
        && at(Platform::Desktop).is_none_or(|desktop| desktop.status != Status::Online)
}

/// Sets the flags of the row item at `item` that `flags` say its member has.
///
/// # Safety
/// `item` must be a row item of the build `at` was read from, writable and not shared.
unsafe fn mark(item: *mut u8, at: &Row, flags: &Flags) {
    if item.is_null() {
        return;
    }
    // SAFETY: what the caller promises; the offsets are fields the renderer itself reads.
    unsafe {
        let user = item.add(at.user).cast::<u64>().read_unaligned();
        for (know, flag) in [(&flags.phone, at.mobile), (&flags.owner, at.owner)] {
            if let (Some(know), Some(flag)) = (know, flag)
                && know(user)
            {
                item.add(flag).write(1);
            }
        }
    }
}

#[cfg(any(all(windows, target_arch = "x86_64"), target_os = "macos"))]
pub use install::{MAX, prepare};

#[cfg(any(all(windows, target_arch = "x86_64"), target_os = "macos"))]
mod install {
    use super::{Flags, Row, mark};
    use crate::hook::{HookError, HookSet};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The return slot, the item and ten words more than a renderer takes; the spare ones on the
    /// stack are the caller's own, passed on unread.
    type RowFn = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;

    /// The most renderers hooked (Stable 2.0.101989 has three, macOS four).
    pub const MAX: usize = 4;
    static ORIGINALS: [AtomicUsize; MAX] = [const { AtomicUsize::new(0) }; MAX];
    static AT: [OnceLock<Row>; MAX] = [const { OnceLock::new() }; MAX];
    static FLAGS: OnceLock<Flags> = OnceLock::new();

    /// What the client calls for `detour` and what the detour calls for the original: arm64
    /// passes the return slot in `x8`, so stubs move it to the first argument and back.
    #[cfg(target_os = "macos")]
    fn shaped(detour: RowFn) -> Result<*const (), HookError> {
        Ok(crate::macos::call::sret_entry(detour as *const () as usize)? as *const ())
    }
    #[cfg(target_os = "macos")]
    fn original(trampoline: usize) -> Result<usize, HookError> {
        Ok(crate::macos::call::sret_thunk(trampoline)?)
    }

    #[cfg(not(target_os = "macos"))]
    fn shaped(detour: RowFn) -> Result<*const (), HookError> {
        Ok(detour as *const ())
    }
    #[cfg(not(target_os = "macos"))]
    fn original(trampoline: usize) -> Result<usize, HookError> {
        Ok(trampoline)
    }

    /// Prepares the detours over `rows` in the image at `base`; the caller installs the set.
    ///
    /// # Safety
    /// `rows` must be [`phoecord_sigs::locate::rows::row_phones`]'s or
    /// [`phoecord_sigs::locate::rows::row_owners`]'s answer for that image.
    pub unsafe fn prepare(
        set: &mut HookSet,
        base: usize,
        rows: &[impl Copy + Into<Row>],
        flags: Flags,
    ) -> Result<(), HookError> {
        if FLAGS.set(flags).is_err() {
            return Ok(());
        }
        let detours: [RowFn; MAX] = [detour::<0>, detour::<1>, detour::<2>, detour::<3>];
        for (i, row) in rows.iter().take(MAX).enumerate() {
            let row: Row = (*row).into();
            let _ = AT[i].set(row);
            let target = base + row.func;
            // SAFETY: what the caller promises; the detour has the target's ABI.
            let hook = unsafe { set.add(target as *const (), shaped(detours[i])?) }?;
            ORIGINALS[i].store(original(hook.original() as usize)?, Ordering::Release);
        }
        Ok(())
    }

    unsafe extern "C-unwind" fn detour<const I: usize>(
        a: usize,
        item: usize,
        c: usize,
        d: usize,
        e: usize,
        f: usize,
        g: usize,
        h: usize,
        i: usize,
        j: usize,
        k: usize,
        l: usize,
    ) -> usize {
        // A panic must not reach the client.
        let _ = std::panic::catch_unwind(|| {
            if let (Some(flags), Some(at)) = (FLAGS.get(), AT[I].get()) {
                // SAFETY: the renderer's own second argument, a copy made for this call.
                unsafe { mark(item as *mut u8, at, flags) };
            }
        });
        // SAFETY: stored before the hook was enabled, so it is the trampoline.
        let original: RowFn = unsafe { std::mem::transmute(ORIGINALS[I].load(Ordering::Acquire)) };
        // SAFETY: the client's own arguments, unchanged.
        unsafe { original(a, item, c, d, e, f, g, h, i, j, k, l) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_is_set_for_who_has_it_and_never_cleared() {
        let at = Row::from(RowPhone {
            func: 0,
            user: 8,
            mobile: 0x12,
            owner: Some(0x14),
        });
        let is = |yes: bool| -> Option<Know> {
            Some(Box::new(move |user| {
                assert_eq!(user, 9);
                yes
            }))
        };
        for (before, phone, after) in [(0, true, 1), (0, false, 0), (1, false, 1)] {
            let mut item = [0u8; 0x18];
            item[8..0x10].copy_from_slice(&9u64.to_le_bytes());
            item[0x12] = before;
            let mut want = item;
            want[0x12] = after;
            let mut flags = Flags {
                phone: is(phone),
                owner: None,
            };
            // SAFETY: the item holds every offset of `at`.
            unsafe { mark(item.as_mut_ptr(), &at, &flags) };
            assert_eq!(
                item, want,
                "without the crown's plugin its flag is left alone"
            );
            flags.owner = is(true);
            want[0x14] = 1;
            // SAFETY: as above.
            unsafe { mark(item.as_mut_ptr(), &at, &flags) };
            assert_eq!(item, want);
        }
    }

    #[test]
    fn a_phone_shows_in_every_status_but_not_beside_an_online_desktop() {
        let on = |platform, status| Indicator { platform, status };
        let phone = on(Platform::Mobile, Status::Idle);
        assert!(on_phone(&[phone]));
        assert!(on_phone(&[
            on(Platform::Desktop, Status::DoNotDisturb),
            phone
        ]));
        assert!(!on_phone(&[on(Platform::Desktop, Status::Online), phone]));
        assert!(!on_phone(&[on(Platform::Web, Status::Online)]));
    }

    /// What a renderer builds, returned through `x8`.
    #[cfg(target_os = "macos")]
    #[derive(Debug, PartialEq, Eq)]
    #[repr(C)]
    struct Built {
        owner: u8,
        user: u64,
        rest: [usize; 3],
    }

    /// A row renderer in its arm64 shape: the item's copy in `x0`, the slot in `x8`.
    #[cfg(target_os = "macos")]
    #[inline(never)]
    extern "C-unwind" fn renderer(item: *mut u8, a: usize, b: usize, c: usize) -> Built {
        use std::hint::black_box;
        let item = black_box(item);
        // SAFETY: the test's own item.
        let (owner, user) = unsafe { (item.add(0x14).read(), item.add(8).cast::<u64>().read()) };
        Built {
            owner,
            user,
            rest: black_box([a, b, c]),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_renderer_gets_the_owners_flag_and_its_own_arguments() {
        let row = RowOwner {
            func: renderer as extern "C-unwind" fn(_, _, _, _) -> _ as usize,
            user: 8,
            owner: 0x14,
        };
        let flags = Flags {
            phone: None,
            owner: Some(Box::new(|user| user == 9)),
        };
        let mut set = crate::hook::HookSet::new();
        // SAFETY: the stand-in above has a renderer's shape.
        set.install_new(|set| unsafe { prepare(set, 0, &[row], flags) })
            .unwrap();
        // Called through a pointer the optimizer does not follow, as the client's code would.
        let renderer = std::hint::black_box(
            renderer as extern "C-unwind" fn(*mut u8, usize, usize, usize) -> Built,
        );
        for (user, was, owner) in [(9u64, 0, 1), (7, 0, 0), (7, 1, 1)] {
            let mut item = [0u64; 3];
            item[1] = user;
            let item = item.as_mut_ptr().cast::<u8>();
            // SAFETY: inside the item.
            unsafe { item.add(0x14).write(was) };
            let built = renderer(item, 0x51, 0x52, 0x53);
            let rest = [0x51, 0x52, 0x53];
            assert_eq!(built, Built { owner, user, rest });
        }
    }
}

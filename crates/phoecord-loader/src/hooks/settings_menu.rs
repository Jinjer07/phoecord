//! BetterSettings' `organizeMenu` (P.76): the settings cog's right-click menu with a submenu per
//! section, as Vencord's BetterSettings draws it.
//!
//! Ported from Vencord `src/plugins/betterSettings/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; author Kyuuhachi): what becomes a submenu and its name. How
//! Phoenix builds the menu is in [`phoecord_sigs::locate::settings_menu`].
//!
//! The builder appends every entry to one `Menu` and hands it to a finishing function. That one
//! `call` is pointed at `finish` (on macOS the function itself has a detour, which leaves other
//! menus alone), which regroups the finished `Menu` first
//! ([`plan`]): the entries under a heading, and all before the first one, which the client draws without
//! one ("User Settings", Vencord's name for it), each become a row with a submenu. The rows are
//! the client's own records moved as they are, and the submenus are made with the client's own
//! `Menu::new`, `Row::new` and `Menu::submenu`; the click handlers and the pages' own quick
//! settings submenus stay in the `Menu`'s flat maps, where the client looks them up by the row's
//! id. The last section (it has no heading), "Log Out" and the staff playgrounds stay as they are.
//!
//! The client builds the menu again, with one page's row alone, when that page is clicked or its
//! submenu opens: such a menu has no heading and is left as it is. For a section's submenu it
//! builds the whole menu, so the ids given here must be the same on every build of it: they count
//! the sections.
//!
//! Off until `[plugins.better_settings] enabled = true` and `organizeMenu = true`; read when the
//! client starts, so a change needs a client restart. A missed locator is a line in `loader.log`
//! and leaves the menu as it is; `disableFade` does not depend on it.

use phoecord_transport::config::Config;
use std::ops::Range;

/// The plugin and the setting that turn this on.
pub const ID: &str = super::tweaks::BETTER_SETTINGS_ID;
pub const SETTING: &str = "organizeMenu";

/// Whether the user switched the plugin and the setting on (the setting is off by default).
pub fn wanted(cfg: &Config) -> bool {
    cfg.is_enabled(ID)
        && cfg
            .plugins
            .get(ID)
            .and_then(|t| t.get(SETTING))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
}

/// What an entry of the menu is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Separator,
    Heading,
    Row,
}

/// A run of entries of the menu, by their places in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Group {
    /// Kept as they are.
    Flat(Range<usize>),
    /// Entries that go into a submenu named by the heading at `title`, or "User Settings". They
    /// start and end with a row; the first section's may have the client's separators between.
    Section {
        title: Option<usize>,
        rows: Range<usize>,
    },
}

/// The menu's entries regrouped, without the separators between the groups; `None` for a menu with
/// no section to make a submenu of (one page's row alone), which is left as it is.
///
/// Every row before the first heading is of the first section, which the client draws with no
/// heading and with a separator inside it. Rows with no heading after that stay as they are.
pub fn plan(kinds: &[Kind]) -> Option<Vec<Group>> {
    let first_heading = kinds.iter().position(|k| *k == Kind::Heading)?;
    let mut groups = Vec::new();
    let user = &kinds[..first_heading];
    if let Some(from) = user.iter().position(|k| *k == Kind::Row)
        && let Some(last) = user.iter().rposition(|k| *k == Kind::Row)
    {
        groups.push(Group::Section {
            title: None,
            rows: from..last + 1,
        });
    }
    let mut titled = false;
    let mut at = first_heading;
    while at < kinds.len() {
        if kinds[at] == Kind::Separator {
            at += 1;
            continue;
        }
        let title = (kinds[at] == Kind::Heading).then_some(at);
        let from = at + usize::from(title.is_some());
        let rows = kinds[from..]
            .iter()
            .position(|k| *k != Kind::Row)
            .map_or(kinds.len(), |n| from + n);
        groups.push(match title {
            Some(_) if from < rows => {
                titled = true;
                Group::Section {
                    title,
                    rows: from..rows,
                }
            }
            // A heading with no row under it stays a heading.
            _ => Group::Flat(at..rows),
        });
        at = rows;
    }
    titled.then_some(groups)
}

/// The element id of the `n`th section's row, the same on every build of the menu.
pub fn section_id(n: usize) -> String {
    format!("phoecord-set-{n}")
}

#[cfg(any(target_arch = "x86_64", target_os = "macos"))]
pub use regroup::{Client, regroup};

#[cfg(any(target_arch = "x86_64", target_os = "macos"))]
mod regroup {
    use super::{Group, Kind, plan, section_id};
    use crate::ui::context_menu::STATIC_FORM;

    /// The client's functions and layout, from `phoecord_sigs::locate::settings_menu`.
    #[derive(Clone, Copy)]
    pub struct Client {
        /// `Menu::new(out) -> out`.
        pub menu_new: unsafe extern "C" fn(*mut u64) -> *mut u64,
        /// `Menu::submenu(&mut self, row, handler, vtable, submenu)`.
        pub submenu: unsafe extern "C" fn(*mut u64, *mut u64, usize, usize, *mut u64),
        /// `Row::new(out, id, len, label) -> out`.
        pub row_new: unsafe extern "C" fn(*mut u64, *const u8, usize, *mut u64) -> *mut u64,
        /// `RawVec<Entry>::grow_one(vec)`.
        pub grow: unsafe extern "C" fn(*mut u64),
        /// The sizes, in words.
        pub entry: usize,
        pub menu: usize,
        /// The first word of a separator and of a heading.
        pub separator: u64,
        pub heading: u64,
        /// The heading's title, in words from its start.
        pub title: usize,
        /// The first section's name.
        pub user_settings: &'static str,
    }

    /// The most entries a menu is expected to have; more is a wrong read.
    const MOST: usize = 512;

    /// Turns the sections of `menu` into submenus. Returns how many there are, `None` when the
    /// menu has none and was left as it is.
    ///
    /// # Safety
    /// `menu` must be a live `Menu` of the client, owned by the caller of the finishing function,
    /// and `client` what the locator found in this image.
    pub unsafe fn regroup(menu: *mut u64, client: &Client) -> Result<Option<usize>, String> {
        // SAFETY: a `Menu` starts with its entries' `Vec`: capacity, pointer, length.
        let (cap, ptr, len) = unsafe { (*menu, *menu.add(1) as *const u64, *menu.add(2) as usize) };
        if len == 0 {
            return Ok(None);
        }
        if len > MOST || cap < len as u64 || ptr.is_null() || !ptr.is_aligned() {
            return Err(format!(
                "the menu's Vec does not read ({cap}, {ptr:p}, {len})"
            ));
        }
        let kinds = (0..len)
            // SAFETY: `len` entries of `client.entry` words each are initialised at `ptr`.
            .map(|n| match unsafe { *ptr.add(n * client.entry) } {
                tag if tag == client.separator => Kind::Separator,
                tag if tag == client.heading => Kind::Heading,
                _ => Kind::Row,
            })
            .collect::<Vec<_>>();
        let Some(groups) = plan(&kinds) else {
            return Ok(None);
        };

        // The entries are moved out: copied to a buffer of ours, the `Vec` emptied. Each goes back
        // into one `Vec` of the client's, once; a separator owns nothing.
        let mut held = Vec::<std::mem::MaybeUninit<u64>>::with_capacity(len * client.entry);
        // SAFETY: the buffer has room for the `len` entries and does not overlap them; its words
        // may stay uninitialised (an entry's padding), which `MaybeUninit` allows. An empty `Vec`
        // with its buffer is a valid one.
        unsafe {
            std::ptr::copy_nonoverlapping(ptr.cast(), held.as_mut_ptr(), len * client.entry);
            held.set_len(len * client.entry);
            *menu.add(2) = 0;
        }
        let entry = |n: usize| held[n * client.entry..].as_ptr().cast::<u64>();

        let mut line = vec![0u64; client.entry];
        line[0] = client.separator;
        let mut sections = 0;
        let mut after: Option<bool> = None;
        for group in groups {
            let section = matches!(group, Group::Section { .. });
            // The section rows stand together; a line parts them from the rest.
            if after.is_some_and(|before| !(before && section)) {
                // SAFETY: a separator is its first word alone.
                unsafe { push(menu, line.as_ptr(), client) };
            }
            after = Some(section);
            match group {
                Group::Flat(entries) => {
                    for n in entries {
                        // SAFETY: entry `n`, moved out above and pushed once.
                        unsafe { push(menu, entry(n), client) };
                    }
                }
                Group::Section { title, rows } => {
                    let mut sub = vec![0u64; client.menu];
                    // SAFETY: `sub` is as large as a `Menu`, which `Menu::new` fills.
                    unsafe { (client.menu_new)(sub.as_mut_ptr()) };
                    for n in rows {
                        // SAFETY: as above, into the submenu's entries. A separator goes in as it
                        // is, a record like the others: the client's own submenus have them.
                        unsafe { push(sub.as_mut_ptr(), entry(n), client) };
                    }
                    let mut label = match title {
                        // SAFETY: the heading's title, a `SharedString` of three words, moved out
                        // with the heading, which goes nowhere else.
                        Some(n) => unsafe { entry(n).add(client.title).cast::<[u64; 3]>().read() },
                        // A `SharedString` of a `&'static str`.
                        None => [
                            u64::from(STATIC_FORM),
                            client.user_settings.as_ptr() as u64,
                            client.user_settings.len() as u64,
                        ],
                    };
                    let id = section_id(sections);
                    let mut row = vec![0u64; client.entry];
                    // SAFETY: `row` is as large as an entry; the id is copied, the label moved in.
                    // `submenu` then moves the row and the submenu in; no handler is `None`.
                    unsafe {
                        (client.row_new)(
                            row.as_mut_ptr(),
                            id.as_ptr(),
                            id.len(),
                            label.as_mut_ptr(),
                        );
                        (client.submenu)(menu, row.as_mut_ptr(), 0, 0, sub.as_mut_ptr());
                    }
                    sections += 1;
                }
            }
        }
        Ok(Some(sections))
    }

    /// `Vec<Entry>::push`: the entry at `entry` moved to the end of the `Vec` `menu` starts with.
    ///
    /// # Safety
    /// `menu` must be a live `Menu` and `entry` an entry that is not used again.
    unsafe fn push(menu: *mut u64, entry: *const u64, client: &Client) {
        // SAFETY: the `Vec`'s capacity, pointer and length; the client's own grow makes room when
        // it is full, so the slot at `len` is inside its buffer.
        unsafe {
            let len = *menu.add(2);
            if len == *menu {
                (client.grow)(menu);
            }
            let to = (*menu.add(1) as *mut u64).add(len as usize * client.entry);
            std::ptr::copy_nonoverlapping(
                entry.cast::<std::mem::MaybeUninit<u64>>(),
                to.cast(),
                client.entry,
            );
            *menu.add(2) = len + 1;
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::install;
#[cfg(target_os = "macos")]
pub use install::prepare;

#[cfg(any(all(windows, target_arch = "x86_64"), target_os = "macos"))]
mod install {
    use super::{Client, regroup};
    #[cfg(windows)]
    use crate::hooks::abi::Memory;
    use crate::hooks::{
        ProcessMemory,
        guard::{Breaker, LogFn},
    };
    use phoecord_sigs::locate::settings_menu::SettingsMenu;
    use std::sync::{OnceLock, atomic::AtomicBool, atomic::Ordering};

    /// `fn(out, menu: &mut Menu, _, _) -> out`, Win64; on arm64 `out` is `x8`, through a stub.
    type Finish = unsafe extern "C" fn(*mut u8, *mut u64, usize, usize) -> *mut u8;

    struct State {
        original: Finish,
        client: Client,
        log: LogFn,
        said: AtomicBool,
        /// Where the builder's call returns to: other menus are finished by the same function.
        #[cfg(target_os = "macos")]
        returns: usize,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static BREAKER: Breaker = Breaker::new("settings menu");

    /// The client's functions and layout in this process.
    ///
    /// # Safety
    /// `found` must be what the structural locator found in this image, loaded at `base`, and
    /// `sret` give a function that takes its return slot first.
    unsafe fn client(
        base: usize,
        found: &SettingsMenu,
        user_settings: &'static str,
        sret: impl Fn(usize) -> Result<usize, String>,
    ) -> Result<Client, String> {
        if !found.entry_size.is_multiple_of(8)
            || !found.menu_size.is_multiple_of(8)
            || !found.title.is_multiple_of(8)
        {
            return Err(format!(
                "the menu's layout is not of whole words ({found:x?})"
            ));
        }
        // SAFETY: the caller's contract: each address is the function the locator names, with the
        // signature its field gives (the client's Rust calls pass these arguments as the C ABI
        // does, but for arm64's return slot, which `sret` moves).
        unsafe {
            Ok(Client {
                menu_new: std::mem::transmute::<usize, unsafe extern "C" fn(*mut u64) -> *mut u64>(
                    sret(base + found.menu_new)?,
                ),
                submenu: std::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(*mut u64, *mut u64, usize, usize, *mut u64),
                >(base + found.submenu),
                row_new: std::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(*mut u64, *const u8, usize, *mut u64) -> *mut u64,
                >(sret(base + found.row_new)?),
                grow: std::mem::transmute::<usize, unsafe extern "C" fn(*mut u64)>(
                    base + found.grow,
                ),
                entry: found.entry_size / 8,
                menu: found.menu_size / 8,
                separator: found.separator,
                heading: found.heading,
                title: found.title / 8,
                user_settings,
            })
        }
    }

    /// Points the builder's finishing call at [`finish`].
    ///
    /// # Safety
    /// `found` must be what the structural locator found in this image, loaded at `base`.
    #[cfg(windows)]
    pub unsafe fn install(
        base: usize,
        found: &SettingsMenu,
        user_settings: &'static str,
        log: LogFn,
    ) -> Result<(), String> {
        // SAFETY: the caller's contract; Win64 passes the return slot first.
        let client = unsafe { client(base, found, user_settings, Ok) }?;
        let site = base + found.finish_call;
        let mut code = [0u8; 5];
        if !ProcessMemory.read(site, &mut code) || code[0] != 0xE8 {
            return Err(format!(
                "the finishing call is not a call rel32 ({code:02x?})"
            ));
        }
        let rel = i32::from_le_bytes([code[1], code[2], code[3], code[4]]);
        let original = (site + 5).wrapping_add_signed(rel as isize);
        let state = State {
            // SAFETY: the target of the builder's finishing call.
            original: unsafe { std::mem::transmute::<usize, Finish>(original) },
            client,
            log,
            said: AtomicBool::new(false),
        };
        // Set before the call is redirected; a second install would find the call redirected to
        // the first one's stub, so it is refused.
        if STATE.set(state).is_err() {
            return Err("already installed".to_owned());
        }
        // SAFETY: `site` is a `call rel32` of the client to a function with `finish`'s signature.
        unsafe { crate::hooks::context_menu::redirect_call(site, finish as *const () as usize) }
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Adds a detour on the function the builder's finishing call goes to. A `bl` reaches 128 MiB,
    /// which may hold no free page around the client's code, so the call itself stays as it is and
    /// the detour tells the builder's call by where it returns to.
    ///
    /// # Safety
    /// As [`install`]'s: `found` is what the structural locator found in this image, at `base`.
    #[cfg(target_os = "macos")]
    pub unsafe fn prepare(
        set: &mut crate::hook::HookSet,
        base: usize,
        found: &SettingsMenu,
        user_settings: &'static str,
        log: LogFn,
    ) -> Result<(), String> {
        use crate::macos::{call::sret_thunk, detour::place_code};
        use phoecord_sigs::arm64::{Insn, decode, sret_callee};
        /// The fifth argument's register, past `finish`'s own four.
        const RETURN_ARG: u32 = 4;
        let failed = |e: crate::macos::detour::DetourError| crate::hook::HookError::from(e);
        let sret = |at| sret_thunk(at).map_err(|e| failed(e).to_string());
        // SAFETY: the caller's contract; `sret_thunk` moves the slot to `x8`.
        let client = unsafe { client(base, found, user_settings, sret) }?;
        let site = base + found.finish_call;
        let mut code = [0u8; 4];
        if !ProcessMemory.read(site, &mut code) {
            return Err("the finishing call is not readable".to_owned());
        }
        let Insn::Bl { target } = decode(u32::from_le_bytes(code), site) else {
            return Err(format!("the finishing call is not a bl ({code:02x?})"));
        };
        let detour = finish_on_mac as *const () as usize;
        let detour = place_code(&sret_callee(detour, Some(RETURN_ARG)))
            .map_err(|e| failed(e).to_string())?;
        // SAFETY: the function the builder's `bl` calls; the stub hands its arguments on.
        let hook = unsafe { set.add(target as *const (), detour as *const ()) }
            .map_err(|e| e.to_string())?;
        let original = sret(hook.original() as usize)?;
        let state = State {
            // SAFETY: the relocated original, which takes its slot first through the thunk.
            original: unsafe { std::mem::transmute::<usize, Finish>(original) },
            client,
            log,
            said: AtomicBool::new(false),
            returns: site + 4,
        };
        // The set is installed after this, so the detour never runs without its state.
        STATE.set(state).map_err(|_| "already installed".to_owned())
    }

    /// The detour on the function that finishes any menu: the builder's call goes through
    /// [`finish`], the others straight to the client's function.
    #[cfg(target_os = "macos")]
    unsafe extern "C" fn finish_on_mac(
        out: *mut u8,
        menu: *mut u64,
        c: usize,
        d: usize,
        returns: usize,
    ) -> *mut u8 {
        match STATE.get() {
            // SAFETY: the client's function with its own arguments.
            Some(state) if state.returns != returns => unsafe { (state.original)(out, menu, c, d) },
            // SAFETY: the builder's finishing call.
            _ => unsafe { finish(out, menu, c, d) },
        }
    }

    /// The finishing call's detour: the sections made submenus, then the client's own function.
    unsafe extern "C" fn finish(out: *mut u8, menu: *mut u64, c: usize, d: usize) -> *mut u8 {
        let Some(state) = STATE.get() else {
            // Not reachable: the call is redirected after the state is set.
            return out;
        };
        let made = BREAKER.guard_result(
            &state.log,
            || None,
            // SAFETY: the builder hands over the `Menu` it finished, which nothing else holds.
            || unsafe { regroup(menu, &state.client) },
        );
        if let Some(sections) = made
            && !state.said.swap(true, Ordering::Relaxed)
        {
            (state.log)(&format!(
                "better_settings: the cog's menu has {sections} submenus"
            ));
        }
        // SAFETY: the client's function with its own arguments.
        unsafe { (state.original)(out, menu, c, d) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::{Heading as H, Row as R, Separator as S};

    #[test]
    fn sections_become_submenus_and_the_last_one_stays() {
        // The first section (no heading), two with a heading, the last one (no heading).
        let kinds = [S, R, R, S, H, R, R, S, H, R, S, R, R];
        assert_eq!(
            plan(&kinds),
            Some(vec![
                Group::Section {
                    title: None,
                    rows: 1..3
                },
                Group::Section {
                    title: Some(4),
                    rows: 5..7
                },
                Group::Section {
                    title: Some(8),
                    rows: 9..10
                },
                Group::Flat(11..13),
            ])
        );
    }

    #[test]
    fn the_first_section_is_one_submenu_across_its_separator() {
        // Seen live on Stable 2.0.101989: Profiles, a separator, Account, Data & Privacy,
        // Messaging Permissions, Notifications; then Billing and the other headings; Developer
        // and Log Out at the end, here with a separator between them too.
        let kinds = [S, R, S, R, R, R, R, S, H, R, R, S, H, R, S, R, S, R];
        assert_eq!(
            plan(&kinds),
            Some(vec![
                Group::Section {
                    title: None,
                    rows: 1..7
                },
                Group::Section {
                    title: Some(8),
                    rows: 9..11
                },
                Group::Section {
                    title: Some(12),
                    rows: 13..14
                },
                Group::Flat(15..16),
                Group::Flat(17..18),
            ])
        );
    }

    #[test]
    fn a_menu_without_sections_is_left_alone() {
        // One page's row, as the client builds it for a click.
        assert_eq!(plan(&[R]), None);
        assert_eq!(plan(&[S, R, S, R, R]), None);
        assert_eq!(plan(&[S, H, S, R]), None, "a heading with no row");
        assert_eq!(plan(&[]), None);
    }

    #[test]
    fn every_entry_but_the_separators_is_placed_once() {
        for kinds in [
            &[H, R, H, S, R, H, R, R, S, S, H, S, R][..],
            &[S, R, S, R, R, R, R, S, H, R, R, S, H, R, S, R, S, R],
            &[R, S, S, R, S, H, S, R, S, H, R, S, R],
        ] {
            let mut placed = Vec::new();
            for group in plan(kinds).unwrap() {
                match group {
                    Group::Flat(r) => placed.extend(r),
                    Group::Section { title, rows } => {
                        placed.extend(title);
                        placed.extend(rows);
                    }
                }
            }
            // A separator inside the first section goes with its rows.
            placed.retain(|&n| kinds[n] != S);
            let all: Vec<usize> = (0..kinds.len()).filter(|&n| kinds[n] != S).collect();
            assert_eq!(placed, all);
        }
    }

    #[test]
    fn off_by_default() {
        let cfg = |text: &str| toml::from_str::<Config>(text).unwrap();
        assert!(!wanted(&Config::default()));
        assert!(!wanted(&cfg("[plugins.better_settings]\nenabled = true")));
        assert!(wanted(&cfg(
            "[plugins.better_settings]\nenabled = true\norganizeMenu = true"
        )));
        assert!(!wanted(&cfg(
            "[plugins.better_settings]\nenabled = false\norganizeMenu = true"
        )));
    }

    /// Stand-ins for the client's functions over a small `Menu`: the entries' `Vec` (three words),
    /// then a word counting submenus. An entry is eight words: its tag, then for a row its id's
    /// length and last byte, its label and the submenu's `Vec`.
    #[cfg(any(target_arch = "x86_64", target_os = "macos"))]
    mod stand_ins {
        use super::super::*;

        const ENTRY: usize = 8;

        unsafe extern "C" fn menu_new(out: *mut u64) -> *mut u64 {
            // SAFETY: the test's `Menu` of four words.
            unsafe { out.copy_from([0, 8, 0, 0].as_ptr(), 4) };
            out
        }

        unsafe extern "C" fn grow(vec: *mut u64) {
            // SAFETY: the test's `Vec`, whose buffers this function alone makes and leaks.
            unsafe {
                let cap = (*vec as usize * 2).max(1);
                let mut to = vec![0u64; cap * ENTRY];
                let len = *vec.add(2) as usize * ENTRY;
                if len > 0 {
                    std::ptr::copy_nonoverlapping(*vec.add(1) as *const u64, to.as_mut_ptr(), len);
                }
                *vec = cap as u64;
                *vec.add(1) = Box::leak(to.into_boxed_slice()).as_mut_ptr() as u64;
            }
        }

        unsafe extern "C" fn row_new(
            out: *mut u64,
            id: *const u8,
            len: usize,
            label: *mut u64,
        ) -> *mut u64 {
            // SAFETY: `out` is an entry, `id` a string of `len` bytes, `label` three words.
            unsafe {
                *out = u64::MAX;
                *out.add(1) = u64::from(*id.add(len - 1));
                out.add(2).copy_from(label, 3);
            }
            out
        }

        unsafe extern "C" fn submenu(
            menu: *mut u64,
            row: *mut u64,
            handler: usize,
            _: usize,
            sub: *mut u64,
        ) {
            assert_eq!(handler, 0);
            // SAFETY: the test's `Menu`s and entry; the submenu's `Vec` is kept in the row.
            unsafe {
                *row.add(5) = *sub.add(1);
                *row.add(6) = *sub.add(2);
                if *menu.add(2) == *menu {
                    grow(menu);
                }
                (*menu.add(1) as *mut u64)
                    .add(*menu.add(2) as usize * ENTRY)
                    .copy_from(row, ENTRY);
                *menu.add(2) += 1;
                *menu.add(3) += 1;
            }
        }

        fn client() -> Client {
            Client {
                menu_new,
                submenu,
                row_new,
                grow,
                entry: ENTRY,
                menu: 4,
                separator: 4,
                heading: 5,
                title: 1,
                user_settings: "User Settings",
            }
        }

        /// A `Menu` of `entries`, `(tag, second word)`.
        fn menu(entries: &[(u64, u64)]) -> [u64; 4] {
            let mut menu = [0, 8, 0, 0];
            for &(tag, word) in entries {
                // SAFETY: the test's `Menu`, grown when full.
                unsafe {
                    if menu[2] == menu[0] {
                        grow(menu.as_mut_ptr());
                    }
                    let to = (menu[1] as *mut u64).add(menu[2] as usize * ENTRY);
                    *to = tag;
                    *to.add(1) = word;
                    *to.add(2) = word + 1;
                    *to.add(3) = word + 2;
                }
                menu[2] += 1;
            }
            menu
        }

        fn entries(ptr: u64, len: u64) -> Vec<[u64; ENTRY]> {
            (0..len as usize)
                // SAFETY: `len` entries at `ptr`, written by the stand-ins.
                .map(|n| unsafe { (ptr as *const [u64; ENTRY]).add(n).read() })
                .collect()
        }

        #[test]
        fn the_menu_is_regrouped_with_the_clients_own_records() {
            const ROW: u64 = u64::MAX;
            let mut m = menu(&[
                (4, 0),
                (ROW, 10),
                (4, 0),
                (ROW, 11),
                (4, 0),
                (5, 0x700),
                (ROW, 20),
                (4, 0),
                (5, 0x800),
                (ROW, 30),
                (ROW, 31),
                (4, 0),
                (ROW, 40),
            ]);
            // SAFETY: a `Menu` of the stand-ins.
            let made = unsafe { regroup(m.as_mut_ptr(), &client()) };
            assert_eq!(made, Ok(Some(3)));
            assert_eq!(m[3], 3);
            let top = entries(m[1], m[2]);
            assert_eq!(
                top.iter().map(|e| e[0]).collect::<Vec<_>>(),
                [ROW, ROW, ROW, 4, ROW],
                "three sections, a line, the last page"
            );
            let ids = top[..3].iter().map(|e| e[1] as u8).collect::<Vec<_>>();
            assert_eq!(ids, *b"012");
            assert_eq!(top[0][2], u64::from(crate::ui::context_menu::STATIC_FORM));
            assert_eq!(top[0][4], "User Settings".len() as u64);
            assert_eq!(top[1][2..5], [0x700, 0x701, 0x702], "the heading's title");
            assert_eq!(top[2][2..5], [0x800, 0x801, 0x802]);
            let rows =
                |e: &[u64; ENTRY]| entries(e[5], e[6]).iter().map(|r| r[1]).collect::<Vec<_>>();
            assert_eq!(rows(&top[0]), [10, 0, 11]);
            assert_eq!(entries(top[0][5], top[0][6])[1][0], 4, "its separator");
            assert_eq!(rows(&top[1]), [20]);
            assert_eq!(rows(&top[2]), [30, 31]);
            assert_eq!(top[4][1], 40);
        }

        /// The real detour on arm64, on a function that returns through `x8` and is called from
        /// two places: only the builder's call has its menu regrouped, through the client's
        /// functions of the arm64 shape, and every argument arrives.
        #[cfg(target_os = "macos")]
        #[test]
        fn only_the_settings_menu_is_regrouped_on_macos() {
            use phoecord_sigs::locate::settings_menu::SettingsMenu;

            #[repr(C)]
            struct Words<const N: usize>([u64; N]);

            extern "C" fn new_menu() -> Words<4> {
                Words([0, 8, 0, 0])
            }
            extern "C" fn new_row(id: *const u8, len: usize, label: *mut u64) -> Words<ENTRY> {
                let mut row = [0; ENTRY];
                // SAFETY: an entry, and what `regroup` passes.
                unsafe { row_new(row.as_mut_ptr(), id, len, label) };
                Words(row)
            }
            /// Gives the number of entries and the arguments back.
            #[inline(never)]
            extern "C" fn finishes(menu: *mut u64, c: usize, d: usize) -> Words<4> {
                // SAFETY: the test's `Menu`.
                Words([
                    unsafe { *menu.add(2) },
                    unsafe { *menu.add(3) },
                    c as u64,
                    d as u64,
                ])
            }
            /// A caller whose second instruction calls [`finishes`].
            macro_rules! caller {
                ($name:ident) => {
                    #[unsafe(naked)]
                    extern "C" fn $name(menu: *mut u64, c: usize, d: usize) -> Words<4> {
                        core::arch::naked_asm!(
                            "stp x29, x30, [sp, #-16]!",
                            "bl {finishes}",
                            "ldp x29, x30, [sp], #16",
                            "ret",
                            finishes = sym finishes,
                        )
                    }
                };
            }
            caller!(builder);
            caller!(another);

            let found = SettingsMenu {
                builder: builder as *const () as usize,
                finish_call: builder as *const () as usize + 4,
                menu_new: new_menu as *const () as usize,
                submenu: submenu as *const () as usize,
                row_new: new_row as *const () as usize,
                grow: grow as *const () as usize,
                entry_size: ENTRY * 8,
                menu_size: 4 * 8,
                separator: 4,
                heading: 5,
                title: 8,
            };
            let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let log: crate::hooks::guard::LogFn = {
                let said = said.clone();
                std::sync::Arc::new(move |line: &str| said.lock().unwrap().push(line.to_owned()))
            };
            let made = || menu(&[(u64::MAX, 10), (4, 0), (5, 0x700), (u64::MAX, 20)]);
            let mut set = crate::hook::HookSet::new();
            // SAFETY: the stand-ins above, at their own addresses.
            unsafe { prepare(&mut set, 0, &found, "User Settings", log) }.unwrap();
            set.install_all().unwrap();
            let (mut ours, mut other) = (made(), made());
            let settings = builder(ours.as_mut_ptr(), 0x11, 0x22);
            let plain = another(other.as_mut_ptr(), 0x33, 0x44);
            set.uninstall_all().unwrap();
            assert_eq!(settings.0, [2, 2, 0x11, 0x22], "two submenus");
            assert_eq!(plain.0, [4, 0, 0x33, 0x44], "another menu as it was");
            let top = entries(ours[1], ours[2]);
            assert_eq!(top[0][4], "User Settings".len() as u64);
            assert_eq!(top[1][2..5], [0x700, 0x701, 0x702]);
            assert_eq!(
                *said.lock().unwrap(),
                ["better_settings: the cog's menu has 2 submenus"]
            );
        }

        #[test]
        fn one_pages_menu_and_a_wrong_vec_are_left_alone() {
            let mut m = menu(&[(u64::MAX, 7)]);
            let before = m;
            // SAFETY: a `Menu` of the stand-ins.
            assert_eq!(unsafe { regroup(m.as_mut_ptr(), &client()) }, Ok(None));
            assert_eq!(m, before);
            let mut wrong = [1, 0, 2, 0];
            // SAFETY: refused before its pointer is read.
            assert!(unsafe { regroup(wrong.as_mut_ptr(), &client()) }.is_err());
        }
    }
}

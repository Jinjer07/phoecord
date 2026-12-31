use super::stand_in::{self, List};
use super::*;
use std::sync::Mutex;

fn labels() -> Labels {
    Labels {
        heading: "PhoeCord",
        pages: [
            "PhoeCord",
            "Plugins",
            "Themes",
            "Backup",
            "Experiments",
            "Sessions",
            "Implicit Friends",
            "QuestMaster",
            "FontLoader",
            "PhoeCord banner",
            "Package 1",
            "Package 2",
            "Package 3",
            "Package 4",
            "Package 5",
            "Package 6",
        ],
    }
}

fn sidebar() -> Sidebar {
    // SAFETY: the functions and the vtable are the stand-ins.
    unsafe {
        Sidebar::new(
            &ProcessMemory,
            stand_in::FUNCTIONS,
            stand_in::vtable(),
            CAPTURES_2208,
        )
    }
    .expect("the stand-in vtable has the right shape")
}

/// The pages of PhoeCord's own, first in [`PhoeCordPage::ALL`]; the rest are packages'.
const BUILT_IN: usize = 10;

fn extend(list: &mut List, selected: Option<PhoeCordPage>) -> Result<(), SidebarError> {
    // SAFETY: the list is a stand-in one, extended once.
    unsafe {
        sidebar().extend(
            &ProcessMemory,
            list.address(),
            &labels(),
            &PhoeCordPage::ALL[..BUILT_IN],
            selected,
            None,
        )
    }
}

/// Account (selected), appearance and developer, with their own icons, between a heading and a
/// divider.
fn list() -> List {
    let mut list = List::new();
    list.push_kind(2);
    list.push_row(1, 100, true);
    list.push_row(11, 111, false);
    list.push_kind(7);
    list.push_row(CARRIER, 116, false);
    list
}

#[test]
fn a_divider_a_heading_and_the_rows_follow_the_clients_items() {
    let mut list = list();
    stand_in::take();
    assert_eq!(extend(&mut list, None), Ok(()));
    let kinds: Vec<u32> = list.items().iter().map(|i| i.kind()).collect();
    assert_eq!(kinds, [2, 0, 0, 7, 0, 7, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(list.items()[6].text_at(8), "PhoeCord");

    let built = stand_in::take();
    let ids: Vec<&str> = built.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "phoecord-sidebar-main",
            "phoecord-sidebar-plugins",
            "phoecord-sidebar-themes",
            "phoecord-sidebar-backup",
            "phoecord-sidebar-experiments",
            "phoecord-sidebar-sessions",
            "phoecord-sidebar-implicit",
            "phoecord-sidebar-quests",
            "phoecord-sidebar-font-loader",
            "phoecord-sidebar-banner",
        ]
    );
    let names: Vec<&str> = built.rows.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(
        names,
        [
            "PhoeCord",
            "Plugins",
            "Themes",
            "Backup",
            "Experiments",
            "Sessions",
            "Implicit Friends",
            "QuestMaster",
            "FontLoader",
            "PhoeCord banner"
        ]
    );
    // Developer's and appearance's icons are there to borrow; for the others the first row's.
    let icons: Vec<u16> = built.rows.iter().map(|r| r.icon).collect();
    assert_eq!(icons, [116, 100, 111, 100, 116, 100, 100, 111, 111, 100]);
    assert!(built.rows.iter().all(|r| !r.selected && r.flag == 0));
    // Each row's click is a counted copy of the first client row's, sent to the carrier page.
    assert_eq!((built.context_clones, built.weak_clones), (10, 10));
    for row in &built.rows {
        assert_eq!(row.captures[..0x50], stand_in::captures(1)[..0x50]);
        assert_eq!(row.captures[0x50], CARRIER);
    }
}

#[test]
fn every_page_row_gets_a_wrapper_with_the_clients_drop_size_and_align() {
    let mut list = list();
    assert_eq!(extend(&mut list, None), Ok(()));
    let client = stand_in::vtable();
    let tables: Vec<usize> = list
        .items()
        .iter()
        .filter(|i| i.kind() == 0)
        .map(|i| i.word(0x58) as usize)
        .collect();
    assert_eq!(tables.len(), 13);
    assert!(tables.iter().all(|t| *t != client));
    // The three client rows share one; PhoeCord's ten each have their own.
    assert!(tables[..3].iter().all(|t| *t == tables[0]));
    let mut own = tables[2..].to_vec();
    own.sort_unstable();
    own.dedup();
    assert_eq!(own.len(), 11);
    for table in tables {
        // SAFETY: a vtable of at least six words.
        let (theirs, ours) = unsafe {
            (
                *(client as *const [usize; 3]),
                *(table as *const [usize; 3]),
            )
        };
        assert_eq!(theirs, ours, "drop glue, size, alignment");
    }
}

#[test]
fn a_selected_page_is_highlighted_and_no_client_row_is() {
    let mut list = list();
    stand_in::take();
    assert_eq!(extend(&mut list, Some(PhoeCordPage::Themes)), Ok(()));
    let selected: Vec<bool> = stand_in::take().rows.iter().map(|r| r.selected).collect();
    assert_eq!(
        selected,
        [
            false, false, true, false, false, false, false, false, false, false
        ]
    );
    let client: Vec<u8> = [1, 2, 4].map(|i| list.items()[i].byte(0xa2)).to_vec();
    assert_eq!(client, [0, 0, 0]);
}

#[test]
fn the_open_row_boxed_with_its_sub_pages_is_a_page_row_too() {
    // PhoeCord's page is open, so the client's open row is developer's.
    let mut list = List::new();
    list.push_row(1, 100, false);
    list.push_open_row(CARRIER, 116);
    stand_in::take();
    assert_eq!(extend(&mut list, Some(PhoeCordPage::Main)), Ok(()));
    let open = list.open_row(1);
    // Wrapped like the other client rows, so a click on it closes PhoeCord's page.
    assert_eq!(open.word(0x58), list.items()[0].word(0x58));
    assert_ne!(open.word(0x58) as usize, stand_in::vtable());
    assert_eq!(open.byte(0xa2), 0, "no client row is highlighted");
    assert_eq!(stand_in::take().rows[0].icon, 116, "developer's icon");
}

#[test]
fn the_open_rows_click_can_be_the_one_copied() {
    let mut list = List::new();
    list.push_open_row(1, 100);
    stand_in::take();
    assert_eq!(extend(&mut list, None), Ok(()));
    assert_eq!(stand_in::take().rows.len(), 10);
    assert_eq!(list.open_row(0).byte(0xa2), 1);
}

#[test]
fn an_item_of_kind_5_without_a_page_row_in_its_box_is_left_alone() {
    let mut list = list();
    list.push_open_row(8, 108);
    list.set_word(5, 0x50, 0x10);
    assert_eq!(extend(&mut list, Some(PhoeCordPage::Main)), Ok(()));
    assert_eq!(list.items()[5].kind(), 5);
    assert_eq!(list.items()[5].word(0x50), 0x10);
}

/// What the sidebar's render does with `selection` for `list`: the page it keeps open.
fn follow(list: &mut List, selection: &Selection) -> Option<PhoeCordPage> {
    // SAFETY: the list is a stand-in one, not extended yet.
    unsafe { sidebar().follow(&ProcessMemory, list.address(), selection, None) }
}

/// The settings closed on a page of PhoeCord's and opened again: the client is on Account, and
/// the list is built before the section's render, with the selection still standing.
#[test]
fn the_selection_goes_when_the_list_shows_a_page_of_the_clients() {
    let selection = Selection::new();
    selection.select(Some(PhoeCordPage::Themes));
    let mut list = list();
    assert_eq!(follow(&mut list, &selection), None);
    assert_eq!(selection.current(), None);
    assert_eq!(extend(&mut list, None), Ok(()));
    assert_eq!(list.items()[1].byte(0xa2), 1, "Account keeps its highlight");

    // The open row boxed with its sub-pages says the same.
    let mut list = List::new();
    list.push_open_row(1, 100);
    list.push_row(CARRIER, 116, false);
    selection.select(Some(PhoeCordPage::Themes));
    assert_eq!(follow(&mut list, &selection), None);
}

#[test]
fn the_selection_stays_while_the_client_is_on_the_carrier_page() {
    let selection = Selection::new();
    selection.select(Some(PhoeCordPage::Plugins));
    let mut list = List::new();
    list.push_row(1, 100, false);
    list.push_open_row(CARRIER, 116);
    assert_eq!(follow(&mut list, &selection), Some(PhoeCordPage::Plugins));
    // No row highlighted (the carrier's accordion closing, a search) says nothing.
    let mut list = List::new();
    list.push_row(1, 100, false);
    assert_eq!(follow(&mut list, &selection), Some(PhoeCordPage::Plugins));
    assert_eq!(selection.current(), Some(PhoeCordPage::Plugins));
}

#[test]
fn the_clients_click_is_left_out_only_on_a_carrier_with_sub_pages_already_open() {
    let selection = Selection::new();
    assert!(!selection.stays(28), "nothing rendered yet");
    selection.saw(1);
    assert!(!selection.stays(28), "the click has to navigate");
    selection.saw(28);
    assert!(selection.stays(28));
    selection.saw(CARRIER);
    assert!(!selection.stays(CARRIER), "a carrier with no sub-pages");
}

#[test]
fn with_nothing_selected_the_clients_highlight_stays() {
    let mut list = list();
    assert_eq!(extend(&mut list, None), Ok(()));
    assert_eq!(list.items()[1].byte(0xa2), 1);
}

/// The only test that clicks, and so the only one that touches [`SELECTION`].
#[test]
fn a_click_sets_the_selection_and_then_runs_the_clients_click() {
    static SEEN: Mutex<()> = Mutex::new(());
    let _one = SEEN.lock();
    let mut list = list();
    assert_eq!(extend(&mut list, None), Ok(()));
    let items = list.items();
    let (client_row, plugins_row) = (&items[4], &items[8]);
    for slot in 0..3 {
        stand_in::take();
        // SAFETY: each is a page row of the extended list.
        let returned = unsafe { stand_in::click(plugins_row, slot, 0x22, 0x33) };
        assert_eq!(SELECTION.current(), Some(PhoeCordPage::Plugins));
        let calls = stand_in::take().clicks;
        assert_eq!(calls.len(), 1);
        assert_eq!(
            (calls[0].slot, calls[0].data, calls[0].window, calls[0].app),
            (slot, plugins_row.word(0x50) as usize, 0x22, 0x33)
        );
        assert_eq!(
            calls[0].selected_then,
            Some(PhoeCordPage::Plugins),
            "set before the client navigates"
        );
        assert_eq!(returned, 0x5107 + slot);
        // SAFETY: as above.
        unsafe { stand_in::click(client_row, slot, 0, 0) };
        assert_eq!(SELECTION.current(), None);
        let calls = stand_in::take().clicks;
        assert_eq!(calls[0].data, client_row.word(0x50) as usize);
    }
    for (index, page) in PhoeCordPage::ALL[..BUILT_IN].iter().copied().enumerate() {
        // SAFETY: as above.
        unsafe { stand_in::click(&items[7 + index], 2, 0, 0) };
        assert_eq!(SELECTION.current(), Some(page));
    }
    SELECTION.select(None);
}

#[test]
fn without_a_client_page_row_to_copy_nothing_is_added() {
    let mut empty = List::new();
    empty.push_kind(2);
    empty.push_kind(7);
    stand_in::take();
    assert_eq!(extend(&mut empty, None), Err(SidebarError::NoPageRow));
    assert_eq!(empty.items().len(), 2);

    // A row of another kind of click (the client's "Log Out") is not a page row.
    let mut other = list();
    for i in [1, 2, 4] {
        other.set_word(i, 0x58, 0x1234);
    }
    assert_eq!(extend(&mut other, None), Err(SidebarError::NoPageRow));
    assert_eq!(other.items().len(), 5);
    let built = stand_in::take();
    assert!(built.rows.is_empty() && built.context_clones == 0 && built.weak_clones == 0);
}

#[test]
fn captures_that_do_not_look_like_a_page_rows_are_not_copied() {
    // The context's tag, a null count, and a page the client does not have.
    for (offset, value) in [(0x00, 7), (0x08, 0), (0x20, 0), (0x38, 0), (0x50, 30)] {
        let mut list = List::new();
        list.push_row(1, 100, true);
        list.set_captured(0, offset, value);
        stand_in::take();
        assert_eq!(
            extend(&mut list, Some(PhoeCordPage::Main)),
            Err(SidebarError::NoPageRow),
            "{offset:#x}"
        );
        assert_eq!(stand_in::take().context_clones, 0);
        assert_eq!(list.items()[0].byte(0xa2), 1, "left as it was");
        assert_eq!(list.items()[0].word(0x58) as usize, stand_in::vtable());
    }
}

#[test]
fn what_is_not_a_list_is_left_alone() {
    stand_in::take();
    // cap, ptr, len: a null pointer, more items than room, too many items, a crooked pointer.
    for header in [[8, 0, 1], [1, 8, 2], [100_000, 8, 100_000], [8, 9, 1]] {
        let header: [u64; 3] = header;
        // SAFETY: nothing is read through the pointer of such a header.
        let result = unsafe {
            sidebar().extend(
                &ProcessMemory,
                header.as_ptr() as usize,
                &labels(),
                &PhoeCordPage::ALL[..BUILT_IN],
                None,
                None,
            )
        };
        assert_eq!(result, Err(SidebarError::NotAList), "{header:?}");
    }
    // SAFETY: an address nothing is at.
    let result = unsafe {
        sidebar().extend(
            &ProcessMemory,
            0x10,
            &labels(),
            &PhoeCordPage::ALL,
            None,
            None,
        )
    };
    assert_eq!(result, Err(SidebarError::Unreadable));
    assert!(stand_in::take().rows.is_empty());
}

#[test]
fn a_vtable_of_another_shape_is_refused() {
    for words in [
        [1, 0x20, 8, 1, 1, 1],
        [1, 0x58, 16, 1, 1, 1],
        [1, 0x58, 8, 1, 1, 0],
        [0, 0x58, 8, 1, 1, 1],
    ] {
        let words: [usize; 6] = words;
        // SAFETY: nothing of it is called.
        let made = unsafe {
            Sidebar::new(
                &ProcessMemory,
                stand_in::FUNCTIONS,
                words.as_ptr() as usize,
                CAPTURES_2208,
            )
        };
        assert_eq!(made.err(), Some(SidebarError::OtherVtable), "{words:?}");
    }
}

#[test]
fn the_selection_stands_only_for_its_view_on_the_carrier_page() {
    let selection = Selection::new();
    assert_eq!(selection.shown(0xA, CARRIER), None);
    selection.select(Some(PhoeCordPage::Backup));
    assert_eq!(selection.shown(0xA, CARRIER), Some(PhoeCordPage::Backup));
    assert_eq!(selection.shown(0xA, CARRIER), Some(PhoeCordPage::Backup));
    assert_eq!(selection.shown(0xA, 1), None, "the client went elsewhere");
    assert_eq!(selection.current(), None);
    assert_eq!(selection.shown(0xA, CARRIER), None, "and it stays dropped");

    selection.select(Some(PhoeCordPage::Main));
    assert_eq!(selection.shown(0xA, CARRIER), Some(PhoeCordPage::Main));
    assert_eq!(selection.shown(0xB, CARRIER), None, "settings opened again");

    // A new selection is not tied to the view of the one before.
    selection.select(Some(PhoeCordPage::Plugins));
    assert_eq!(selection.shown(0xB, CARRIER), Some(PhoeCordPage::Plugins));
}

#[test]
fn the_sidebars_strings_exist_in_both_languages() {
    for lang in ["en", "ru"] {
        let tr = phoecord_i18n::Localizer::new(lang);
        let keys = PhoeCordPage::ALL.map(PhoeCordPage::title_key);
        // The package slots have no key of their own.
        let keys: Vec<_> = keys.into_iter().filter(|k| !k.is_empty()).collect();
        for key in keys.into_iter().chain(["phoenix-sidebar-heading"]) {
            assert!(tr.try_t(key).is_some(), "{lang} lacks {key}");
        }
    }
}

#[test]
fn labels_follow_the_pages_order() {
    let made = Labels::new(&|key| format!("<{key}>")).unwrap();
    assert_eq!(made.heading, "<phoenix-sidebar-heading>");
    for page in PhoeCordPage::ALL.into_iter().filter(|p| p.slot().is_none()) {
        assert_eq!(made.page(page), format!("<{}>", page.title_key()));
    }
}

#[test]
fn the_click_closure_is_told_by_each_checked_builds_layout() {
    // A closure of 0.1.0.2498: three counted pointers in the context, the weak handle at 0x38,
    // the page at 0x58.
    fn closure(layout: &CaptureLayout, page: u8) -> &'static [u64] {
        let mut words = vec![0u64; layout.len / 8];
        words[0] = 1;
        for offset in layout.counted {
            words[offset / 8] = 0x1000 + *offset as u64;
        }
        words[(layout.weak + 8) / 8] = 0x2000;
        words[layout.page / 8] = u64::from(page);
        Box::leak(words.into_boxed_slice())
    }
    for layout in [CAPTURES_2208, CAPTURES_2498] {
        let at = closure(&layout, 3).as_ptr() as usize;
        assert!(
            looks_like_captures(&ProcessMemory, at, &layout),
            "{layout:?}"
        );
        let at = closure(&layout, CLIENT_PAGES).as_ptr() as usize;
        assert!(
            !looks_like_captures(&ProcessMemory, at, &layout),
            "a page the client lacks"
        );
    }
    // A closure of the other build is not taken for this one's.
    let theirs = closure(&CAPTURES_2498, 3).as_ptr() as usize;
    assert!(!looks_like_captures(&ProcessMemory, theirs, &CAPTURES_2208));
    const { assert!(CAPTURES_2208.len <= CAPTURES_MAX && CAPTURES_2498.len <= CAPTURES_MAX) };
    assert_eq!(captures_for_build(Some("0.1.0.2208")), Some(CAPTURES_2208));
    assert_eq!(captures_for_build(Some("0.1.0.2498")), Some(CAPTURES_2498));
    assert_eq!(captures_for_build(Some("0.1.0.7")), None);
    assert_eq!(captures_for_build(None), None);
}

#[test]
fn a_row_vtable_of_the_other_builds_closure_size_is_refused() {
    let words: [usize; 6] = [0x1000, CAPTURES_2498.len, 8, 0x2000, 0x3000, 0x4000];
    // SAFETY: the vtable is the words above; the functions are the stand-ins'.
    let refused = unsafe {
        Sidebar::new(
            &ProcessMemory,
            stand_in::FUNCTIONS,
            words.as_ptr() as usize,
            CAPTURES_2208,
        )
    };
    assert!(matches!(refused, Err(SidebarError::OtherVtable)));
}

/// The loader calls `clone_context` as a function, so its match must start at the function's
/// entry. On 0.1.0.2498 the function opens with `push rsi` (`56`) before the code 0.1.0.2208's
/// match starts at; a match without it makes the call land after the push, and the closing
/// `pop rsi; ret` returns into garbage (a jump to address 1, live 2026-12-07).
#[test]
fn clone_context_matches_at_its_entry_on_both_builds() {
    let table: toml::Table = toml::from_str(crate::signatures::BUILTIN).expect("the table parses");
    let aob = |build: &str| {
        table["build"][build]["settings_sidebar_clone_context"]["aob"]
            .as_str()
            .expect("an aob")
            .to_owned()
    };
    assert!(aob("0.1.0.2208").starts_with("83 3A 01"));
    assert!(aob("0.1.0.2498").starts_with("56 83 3A 01"));
}

/// 2.0.101652 has no context clone to call: PhoeCord's copy counts each `Arc` once, copies the
/// context's words and leaves the weak handle to `clone_weak`.
#[test]
fn an_inlined_context_clone_counts_each_arc_and_copies_only_the_context() {
    let layout = CAPTURES_2498;
    let counts = [const { AtomicUsize::new(1) }; 3];
    let mut from = [0usize; CAPTURES_2498.len / 8];
    for (i, word) in from.iter_mut().enumerate() {
        *word = 0x100 + i;
    }
    for (offset, count) in layout.counted.iter().zip(&counts) {
        from[offset / 8] = (&raw const *count) as usize;
    }
    let mut to = [0usize; CAPTURES_2498.len / 8];
    // SAFETY: both are `layout.len` bytes, and each counted word points at a live count.
    unsafe {
        clone_counted(to.as_mut_ptr() as usize, from.as_ptr() as usize, &layout);
    }
    let context = layout.weak / 8;
    assert_eq!(to[..context], from[..context]);
    assert!(to[context..].iter().all(|&word| word == 0));
    assert!(counts.iter().all(|c| c.load(Ordering::Relaxed) == 2));
}

/// On 2.0.101652 the client's push only grows a full list; PhoeCord's rows still arrive whole and
/// counted, whether the list has room or not.
#[test]
fn a_push_that_only_grows_the_list_still_adds_the_section() {
    let functions = Functions {
        push: stand_in::grow,
        push_grows: true,
        ..stand_in::FUNCTIONS
    };
    // SAFETY: the functions and the vtable are the stand-ins.
    let sidebar =
        unsafe { Sidebar::new(&ProcessMemory, functions, stand_in::vtable(), CAPTURES_2208) }
            .expect("the stand-in vtable has the right shape");
    for full in [true, false] {
        let mut list = list();
        let before = list.items();
        if full {
            // SAFETY: the stand-in header's capacity, lowered to its length.
            unsafe { (list.address() as *mut usize).write(before.len()) };
        }
        // SAFETY: the list is a stand-in one, extended once.
        let added = unsafe {
            sidebar.extend(
                &ProcessMemory,
                list.address(),
                &labels(),
                &PhoeCordPage::ALL[..BUILT_IN],
                None,
                None,
            )
        };
        assert_eq!(added, Ok(()));
        let items = list.items();
        let kinds: Vec<u32> = items.iter().map(|i| i.kind()).collect();
        assert_eq!(
            kinds,
            [2, 0, 0, 7, 0, 7, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            "full: {full}"
        );
        assert_eq!(items[0].0, before[0].0, "full: {full}");
        assert_eq!(items[6].text_at(8), "PhoeCord", "full: {full}");
    }
}

#[test]
fn a_carrier_nobody_chose_is_told_apart_from_a_chosen_16() {
    assert_eq!(chosen_carrier(None, || None, || None), None);
    assert_eq!(chosen_carrier(Some("31"), || None, || Some(99)), None);
    assert_eq!(chosen_carrier(None, || None, || Some(16)), Some(16));
    assert_eq!(chosen_carrier(Some("25"), || None, || None), Some(25));
}

#[test]
fn the_carrier_is_16_unless_a_valid_override_names_another() {
    assert_eq!(carrier_from(None, || None, || None), CARRIER);
    assert_eq!(
        carrier_from(None, || None, || Some(28)),
        28,
        "the located one"
    );
    assert_eq!(carrier_from(Some("21"), || Some(9), || Some(28)), 21);
    assert_eq!(carrier_from(None, || Some(9), || Some(28)), 9);
    assert_eq!(
        carrier_from(Some("x"), || Some(9), || None),
        9,
        "an unreadable variable"
    );
    assert_eq!(
        carrier_from(Some("31"), || None, || None),
        CARRIER,
        "past the client's pages"
    );
    assert_eq!(carrier_from(Some("-1"), || Some(300), || Some(99)), CARRIER);
}

#[test]
fn font_loader_page_matches_the_sidebar_and_wrapper_counts() {
    assert_eq!(
        PhoeCordPage::ALL.len(),
        BUILT_IN + crate::ui::plugin_pages::SLOTS
    );
    assert_eq!(PhoeCordPage::Package1.slot(), Some(0));
    assert_eq!(PhoeCordPage::Banner.slot(), None);
    assert_eq!(PhoeCordPage::FontLoader.plugin(), Some("font_loader"));
    assert_eq!(sidebar().wrappers.len(), PhoeCordPage::ALL.len() + 1);
}

/// [`extend`] on `sidebar` in a settings search for `query`; the labels of the rows built.
fn search(sidebar: &Sidebar, list: &mut List, query: &str) -> Result<Vec<String>, SidebarError> {
    stand_in::take();
    // SAFETY: the list is a stand-in one, extended once.
    unsafe {
        sidebar.extend(
            &ProcessMemory,
            list.address(),
            &labels(),
            &PhoeCordPage::ALL[..BUILT_IN],
            None,
            Some(query),
        )
    }?;
    Ok(stand_in::take().rows.into_iter().map(|r| r.label).collect())
}

#[test]
fn a_search_lists_the_rows_it_matches() {
    let sidebar = sidebar();
    let mut matched = list();
    assert_eq!(search(&sidebar, &mut matched, "PLUG").unwrap(), ["Plugins"]);
    let kinds: Vec<u32> = matched.items().iter().map(|i| i.kind()).collect();
    assert_eq!(kinds, [2, 0, 0, 7, 0, 7, 2, 0]);
    // The heading's name lists the whole section.
    for query in ["phoecord", " Phoe ", ""] {
        assert_eq!(
            search(&sidebar, &mut list(), query).unwrap().len(),
            BUILT_IN,
            "{query:?}"
        );
    }
    // Nothing of PhoeCord's: the client's list alone, its rows still wrapped.
    let mut other = list();
    assert_eq!(search(&sidebar, &mut other, "voice").unwrap().len(), 0);
    assert_eq!(other.items().len(), 5);
    assert_ne!(other.items()[1].word(0x58) as usize, stand_in::vtable());
}

#[test]
fn a_search_the_client_has_nothing_for_still_lists_phoecords_rows() {
    let sidebar = sidebar();
    // Nothing to copy a click from before the full list has been seen.
    assert_eq!(
        search(&sidebar, &mut List::new(), "plugins"),
        Err(SidebarError::NoPageRow)
    );
    assert!(!sidebar.keeps_a_click());
    search(&sidebar, &mut list(), "").unwrap();
    assert!(sidebar.keeps_a_click());

    let mut empty = List::new();
    stand_in::take();
    // SAFETY: the list is a stand-in one, extended once.
    let added = unsafe {
        sidebar.extend(
            &ProcessMemory,
            empty.address(),
            &labels(),
            &PhoeCordPage::ALL[..BUILT_IN],
            Some(PhoeCordPage::Plugins),
            Some("plugins"),
        )
    };
    assert_eq!(added, Ok(()));
    let kinds: Vec<u32> = empty.items().iter().map(|i| i.kind()).collect();
    assert_eq!(kinds, [2, 0], "the heading and the row, no line above them");
    let row = stand_in::take().rows.remove(0);
    assert_eq!((row.label.as_str(), row.icon), ("Plugins", 100));
    assert!(row.selected);
    assert_eq!(row.captures[..0x50], stand_in::captures(1)[..0x50]);
    assert_eq!(row.captures[0x50], CARRIER);
}

#[test]
fn an_empty_list_outside_a_search_is_not_the_sidebars() {
    let sidebar = sidebar();
    search(&sidebar, &mut list(), "").unwrap();
    assert_eq!(
        search(&sidebar, &mut List::new(), "  "),
        Err(SidebarError::NotAList)
    );
}

#[test]
fn the_kept_click_is_replaced_and_dropped_when_the_view_changes() {
    let sidebar = sidebar();
    let drops = |list: &mut List| {
        stand_in::take();
        // SAFETY: the list is a stand-in one, extended once.
        unsafe {
            sidebar.extend(
                &ProcessMemory,
                list.address(),
                &labels(),
                &[],
                None,
                Some(""),
            )
        }
        .unwrap();
        let seen = stand_in::take();
        (seen.context_clones, seen.drops)
    };
    assert_eq!(drops(&mut list()), (1, 0));
    assert_eq!(drops(&mut list()), (0, 0), "the same view's: kept");
    let mut reopened = list();
    reopened.set_captured(1, 0x38, 0x9000);
    assert_eq!(drops(&mut reopened), (1, 1));
}

#[test]
fn a_page_is_found_by_its_english_name_too() {
    let mut shown = labels();
    shown.pages[PhoeCordPage::Plugins as usize] = "Плагины";
    let found = |query| matching(&PhoeCordPage::ALL[..BUILT_IN], &shown, query);
    assert_eq!(found("plugins"), [PhoeCordPage::Plugins]);
    assert_eq!(found("плаг"), [PhoeCordPage::Plugins]);
    let tr = phoecord_i18n::Localizer::new("en");
    for page in &PhoeCordPage::ALL[..BUILT_IN] {
        assert_eq!(page.english(), tr.t(page.title_key()), "{page:?}");
    }
}

/// A `SharedString` as the client keeps it: the tag, then the text or a pointer and a length.
fn shared(tag: u8, inline: &[u8], at: usize, len: usize) -> [u8; 24] {
    let mut out = [0; 24];
    out[0] = tag;
    if tag <= 0x17 {
        out[1..=inline.len()].copy_from_slice(inline);
    } else {
        out[8..16].copy_from_slice(&at.to_ne_bytes());
        out[16..24].copy_from_slice(&len.to_ne_bytes());
    }
    out
}

#[test]
fn the_searchs_text_is_read_from_the_view_the_render_holds() {
    let long = b"a search longer than the inline form";
    let heap = [&[0u8; 16][..], long].concat();
    let forms = [
        (shared(7, b"plugins", 0, 0), "plugins"),
        (shared(0, b"", 0, 0), ""),
        (
            shared(0x18, b"", long.as_ptr() as usize, long.len()),
            "a search longer than the inline form",
        ),
        (
            shared(0x19, b"", heap.as_ptr() as usize, long.len()),
            "a search longer than the inline form",
        ),
    ];
    for (value, text) in forms {
        let mut view = [0u8; 48];
        view[16..40].copy_from_slice(&value);
        assert_eq!(
            shared_text(&ProcessMemory, view.as_ptr() as usize + 16).as_deref(),
            Some(text)
        );
    }
    assert_eq!(shared_text(&ProcessMemory, 0x10), None);
    let odd = shared(0x1a, b"", 0, 0);
    assert_eq!(shared_text(&ProcessMemory, odd.as_ptr() as usize), None);
}

#[test]
fn the_list_hook_takes_the_search_of_its_own_render_once() {
    *lock(&QUERY) = Some("plug".to_owned());
    assert_eq!(take_query().as_deref(), Some("plug"));
    assert_eq!(take_query(), None);
}

#[test]
fn the_stub_reads_the_view_where_the_clone_does() {
    // A register: `mov rax, r15`; `mov rax, rbx`.
    assert_eq!(load_view(15, None), Some(vec![0x4C, 0x89, 0xF8]));
    assert_eq!(load_view(3, None), Some(vec![0x48, 0x89, 0xD8]));
    // A frame slot off `rbp`, and off `rsp` past the stub's own push.
    assert_eq!(
        load_view(5, Some(0x1d58)),
        Some(vec![0x48, 0x8B, 0x85, 0x58, 0x1D, 0, 0])
    );
    assert_eq!(
        load_view(4, Some(0x18)),
        Some(vec![0x48, 0x8B, 0x84, 0x24, 0x20, 0, 0, 0])
    );
    // Nothing else is read.
    assert_eq!(load_view(4, None), None);
    assert_eq!(load_view(3, Some(8)), None);
    assert_eq!(load_view(16, None), None);
    let at = SearchAt {
        view_reg: 15,
        view_slot: None,
        query: 0x198,
    };
    let stub = search_stub(&at, 0x1111, 0x2222, 0x3333).expect("a stub");
    assert_eq!(stub[..4], [0x50, 0x4C, 0x89, 0xF8]);
    assert_eq!(stub.len(), 1 + 3 + 16 + 3 + 28);
}

/// The stub runs in the middle of the render: run it for real, with no section prepared (the
/// hook then goes where the client's check said).
#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
#[test]
fn the_search_stub_goes_where_the_check_said_and_keeps_the_registers() {
    let page = test_page();
    // `mov r13d, imm32; ret`: where the client's jump and its empty state would be.
    let place = |at: usize, mark: u8| {
        let code = [0x41, 0xBD, mark, 0, 0, 0, 0xC3];
        // SAFETY: inside a fresh read-write-execute page of ours.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (page + at) as *mut u8, code.len()) };
        (page + at) as u64
    };
    let (taken, next) = (place(128, 1), place(160, 2));
    let at = SearchAt {
        view_reg: 12,
        view_slot: None,
        query: 0x10,
    };
    let body = search_stub(&at, taken, next, search_entry as *const () as u64).expect("a stub");
    // SAFETY: the same page, below the two places.
    unsafe { std::ptr::copy_nonoverlapping(body.as_ptr(), page as *mut u8, body.len()) };
    // What the check read: a zero takes the client's jump.
    for (flag, went) in [(0u8, 1u64), (1, 2)] {
        let (mut rax, mut rcx, mut rdx) = (0xA0u64, 0xC0u64, 0xD0u64);
        let (mut rsi, mut rdi) = (0x51u64, 0xD1u64);
        let (mut r8, mut r9, mut r10, mut r11) = (8u64, 9u64, 10u64, 11u64);
        let mut xmm0 = 1.5f64;
        let r13: u64;
        // SAFETY: the stub takes the flags and `r12` (no view: nothing is read), goes to one of
        // the two places above, which write `r13` and return; an `asm!` block's stack is
        // aligned as the render's is.
        unsafe {
            std::arch::asm!(
                "cmp {flag}, 0",
                "call r15",
                flag = in(reg_byte) flag,
                in("r15") page,
                in("r12") 0u64,
                out("r13") r13,
                inout("rax") rax,
                inout("rcx") rcx,
                inout("rdx") rdx,
                inout("rsi") rsi,
                inout("rdi") rdi,
                inout("r8") r8,
                inout("r9") r9,
                inout("r10") r10,
                inout("r11") r11,
                inout("xmm0") xmm0,
            );
        }
        assert_eq!(r13, went);
        assert_eq!(
            (rax, rcx, rdx, rsi, rdi, r8, r9, r10, r11, xmm0.to_bits()),
            (0xA0, 0xC0, 0xD0, 0x51, 0xD1, 8, 9, 10, 11, 1.5f64.to_bits())
        );
    }
}

/// A read-write-execute page of the test's own.
#[cfg(all(windows, target_arch = "x86_64"))]
fn test_page() -> usize {
    alloc_near(search_entry as *const () as usize).expect("a page")
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn test_page() -> usize {
    // SAFETY: a fresh anonymous mapping of ours.
    let page = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    assert_ne!(page, libc::MAP_FAILED);
    page as usize
}

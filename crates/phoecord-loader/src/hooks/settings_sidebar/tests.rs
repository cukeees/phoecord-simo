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

fn extend(list: &mut List, selected: Option<PhoeCordPage>) -> Result<(), SidebarError> {
    // SAFETY: the list is a stand-in one, extended once.
    unsafe {
        sidebar().extend(
            &ProcessMemory,
            list.address(),
            &labels(),
            &PhoeCordPage::ALL,
            selected,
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
fn a_divider_a_heading_and_eight_rows_follow_the_clients_items() {
    let mut list = list();
    stand_in::take();
    assert_eq!(extend(&mut list, None), Ok(()));
    let kinds: Vec<u32> = list.items().iter().map(|i| i.kind()).collect();
    assert_eq!(kinds, [2, 0, 0, 7, 0, 7, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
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
            "phoecord-sidebar-quests"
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
            "QuestMaster"
        ]
    );
    // Developer's and appearance's icons are there to borrow; for the others the first row's.
    let icons: Vec<u16> = built.rows.iter().map(|r| r.icon).collect();
    assert_eq!(icons, [116, 100, 111, 100, 116, 100, 100, 111]);
    assert!(built.rows.iter().all(|r| !r.selected && r.flag == 0));
    // Each row's click is a counted copy of the first client row's, sent to the carrier page.
    assert_eq!((built.context_clones, built.weak_clones), (8, 8));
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
    assert_eq!(tables.len(), 11);
    assert!(tables.iter().all(|t| *t != client));
    // The three client rows share one; PhoeCord's eight each have their own.
    assert!(tables[..3].iter().all(|t| *t == tables[0]));
    let mut own = tables[2..].to_vec();
    own.sort_unstable();
    own.dedup();
    assert_eq!(own.len(), 9);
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
        [false, false, true, false, false, false, false, false]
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
    assert_eq!(stand_in::take().rows.len(), 8);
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
    for (index, page) in PhoeCordPage::ALL.into_iter().enumerate() {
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
                &PhoeCordPage::ALL,
                None,
            )
        };
        assert_eq!(result, Err(SidebarError::NotAList), "{header:?}");
    }
    // SAFETY: an address nothing is at.
    let result =
        unsafe { sidebar().extend(&ProcessMemory, 0x10, &labels(), &PhoeCordPage::ALL, None) };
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
        for key in keys.into_iter().chain(["phoenix-sidebar-heading"]) {
            assert!(tr.try_t(key).is_some(), "{lang} lacks {key}");
        }
    }
}

#[test]
fn labels_follow_the_pages_order() {
    let made = Labels::new(&|key| format!("<{key}>")).unwrap();
    assert_eq!(made.heading, "<phoenix-sidebar-heading>");
    for page in PhoeCordPage::ALL {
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
                &PhoeCordPage::ALL,
                None,
            )
        };
        assert_eq!(added, Ok(()));
        let items = list.items();
        let kinds: Vec<u32> = items.iter().map(|i| i.kind()).collect();
        assert_eq!(
            kinds,
            [2, 0, 0, 7, 0, 7, 2, 0, 0, 0, 0, 0, 0, 0, 0],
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

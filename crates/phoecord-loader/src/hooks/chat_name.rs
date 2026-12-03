//! ShowMeYourName in chat (task 2.3.13), on the view-render wrap of 2.3.10: after `RowView`'s
//! render, the author's name in the row's header is rewritten as the plugin says
//! ([`crate::ui::name::chat_name`]), e.g. `bob (Bobby)`.
//!
//! From the live probe runs on 0.1.0.2208 (`phoecord-recon` issue #8, `probes/2.3.13-names/`,
//! Nanda, 2026-12-03):
//!
//! * the author's id is at `RowView` [`AUTHOR_CHAIN`] (`+0x120 -> +0x18 -> +0x130`) in every row
//!   that draws a name header (10 of 10). It is not there in a row that continues the same
//!   author's messages, which has no name to rewrite: such a row is left alone;
//! * the name is a `SharedString` at [`NAME_AT`] in a leaf element of the row's output, found
//!   inline (`1..=23` bytes) in every run.
//!
//! The leaf is found by what it holds, not by its type: the first element in the output
//! (pre-order, bounded) with one of the author's names at [`NAME_AT`]. The path to it is kept
//! ([`MAX_PATHS`] paths), so a redraw follows it with a few reads instead of a walk.
//!
//! The rewrite puts a `&'static str` `SharedString` in place (tag `0x18`, pointer, length), from
//! [`intern`]. It is done only over an inline or `&'static str` one: neither owns anything, so
//! nothing is leaked or freed twice. **Open (2.5.1, the v4 probe's `leaf-shape`):** whether
//! anything else in the leaf depends on the name's length (text runs, a cached layout); a
//! different length would then be drawn wrongly.

use crate::hooks::abi::Memory;
use crate::hooks::element::intern;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::ui::name::{On, chat_name};
use phoecord_plugins::names::Names;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// `RowView` → … → the author's user id (`u64`), live on 0.1.0.2208.
pub const AUTHOR_CHAIN: [usize; 3] = [0x120, 0x18, 0x130];
/// Where the name's `SharedString` is in its element's data.
pub const NAME_AT: usize = 0x10;
/// The walk's bounds: elements, depth, and how much of each element is looked through.
const MAX_NODES: usize = 400;
const MAX_DEPTH: usize = 16;
const SCAN: usize = 0x400;
/// The paths to a name kept (a plain row, a row under a reply, …).
pub const MAX_PATHS: usize = 8;
/// How long what the model said about a name is kept.
const KEEP: Duration = Duration::from_secs(5);
/// A `SharedString`'s tag byte for a `&'static str`.
const STATIC: u8 = 0x18;

/// The client's image, to tell a vtable from any other pointer.
#[derive(Clone, Copy, Debug)]
pub struct Image {
    pub base: usize,
    pub len: usize,
}

impl Image {
    fn contains(&self, p: usize) -> bool {
        p >= self.base && p < self.base + self.len
    }
}

/// One step from an element to a child: an element inline in its data, the `i`th of a `Vec` of
/// elements (its pointer at `+o`, its length at `+len`), or one a pointer at `+o` points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Inline(usize),
    Item { ptr: usize, len: usize, i: usize },
    Pointer(usize),
}

/// The author of the row at `view`; `None` when the chain breaks (a row without a header).
pub fn author(mem: &impl Memory, view: usize) -> Option<u64> {
    let mut at = view;
    for (i, off) in AUTHOR_CHAIN.iter().enumerate() {
        let w = mem.word(at.checked_add(*off)?)?;
        if i + 1 == AUTHOR_CHAIN.len() {
            return Some(w as u64);
        }
        if !pointer(w) {
            return None;
        }
        at = w;
    }
    None
}

fn pointer(p: usize) -> bool {
    (0x10000..0x8000_0000_0000).contains(&p)
}

/// The data of the `AnyElement` at `addr` (arena, data, vtable in the image, 0), with its size.
fn element_at(mem: &impl Memory, image: Image, addr: usize) -> Option<(usize, usize)> {
    let data = mem.word(addr + 8)?;
    let vtable = mem.word(addr + 16)?;
    if mem.word(addr + 24)? != 0 || !pointer(data) || !image.contains(vtable) {
        return None;
    }
    let size = mem.word(vtable + 8)?;
    let align = mem.word(vtable + 16)?;
    if !(1..=0x4000).contains(&size) || !align.is_power_of_two() || align > 64 {
        return None;
    }
    Some((data, size))
}

/// The text of the `SharedString` at `at`, inline or `&'static str` only (the forms the rewrite
/// may replace), with its form.
fn name_at(mem: &impl Memory, at: usize) -> Option<String> {
    let mut b = [0u8; 24];
    if !mem.read(at, &mut b) {
        return None;
    }
    let bytes = match b[0] {
        STATIC => {
            let ptr = u64::from_le_bytes(b[8..16].try_into().unwrap()) as usize;
            let len = u64::from_le_bytes(b[16..24].try_into().unwrap()) as usize;
            if !pointer(ptr) || len == 0 || len > 256 {
                return None;
            }
            let mut v = vec![0u8; len];
            mem.read(ptr, &mut v).then_some(v)?
        }
        n @ 1..=23 => b[1..1 + n as usize].to_vec(),
        _ => return None,
    };
    String::from_utf8(bytes).ok()
}

/// The child one step from the element with `data`.
fn step(mem: &impl Memory, image: Image, data: usize, s: Step) -> Option<(usize, usize)> {
    match s {
        Step::Inline(o) => element_at(mem, image, data + o),
        Step::Item { ptr, len, i } => {
            let p = mem.word(data + ptr)?;
            if i >= mem.word(data + len)? || !pointer(p) {
                return None;
            }
            element_at(mem, image, p + 32 * i)
        }
        Step::Pointer(o) => element_at(mem, image, mem.word(data + o).filter(|&p| pointer(p))?),
    }
}

/// The element `path` leads to from the root at `out`.
fn follow(mem: &impl Memory, image: Image, out: usize, path: &[Step]) -> Option<usize> {
    let (mut data, _) = element_at(mem, image, out)?;
    for &s in path {
        data = step(mem, image, data, s)?.0;
    }
    Some(data)
}

/// The first element under `out` (pre-order, bounded) whose name at [`NAME_AT`] `wanted` takes,
/// with the path to it and that name.
fn search(
    mem: &impl Memory,
    image: Image,
    out: usize,
    wanted: &dyn Fn(&str) -> bool,
) -> Option<(Vec<Step>, usize, String)> {
    let root = element_at(mem, image, out)?;
    let mut seen = 0;
    let mut path = Vec::new();
    visit(mem, image, root, &mut path, &mut seen, wanted)
}

fn visit(
    mem: &impl Memory,
    image: Image,
    (data, size): (usize, usize),
    path: &mut Vec<Step>,
    seen: &mut usize,
    wanted: &dyn Fn(&str) -> bool,
) -> Option<(Vec<Step>, usize, String)> {
    *seen += 1;
    if *seen > MAX_NODES || path.len() > MAX_DEPTH {
        return None;
    }
    if size >= NAME_AT + 24
        && let Some(name) = name_at(mem, data + NAME_AT)
        && wanted(&name)
    {
        return Some((path.clone(), data, name));
    }
    let size = size.min(SCAN);
    let mut o = 0;
    while o + 8 <= size {
        let mut tries = vec![Step::Inline(o), Step::Pointer(o)];
        // A `Vec` as (cap, ptr, len) or (ptr, cap, len): its items.
        for (ptr, len) in [(o + 8, o + 16), (o, o + 16)] {
            if let Some(n) = mem.word(data + len)
                && (1..=64).contains(&n)
            {
                tries.extend((0..n).map(|i| Step::Item { ptr, len, i }));
            }
        }
        for s in tries {
            if let Some(child) = step(mem, image, data, s)
                && child.0 != data
            {
                path.push(s);
                let hit = visit(mem, image, child, path, seen, wanted);
                path.pop();
                if hit.is_some() {
                    return hit;
                }
            }
        }
        o += 8;
    }
    None
}

/// Puts `text` as a `&'static str` `SharedString` at `at`.
///
/// # Safety
/// `at` must be a writable `SharedString` that owns nothing (inline or `&'static str`).
unsafe fn put_static(at: usize, text: &'static str) {
    let words = [STATIC as u64, text.as_ptr() as u64, text.len() as u64];
    // SAFETY: the caller's contract; three aligned words of the string.
    unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), at as *mut u64, 3) };
}

/// What was worked out about one author, kept for [`KEEP`].
#[derive(Default)]
struct Kept {
    at: Option<Instant>,
    /// The author's names.
    names: HashMap<u64, Vec<String>>,
    /// The line drawn for (author, name shown); `None` to leave it.
    lines: HashMap<(u64, String), Option<&'static str>>,
}

/// The hook on [`crate::found::View::MessageRow`].
pub struct ChatNameHook<M> {
    memory: M,
    image: Image,
    names: Arc<Names>,
    on: On,
    paths: Mutex<Vec<Vec<Step>>>,
    kept: Mutex<Kept>,
}

impl<M: Memory + Send + Sync + 'static> ChatNameHook<M> {
    /// # Safety
    /// `memory` must read this process, and the client must draw with the element layout above
    /// (0.1.0.2208): the hook writes the name it finds.
    pub unsafe fn new(memory: M, image: Image, names: Arc<Names>, on: On) -> Self {
        ChatNameHook {
            memory,
            image,
            names,
            on,
            paths: Mutex::new(Vec::new()),
            kept: Mutex::new(Kept::default()),
        }
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        let mut k = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if k.at.is_none_or(|at| at.elapsed() > KEEP) {
            *k = Kept {
                at: Some(Instant::now()),
                ..Kept::default()
            };
        }
        k
    }

    /// The author's names, and the lines already drawn for them (a leaf the client kept from the
    /// last frame holds one).
    fn wanted(&self, author: u64) -> Vec<String> {
        let mut k = self.kept();
        let mut names = k
            .names
            .entry(author)
            .or_insert_with(|| self.names.names_of(author))
            .clone();
        names.extend(
            k.lines
                .iter()
                .filter(|((a, _), _)| *a == author)
                .filter_map(|(_, line)| line.map(str::to_string)),
        );
        names
    }

    fn line(&self, author: u64, shown: &str) -> Option<&'static str> {
        let mut k = self.kept();
        if let Some(line) = k.lines.get(&(author, shown.to_string())) {
            return *line;
        }
        let line = chat_name(&self.names, self.on, author, shown).and_then(|l| intern(&l));
        k.lines.insert((author, shown.to_string()), line);
        line
    }

    /// The leaf holding one of `wanted` under `out`: by a kept path first, else by a walk.
    fn find(&self, out: usize, wanted: &[String]) -> Option<(usize, String)> {
        let takes = |n: &str| wanted.iter().any(|w| w == n);
        let paths = self
            .paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for path in &paths {
            if let Some(data) = follow(&self.memory, self.image, out, path)
                && let Some(name) = name_at(&self.memory, data + NAME_AT)
                && takes(&name)
            {
                return Some((data, name));
            }
        }
        let (path, data, name) = search(&self.memory, self.image, out, &takes)?;
        let mut paths = self.paths.lock().unwrap_or_else(PoisonError::into_inner);
        if paths.len() < MAX_PATHS && !paths.contains(&path) {
            paths.push(path);
        }
        Some((data, name))
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for ChatNameHook<M> {
    fn after(&self, call: &RenderCall) {
        let Some(author) = author(&self.memory, call.state) else {
            return;
        };
        let wanted = self.wanted(author);
        if wanted.is_empty() {
            return;
        }
        let Some((data, shown)) = self.find(call.out, &wanted) else {
            return;
        };
        let Some(line) = self.line(author, &shown) else {
            return;
        };
        if line != shown {
            // SAFETY: `name_at` read an inline or `&'static str` `SharedString` there, which owns
            // nothing; the element is the client's, written on its UI thread during its render.
            unsafe { put_static(data + NAME_AT, line) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::Val;

    /// Reads this process directly, inside the test's own buffers only (the walk tries words
    /// that are not pointers).
    struct Direct(Vec<(usize, usize)>);
    impl Memory for Direct {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let inside = self
                .0
                .iter()
                .any(|&(at, len)| addr >= at && addr + buf.len() <= at + len);
            if inside {
                // SAFETY: inside one of the test's live buffers.
                unsafe {
                    std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
                };
            }
            inside
        }
    }

    const BOB: u64 = 200_000_000_000_000_002;
    const G: u64 = 100_000_000_000_000_001;

    fn names() -> Arc<Names> {
        let names = Names::default();
        let json = format!(
            r#"{{"id":"{G}","owner_id":"1","roles":[],
               "members":[{{"user":{{"id":"{BOB}","username":"bob"}},"nick":"Bobby","roles":[]}}]}}"#
        );
        names.observe(
            "GUILD_CREATE",
            &Val::from_json(serde_json::from_str(&json).unwrap()),
        );
        Arc::new(names)
    }

    /// A row: the view's author chain, and an output element whose data holds a `Vec` of two
    /// children: a text with something else, then the name leaf with "Bobby" inline at `+0x10`.
    struct Row {
        image: Vec<u64>,
        view: Vec<u64>,
        hop1: Vec<u64>,
        hop2: Vec<u64>,
        out: [u64; 4],
        root: Vec<u64>,
        items: Vec<u64>,
        other: Vec<u64>,
        leaf: Vec<u64>,
    }

    fn inline(text: &str) -> [u64; 3] {
        let mut b = [0u8; 24];
        b[0] = text.len() as u8;
        b[1..1 + text.len()].copy_from_slice(text.as_bytes());
        [0, 1, 2].map(|i| u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap()))
    }

    fn row(author: u64) -> Box<Row> {
        let mut r = Box::new(Row {
            image: vec![0; 16],
            view: vec![0; 0x140 / 8],
            hop1: vec![0; 8],
            hop2: vec![0; 0x140 / 8],
            out: [0; 4],
            root: vec![0; 8],
            items: vec![0; 8],
            other: vec![0; 8],
            leaf: vec![0; 8],
        });
        // Two "vtables" in the image: size 0x40, align 8.
        r.image[1] = 0x40;
        r.image[2] = 8;
        r.image[9] = 0x40;
        r.image[10] = 8;
        let vt = r.image.as_ptr() as u64;
        r.view[0x120 / 8] = r.hop1.as_ptr() as u64;
        r.hop1[0x18 / 8] = r.hop2.as_ptr() as u64;
        r.hop2[0x130 / 8] = author;
        r.out = [0xa, r.root.as_ptr() as u64, vt, 0];
        // root: a Vec (cap, ptr, len) at +0x18.
        r.root[3] = 2;
        r.root[4] = r.items.as_ptr() as u64;
        r.root[5] = 2;
        r.items[..4].copy_from_slice(&[0xa, r.other.as_ptr() as u64, vt + 64, 0]);
        r.items[4..].copy_from_slice(&[0xa, r.leaf.as_ptr() as u64, vt + 64, 0]);
        r.other[2..5].copy_from_slice(&inline("hello"));
        r.leaf[2..5].copy_from_slice(&inline("Bobby"));
        r
    }

    impl Row {
        fn mem(&self) -> Direct {
            let span = |v: &Vec<u64>| (v.as_ptr() as usize, v.len() * 8);
            Direct(vec![
                span(&self.image),
                span(&self.view),
                span(&self.hop1),
                span(&self.hop2),
                (self.out.as_ptr() as usize, 32),
                span(&self.root),
                span(&self.items),
                span(&self.other),
                span(&self.leaf),
            ])
        }
    }

    /// The leaf's name as the hook left it: inline, or the interned `&'static str` it put there.
    fn leaf_name(r: &Row) -> String {
        let at = r.leaf.as_ptr() as usize + NAME_AT;
        if r.leaf[NAME_AT / 8] as u8 == STATIC {
            let (ptr, len) = (r.leaf[NAME_AT / 8 + 1], r.leaf[NAME_AT / 8 + 2]);
            // SAFETY: the hook put an interned `&'static str` there.
            let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
            return String::from_utf8(bytes.to_vec()).unwrap();
        }
        name_at(&r.mem(), at).unwrap()
    }

    fn hook(r: &Row) -> ChatNameHook<Direct> {
        let image = Image {
            base: r.image.as_ptr() as usize,
            len: r.image.len() * 8,
        };
        let on = On {
            show_me_your_name: true,
            ..On::default()
        };
        // SAFETY: `Direct` reads this process; the tree is the test's own.
        unsafe { ChatNameHook::new(r.mem(), image, names(), on) }
    }

    fn render(h: &ChatNameHook<Direct>, r: &Row) {
        h.after(&RenderCall {
            view: crate::found::View::MessageRow,
            out: r.out.as_ptr() as usize,
            state: r.view.as_ptr() as usize,
            window: 0,
            cx: 0,
        });
    }

    #[test]
    fn the_authors_name_is_rewritten_and_the_path_kept() {
        let r = row(BOB);
        let h = hook(&r);
        render(&h, &r);
        assert_eq!(leaf_name(&r).as_str(), "bob (Bobby)");
        assert_eq!(
            name_at(&r.mem(), r.other.as_ptr() as usize + NAME_AT).as_deref(),
            Some("hello")
        );
        assert_eq!(h.paths.lock().unwrap().len(), 1);
        // Drawn again (the leaf kept from the last frame): still the same, no new path.
        render(&h, &r);
        assert_eq!(leaf_name(&r).as_str(), "bob (Bobby)");
        assert_eq!(h.paths.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_row_without_a_known_author_is_left_alone() {
        for author in [0, 200_000_000_000_000_099] {
            let r = row(author);
            let h = hook(&r);
            render(&h, &r);
            assert_eq!(leaf_name(&r).as_str(), "Bobby");
        }
        // A broken chain (a row that continues the same author's messages).
        let mut r = row(BOB);
        r.view[0x120 / 8] = 7;
        let h = hook(&r);
        render(&h, &r);
        assert_eq!(leaf_name(&r).as_str(), "Bobby");
    }

    #[test]
    fn an_arc_string_is_not_replaced() {
        let r = row(BOB);
        let mut b = [0u8; 8];
        b[0] = 0x19;
        let leaf = r.leaf.as_ptr() as *mut u64;
        // SAFETY: the test's own buffer.
        unsafe { *leaf.add(2) = u64::from_le_bytes(b) };
        let h = hook(&r);
        render(&h, &r);
        assert_eq!(r.leaf[2] as u8, 0x19);
    }
}

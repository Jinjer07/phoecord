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
//! nothing is leaked or freed twice. The v4 probe's `leaf-shape` found the leaf (`vt+0x14999a00`,
//! size `0x30`) holds only the name and a heap pointer, no text runs, so a name of another length
//! is safe there.
//!
//! **Log (the v4 feature run rewrote nothing):** each row ends in one [`Outcome`]. The first
//! [`LOG_EACH`] of each kind go to the log with how far the hook got (no client text: counts,
//! lengths, the path's steps), and a tally every [`TALLY_EVERY`] rows.
//!
//! **Open (the v4 feature run, recon #8):** the leaf was rewritten (`rewritten … new-len=15`) and
//! the screen kept the old name, so what is painted is most likely another copy of it. The
//! header holds more (its sibling `vt+0x178b6a90` at `+0x320`..`+0x340`, and below it).
//! [`Target`] (`PHOECORD_NAMES_TARGET`) rewrites every copy in the header, or those of one
//! element, and logs which, to find the painted one.

use crate::hooks::abi::Memory;
use crate::hooks::element::intern;
use crate::hooks::guard::LogFn;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::ui::name::{On, chat_name};
use phoecord_plugins::names::Names;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// `RowView` → … → the author's user id (`u64`), live on 0.1.0.2208.
pub const AUTHOR_CHAIN: [usize; 3] = [0x120, 0x18, 0x130];
/// Where the name's `SharedString` is in its element's data.
pub const NAME_AT: usize = 0x10;
/// The walk's bounds: distinct elements, depth, and how much of each element is looked through.
const MAX_NODES: usize = 1500;
const MAX_DEPTH: usize = 16;
const SCAN: usize = 0x400;
/// The paths to a name kept (a plain row, a row under a reply, …).
pub const MAX_PATHS: usize = 8;
/// How long what the model said about a name is kept.
const KEEP: Duration = Duration::from_secs(5);
/// A `SharedString`'s tag byte for a `&'static str`.
const STATIC: u8 = 0x18;
/// A `SharedString`'s tag byte for an `Arc<str>` (bytes at the pointer `+0x10`).
const ARC: u8 = 0x19;
/// How many rows of each [`Outcome`] are logged one by one.
pub const LOG_EACH: usize = 3;
/// A tally of the outcomes every so many rows, up to [`MAX_TALLIES`] times.
pub const TALLY_EVERY: usize = 500;
const MAX_TALLIES: usize = 20;

/// How one row ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The author chain broke: a row without a name header.
    NoAuthor,
    /// The model has no name for the author.
    UnknownAuthor,
    /// None of the author's names was found in the row's output.
    NotFound,
    /// Found, but the line is the name already shown.
    Same,
    /// Found, but the string owns its bytes (`Arc`), so it is left.
    NotRewritable,
    /// Rewritten.
    Rewritten,
    /// The leaf already holds the line drawn for it last frame.
    AlreadyRewritten,
}

impl Outcome {
    const ALL: [Outcome; 7] = [
        Outcome::NoAuthor,
        Outcome::UnknownAuthor,
        Outcome::NotFound,
        Outcome::Same,
        Outcome::NotRewritable,
        Outcome::Rewritten,
        Outcome::AlreadyRewritten,
    ];

    fn key(self) -> &'static str {
        match self {
            Outcome::NoAuthor => "no-author",
            Outcome::UnknownAuthor => "author-unknown",
            Outcome::NotFound => "not-found",
            Outcome::Same => "nothing-to-change",
            Outcome::NotRewritable => "not-rewritable",
            Outcome::Rewritten => "rewritten",
            Outcome::AlreadyRewritten => "already-rewritten",
        }
    }

    fn index(self) -> usize {
        Outcome::ALL.iter().position(|o| *o == self).unwrap_or(0)
    }
}

/// The counts behind the log lines.
#[derive(Default)]
struct Tally {
    rows: usize,
    each: [usize; 7],
    tallies: usize,
}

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

/// An element: its data, its size and its vtable.
type Node = (usize, usize, usize);

/// The data of the `AnyElement` at `addr` (arena, data, vtable in the image, 0), with its size
/// and vtable.
fn element_at(mem: &impl Memory, image: Image, addr: usize) -> Option<Node> {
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
    Some((data, size, vtable))
}

/// The text of the `SharedString` at `at`, and whether the rewrite may replace it: an inline or
/// `&'static str` one may, an `Arc<str>` one (read only to say why it was left) may not.
fn name_at(mem: &impl Memory, at: usize) -> Option<(String, bool)> {
    let mut b = [0u8; 24];
    if !mem.read(at, &mut b) {
        return None;
    }
    let word = |i: usize| u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap()) as usize;
    let far = |ptr: usize, len: usize| {
        if !pointer(ptr) || len == 0 || len > 256 {
            return None;
        }
        let mut v = vec![0u8; len];
        mem.read(ptr, &mut v).then_some(v)
    };
    let (bytes, rewritable) = match b[0] {
        STATIC => (far(word(1), word(2))?, true),
        ARC => (far(word(1).checked_add(0x10)?, word(2))?, false),
        n @ 1..=23 => (b[1..1 + n as usize].to_vec(), true),
        _ => return None,
    };
    Some((String::from_utf8(bytes).ok()?, rewritable))
}

/// The child one step from the element with `data`.
fn step(mem: &impl Memory, image: Image, data: usize, s: Step) -> Option<Node> {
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
fn follow(mem: &impl Memory, image: Image, out: usize, path: &[Step]) -> Option<Node> {
    let mut node = element_at(mem, image, out)?;
    for &s in path {
        node = step(mem, image, node.0, s)?;
    }
    Some(node)
}

/// The children of the element with `data` and `size`: inline, through a pointer, or a `Vec`'s
/// items, each with the step to it.
fn children(mem: &impl Memory, image: Image, data: usize, size: usize) -> Vec<(Step, Node)> {
    let size = size.min(SCAN);
    let mut found = Vec::new();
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
        found.extend(
            tries
                .into_iter()
                .filter_map(|s| step(mem, image, data, s).map(|n| (s, n))),
        );
        o += 8;
    }
    found
}

/// A leaf found: the path to it, its data, the name it holds and whether it may be rewritten.
type Found = (Vec<Step>, usize, String, bool);

/// How far a walk went: the root was an element, and how many distinct elements it looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Walked {
    root: bool,
    nodes: usize,
}

/// The first element under `out` (pre-order, each element once, bounded) whose name at
/// [`NAME_AT`] `wanted` takes, with the path to it and that name.
fn search(
    mem: &impl Memory,
    image: Image,
    out: usize,
    wanted: &dyn Fn(&str) -> bool,
) -> (Option<Found>, Walked) {
    let Some(root) = element_at(mem, image, out) else {
        return (None, Walked::default());
    };
    let mut seen = HashSet::new();
    let mut path = Vec::new();
    let hit = visit(mem, image, root, &mut path, &mut seen, wanted);
    let walked = Walked {
        root: true,
        nodes: seen.len(),
    };
    (hit, walked)
}

fn visit(
    mem: &impl Memory,
    image: Image,
    (data, size, _): Node,
    path: &mut Vec<Step>,
    seen: &mut HashSet<usize>,
    wanted: &dyn Fn(&str) -> bool,
) -> Option<Found> {
    if seen.len() >= MAX_NODES || path.len() > MAX_DEPTH || !seen.insert(data) {
        return None;
    }
    if size >= NAME_AT + 24
        && let Some((name, rewritable)) = name_at(mem, data + NAME_AT)
        && wanted(&name)
    {
        return Some((path.clone(), data, name, rewritable));
    }
    for (s, child) in children(mem, image, data, size) {
        if seen.contains(&child.0) {
            continue;
        }
        path.push(s);
        let hit = visit(mem, image, child, path, seen, wanted);
        path.pop();
        if hit.is_some() {
            return hit;
        }
    }
    None
}

/// Which copies of the shown name the hook rewrites, from `PHOECORD_NAMES_TARGET`: an experiment
/// switch for the v4 feature run (recon #8), where the leaf at [`NAME_AT`] was rewritten and the
/// screen kept the old name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    /// The leaf only (unset).
    #[default]
    Leaf,
    /// Every copy in the header (`all`).
    All,
    /// The copies in elements with this vtable RVA (`0x178b6a90`).
    Only(usize),
}

impl Target {
    pub fn parse(value: Option<&str>) -> Target {
        match value.map(str::trim) {
            None | Some("") => Target::Leaf,
            Some("all") => Target::All,
            Some(v) => usize::from_str_radix(v.trim_start_matches("0x"), 16)
                .map(Target::Only)
                .unwrap_or_default(),
        }
    }

    fn takes(self, rva: usize) -> bool {
        match self {
            Target::Leaf => false,
            Target::All => true,
            Target::Only(r) => r == rva,
        }
    }
}

/// How far above the leaf the copies are looked for: the header (`vt+0x1643aa80`, which holds
/// both the leaf's parent and its sibling `vt+0x178b6a90`, the one with more copies).
const HEADER_UP: usize = 3;
/// The bounds of that look: elements, and bytes of each element read.
const COPY_NODES: usize = 300;
const COPY_SCAN: usize = 0x1000;
/// How many rows log their copies one by one.
const LOG_COPIES: usize = 5;

/// A copy of the shown name: its element's vtable RVA, its offset there, its address, and whether
/// it may be rewritten (inline or `&'static str`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NameCopy {
    rva: usize,
    off: usize,
    at: usize,
    rewritable: bool,
}

/// Every `SharedString` equal to `shown` in the elements under `top` (each element read once,
/// whole, and each address once).
fn copies(mem: &impl Memory, image: Image, top: Node, shown: &str) -> (Vec<NameCopy>, usize) {
    let mut seen = HashSet::new();
    let mut at = HashSet::new();
    let mut found = Vec::new();
    let mut stack = vec![top];
    while let Some((data, size, vtable)) = stack.pop() {
        if seen.len() >= COPY_NODES || !seen.insert(data) {
            continue;
        }
        let mut buf = vec![0u8; size.min(COPY_SCAN)];
        if mem.read(data, &mut buf) {
            let mut off = 0;
            while off + 24 <= buf.len() {
                if let Some(rewritable) = copy_at(mem, &buf[off..off + 24], shown)
                    && at.insert(data + off)
                {
                    found.push(NameCopy {
                        rva: vtable - image.base,
                        off,
                        at: data + off,
                        rewritable,
                    });
                }
                off += 8;
            }
        }
        stack.extend(
            children(mem, image, data, size)
                .into_iter()
                .map(|(_, n)| n)
                .filter(|n| !seen.contains(&n.0)),
        );
    }
    (found, seen.len())
}

/// Whether the 24 bytes `b` are a `SharedString` holding `shown`, and if so whether it may be
/// rewritten.
fn copy_at(mem: &impl Memory, b: &[u8], shown: &str) -> Option<bool> {
    let word = |i: usize| u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap()) as usize;
    let n = shown.len();
    match b[0] {
        t @ 1..=23 if t as usize == n => (&b[1..1 + n] == shown.as_bytes()).then_some(true),
        STATIC | ARC if word(2) == n && pointer(word(1)) => {
            let ptr = if b[0] == ARC { word(1) + 0x10 } else { word(1) };
            let mut v = vec![0u8; n];
            (mem.read(ptr, &mut v) && v == shown.as_bytes()).then_some(b[0] == STATIC)
        }
        _ => None,
    }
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
    log: Option<LogFn>,
    tally: Mutex<Tally>,
    target: Target,
    copies_logged: Mutex<usize>,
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
            log: None,
            tally: Mutex::new(Tally::default()),
            target: Target::Leaf,
            copies_logged: Mutex::new(0),
        }
    }

    /// Which copies of the shown name are rewritten ([`Target`]).
    pub fn with_target(mut self, target: Target) -> Self {
        self.target = target;
        self
    }

    /// Rewrites the copies [`Target`] takes in the header above the leaf at `path`; logs the
    /// first rows' copies. Returns how many were rewritten.
    fn rewrite_copies(&self, out: usize, path: &[Step], shown: &str, line: &'static str) -> usize {
        let top = path.len().saturating_sub(HEADER_UP);
        let Some(top) = follow(&self.memory, self.image, out, &path[..top]) else {
            return 0;
        };
        let (found, elements) = copies(&self.memory, self.image, top, shown);
        let mut done = Vec::new();
        for c in &found {
            if c.rewritable && self.target.takes(c.rva) {
                // SAFETY: `copy_at` read an inline or `&'static str` `SharedString` there, which
                // owns nothing; the element is the client's, written on its UI thread during its
                // render.
                unsafe { put_static(c.at, line) };
                done.push(*c);
            }
        }
        if let Some(log) = &self.log {
            let mut n = self
                .copies_logged
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if *n < LOG_COPIES {
                *n += 1;
                let list = |keep: &dyn Fn(&NameCopy) -> bool| {
                    found
                        .iter()
                        .filter(|c| keep(c))
                        .map(|c| format!("vt+{:#x}+{:#x}", c.rva, c.off))
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                log(&format!(
                    "names: chat copies #{n}: target={:?} elements={elements} rewritten=[{}] left=[{}] arc=[{}]",
                    self.target,
                    list(&|c| done.contains(c)),
                    list(&|c| c.rewritable && !done.contains(c)),
                    list(&|c| !c.rewritable),
                ));
            }
        }
        done.len()
    }

    /// Logs each row's [`Outcome`] (the first few of each kind, and a tally) to `log`.
    pub fn with_log(mut self, log: LogFn) -> Self {
        self.log = Some(log);
        self
    }

    /// Counts `outcome`, and logs it with `detail` while that kind is new.
    fn note(&self, outcome: Outcome, detail: impl FnOnce() -> String) {
        let Some(log) = &self.log else {
            return;
        };
        let mut t = self.tally.lock().unwrap_or_else(PoisonError::into_inner);
        t.rows += 1;
        t.each[outcome.index()] += 1;
        let n = t.each[outcome.index()];
        if n <= LOG_EACH {
            log(&format!(
                "names: chat row {} #{n}: {}",
                outcome.key(),
                detail()
            ));
        }
        if t.rows.is_multiple_of(TALLY_EVERY) && t.tallies < MAX_TALLIES {
            t.tallies += 1;
            let each = Outcome::ALL
                .iter()
                .map(|o| format!("{}={}", o.key(), t.each[o.index()]))
                .collect::<Vec<_>>()
                .join(" ");
            log(&format!("names: chat rows={} {each}", t.rows));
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

    /// Whether `shown` is a line this hook drew for `author`.
    fn drawn(&self, author: u64, shown: &str) -> bool {
        self.kept()
            .lines
            .iter()
            .any(|((a, _), line)| *a == author && *line == Some(shown))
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

    /// The leaf holding one of `wanted` under `out`: by a kept path first, else by a walk (how
    /// far it went is returned for the log).
    fn find(&self, out: usize, wanted: &[String]) -> Result<Found, (Walked, usize)> {
        let takes = |n: &str| wanted.iter().any(|w| w == n);
        let paths = self
            .paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for path in &paths {
            if let Some((data, _, _)) = follow(&self.memory, self.image, out, path)
                && let Some((name, rewritable)) = name_at(&self.memory, data + NAME_AT)
                && takes(&name)
            {
                return Ok((path.clone(), data, name, rewritable));
            }
        }
        let (hit, walked) = search(&self.memory, self.image, out, &takes);
        let found = hit.ok_or((walked, paths.len()))?;
        let mut paths = self.paths.lock().unwrap_or_else(PoisonError::into_inner);
        if paths.len() < MAX_PATHS && !paths.contains(&found.0) {
            paths.push(found.0.clone());
        }
        Ok(found)
    }
}

/// A path's steps for the log: `@0x40` inline, `*0x58` through a pointer, `[0x18]2` a `Vec`'s item.
fn steps(path: &[Step]) -> String {
    path.iter()
        .map(|s| match *s {
            Step::Inline(o) => format!("@{o:#x}"),
            Step::Pointer(o) => format!("*{o:#x}"),
            Step::Item { ptr, i, .. } => format!("[{ptr:#x}]{i}"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl<M: Memory + Send + Sync + 'static> ViewHook for ChatNameHook<M> {
    fn after(&self, call: &RenderCall) {
        let Some(author) = author(&self.memory, call.state) else {
            self.note(Outcome::NoAuthor, String::new);
            return;
        };
        let wanted = self.wanted(author);
        if wanted.is_empty() {
            self.note(Outcome::UnknownAuthor, || format!("author={author}"));
            return;
        }
        let (path, data, shown, rewritable) = match self.find(call.out, &wanted) {
            Ok(found) => found,
            Err((walked, kept)) => {
                self.note(Outcome::NotFound, || {
                    format!(
                        "author={author} names={} root-is-element={} nodes={} limit={MAX_NODES} kept-paths={kept}",
                        wanted.len(),
                        walked.root,
                        walked.nodes
                    )
                });
                return;
            }
        };
        let which = wanted.iter().position(|w| *w == shown).unwrap_or(0);
        let detail = |extra: String| {
            format!(
                "author={author} name#{which}-of-{} len={} path=[{}]{extra}",
                wanted.len(),
                shown.len(),
                steps(&path)
            )
        };
        if self.drawn(author, &shown) {
            self.note(Outcome::AlreadyRewritten, || detail(String::new()));
            return;
        }
        if !rewritable {
            self.note(Outcome::NotRewritable, || detail(" form=arc".into()));
            return;
        }
        match self.line(author, &shown) {
            Some(line) if line != shown => {
                let n = if self.target == Target::Leaf {
                    // SAFETY: `name_at` read an inline or `&'static str` `SharedString` there,
                    // which owns nothing; the element is the client's, written on its UI thread
                    // during its render.
                    unsafe { put_static(data + NAME_AT, line) };
                    1
                } else {
                    self.rewrite_copies(call.out, &path, &shown, line)
                };
                self.note(Outcome::Rewritten, || {
                    detail(format!(" new-len={} copies={n}", line.len()))
                });
            }
            _ => self.note(Outcome::Same, || detail(String::new())),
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
        r.image[5] = 0x40;
        r.image[6] = 8;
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
        // The other child has its own vtable (`vt + 32`), to tell it from the leaf.
        r.items[..4].copy_from_slice(&[0xa, r.other.as_ptr() as u64, vt + 32, 0]);
        r.items[4..].copy_from_slice(&[0xa, r.leaf.as_ptr() as u64, vt + 64, 0]);
        r.other[2..5].copy_from_slice(&inline("hello"));
        r.leaf[2..5].copy_from_slice(&inline("Bobby"));
        r
    }

    impl Row {
        fn mem(&self) -> Direct {
            let span = |v: &Vec<u64>| (v.as_ptr() as usize, v.len() * 8);
            // The line the hook puts there (`intern` keeps equal strings once), so a redraw reads it.
            let line = intern("bob (Bobby)").unwrap();
            Direct(vec![
                (line.as_ptr() as usize, line.len()),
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
        name_at(&r.mem(), at).unwrap().0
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
            name_at(&r.mem(), r.other.as_ptr() as usize + NAME_AT).map(|n| n.0),
            Some("hello".to_string())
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

    fn logged(h: ChatNameHook<Direct>) -> (ChatNameHook<Direct>, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let h = h.with_log(Arc::new(move |l: &str| {
            sink.lock().unwrap().push(l.to_string())
        }));
        (h, lines)
    }

    #[test]
    fn each_row_says_how_it_ended_without_the_name() {
        let r = row(BOB);
        let (h, lines) = logged(hook(&r));
        render(&h, &r);
        render(&h, &r);
        let lines = lines.lock().unwrap().clone();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with("names: chat row rewritten #1: author="),
            "{}",
            lines[0]
        );
        assert!(
            lines[0].contains("len=5 path=[[0x20]1] new-len=11"),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].starts_with("names: chat row already-rewritten #1"),
            "{}",
            lines[1]
        );
        assert!(
            lines
                .iter()
                .all(|l| !l.contains("Bobby") && !l.contains("bob "))
        );
    }

    #[test]
    fn a_miss_says_why() {
        // No author.
        let mut r = row(BOB);
        r.view[0x120 / 8] = 7;
        let (h, lines) = logged(hook(&r));
        render(&h, &r);
        assert!(lines.lock().unwrap()[0].contains("no-author #1"));
        // Unknown author.
        let r = row(200_000_000_000_000_099);
        let (h, lines) = logged(hook(&r));
        render(&h, &r);
        assert!(lines.lock().unwrap()[0].contains("author-unknown #1"));
        // Not found: the leaf shows something else.
        let mut r = row(BOB);
        r.leaf[2..5].copy_from_slice(&inline("someone"));
        let (h, lines) = logged(hook(&r));
        render(&h, &r);
        let l = lines.lock().unwrap()[0].clone();
        assert!(
            l.contains("not-found #1") && l.contains("root-is-element=true nodes=3"),
            "{l}"
        );
        // Arc.
        let r = row(BOB);
        let leaf = r.leaf.as_ptr() as *mut u64;
        let text = Box::leak(Box::new([0u64; 3]));
        text[2] = u64::from_le_bytes(*b"Bobby\0\0\0");
        let mut tag = [0u8; 8];
        tag[0] = ARC;
        // SAFETY: the test's own buffer.
        unsafe {
            *leaf.add(2) = u64::from_le_bytes(tag);
            *leaf.add(3) = text.as_ptr() as u64;
            *leaf.add(4) = 5;
        }
        let mut mem = r.mem();
        mem.0.push((text.as_ptr() as usize, 24));
        let image = Image {
            base: r.image.as_ptr() as usize,
            len: r.image.len() * 8,
        };
        let on = On {
            show_me_your_name: true,
            ..On::default()
        };
        // SAFETY: as in `hook`.
        let (h, lines) = logged(unsafe { ChatNameHook::new(mem, image, names(), on) });
        render(&h, &r);
        let l = lines.lock().unwrap()[0].clone();
        assert!(
            l.contains("not-rewritable #1") && l.contains("form=arc"),
            "{l}"
        );
        assert_eq!(r.leaf[2] as u8, ARC);
    }

    #[test]
    fn a_tree_that_points_back_is_walked_once() {
        let mut r = row(BOB);
        r.leaf[2..5].copy_from_slice(&inline("someone"));
        // The other child holds the root again, inline at +0x20.
        let root = r.out;
        r.other[4..8].copy_from_slice(&root);
        let (h, lines) = logged(hook(&r));
        render(&h, &r);
        let l = lines.lock().unwrap()[0].clone();
        assert!(l.contains("nodes=3 "), "{l}");
    }

    #[test]
    fn the_target_switch_reads_its_values() {
        assert_eq!(Target::parse(None), Target::Leaf);
        assert_eq!(Target::parse(Some("")), Target::Leaf);
        assert_eq!(Target::parse(Some(" all ")), Target::All);
        assert_eq!(Target::parse(Some("0x178b6a90")), Target::Only(0x178b6a90));
        assert_eq!(Target::parse(Some("178b6a90")), Target::Only(0x178b6a90));
        assert_eq!(Target::parse(Some("nonsense")), Target::Leaf);
    }

    /// A row whose other child holds a second copy of the name, at `+0x28`.
    fn row_with_a_copy() -> Box<Row> {
        let mut r = row(BOB);
        r.other[5..8].copy_from_slice(&inline("Bobby"));
        r
    }

    fn other_name(r: &Row) -> String {
        let at = 5;
        if r.other[at] as u8 == STATIC {
            let (ptr, len) = (r.other[at + 1], r.other[at + 2]);
            // SAFETY: the hook put an interned `&'static str` there.
            let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
            return String::from_utf8(bytes.to_vec()).unwrap();
        }
        name_at(&r.mem(), r.other.as_ptr() as usize + 0x28)
            .unwrap()
            .0
    }

    #[test]
    fn the_target_says_which_copies_are_rewritten() {
        let other_rva = 32;
        let leaf_rva = 64;
        for (target, leaf, other) in [
            (Target::Leaf, "bob (Bobby)", "Bobby"),
            (Target::All, "bob (Bobby)", "bob (Bobby)"),
            (Target::Only(other_rva), "Bobby", "bob (Bobby)"),
            (Target::Only(leaf_rva), "bob (Bobby)", "Bobby"),
        ] {
            let r = row_with_a_copy();
            let (h, lines) = logged(hook(&r).with_target(target));
            render(&h, &r);
            assert_eq!(leaf_name(&r), leaf, "{target:?}");
            assert_eq!(other_name(&r), other, "{target:?}");
            assert_eq!(
                name_at(&r.mem(), r.other.as_ptr() as usize + NAME_AT)
                    .unwrap()
                    .0,
                "hello"
            );
            let lines = lines.lock().unwrap().clone();
            if target != Target::Leaf {
                let copies = lines.iter().find(|l| l.contains("chat copies #1")).unwrap();
                assert!(
                    copies.contains("vt+0x20+0x28") && copies.contains("vt+0x40+0x10"),
                    "{copies}"
                );
                assert!(!copies.contains("Bobby"), "{copies}");
            }
        }
    }
}

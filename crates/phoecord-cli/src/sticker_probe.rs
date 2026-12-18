//! RE probe v13 for P.44 StickerPaste and P.28 BetterUploadButton (`phoecord-recon` `probes/p44-sticker-paste/`; not for
//! commit).
//!
//! Vencord's StickerPaste makes a pick in the sticker picker put the sticker into the chat box
//! instead of sending it at once. Discord's web client already does that when files are being
//! uploaded (`if (getUploadCount(..)) { add to the draft } else { send }`); the plugin makes that
//! test always true. This probe looks for the same choice in Phoenix.
//!
//! `phoecord probe-sticker <exe> [--out FILE]` reads a client exe from disk, without running it,
//! and writes:
//!
//! - **types**: every Rust path in the image naming stickers, the composer's draft or its uploads;
//! - **renders**: the `Render::render` of every view type among them, disassembled, then the
//!   closures each render loads (the click handlers: the sticker pick), disassembled too;
//! - **source files**: every panic location's file naming stickers, the composer, drafts or
//!   uploads, with its functions; the sticker files' functions with their strings and calls;
//! - **sticker strings**: the functions that load `sticker_ids` and the other sticker words,
//!   disassembled, and their callers two levels up (the pick handler calls the send).
//!
//! For P.28 (BetterUploadButton: a click on the composer's attach button opens the file dialog
//! at once, a right click opens its menu) the same sections cover the attach button: types and
//! views naming uploads, attachments or the composer's buttons, and the **upload strings**: the
//! functions loading the attach menu's and the file dialog's words, disassembled with their
//! callers. The button's click closure either opens the menu or (on a double click, in the web
//! client) the file dialog: the second is what a single click should run.
//!
//! In a disassembly, a call next to a sticker id that goes either to the message send or to the
//! composer is the branch StickerPaste flips; the test before it is the hook.

use anyhow::{Context, Result};
use iced_x86::{Decoder, DecoderOptions, Formatter, Instruction, IntelFormatter, OpKind};
use phoecord_sigs::{
    file::BinaryFile,
    image::Format,
    index::{Index, Isa},
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// Words that make a Rust path worth listing (lowercase).
pub const TYPE_WORDS: &[&str] = &[
    "sticker",
    "composer",
    "draft",
    "pending_upload",
    "upload_queue",
    "uploads::",
    "attachment_tray",
    "attach",
    "upload",
    "file_dialog",
    "filedialog",
    "file_picker",
    "rfd::",
    "chat_input_button",
    "chatinputbutton",
];

/// Words in a source path that mark it as the picker's, the composer's or the uploads'.
pub const PATH_WORDS: &[&str] = &[
    "sticker",
    "composer",
    "draft",
    "upload",
    "expression",
    "attach",
    "file_dialog",
    "file_picker",
    "chat_input",
    "rfd",
];

/// Source paths whose functions are listed one by one, with strings and calls.
pub const DETAIL_WORDS: &[&str] = &[
    "sticker",
    "composer",
    "draft",
    "upload",
    "attach",
    "file_dialog",
    "file_picker",
    "chat_input",
];

/// Strings whose loaders are disassembled and walked up (lowercase).
pub const SEND_WORDS: &[&str] = &[
    "sticker_ids",
    "sticker_id",
    "send_sticker",
    "sendsticker",
    "sticker_send",
    "add_sticker",
    "insert_sticker",
    "pending_sticker",
    "draft_sticker",
];

/// P.28: strings whose loaders are disassembled and walked up (lowercase): the attach button's
/// menu and the file dialog it opens.
pub const UPLOAD_WORDS: &[&str] = &[
    "upload a file",
    "upload_file",
    "uploadfile",
    "upload-file",
    "attach_button",
    "attachbutton",
    "attach-button",
    "upload_button",
    "open_file_dialog",
    "file_dialog",
    "pick_files",
    "pick_file",
    "fileopendialog",
    "getopenfilename",
    "chat_input_button",
    "create thread",
    "use apps",
];

/// Strings only listed with their loaders (lowercase).
pub const OTHER_WORDS: &[&str] = &[
    "sticker",
    "upload_count",
    "uploadcount",
    "pending_upload",
    "is_uploading",
    "uploading",
    "attachments",
    "draft",
];

/// Limits: functions disassembled, instructions per function, closures per render, rows per
/// word, types listed, view renders tried, functions listed per file, callers per level.
const MAX_DISASM: usize = 260;
/// Of those, the most spent on renders and their closures.
const MAX_VIEW_DISASM: usize = 150;
const MAX_INSNS: usize = 6000;
const MAX_CLOSURES: usize = 40;
const MAX_ROWS: usize = 40;
const MAX_TYPES: usize = 2000;
const MAX_VIEWS: usize = 90;
const MAX_FILE_FUNCS: usize = 400;
const MAX_CALLERS: usize = 12;
/// How far a string's context reaches each way from the hit.
const CONTEXT: usize = 96;

/// Names an address for the report: a panic location's `file:line`, or a short string.
pub(crate) struct Namer<'a, 'ix> {
    pub(crate) ix: &'a Index<'ix>,
    base: usize,
}

impl<'a, 'ix> Namer<'a, 'ix> {
    pub(crate) fn new(ix: &'a Index<'ix>, base: usize) -> Self {
        Self { ix, base }
    }
}

impl Namer<'_, '_> {
    pub(crate) fn rva(&self, addr: usize) -> usize {
        addr.wrapping_sub(self.base)
    }

    /// The printable text at `addr` (at least four bytes), or the `&str` a slot there holds.
    fn text(&self, addr: usize) -> Option<String> {
        let image = self.ix.image;
        let seg = image
            .segments
            .iter()
            .find(|s| !s.executable && (s.addr..s.addr + s.bytes.len()).contains(&addr))?;
        let bytes = &seg.bytes[addr - seg.addr..];
        let run = bytes
            .iter()
            .take(120)
            .take_while(|b| (0x20..0x7f).contains(*b))
            .count();
        if run >= 4 {
            return Some(String::from_utf8_lossy(&bytes[..run]).into_owned());
        }
        let ptr = image.read_usize(addr)?;
        let len = image.read_usize(addr + image.pointer_width)?;
        if !(2..=200).contains(&len) {
            return None;
        }
        let text = image.read(ptr, len)?;
        text.iter()
            .all(|b| (0x20..0x7f).contains(b))
            .then(|| format!("&{:?}", String::from_utf8_lossy(text)))
    }

    /// The `file:line` of the panic location at `addr`.
    fn location(&self, addr: usize) -> Option<String> {
        let loc = self.ix.location_at(addr)?;
        let file = self.ix.str_of(loc.file);
        let short = file.rsplit(['/', '\\']).next().unwrap_or(file);
        Some(format!("{short}:{}", loc.line))
    }

    /// The panic locations a function loads, `file:line`, in order, deduplicated.
    pub(crate) fn lines_of(&self, start: usize) -> Vec<String> {
        let Some(func) = self.ix.function(start) else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        func.loads()
            .into_iter()
            .filter_map(|t| self.location(t))
            .filter(|l| seen.insert(l.clone()))
            .collect()
    }

    /// A callee: its RVA and the first panic location it loads.
    pub(crate) fn callee(&self, target: usize) -> String {
        match self.lines_of(target).first() {
            Some(line) => format!("{:#010x} ({line})", self.rva(target)),
            None => format!("{:#010x}", self.rva(target)),
        }
    }

    /// The closure vtable at `addr`, `[drop, size, align, call_once, call_mut, ..]`: its code.
    fn vtable(&self, addr: usize) -> Vec<usize> {
        let image = self.ix.image;
        let w = image.pointer_width;
        let word = |i: usize| image.read_usize(addr + i * w);
        let (Some(size), Some(align)) = (word(1), word(2)) else {
            return Vec::new();
        };
        if size > 1 << 16 || !align.is_power_of_two() || align > 64 {
            return Vec::new();
        }
        let is_fn = |a: usize| self.ix.function(a).is_some_and(|f| f.start == a);
        (3..6).filter_map(word).take_while(|&a| is_fn(a)).collect()
    }

    /// The strings a function loads.
    pub(crate) fn strings_of(&self, start: usize) -> BTreeSet<String> {
        self.ix.function(start).map_or_else(BTreeSet::new, |func| {
            func.loads()
                .into_iter()
                .filter(|t| self.ix.location_at(*t).is_none())
                .filter_map(|t| self.text(t))
                .collect()
        })
    }

    /// The functions that call `start`.
    pub(crate) fn callers(&self, start: usize) -> Vec<usize> {
        let mut out = self
            .ix
            .funcs(self.ix.call_sites(start))
            .iter()
            .map(|f| f.start)
            .collect::<Vec<_>>();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Disassembles `start`, naming calls, jumps out and loads; returns the closures it loads.
pub(crate) fn disasm(namer: &Namer<'_, '_>, start: usize, out: &mut String) -> Vec<usize> {
    let mut closures = Vec::new();
    let Some(func) = namer.ix.function(start) else {
        let _ = writeln!(out, "  (no function at {:#010x})", namer.rva(start));
        return closures;
    };
    let Some(bytes) = namer.ix.image.read(func.start, func.size()) else {
        return closures;
    };
    let mut decoder = Decoder::with_ip(64, bytes, func.start as u64, DecoderOptions::NONE);
    let mut formatter = IntelFormatter::new();
    let mut text = String::new();
    let mut insn = Instruction::default();
    let mut count = 0;
    while decoder.can_decode() {
        if count == MAX_INSNS {
            let _ = writeln!(out, "  ... (cut at {MAX_INSNS} instructions)");
            break;
        }
        count += 1;
        decoder.decode_out(&mut insn);
        text.clear();
        formatter.format(&insn, &mut text);
        let mut note = String::new();
        let target = if insn.is_ip_rel_memory_operand() {
            Some(insn.ip_rel_memory_address() as usize)
        } else if (0..insn.op_count()).any(|i| insn.op_kind(i) == OpKind::NearBranch64) {
            Some(insn.near_branch64() as usize)
        } else {
            None
        };
        if let Some(t) = target {
            if insn.is_call_near()
                || (insn.is_jmp_short_or_near() && !(func.start..func.end).contains(&t))
            {
                note = format!("-> {}", namer.callee(t));
            } else if let Some(loc) = namer.location(t) {
                note = format!("@ {loc}");
            } else if let Some(s) = namer.text(t) {
                note = format!("{s:?}");
            } else {
                let code = namer.vtable(t);
                if !code.is_empty() {
                    note = format!(
                        "vtable {}",
                        code.iter()
                            .map(|c| format!("{:#010x}", namer.rva(*c)))
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                    closures.extend(code.iter().skip(1));
                }
            }
        }
        let _ = if note.is_empty() {
            writeln!(out, "  {:#010x} {text}", namer.rva(insn.ip() as usize))
        } else {
            writeln!(
                out,
                "  {:#010x} {text:<48} ; {note}",
                namer.rva(insn.ip() as usize)
            )
        };
    }
    closures
}

/// The printable run around `at` in `bytes`, up to [`CONTEXT`] bytes each way.
#[must_use]
pub fn context_at(bytes: &[u8], at: usize) -> String {
    let printable = |b: u8| (0x20..0x7f).contains(&b);
    let mut start = at;
    while start > 0 && at - start < CONTEXT && printable(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = at;
    while end < bytes.len() && end - at < CONTEXT && printable(bytes[end]) {
        end += 1;
    }
    String::from_utf8_lossy(&bytes[start..end]).into_owned()
}

/// The functions that load a string holding `word` (lowercase), by the string's text.
pub(crate) fn loaders_of(ix: &Index<'_>, word: &str) -> BTreeMap<String, BTreeSet<usize>> {
    let mut found: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for seg in ix.image.segments.iter().filter(|s| !s.executable) {
        let lower = seg.bytes.to_ascii_lowercase();
        for off in memchr::memmem::find_iter(&lower, word.as_bytes()) {
            let hit = seg.addr + off;
            let text = context_at(&seg.bytes, off);
            // The literal holding the hit starts at most 512 bytes before it.
            let loads = ix.loads_of(hit.saturating_sub(512)..hit + 1);
            let Some(closest) = loads.iter().map(|&(_, t)| t).max() else {
                continue;
            };
            let funcs = ix.funcs(
                loads
                    .iter()
                    .filter(|&&(_, t)| t == closest)
                    .map(|&(site, _)| site)
                    .collect::<Vec<_>>(),
            );
            found
                .entry(text)
                .or_default()
                .extend(funcs.iter().map(|f| f.start));
            if found.len() >= MAX_ROWS {
                return found;
            }
        }
    }
    found
}

/// The distinct Rust paths (`a::b::C`, generics cut) in `bytes` holding one of [`TYPE_WORDS`].
#[must_use]
pub fn type_paths(bytes: &[u8]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b':';
    let mut i = 0;
    while i < bytes.len() {
        if !ident(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && ident(bytes[i]) {
            i += 1;
        }
        let token = &bytes[start..i];
        if token.len() < 8 || token.len() > 200 || !token.windows(2).any(|w| w == b"::") {
            continue;
        }
        let text = String::from_utf8_lossy(token).trim_matches(':').to_owned();
        let lower = text.to_ascii_lowercase();
        if TYPE_WORDS.iter().any(|w| lower.contains(w)) {
            found.insert(text);
        }
    }
    found
}

/// The order views are tried in, sticker views first (`None`: not one of ours).
#[must_use]
pub fn view_rank(path: &str) -> Option<usize> {
    let lower = path.to_ascii_lowercase();
    ["sticker", "chatinputbutton", "attach", "upload", "composer"]
        .iter()
        .position(|w| lower.contains(w))
}

/// Whether a type path looks like a view (`a::b::Name`, the last part in CamelCase) of the
/// client's own crates.
#[must_use]
pub fn view_like(path: &str) -> bool {
    let last = path.rsplit("::").next().unwrap_or("");
    path.starts_with("discord_desktop")
        && last.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && last.chars().all(|c| c.is_ascii_alphanumeric())
}

pub(crate) fn section(report: &mut String, title: &str) {
    let _ = writeln!(report, "\n\n######## {title}");
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    exe: &Path,
    out: &Path,
    v14: bool,
    v15: bool,
    v26: bool,
    v27: bool,
    at: &[String],
    find: &[String],
    calls: usize,
    vtables: &[String],
    refs: &[String],
) -> Result<()> {
    let at = crate::sticker_probe_v14::parse_rvas(at)?;
    let vtables = crate::sticker_probe_v14::parse_rvas(vtables)?;
    let refs = crate::sticker_probe_v14::parse_rvas(refs)?;
    let bytes = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let path = exe.display().to_string();
    let parsed = BinaryFile::parse(&path, &bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
    let image = parsed.image();
    let Some(isa) = parsed.desktop_isa() else {
        anyhow::bail!("{path} is not an x86-64 Windows or Linux Discord exe");
    };
    let base = match (isa, image.pdata) {
        (Isa::X86_64 { win64: true }, Some(pdata)) => pdata.image_base,
        _ if image.format == Format::Elf => 0,
        _ => anyhow::bail!("{path}: no image base"),
    };
    eprintln!("indexing {path} (takes a while)...");
    let ix = Index::new(image, isa);
    if v27 {
        return crate::sticker_probe_v27::run(&ix, base, &path, bytes.len(), out);
    }
    if v26 {
        return crate::sticker_probe_v26::run(&ix, base, &path, bytes.len(), out);
    }
    if v15 {
        return crate::sticker_probe_v15::run(&ix, base, &path, bytes.len(), out);
    }
    if v14 || !at.is_empty() || !find.is_empty() || !vtables.is_empty() || !refs.is_empty() {
        return crate::sticker_probe_v14::run(
            &ix,
            base,
            &path,
            bytes.len(),
            out,
            &at,
            find,
            calls,
            &vtables,
            &refs,
        );
    }
    let namer = Namer { ix: &ix, base };
    let mut done = BTreeSet::new();
    let mut report = String::new();
    let _ = writeln!(
        report,
        "PhoeCord sticker probe v13 (P.44 StickerPaste, P.28 BetterUploadButton)\nexe: {path}\nsize: {}",
        bytes.len()
    );

    // Types.
    let mut types = BTreeSet::new();
    for seg in ix.image.segments.iter().filter(|s| !s.executable) {
        types.extend(type_paths(&seg.bytes));
    }
    section(&mut report, &format!("types ({})", types.len()));
    for t in types.iter().take(MAX_TYPES) {
        let _ = writeln!(report, "{t}");
    }

    // The views' renders, and the closures they load.
    let into_any = phoecord_sigs::locate::gpui::gpui(&ix).map(|g| g.div_into_any);
    section(
        &mut report,
        &format!(
            "renders (div_into_any: {:?})",
            into_any.as_ref().map(|a| namer.rva(*a))
        ),
    );
    let mut views = types
        .iter()
        .filter(|t| view_like(t))
        .filter_map(|t| view_rank(t).map(|rank| (rank, t)))
        .collect::<Vec<_>>();
    views.sort();
    let views = views
        .into_iter()
        .map(|(_, t)| t)
        .take(MAX_VIEWS)
        .collect::<Vec<_>>();
    let mut closures = Vec::new();
    for view in views {
        let found = into_any
            .as_ref()
            .map(|&ia| {
                phoecord_sigs::locate::views::view_render_candidates(&ix, view.as_bytes(), ia)
            })
            .unwrap_or_default();
        if found.is_empty() {
            let _ = writeln!(report, "-- {view}: not found");
            continue;
        }
        let _ = writeln!(
            report,
            "\n-- {view}: {}",
            found
                .iter()
                .map(|r| format!("{:#010x}", namer.rva(*r)))
                .collect::<Vec<_>>()
                .join(" ")
        );
        for render in found {
            if done.len() < MAX_VIEW_DISASM && done.insert(render) {
                let _ = writeln!(
                    report,
                    "render {:#010x} lines {:?}",
                    namer.rva(render),
                    namer.lines_of(render)
                );
                let mut more = disasm(&namer, render, &mut report);
                more.truncate(MAX_CLOSURES);
                closures.extend(more);
            }
        }
    }
    section(
        &mut report,
        &format!("closures the renders load ({})", closures.len()),
    );
    for closure in closures {
        if done.len() < MAX_VIEW_DISASM && done.insert(closure) {
            let _ = writeln!(
                report,
                "\nclosure {:#010x} lines {:?} strings {:?}",
                namer.rva(closure),
                namer.lines_of(closure),
                namer.strings_of(closure)
            );
            disasm(&namer, closure, &mut report);
        }
    }

    // Source files.
    let mut files: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for loc in ix.locations() {
        let file = ix.str_of(loc.file);
        let lower = file.to_ascii_lowercase();
        if !PATH_WORDS.iter().any(|w| lower.contains(w)) {
            continue;
        }
        let funcs = files.entry(file.to_owned()).or_default();
        let sites = ix
            .loads_of(loc.file.slot..loc.file.slot + 1)
            .into_iter()
            .map(|(site, _)| site);
        funcs.extend(ix.funcs(sites).iter().map(|f| f.start));
    }
    section(&mut report, &format!("source files ({})", files.len()));
    for (file, funcs) in &files {
        let _ = writeln!(report, "{file}: {} functions", funcs.len());
    }
    for (file, funcs) in &files {
        let lower = file.to_ascii_lowercase();
        if !DETAIL_WORDS.iter().any(|w| lower.contains(w)) {
            continue;
        }
        let _ = writeln!(report, "\n== {file}");
        for &func in funcs.iter().take(MAX_FILE_FUNCS) {
            let Some(f) = ix.function(func) else { continue };
            let calls = f
                .calls()
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|c| namer.callee(c))
                .collect::<Vec<_>>();
            let _ = writeln!(
                report,
                "fn {:#010x} size {:#x} callers {} lines {:?}\n    strings {:?}\n    calls {}",
                namer.rva(func),
                f.size(),
                ix.call_sites(func).len(),
                namer.lines_of(func),
                namer.strings_of(func),
                calls.join(" ")
            );
        }
    }

    // The sticker send: its loaders, disassembled, and their callers.
    section(
        &mut report,
        "sticker strings (P.44), then upload strings (P.28)",
    );
    for word in SEND_WORDS.iter().chain(UPLOAD_WORDS) {
        let found = loaders_of(&ix, word);
        let _ = writeln!(report, "\n== \"{word}\": {} strings", found.len());
        for (text, funcs) in &found {
            let _ = writeln!(
                report,
                "{text:?}\n    loaded by {}",
                funcs
                    .iter()
                    .map(|f| namer.callee(*f))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            for &func in funcs {
                let mut level = vec![func];
                for depth in 1..=2 {
                    let mut next = Vec::new();
                    for &f in &level {
                        let callers = namer.callers(f);
                        let _ = writeln!(
                            report,
                            "    {}caller(s) of {:#010x}: {}",
                            "  ".repeat(depth - 1),
                            namer.rva(f),
                            callers
                                .iter()
                                .take(MAX_CALLERS)
                                .map(|c| namer.callee(*c))
                                .collect::<Vec<_>>()
                                .join(" ")
                        );
                        next.extend(callers.into_iter().take(MAX_CALLERS));
                    }
                    level = next;
                }
                if done.len() < MAX_DISASM && done.insert(func) {
                    let _ = writeln!(
                        report,
                        "\nfn {:#010x} lines {:?} strings {:?}",
                        namer.rva(func),
                        namer.lines_of(func),
                        namer.strings_of(func)
                    );
                    disasm(&namer, func, &mut report);
                    for caller in namer.callers(func).into_iter().take(4) {
                        if done.len() < MAX_DISASM && done.insert(caller) {
                            let _ = writeln!(
                                report,
                                "\ncaller {:#010x} of {:#010x} lines {:?} strings {:?}",
                                namer.rva(caller),
                                namer.rva(func),
                                namer.lines_of(caller),
                                namer.strings_of(caller)
                            );
                            disasm(&namer, caller, &mut report);
                        }
                    }
                }
            }
        }
    }
    for word in OTHER_WORDS {
        let found = loaders_of(&ix, word);
        let _ = writeln!(report, "\n== \"{word}\": {} strings", found.len());
        for (text, funcs) in &found {
            let _ = writeln!(
                report,
                "{text:?}\n    loaded by {}",
                funcs
                    .iter()
                    .map(|f| namer.callee(*f))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
    }

    std::fs::write(out, &report).with_context(|| format!("writing {}", out.display()))?;
    println!(
        "sticker probe v13: {} types, {} source files, {} functions disassembled, report written to {}",
        types.len(),
        files.len(),
        done.len(),
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_paths_keep_the_stickers_and_the_composer() {
        let bytes = b"gpui::view::ViewElement<discord_desktop_expressions::chat::sticker_picker::StickerTab>\0core::fmt::Write\0discord_desktop::chat::pane_parts::ComposerView";
        let found = type_paths(bytes);
        assert!(found.contains("discord_desktop_expressions::chat::sticker_picker::StickerTab"));
        assert!(found.contains("discord_desktop::chat::pane_parts::ComposerView"));
        assert!(!found.iter().any(|t| t.contains("fmt")));
    }

    #[test]
    fn views_are_the_clients_camel_case_types() {
        assert!(view_like(
            "discord_desktop_expressions::chat::sticker_picker::StickerTab"
        ));
        assert!(!view_like(
            "discord_desktop_expressions::chat::sticker_picker"
        ));
        assert!(!view_like("gpui::view::StickerTab"));
    }

    #[test]
    fn sticker_views_come_first() {
        assert_eq!(view_rank("a::sticker_picker::StickerTab"), Some(0));
        assert!(view_rank("a::AttachButton") > view_rank("a::StickerTab"));
        assert_eq!(view_rank("a::MessageRow"), None);
    }

    #[test]
    fn context_stops_at_unprintable_bytes() {
        assert_eq!(context_at(b"\0sticker_ids\0x", 5), "sticker_ids");
    }
}

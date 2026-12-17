//! RE probe v14 for P.44 StickerPaste and P.28 BetterUploadButton (`phoecord-recon`
//! `probes/p44-sticker-paste/`; not for commit).
//!
//! v13 (Stable 2.0.101652) found the two places but listed them only one level deep:
//!
//! - **P.44**: the sticker pick, in `pane_pickers.rs` near line 1470 (`0x0725273b`), calls
//!   `0x06fd961b`, which spawns `PanePickers::chat_send_sticker_now`. Is there a branch to the
//!   composer (`composer_stage`) beside it, as in the web client?
//! - **P.28**: the attach button's menu is built by `0x072624f2` (`pane_attach_menu.rs`), called
//!   at `0x072920b0`; its "Upload a File" item takes its handler from `0x06f9277d`. What does the
//!   button's click run, and what does "Upload a File" run (`nav::UploadFile`, `chat_run_upload`)?
//!
//! `phoecord probe-sticker <exe> --v14 [--out FILE]` disassembles the functions holding those
//! addresses, the closures they load (two levels), and the functions loading the named handlers'
//! strings; with each, its callers two levels up. Addresses are for Stable 2.0.101652: on another
//! build the RVAs are wrong, and the strings section is what still holds.

use crate::sticker_probe::{Namer, disasm, loaders_of, section};
use anyhow::{Context, Result};
use phoecord_sigs::index::Index;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

/// The build the RVAs are from.
pub const BUILD: &str = "Stable 2.0.101652";

/// Addresses (RVAs on [`BUILD`]) whose functions are disassembled, with what each one is.
pub const TARGETS: &[(usize, &str)] = &[
    (
        0x0725_273b,
        "P.44: the sticker pick (pane_pickers.rs:1470), calls 0x06fd961b",
    ),
    (
        0x06fd_961b,
        "P.44: spawns PanePickers::chat_send_sticker_now",
    ),
    (
        0x06e5_f4b6,
        "P.44: the chat_send_sticker_now closure's start (seen in v13)",
    ),
    (
        0x0729_20b0,
        "P.28: the call of the attach menu builder 0x072624f2",
    ),
    (
        0x0726_24f2,
        "P.28: the attach menu builder (pane_attach_menu.rs)",
    ),
    (0x06f9_277d, "P.28: the \"Upload a File\" item's handler"),
    (
        0x06f9_21b5,
        "P.28: the \"Upload your message as a file\" item's handler, to compare",
    ),
];

/// Strings whose loaders are disassembled (lowercase, matched case-insensitively).
pub const WORDS: &[&str] = &[
    "chat_send_sticker_now",
    "composer_stage",
    "composer_submit",
    "chat_run_upload",
    "nav::uploadfile",
    "pane_upload",
    "pane_pickers",
    "sticker_command",
];

/// Limits: functions disassembled, closures followed per function, callers per level.
const MAX_DISASM: usize = 200;
const MAX_CLOSURES: usize = 16;
const MAX_CALLERS: usize = 8;

/// The callers of `start` two levels up, one line per level.
fn callers_up(namer: &Namer<'_, '_>, start: usize, report: &mut String) -> Vec<usize> {
    let first = namer.callers(start);
    let _ = writeln!(
        report,
        "  callers: {}",
        first
            .iter()
            .take(MAX_CALLERS)
            .map(|c| namer.callee(*c))
            .collect::<Vec<_>>()
            .join(" ")
    );
    for &c in first.iter().take(MAX_CALLERS) {
        let _ = writeln!(
            report,
            "    callers of {:#010x}: {}",
            namer.rva(c),
            namer
                .callers(c)
                .iter()
                .take(MAX_CALLERS)
                .map(|cc| namer.callee(*cc))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    first
}

/// Disassembles the function at `start` once, with its callers, then the closures it loads, two
/// levels deep.
fn dump(
    namer: &Namer<'_, '_>,
    start: usize,
    why: &str,
    depth: usize,
    done: &mut BTreeSet<usize>,
    report: &mut String,
) {
    if done.len() >= MAX_DISASM || !done.insert(start) {
        return;
    }
    let _ = writeln!(
        report,
        "\n{}fn {:#010x} ({why}) lines {:?} strings {:?}",
        "#".repeat(depth + 1),
        namer.rva(start),
        namer.lines_of(start),
        namer.strings_of(start)
    );
    callers_up(namer, start, report);
    let closures = disasm(namer, start, report);
    if depth < 2 {
        for c in closures.into_iter().take(MAX_CLOSURES) {
            let why = format!("closure loaded by {:#010x}", namer.rva(start));
            dump(namer, c, &why, depth + 1, done, report);
        }
    }
}

/// Words read from each `--vtable` (drop, size, align, then the methods).
const VTABLE_WORDS: usize = 8;

/// The most call sites a callee may have and still be followed by `--calls`: more is a shared
/// helper (drop, alloc, memcpy, formatting).
const MAX_CALLEE_SITES: usize = 40;

/// Disassembles the direct callees of `start`, `levels` deep (v18 `--calls`), skipping shared
/// helpers.
fn follow_calls(
    namer: &Namer<'_, '_>,
    start: usize,
    levels: usize,
    done: &mut BTreeSet<usize>,
    report: &mut String,
) {
    if levels == 0 {
        return;
    }
    let Some(func) = namer.ix.function(start) else {
        return;
    };
    let mut callees: Vec<usize> = func.calls();
    callees.sort_unstable();
    callees.dedup();
    for c in callees {
        if done.contains(&c) || namer.ix.call_sites(c).len() > MAX_CALLEE_SITES {
            continue;
        }
        let why = format!("called by {:#010x}", namer.rva(start));
        dump(namer, c, &why, 1, done, report);
        follow_calls(namer, c, levels - 1, done, report);
    }
}

/// Parses `--at` values: RVAs in hex (`0x` optional).
pub fn parse_rvas(values: &[String]) -> Result<Vec<usize>> {
    values
        .iter()
        .map(|v| {
            let hex = v.trim().trim_start_matches("0x").trim_start_matches("0X");
            usize::from_str_radix(hex, 16).with_context(|| format!("not a hex RVA: {v}"))
        })
        .collect()
}

/// Data slots of one `--refs` target that are followed.
const REFS_SLOTS: usize = 16;
/// How far before a slot its vtable may start: entry 5.
const REFS_BACK: usize = 5 * 8;

/// v14, or with `at` (RVAs given on the command line) only those functions, the same way.
#[allow(clippy::too_many_arguments)]
pub fn run(
    ix: &Index<'_>,
    base: usize,
    path: &str,
    size: usize,
    out: &Path,
    at: &[usize],
    find: &[String],
    calls: usize,
    vtables: &[usize],
    refs: &[usize],
) -> Result<()> {
    let namer = Namer::new(ix, base);
    let mut done = BTreeSet::new();
    let mut report = String::new();
    let _ = writeln!(
        report,
        "PhoeCord sticker probe v14/v22 (P.44 StickerPaste, P.28 BetterUploadButton; RVAs from {BUILD})\nexe: {path}\nsize: {size}"
    );

    section(&mut report, "targets");
    let asked = at
        .iter()
        .map(|&rva| (rva, "asked for (--at)"))
        .collect::<Vec<_>>();
    let targets: &[(usize, &str)] = if at.is_empty() { TARGETS } else { &asked };
    for &(rva, why) in targets {
        let addr = base + rva;
        match ix.function(addr) {
            Some(func) => {
                let _ = writeln!(
                    report,
                    "\n== {rva:#010x}: {why}: in fn {:#010x} (+{:#x})",
                    namer.rva(func.start),
                    addr - func.start
                );
                dump(&namer, func.start, why, 0, &mut done, &mut report);
                follow_calls(&namer, func.start, calls, &mut done, &mut report);
            }
            None => {
                let _ = writeln!(
                    report,
                    "\n== {rva:#010x}: {why}: no function (another build?)"
                );
            }
        }
    }

    if !vtables.is_empty() {
        section(&mut report, "vtables (--vtable)");
    }
    for &rva in vtables {
        let addr = base + rva;
        let words = ix
            .image
            .read(addr, VTABLE_WORDS * 8)
            .map(|b| {
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|w| u64::from_le_bytes(*w) as usize)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let _ = writeln!(
            report,
            "\n== vtable {rva:#010x}: {}",
            words
                .iter()
                .map(|&w| match w.checked_sub(base) {
                    Some(r) if ix.function(w).is_some() => format!("{r:#010x}"),
                    _ => format!("{w:#x}"),
                })
                .collect::<Vec<_>>()
                .join(" ")
        );
        for (i, &w) in words.iter().enumerate() {
            if ix.function(w).is_some_and(|f| f.start == w) {
                let why = format!("vtable {rva:#010x} entry {i}");
                dump(&namer, w, &why, 0, &mut done, &mut report);
                follow_calls(&namer, w, calls, &mut done, &mut report);
            }
        }
    }

    if !refs.is_empty() {
        section(&mut report, "references (--refs)");
    }
    for &rva in refs {
        let addr = base + rva;
        let slots = ix.image.pointers_to(addr);
        let _ = writeln!(
            report,
            "\n== refs to {rva:#010x}: {} data slots, loaded directly by {}",
            slots.len(),
            ix.loads_of(addr..addr + 1)
                .iter()
                .map(|&(site, _)| format!("{:#010x}", namer.rva(site)))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let mut loaders = ix
            .loads_of(addr..addr + 1)
            .into_iter()
            .map(|(site, _)| site)
            .collect::<Vec<_>>();
        for &slot in slots.iter().take(REFS_SLOTS) {
            // A closure vtable holds the function at entry 3, 4 or 5 and is loaded by its start.
            let start = slot.saturating_sub(REFS_BACK);
            let words = ix
                .image
                .read(start, REFS_BACK + 8)
                .map(|b| {
                    b.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|w| format!("{:#x}", u64::from_le_bytes(*w)))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            let loads = ix.loads_of(start..slot + 1);
            let _ = writeln!(
                report,
                "slot {:#010x} (words from {:#010x}: {words}); loaded: {}",
                namer.rva(slot),
                namer.rva(start),
                loads
                    .iter()
                    .map(|&(site, at)| format!(
                        "{:#010x} loads {:#010x}",
                        namer.rva(site),
                        namer.rva(at)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            loaders.extend(loads.into_iter().map(|(site, _)| site));
        }
        loaders.sort_unstable();
        loaders.dedup();
        for site in loaders {
            if let Some(func) = ix.function(site) {
                let why = format!("references {rva:#010x} at {:#010x}", namer.rva(site));
                dump(&namer, func.start, &why, 0, &mut done, &mut report);
                follow_calls(&namer, func.start, calls, &mut done, &mut report);
            }
        }
    }

    section(&mut report, "handler strings");
    let find: Vec<String> = find.iter().map(|w| w.to_ascii_lowercase()).collect();
    let words: Vec<&str> = if !find.is_empty() {
        find.iter().map(String::as_str).collect()
    } else if at.is_empty() {
        WORDS.to_vec()
    } else {
        Vec::new()
    };
    for word in words {
        let found = loaders_of(ix, word);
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
                let why = format!("loads {word:?}");
                dump(&namer, func, &why, 1, &mut done, &mut report);
                for caller in namer.callers(func).into_iter().take(2) {
                    let why = format!("calls {:#010x}", namer.rva(func));
                    dump(&namer, caller, &why, 1, &mut done, &mut report);
                }
            }
        }
    }

    std::fs::write(out, &report).with_context(|| format!("writing {}", out.display()))?;
    println!(
        "sticker probe v14: {} functions disassembled, report written to {}",
        done.len(),
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rvas_parse_with_or_without_0x() {
        let rvas = parse_rvas(&["0x07263af1".to_owned(), "7264017".to_owned()]).unwrap();
        assert_eq!(rvas, vec![0x0726_3af1, 0x0726_4017]);
        assert!(parse_rvas(&["zz".to_owned()]).is_err());
    }

    #[test]
    fn targets_and_words_are_set() {
        assert!(TARGETS.iter().any(|(rva, _)| *rva == 0x0725_273b));
        assert!(WORDS.iter().all(|w| w.to_ascii_lowercase() == *w));
    }
}

//! RE probe v26 for P.97 RoleColorEverywhere `voiceUsers` and P.96 Translate's hover bar button
//! (`phoecord-recon` `probes/p96-p97/`; not for commit).
//!
//! `phoecord probe-sticker <exe> --v26 [--out FILE]` reads a client exe from disk, without
//! running it, and writes:
//!
//! - **P.97, voice user rows**: the functions loading `voice-user-name-box` and
//!   `voice-user-name-leaf` (on 0.1.0.2498 one builder, `discord-desktop-voice`'s
//!   `sidebar_voice/rows.rs`), each with its stack arity, every callee with its caller count (a
//!   theme lookup has thousands), whether it calls the theme lookup the member list's header
//!   builder calls (`locate::member_header`), and every 4-byte load at a palette offset, named by
//!   its theme token; then disassembled, with its callers two levels up and its direct callees;
//! - **P.96, the message hover bar**: the functions loading `hover-bar` and
//!   `MESSAGE_UTILITIES_A11Y_LABEL` (on 0.1.0.2208 the bar's container `0x421c216` and render
//!   `0x421ba1e`), their callers two levels up and every direct callee with the strings it loads
//!   (each button's builder loads its own id and label), disassembled;
//! - **P.96, translate**: every string holding `translat` (any case) with its loaders: the
//!   client's own Translate label and icon, if it has them.

use crate::sticker_probe::{Namer, disasm, loaders_of, section};
use anyhow::{Context, Result};
use phoecord_loader::theme::tokens;
use phoecord_sigs::index::{Index, Op};
use phoecord_sigs::locate::stack_arity;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

/// The voice user row's element ids.
pub const VOICE_IDS: &[&[u8]] = &[b"voice-user-name-box", b"voice-user-name-leaf"];
/// The hover bar's element id and label key.
pub const BAR_IDS: &[&[u8]] = &[b"hover-bar", b"MESSAGE_UTILITIES_A11Y_LABEL"];
/// Other words whose strings are listed with their loaders (lowercase).
pub const WORDS: &[&str] = &["translat", "voice-user", "hover-bar", "message-utilit"];

/// At least this many callers make a callee a theme lookup candidate.
const THEME_CALLERS: usize = 500;
/// Most direct callees listed for a function, and most functions disassembled.
const MAX_CALLEES: usize = 120;
const MAX_DISASM: usize = 120;
const MAX_CALLERS: usize = 10;

/// The theme token a palette offset names, if it is a 4-byte aligned slot of the palette.
pub fn token_at(offset: isize) -> Option<&'static str> {
    let offset = usize::try_from(offset).ok()?;
    if offset % 4 != 0 {
        return None;
    }
    tokens::token_name(offset / 4)
}

/// One function's facts: arity, callees with caller counts, palette loads, then disassembly.
pub(crate) fn facts(
    namer: &Namer<'_, '_>,
    start: usize,
    theme: Option<usize>,
    report: &mut String,
) {
    let ix = namer.ix;
    let Ok(func) = ix.func(start) else {
        let _ = writeln!(report, "  (not a function start)");
        return;
    };
    let _ = writeln!(
        report,
        "  lines {:?}\n  strings {:?}\n  stack arity {:?}",
        namer.lines_of(start),
        namer.strings_of(start),
        stack_arity(ix, &func)
    );
    let callers = namer.callers(start);
    let _ = writeln!(
        report,
        "  callers ({}): {}",
        callers.len(),
        callers
            .iter()
            .take(MAX_CALLERS)
            .map(|&c| namer.callee(c))
            .collect::<Vec<_>>()
            .join(" ")
    );
    for &c in callers.iter().take(MAX_CALLERS) {
        let _ = writeln!(
            report,
            "    callers of {:#010x}: {}",
            namer.rva(c),
            namer
                .callers(c)
                .iter()
                .take(MAX_CALLERS)
                .map(|&cc| namer.callee(cc))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    let calls = func.calls();
    if let Some(theme) = theme {
        let _ = writeln!(
            report,
            "  calls the member header's theme lookup {:#010x}: {}",
            namer.rva(theme),
            calls.contains(&theme)
        );
    }
    let mut seen = BTreeSet::new();
    let _ = writeln!(report, "  callees in order ({}):", calls.len());
    for &callee in calls.iter().filter(|c| seen.insert(**c)).take(MAX_CALLEES) {
        let n = ix.call_sites(callee).len();
        let _ = writeln!(
            report,
            "    {:#010x} callers {n}{} strings {:?}",
            namer.rva(callee),
            if n >= THEME_CALLERS { " THEME?" } else { "" },
            namer
                .strings_of(callee)
                .into_iter()
                .take(6)
                .collect::<Vec<_>>()
        );
    }
    let _ = writeln!(report, "  4-byte loads at palette offsets:");
    for step in func.steps() {
        if let Op::Load {
            base,
            offset,
            size: 4,
            ..
        } = step.op
            && let Some(token) = token_at(offset)
        {
            let _ = writeln!(
                report,
                "    {:#010x} [{base:?}+{offset:#x}] {token}",
                namer.rva(step.at)
            );
        }
    }
}

/// Facts and disassembly of every function loading one of `ids`, then of their direct callees
/// that load strings (`callees`).
fn by_ids(
    namer: &Namer<'_, '_>,
    ids: &[&[u8]],
    theme: Option<usize>,
    callees: bool,
    done: &mut BTreeSet<usize>,
    report: &mut String,
) {
    let ix = namer.ix;
    for id in ids {
        let funcs: Vec<usize> = ix.literal(id).iter().map(|f| f.start).collect();
        let _ = writeln!(
            report,
            "\n== {:?}: loaded by {}",
            String::from_utf8_lossy(id),
            funcs
                .iter()
                .map(|&f| format!("{:#010x}", namer.rva(f)))
                .collect::<Vec<_>>()
                .join(" ")
        );
        for start in funcs {
            if done.len() >= MAX_DISASM || !done.insert(start) {
                continue;
            }
            let _ = writeln!(report, "\n# fn {:#010x}", namer.rva(start));
            facts(namer, start, theme, report);
            disasm(namer, start, report);
            if !callees {
                continue;
            }
            let Ok(func) = ix.func(start) else { continue };
            for callee in func.calls() {
                if done.len() >= MAX_DISASM
                    || namer.strings_of(callee).is_empty()
                    || ix.call_sites(callee).len() >= THEME_CALLERS
                    || !done.insert(callee)
                {
                    continue;
                }
                let _ = writeln!(
                    report,
                    "\n## fn {:#010x} (called by {:#010x})",
                    namer.rva(callee),
                    namer.rva(start)
                );
                facts(namer, callee, theme, report);
                disasm(namer, callee, report);
            }
        }
    }
}

pub fn run(ix: &Index<'_>, base: usize, path: &str, size: usize, out: &Path) -> Result<()> {
    let namer = Namer::new(ix, base);
    let mut done = BTreeSet::new();
    let mut report = String::new();
    let _ = writeln!(
        report,
        "PhoeCord probe v26 (P.97 voiceUsers, P.96 Translate hover bar button)\nexe: {path}\nsize: {size}"
    );

    let header = phoecord_sigs::locate::member_header::member_header(ix);
    let theme = header.as_ref().ok().map(|h| h.theme);
    section(&mut report, "member header (P.57's locator)");
    let _ = writeln!(
        report,
        "{}",
        match &header {
            Ok(h) => format!(
                "builder {:#010x} args {} theme {:#010x}",
                namer.rva(h.builder),
                h.args,
                namer.rva(h.theme)
            ),
            Err(e) => format!("not found: {e}"),
        }
    );

    section(&mut report, "P.97 voice user rows");
    by_ids(&namer, VOICE_IDS, theme, false, &mut done, &mut report);

    section(&mut report, "P.96 hover bar");
    by_ids(&namer, BAR_IDS, theme, true, &mut done, &mut report);

    section(&mut report, "strings");
    for word in WORDS {
        let found = loaders_of(ix, word);
        let _ = writeln!(report, "\n== {word:?}: {} strings", found.len());
        for (text, funcs) in &found {
            let _ = writeln!(
                report,
                "{text:?}\n    loaded by {}",
                funcs
                    .iter()
                    .map(|&f| namer.callee(f))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
    }

    std::fs::write(out, &report).with_context(|| format!("writing {}", out.display()))?;
    println!(
        "probe v26: {} functions disassembled, report written to {}",
        done.len(),
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_offsets_name_tokens() {
        let i = tokens::token_index("channels-default").unwrap();
        assert_eq!(token_at((i * 4) as isize), Some("channels-default"));
        assert_eq!(token_at(-4), None);
        assert_eq!(token_at(2), None);
        assert_eq!(token_at((tokens::TOKEN_COUNT * 4) as isize), None);
    }
}

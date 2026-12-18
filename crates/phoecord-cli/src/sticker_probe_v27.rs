//! RE probe v27 for P.78 LoadingQuotes (`phoecord-recon` `probes/p78-loading-quotes/`; not for
//! commit).
//!
//! Vencord's LoadingQuotes replaces the line Discord shows on its loading screen (a "did you
//! know" tip or a joke) with one picked from the user's own list, Discord's presets, or both.
//! Phoenix's loading screen is the view `discord_desktop::app::Splash` (`gpui-lifecycle.md`).
//!
//! `phoecord probe-sticker <exe> --v27 [--out FILE]` reads a client exe from disk, without
//! running it, and writes:
//!
//! - **splash renders**: `Splash`'s `Render::render`, with its facts (callees, strings, arity)
//!   and disassembly, then every direct callee that loads strings, the same way (the line's
//!   builder and the pick of the line should be among them);
//! - **strings**: every string holding a loading or tip word (any case) with the functions
//!   loading it; the loaders of the key-like ones (`LOADING_...`, `..._TIP_...`) disassembled.

use crate::sticker_probe::{Namer, disasm, loaders_of, section};
use crate::sticker_probe_v26::facts;
use anyhow::{Context, Result};
use phoecord_sigs::index::Index;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

/// The loading screen's view type.
pub const SPLASH: &[u8] = b"discord_desktop::app::Splash";
/// Words whose strings are listed with their loaders (lowercase).
pub const WORDS: &[&str] = &[
    "loading_",
    "loading-",
    "did_you_know",
    "did you know",
    "splash",
    "quote",
    "_tip",
    "tip_",
    "upsorbing",
    "bonfire",
];

/// Most functions disassembled, and most loaders disassembled per word.
const MAX_DISASM: usize = 150;
const MAX_PER_WORD: usize = 12;
/// At least this many callers make a callee too common to follow.
const COMMON: usize = 500;

/// A string that looks like a translation key or an element id worth disassembling the loaders
/// of: no spaces, at most 64 bytes.
pub fn key_like(text: &str) -> bool {
    let t = text.trim_matches('"');
    !t.is_empty() && t.len() <= 64 && !t.contains(' ')
}

fn dump(
    namer: &Namer<'_, '_>,
    start: usize,
    why: &str,
    done: &mut BTreeSet<usize>,
    report: &mut String,
) -> bool {
    if done.len() >= MAX_DISASM || !done.insert(start) {
        return false;
    }
    let _ = writeln!(report, "\n# fn {:#010x} ({why})", namer.rva(start));
    facts(namer, start, None, report);
    disasm(namer, start, report);
    true
}

pub fn run(ix: &Index<'_>, base: usize, path: &str, size: usize, out: &Path) -> Result<()> {
    let namer = Namer::new(ix, base);
    let mut done = BTreeSet::new();
    let mut report = String::new();
    let _ = writeln!(
        report,
        "PhoeCord probe v27 (P.78 LoadingQuotes)\nexe: {path}\nsize: {size}"
    );

    let into_any = phoecord_sigs::locate::gpui::gpui(ix).map(|g| g.div_into_any);
    section(
        &mut report,
        &format!(
            "splash renders (div_into_any: {:?})",
            into_any.as_ref().map(|a| namer.rva(*a))
        ),
    );
    let renders = into_any
        .as_ref()
        .map(|&ia| phoecord_sigs::locate::views::view_render_candidates(ix, SPLASH, ia))
        .unwrap_or_default();
    let _ = writeln!(
        report,
        "{}: {}",
        String::from_utf8_lossy(SPLASH),
        renders
            .iter()
            .map(|&r| format!("{:#010x}", namer.rva(r)))
            .collect::<Vec<_>>()
            .join(" ")
    );
    for render in renders {
        if !dump(&namer, render, "Splash render", &mut done, &mut report) {
            continue;
        }
        let Ok(func) = ix.func(render) else { continue };
        for callee in func.calls() {
            if namer.strings_of(callee).is_empty() || ix.call_sites(callee).len() >= COMMON {
                continue;
            }
            let why = format!("called by the render {:#010x}", namer.rva(render));
            dump(&namer, callee, &why, &mut done, &mut report);
        }
    }

    section(&mut report, "strings");
    let mut keyed = Vec::new();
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
            if key_like(text) {
                keyed.extend(funcs.iter().take(MAX_PER_WORD).map(|&f| (f, text.clone())));
            }
        }
    }

    section(&mut report, "loaders of key-like strings");
    for (func, text) in keyed {
        dump(
            &namer,
            func,
            &format!("loads {text:?}"),
            &mut done,
            &mut report,
        );
    }

    std::fs::write(out, &report).with_context(|| format!("writing {}", out.display()))?;
    println!(
        "probe v27: {} functions disassembled, report written to {}",
        done.len(),
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_no_spaces() {
        assert!(key_like("LOADING_DID_YOU_KNOW"));
        assert!(key_like("\"splash-line\""));
        assert!(!key_like(
            "Did you know that Discord was almost called Bonfire?"
        ));
        assert!(!key_like(""));
    }

    #[test]
    fn words_are_lowercase() {
        for w in WORDS {
            assert_eq!(*w, w.to_lowercase());
        }
    }
}

//! RE probe v15 for P.28 BetterUploadButton (`phoecord-recon` `probes/p44-sticker-paste/`; not
//! for commit): where the composer's "+" button opens its menu.
//!
//! v14 (Stable 2.0.101652) showed that the attach menu is one of the chat pane's menus:
//! `0x07291ff5` (`pane_menu.rs`) builds the open menu, none when `[pane+0xF00] == 2`, else the
//! kind in `[pane+0xF10]` picks it through a jump table (`lea rcx,[table]`, `movsxd rax,
//! [rcx+rax*4]`, `add rax,rcx`, `jmp rax`), and the attach menu's case calls `0x072624f2` at
//! `0x072920b0`. The click on "+" must write that kind.
//!
//! `phoecord probe-sticker <exe> --v15 [--out FILE]`:
//!
//! - **menu kinds**: the jump table's entries, each kind with the case it jumps to, and which kind
//!   is the attach menu's;
//! - **writers**: every instruction in the code that stores to `+0xF10` or `+0xF00` (any base
//!   register), by function, with the value when it is a constant; the functions that store the
//!   attach kind are disassembled with their callers and the closures they load;
//! - **button strings**: the loaders of the "+" button's likely words (icon, label), listed.
//!
//! The RVAs are for Stable 2.0.101652.

use crate::sticker_probe::{Namer, disasm, loaders_of, section};
use anyhow::{Context, Result};
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use phoecord_sigs::index::Index;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// The menu builder, its jump table and the attach case, as RVAs on Stable 2.0.101652.
const MENU_FN: usize = 0x0729_1ff5;
const ATTACH_CALL: usize = 0x0729_20b0;
/// The pane's open-menu fields.
const KIND_OFFSET: i64 = 0xF10;
const OPEN_OFFSET: i64 = 0xF00;

/// Words of the "+" button looked for in strings (lowercase).
pub const BUTTON_WORDS: &[&str] = &[
    "circle-plus",
    "circle_plus",
    "plus-circle",
    "plus_circle",
    "attach-plus",
    "chat_attach",
    "upload_or_invite",
    "channel-attach",
    "attach_menu",
    "pane_attach_menu",
];

/// Limits: writers listed, functions disassembled.
const MAX_WRITERS: usize = 400;
const MAX_DISASM: usize = 40;

/// A jump table found in the menu builder: its address and the kinds' targets.
fn jump_table(namer: &Namer<'_, '_>, base: usize) -> Option<(usize, Vec<usize>)> {
    let ix = namer.ix;
    let func = ix.function(base + MENU_FN)?;
    let bytes = ix.image.read(func.start, func.size())?;
    let mut decoder = Decoder::with_ip(64, bytes, func.start as u64, DecoderOptions::NONE);
    let mut table = None;
    for insn in &mut decoder {
        if insn.code() == Code::Lea_r64_m && insn.is_ip_rel_memory_operand() {
            let t = insn.ip_rel_memory_address() as usize;
            // The first table the function loads: entries are i32 offsets from the table.
            let first = ix.image.read_u32(t)? as i32;
            let target = (t as i64 + i64::from(first)) as usize;
            if (func.start..func.end).contains(&target) {
                table = Some(t);
                break;
            }
        }
    }
    let table = table?;
    let mut targets = Vec::new();
    for i in 0..64 {
        let Some(raw) = ix.image.read_u32(table + i * 4) else {
            break;
        };
        let target = (table as i64 + i64::from(raw as i32)) as usize;
        if !(func.start..func.end).contains(&target) {
            break;
        }
        targets.push(target);
    }
    Some((table, targets))
}

/// A store to `[reg+offset]` with `offset` one of the open-menu fields: (offset, constant).
fn menu_store(insn: &Instruction) -> Option<(i64, Option<u64>)> {
    if insn.op_count() != 2 || insn.op0_kind() != OpKind::Memory {
        return None;
    }
    if insn.mnemonic() != Mnemonic::Mov {
        return None;
    }
    if insn.memory_base() == Register::RIP || insn.memory_base() == Register::None {
        return None;
    }
    let offset = insn.memory_displacement64() as i64;
    if offset != KIND_OFFSET && offset != OPEN_OFFSET {
        return None;
    }
    let value = match insn.op1_kind() {
        OpKind::Immediate8
        | OpKind::Immediate16
        | OpKind::Immediate32
        | OpKind::Immediate8to32
        | OpKind::Immediate8to64
        | OpKind::Immediate32to64 => Some(insn.immediate(1)),
        _ => None,
    };
    Some((offset, value))
}

pub fn run(ix: &Index<'_>, base: usize, path: &str, size: usize, out: &Path) -> Result<()> {
    let namer = Namer::new(ix, base);
    let mut report = String::new();
    let _ = writeln!(
        report,
        "PhoeCord sticker probe v15 (P.28 BetterUploadButton; RVAs from Stable 2.0.101652)\nexe: {path}\nsize: {size}"
    );

    // Menu kinds.
    section(&mut report, "menu kinds");
    let mut attach_kinds = BTreeSet::new();
    match jump_table(&namer, base) {
        Some((table, targets)) => {
            let _ = writeln!(
                report,
                "table {:#010x}, {} entries",
                namer.rva(table),
                targets.len()
            );
            for (kind, &t) in targets.iter().enumerate() {
                // The attach case starts a few instructions before its call.
                let attach =
                    (base + ATTACH_CALL).saturating_sub(0x30) <= t && t <= base + ATTACH_CALL;
                if attach {
                    attach_kinds.insert(kind as u64);
                }
                let _ = writeln!(
                    report,
                    "kind {kind}: {:#010x}{}",
                    namer.rva(t),
                    if attach { "  <- attach menu" } else { "" }
                );
            }
        }
        None => {
            let _ = writeln!(
                report,
                "no jump table found in {MENU_FN:#010x} (another build?)"
            );
        }
    }

    // Writers.
    section(
        &mut report,
        &format!(
            "writers of +{KIND_OFFSET:#x} / +{OPEN_OFFSET:#x} (attach kinds {attach_kinds:?})"
        ),
    );
    let mut writers: BTreeMap<usize, Vec<(usize, i64, Option<u64>)>> = BTreeMap::new();
    let mut count = 0;
    for seg in ix.image.segments.iter().filter(|s| s.executable) {
        let mut decoder = Decoder::with_ip(64, &seg.bytes, seg.addr as u64, DecoderOptions::NONE);
        let mut insn = Instruction::default();
        while decoder.can_decode() {
            decoder.decode_out(&mut insn);
            let Some((offset, value)) = menu_store(&insn) else {
                continue;
            };
            let at = insn.ip() as usize;
            let Some(func) = ix.function(at) else {
                continue;
            };
            writers
                .entry(func.start)
                .or_default()
                .push((at, offset, value));
            count += 1;
        }
    }
    let _ = writeln!(report, "{count} stores in {} functions", writers.len());
    let mut to_dump = Vec::new();
    for (func, stores) in writers.iter().take(MAX_WRITERS) {
        let both =
            stores.iter().any(|s| s.1 == KIND_OFFSET) && stores.iter().any(|s| s.1 == OPEN_OFFSET);
        let attach = stores
            .iter()
            .any(|s| s.1 == KIND_OFFSET && s.2.is_some_and(|v| attach_kinds.contains(&v)));
        let _ = writeln!(
            report,
            "fn {}{}{}: {}",
            namer.callee(*func),
            if both { " [both]" } else { "" },
            if attach { " [attach kind]" } else { "" },
            stores
                .iter()
                .map(|(at, off, v)| format!(
                    "{:#010x} +{off:#x}={}",
                    namer.rva(*at),
                    v.map_or("reg".to_owned(), |v| v.to_string())
                ))
                .collect::<Vec<_>>()
                .join(" ")
        );
        if attach || both {
            to_dump.push((*func, attach));
        }
    }
    // Attach writers first.
    to_dump.sort_by_key(|&(f, attach)| (!attach, f));

    section(
        &mut report,
        "writers disassembled (attach kind first, then both fields)",
    );
    let mut done = BTreeSet::new();
    for (func, _) in to_dump {
        if done.len() >= MAX_DISASM || !done.insert(func) {
            continue;
        }
        let callers = namer.callers(func);
        let _ = writeln!(
            report,
            "\nfn {:#010x} lines {:?} strings {:?}\n  callers: {}",
            namer.rva(func),
            namer.lines_of(func),
            namer.strings_of(func),
            callers
                .iter()
                .take(8)
                .map(|c| namer.callee(*c))
                .collect::<Vec<_>>()
                .join(" ")
        );
        for &c in callers.iter().take(8) {
            let _ = writeln!(
                report,
                "    callers of {:#010x}: {}",
                namer.rva(c),
                namer
                    .callers(c)
                    .iter()
                    .take(8)
                    .map(|cc| namer.callee(*cc))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        disasm(&namer, func, &mut report);
    }

    // Button strings.
    section(&mut report, "button strings");
    for word in BUTTON_WORDS {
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
        }
    }

    std::fs::write(out, &report).with_context(|| format!("writing {}", out.display()))?;
    println!(
        "sticker probe v15: {count} menu-field stores in {} functions, {} disassembled, report written to {}",
        writers.len(),
        done.len(),
        out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Instruction {
        Decoder::with_ip(64, bytes, 0x1000, DecoderOptions::NONE).decode()
    }

    #[test]
    fn a_constant_kind_store_is_seen() {
        // mov qword ptr [rsi+0F10h],3
        let bytes = [
            0x48, 0xc7, 0x86, 0x10, 0x0f, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00,
        ];
        assert_eq!(menu_store(&decode(&bytes)), Some((0xF10, Some(3))));
    }

    #[test]
    fn other_offsets_and_loads_are_not() {
        // mov rax,[r12+0F10h]: a load.
        let load = [0x49, 0x8b, 0x84, 0x24, 0x10, 0x0f, 0x00, 0x00];
        assert_eq!(menu_store(&decode(&load)), None);
        // mov qword ptr [rsi+8],0
        let other = [0x48, 0xc7, 0x46, 0x08, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(menu_store(&decode(&other)), None);
    }
}

//! The chat box's "+" (attach) button click, for BetterUploadButton (P.28).
//!
//! Vencord's BetterUploadButton makes a plain click on "+" open the file dialog and keeps the
//! menu for another click. In Phoenix the button's click handler (a listener on the chat pane,
//! reached only through its closure's vtable) returns unless the pane may attach (a check in
//! `composer.rs`), sends an analytics event, then opens the pane's menu as the attach menu: it
//! clears the menu's slot (`[pane + menu]` and the kind at `[pane + menu + 0x10]`, kind 0 being
//! the attach menu in `pane_menu.rs`'s jump table), marks it shown (`byte [pane + menu + 0x38] =
//! 0xFF`) and stores the button's position after it. Its first test is `cmp dword [rcx], 1`.
//! Seen on Stable 2.0.101652 at RVA `0x07263af1` with the menu at `+0xF00` (phoecord-recon
//! probes v15, v16). A detour on it can skip the menu; Shift+click keeps it (owner's ruling,
//! 2026-12-17).
//!
//! Found as the one function whose head has that test, which stores those three fields and calls
//! a function of `composer.rs`. Its unwind copy stores the same fields but calls nothing.
//!
//! On macOS arm64 (Stable 2.0.102170, Canary 2.0.102275) the handler has a function of its own,
//! `fn(pane, window, cx)`, that a branch in the closure's vtable leads to. It tests the first word
//! of the pane instead (`ldr x8, [x0]; cbz x8, end`) and stores the same three fields. The menu's
//! kind tells it from the pane's other menu, which one more function opens the same way.

use crate::{
    Found,
    arm64::{Insn, store_byte_at},
    index::{Isa, Native, Op, Reg, Step, Value},
};

/// The menu field's offsets relative to the slot: the kind, and the shown byte.
const KIND: isize = 0x10;
const SHOWN: isize = 0x38;
/// Where the slot may be in the pane (`+0xF00` on 2.0.101652).
const SLOT: std::ops::Range<isize> = 0x100..0x1_0000;
/// The instructions of the head searched for `cmp dword [rcx], 1` (the 12th on 2.0.101652).
const HEAD: usize = 32;

/// Why the button is not looked for on Linux: its hook would have nothing to do there.
const NOT_ON_LINUX: &str = "not on Linux yet: BetterUploadButton picks \"Upload a File\" with \
     Windows key presses, and the client's own file dialog opener is not located";

/// The click handler and where its pane keeps the open menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttachButton {
    /// The "+" click listener: `fn(pane, event, window, cx)`.
    pub click: usize,
    /// The pane's open-menu slot: `[pane + menu]`, the kind at `+0x10`, the shown byte at `+0x38`.
    pub menu: usize,
}

/// Locates [`AttachButton`].
pub fn attach_button(ix: &crate::index::Index<'_>) -> Found<AttachButton> {
    match ix.isa {
        Isa::X86_64 { win64: true } => {}
        Isa::X86_64 { win64: false } => return Err(NOT_ON_LINUX.to_owned()),
        Isa::Aarch64 if ix.image.format == crate::image::Format::MachO => {}
        _ => return Err("only Windows x86-64 and macOS arm64 are supported".to_owned()),
    }
    let arm64 = ix.isa == Isa::Aarch64;
    let composer = ix
        .source("composer.rs")
        .iter()
        .map(|f| f.start)
        .collect::<std::collections::BTreeSet<_>>();
    if composer.is_empty() {
        return Err("no function of composer.rs".to_owned());
    }
    let found = ix
        .heads(HEAD, |head| {
            if arm64 {
                tests_the_pane(head)
            } else {
                head.iter().any(tests_first_word)
            }
        })
        .iter()
        .filter_map(|func| {
            let menu = if arm64 {
                opens_attach_menu(&func.steps())?
            } else {
                opens_menu(&func.flat_steps())?
            };
            func.calls()
                .iter()
                .any(|c| composer.contains(c))
                .then_some((func.start, menu))
        })
        .collect::<Vec<_>>();
    let (click, menu) = crate::only(found, "\"+\" button click")?;
    crate::locate::entry_hookable(ix, click)?;
    let menu = usize::try_from(menu).map_err(|_| "menu slot is negative")?;
    Ok(AttachButton { click, menu })
}

/// `cmp dword [reg], 1`.
fn tests_first_word(step: &Step) -> bool {
    matches!(
        step.op,
        Op::CmpMem {
            offset: 0,
            size: 4,
            value: 1,
            ..
        }
    )
}

/// The slot offset when `steps` clear a menu slot's word and kind and set its shown byte to
/// 0xFF, all on one base register.
fn opens_menu(steps: &[Step]) -> Option<isize> {
    let stores = steps
        .iter()
        .filter_map(|s| match s.op {
            Op::Store {
                value,
                base,
                offset,
                size,
            } => Some((value, base, offset, size)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let found = stores
        .iter()
        .filter(|&&(_, _, offset, size)| size == 8 && SLOT.contains(&offset))
        .filter(|&&(_, base, offset, _)| {
            stores
                .iter()
                .any(|&(_, b, o, s)| b == base && o == offset + KIND && s == 8)
                && stores.iter().any(|&(v, b, o, s)| {
                    b == base && o == offset + SHOWN && s == 1 && v == Value::Imm(0xFF)
                })
        })
        .map(|&(_, _, offset, _)| offset)
        .collect::<std::collections::BTreeSet<_>>();
    match found.len() {
        1 => found.first().copied(),
        _ => None,
    }
}

/// `ldr x8, [x0]; cbz x8, _`: arm64's test of the pane's first word.
fn tests_the_pane(head: &[Step]) -> bool {
    head.windows(2).any(|pair| {
        matches!(
            (pair[0].op, pair[1].native),
            (
                Op::Load { reg, base: 0, offset: 0, size: 8 },
                Native::Arm64(Insn::Cbz { rt, nonzero: false, .. }),
            ) if rt == reg
        )
    })
}

/// [`opens_menu`] on arm64, for the attach menu alone: the kind is stored as 0 too. The shown byte
/// is often past what `strb` reaches, so its offset comes in a register.
fn opens_attach_menu(steps: &[Step]) -> Option<isize> {
    let mut constants = [None::<u64>; 32];
    let mut cleared = std::collections::BTreeSet::<(Reg, isize)>::new();
    let mut shown = Vec::new();
    for step in steps {
        let constant = |reg: Reg| constants[usize::from(reg)];
        match step.op {
            Op::Store {
                value,
                base,
                offset,
                size: 8,
            } if Isa::Aarch64.is_zero(value) => {
                cleared.insert((base, offset));
            }
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 1,
            } if constant(value) == Some(0xFF) => shown.push((base, offset)),
            _ => {}
        }
        if let Native::Arm64(insn) = step.native
            && let Some((value, base, index)) = store_byte_at(insn)
            && constant(value) == Some(0xFF)
            && let Some(offset) = constant(index).and_then(|o| isize::try_from(o).ok())
        {
            shown.push((base, offset));
        }
        for (reg, held) in (0u32..).zip(&mut constants) {
            if step.writes & 1 << reg != 0 {
                *held = None;
            }
        }
        if let Op::Imm { reg, value } = step.op {
            constants[usize::from(reg)] = Some(value);
        }
    }
    let found = shown
        .into_iter()
        .map(|(base, offset)| (base, offset - SHOWN))
        .filter(|&(base, slot)| {
            SLOT.contains(&slot)
                && cleared.contains(&(base, slot))
                && cleared.contains(&(base, slot + KIND))
        })
        .map(|(_, slot)| slot)
        .collect::<std::collections::BTreeSet<_>>();
    match found.len() {
        1 => found.first().copied(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };

    fn steps(bytes: &[u8]) -> Vec<Step> {
        let img = image(Format::Pe, bytes.to_vec());
        op::decode(&img, Isa::X86_64 { win64: true }, BASE, BASE + bytes.len())
    }

    /// The stores of the click on 2.0.101652: `xor eax, eax; mov [rcx+0F00h], rax;
    /// mov [rcx+0F10h], rax; mov byte [rcx+0F38h], 0FFh`.
    const OPEN: [u8; 23] = [
        0x31, 0xc0, // xor eax, eax
        0x48, 0x89, 0x81, 0x00, 0x0f, 0x00, 0x00, // mov [rcx+0F00h], rax
        0x48, 0x89, 0x81, 0x10, 0x0f, 0x00, 0x00, // mov [rcx+0F10h], rax
        0xc6, 0x81, 0x38, 0x0f, 0x00, 0x00, 0xff, // mov byte [rcx+0F38h], 0FFh
    ];

    #[test]
    fn the_menu_slot_comes_from_the_three_stores() {
        assert_eq!(opens_menu(&steps(&OPEN)), Some(0xF00));
    }

    #[test]
    fn a_missing_or_other_store_is_no_match() {
        // Shown byte set to 0 instead of 0xFF.
        let mut other = OPEN;
        other[22] = 0;
        assert_eq!(opens_menu(&steps(&other)), None);
        // The kind stored on another base register (rdx).
        let mut other = OPEN;
        other[11] = 0x82;
        assert_eq!(opens_menu(&steps(&other)), None);
        // No kind store at all.
        assert_eq!(
            opens_menu(&steps(&[&OPEN[..9], &OPEN[16..]].concat())),
            None
        );
    }

    #[test]
    fn the_head_test_is_cmp_dword_rcx_1() {
        assert!(steps(&[0x83, 0x39, 0x01]).iter().any(tests_first_word)); // cmp dword [rcx], 1
        assert!(
            !steps(&[0x83, 0x79, 0x08, 0x01])
                .iter()
                .any(tests_first_word)
        ); // [rcx+8]
        assert!(!steps(&[0x80, 0x39, 0x01]).iter().any(tests_first_word)); // byte
    }

    #[test]
    fn linux_says_why_it_is_missing() {
        let img = image(Format::Elf, vec![0xC3]);
        let ix = crate::index::Index::new(&img, Isa::X86_64 { win64: false });
        assert_eq!(attach_button(&ix), Err(NOT_ON_LINUX.to_owned()));
    }

    /// `str xzr, [x21, #slot]; str xzr, [x21, #kind]; mov w8, #shown; mov w9, #0xff;
    /// strb w9, [x21, x8]`, with the register whose value is the kind's.
    fn opens_on_arm64(kind: u32) -> Vec<u32> {
        let store = |reg: u32, offset: u32| 0xF900_0000 | (offset / 8) << 10 | 21 << 5 | reg;
        let mov = |reg: u32, value: u32| 0x5280_0000 | value << 5 | reg;
        vec![
            store(31, 0x1150),
            store(kind, 0x1160),
            mov(8, 0x1188),
            mov(9, 0xFF),
            0x3820_6800 | 8 << 16 | 21 << 5 | 9,
        ]
    }

    #[test]
    fn the_attach_menu_is_told_from_the_other_one_on_arm64() {
        use crate::index::test_image::arm64;
        let slot = |words: &[u32]| {
            arm64(words, |ix| {
                opens_attach_menu(&ix.func(BASE).unwrap().steps())
            })
        };
        assert_eq!(slot(&opens_on_arm64(31)), Some(0x1150));
        // The other menu's kind is in a register.
        assert_eq!(slot(&opens_on_arm64(8)), None);
        // Hidden, not shown.
        let mut hidden = opens_on_arm64(31);
        hidden[3] = 0x5280_0009;
        assert_eq!(slot(&hidden), None);
    }

    #[test]
    fn the_panes_first_word_is_tested_on_arm64() {
        use crate::index::test_image::arm64;
        let tests =
            |words: &[u32]| arm64(words, |ix| tests_the_pane(&ix.func(BASE).unwrap().steps()));
        // ldr x8, [x0]; cbz x8, +4
        assert!(tests(&[0xF940_0008, 0xB400_0028, 0xD65F_03C0]));
        // cbz x9; ldr x8, [x1]
        assert!(!tests(&[0xF940_0008, 0xB400_0029, 0xD65F_03C0]));
        assert!(!tests(&[0xF940_0028, 0xB400_0028, 0xD65F_03C0]));
    }
}

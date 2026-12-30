//! What decides whether Phoenix animates an emoji, a GIF or a sticker (AlwaysAnimate, P.46).
//!
//! The account's settings (`PreloadedUserSettings.text_and_images`: `animate_emoji`,
//! `gif_auto_play`, `animate_stickers`) are read through one small getter each, shared by the
//! settings page and every view that draws one of them. Each getter reads the pending copy of
//! the settings, then the synced one, and answers the default when neither holds a value:
//!
//! ```text
//! cmp dword [rcx + pending], -1      ; no pending copy?
//! movzx eax, byte [rcx + pending_field]
//! ...
//! cmp dword [rcx + synced], -1       ; no synced copy?
//! movzx ecx, byte [rcx + synced_field]
//! ...
//! setne al                           ; anything but an explicit `false` animates
//! ret
//! ```
//!
//! The sticker one maps `animate_stickers` (0 always, 1 on interaction, 2 never) the same way and
//! answers 0 when unset. Made to answer "animate" (true, or 0 for stickers), the client animates
//! them as if the account said so, while the account's settings, the settings page's switches
//! and what the client saves stay as they are.
//!
//! Game Mode (experiment `2026-08-game-mode`) turns the three off in the views on its own,
//! whatever these getters answer ("This is temporarily off while Game Mode is active"); the
//! plugin turns the experiment off instead (`phoecord-plugins`' `always_animate`), so nothing
//! here touches it.
//!
//! Each patch is a function entry made to answer at once (`push imm8; pop rax; ret`, four bytes),
//! located from code flow on each build, not from one build's bytes: the settings page's rows
//! name their actions (`set-gif`, `set-anim-emoji`), and each row reads its setting's default
//! through a helper calling the getter. Since Canary 2.0.102200 the accessibility page draws the
//! GIF and emoji rows with one function told which of the two it is ([`shared_row_getters`]).
//! That function is read on x86-64 and, a little differently compiled, on arm64
//! ([`shared_row_arm64`]).

use crate::{
    Found,
    arm64::{Insn, cond},
    index::{Func, Index, Isa, Native, Op, Reg, Step, Value},
    locate::CodePatch,
};

/// The action id of the settings page's "Play GIFs when Discord is focused" row.
pub const GIF_ACTION: &[u8] = b"set-gif";
/// The action id of the settings page's "Play animated emoji" row.
pub const EMOJI_ACTION: &[u8] = b"set-anim-emoji";
/// The element ids of the accessibility page's GIF, emoji and sticker rows (Canary 2.0.102200).
pub const GIF_ROW: &[u8] = b"a11y-animate-gifs";
pub const EMOJI_ROW: &[u8] = b"a11y-animate-emoji";
pub const STICKER_ROW: &[u8] = b"a11y-animate-stickers";
/// The largest setting getter: 0x32 and 0x4b bytes on 2.0.101321.
const GETTER_MAX: usize = 0x60;
/// The largest default helper between a row and its getter: 0x52 bytes on 2.0.101321.
const HELPER_MAX: usize = 0x100;
/// How many calls before its action a row's default helper may be.
const ROW_CALLS: usize = 4;

/// `push 1; pop rax; ret`: a `bool` getter that answers true, `rax` whole.
const ANSWER_TRUE: [u8; 4] = [0x6A, 0x01, 0x58, 0xC3];
/// `push 0; pop rax; ret`: the sticker getter answering 0, "always animate".
const ANSWER_ZERO: [u8; 4] = [0x6A, 0x00, 0x58, 0xC3];
/// `mov w0, #1; ret`: the arm64 bool getter answering true.
const ANSWER_TRUE_ARM64: [u8; 8] = [0x20, 0x00, 0x80, 0x52, 0xC0, 0x03, 0x5F, 0xD6];
/// `mov w0, #0; ret`: the arm64 sticker getter answering 0, "always animate".
const ANSWER_ZERO_ARM64: [u8; 8] = [0x00, 0x00, 0x80, 0x52, 0xC0, 0x03, 0x5F, 0xD6];

/// The bytes a true-answering getter's entry is overwritten with, for this ISA.
fn answer_true(ix: &Index<'_>) -> &'static [u8] {
    match ix.isa {
        Isa::Aarch64 => &ANSWER_TRUE_ARM64,
        _ => &ANSWER_TRUE,
    }
}

/// The bytes the sticker getter's entry is overwritten with, for this ISA.
fn answer_zero(ix: &Index<'_>) -> &'static [u8] {
    match ix.isa {
        Isa::Aarch64 => &ANSWER_ZERO_ARM64,
        _ => &ANSWER_ZERO,
    }
}

/// The three setting getters, as addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Getters {
    /// `animate_emoji(&settings) -> bool`.
    pub emoji: usize,
    /// `gif_auto_play(&settings) -> bool`.
    pub gifs: usize,
    /// `animate_stickers(&settings) -> u8` (0 always, 1 on interaction, 2 never).
    pub stickers: usize,
}

/// What kind of setting getter a function is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Getter {
    /// Answers a `bool` (`setne`).
    Bool,
    /// Answers the sticker mode: compares the value with 1 and with 2.
    Stickers,
}

/// What kind of setting getter `func` is, if one: small, no calls, opening on
/// `cmp dword [first argument + _], -1` and ending in `ret`.
pub fn getter_kind(ix: &Index<'_>, func: &Func<'_>) -> Option<Getter> {
    if func.size() > GETTER_MAX {
        return None;
    }
    let arg = ix.isa.arg(0)?;
    let steps = func.steps();
    // The getter opens by reading the settings through its first argument: `cmp dword [arg + _],
    // -1` on x86, and on arm64 a plain load of the pending copy's pointer from the argument (the
    // -1 sentinel is compared a few steps later, after the load, not in one memory compare).
    let opens = match ix.isa {
        Isa::Aarch64 => matches!(steps.first()?.op, Op::Load { base, .. } if base == arg),
        _ => matches!(
            steps.first()?.op,
            Op::CmpMem { base, size: 4, value, .. } if base == arg && value as u32 == u32::MAX
        ),
    };
    if !opens || !matches!(steps.last()?.op, Op::Ret) {
        return None;
    }
    let inside = func.start..func.end;
    if steps.iter().any(|step| match step.op {
        Op::Call(_) => true,
        Op::Jump(target) => !inside.contains(&target),
        _ => false,
    }) {
        return None;
    }
    // `setne al; ret` (x86) or `cset w0, ne; ret` (arm64): the answer is "not an explicit false".
    let ret = ix.isa.ret();
    let setne = steps.len() >= 2
        && match steps[steps.len() - 2].native {
            Native::X86(iced_x86::Mnemonic::Setne) => true,
            Native::Arm64(Insn::Cset { rd, cond: 1 }) => rd == ret,
            _ => false,
        };
    let compares = |v: u64| {
        steps
            .iter()
            .any(|step| matches!(step.op, Op::Cmp { value, .. } if value == v))
    };
    if setne {
        Some(Getter::Bool)
    } else if compares(1) && compares(2) {
        Some(Getter::Stickers)
    } else {
        None
    }
}

/// The getter of kind `kind` that `helper` calls, if it is a small function calling exactly one.
fn helper_getter(ix: &Index<'_>, helper: usize, kind: Getter) -> Option<usize> {
    let func = ix.func(helper).ok()?;
    if func.size() > HELPER_MAX {
        return None;
    }
    let mut getters = func
        .calls()
        .into_iter()
        .filter(|&callee| {
            ix.func(callee)
                .is_ok_and(|g| getter_kind(ix, &g) == Some(kind))
        })
        .collect::<Vec<_>>();
    getters.sort_unstable();
    getters.dedup();
    match getters[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// Where `page` loads the action id `needle`.
fn action_site(ix: &Index<'_>, page: &Func<'_>, needle: &[u8]) -> Found<usize> {
    let bases = ix.literal_bases(needle);
    let sites = page
        .steps()
        .into_iter()
        .filter(|step| matches!(step.op, Op::Addr { target, .. } if bases.contains(&target)))
        .map(|step| step.at)
        .collect::<Vec<_>>();
    crate::only(
        sites,
        &format!("the load of {}", String::from_utf8_lossy(needle)),
    )
}

/// The bool getter a row of `page` reads its default from: the last of the [`ROW_CALLS`] calls
/// before the row's action at `site` (and at or past `after`) whose callee is a helper calling one.
fn row_getter(ix: &Index<'_>, page: &Func<'_>, site: usize, after: usize) -> Found<usize> {
    page.calls_at()
        .into_iter()
        .filter(|&(at, _)| after <= at && at < site)
        .rev()
        .take(ROW_CALLS)
        .find_map(|(_, callee)| helper_getter(ix, callee, Getter::Bool))
        .ok_or_else(|| format!("no setting getter is read before the action at {site:#x}"))
}

/// The one sticker-shaped getter `func` calls.
fn sticker_callee(ix: &Index<'_>, func: &Func<'_>) -> Found<usize> {
    let mut stickers = func
        .calls()
        .into_iter()
        .filter(|&callee| {
            ix.func(callee)
                .is_ok_and(|g| getter_kind(ix, &g) == Some(Getter::Stickers))
        })
        .collect::<Vec<_>>();
    stickers.sort_unstable();
    stickers.dedup();
    crate::one("the sticker setting getter", &stickers)
}

/// The three setting getters, from the settings page's rows: rows naming their actions
/// ([`action_row_getters`]), or one function drawing both the GIF and the emoji row
/// ([`shared_row_getters`]).
pub fn getters(ix: &Index<'_>) -> Found<Getters> {
    action_row_getters(ix)
        .or_else(|actions| shared_row_getters(ix).map_err(|shared| format!("{actions}; {shared}")))
}

/// The getters where each row names its action.
///
/// The page is the one function loading both [`GIF_ACTION`] and [`EMOJI_ACTION`]. Each row
/// reads its setting's default, when the account holds none, through a small helper calling the
/// setting's getter, a few calls before loading its action id; the emoji row comes after the GIF
/// row. The sticker row reads the sticker getter itself: the one sticker-shaped callee of the
/// page.
fn action_row_getters(ix: &Index<'_>) -> Found<Getters> {
    let page = ix.literal(EMOJI_ACTION).one("the animated emoji row")?;
    let gif_site = action_site(ix, &page, GIF_ACTION)?;
    let emoji_site = action_site(ix, &page, EMOJI_ACTION)?;
    if gif_site > emoji_site {
        return Err("the GIF row comes after the emoji row".into());
    }
    let gifs = row_getter(ix, &page, gif_site, page.start)?;
    let emoji = row_getter(ix, &page, emoji_site, gif_site)?;
    if gifs == emoji {
        return Err(format!("the GIF and emoji rows read one getter {gifs:#x}"));
    }
    let stickers = sticker_callee(ix, &page)?;
    Ok(Getters {
        emoji,
        gifs,
        stickers,
    })
}

/// How many instructions around a test of the row's kind belong to the choice it makes.
const CHOICE: usize = 8;

/// The getters where one function draws the GIF and the emoji row, told by a bool which one it
/// is (Canary 2.0.102200, Windows and Linux):
///
/// ```text
/// test r15b, r15b             ; the emoji row?
/// je gifs
/// call animate_emoji
/// jmp next
/// gifs:
/// call gif_auto_play
/// next:
/// ...
/// lea rax, [a11y-animate-emoji]
/// lea rsi, [a11y-animate-gifs]
/// test bl, bl                 ; the same bool, from its stack slot
/// cmovne rsi, rax
/// ```
///
/// The row's id says which value of the bool is the emoji row, and so which getter is which:
/// the two getters look alike, and their order in the code proves nothing. The sticker row is a
/// function of its own, loading [`STICKER_ROW`]; its one sticker-shaped callee is the getter.
fn shared_row_getters(ix: &Index<'_>) -> Found<Getters> {
    use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
    let row = ix.literal(EMOJI_ROW).one("the GIF and emoji row")?;
    if ix.isa == Isa::Aarch64 {
        let (emoji, gifs) = shared_row_arm64(ix, &row)?;
        let stickers = sticker_callee(ix, &ix.literal(STICKER_ROW).one("the sticker row")?)?;
        return Ok(Getters {
            emoji,
            gifs,
            stickers,
        });
    }
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return Err("the row drawing GIFs and emoji is read on x86-64 and arm64 only".into());
    }
    let (gif_ids, emoji_ids) = (ix.literal_bases(GIF_ROW), ix.literal_bases(EMOJI_ROW));
    let code = ix
        .image
        .read(row.start, row.size())
        .ok_or_else(|| format!("{row:?} is unmapped"))?;
    let insns = Decoder::with_ip(64, code, row.start as u64, DecoderOptions::NONE)
        .into_iter()
        .collect::<Vec<Instruction>>();
    // `test r8, r8`: the byte register tested.
    let tested = |insn: &Instruction| {
        (insn.mnemonic() == Mnemonic::Test
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Register
            && insn.op0_register() == insn.op1_register()
            && insn.op0_register().size() == 1)
            .then(|| insn.op0_register())
    };
    let calls = row.calls_at();
    let getter_after = |at: usize| {
        let (_, callee) = insns[at..]
            .iter()
            .take(2)
            .find_map(|insn| calls.iter().find(|call| call.0 == insn.ip() as usize))?;
        let func = ix.func(*callee).ok()?;
        (getter_kind(ix, &func) == Some(Getter::Bool)).then_some(*callee)
    };

    // The getter read with the bool set, the one read with it clear, and where the bool is.
    let mut choices = Vec::new();
    for (at, pair) in insns.windows(2).enumerate() {
        let (Some(flag), Mnemonic::Je | Mnemonic::Jne) = (tested(&pair[0]), pair[1].mnemonic())
        else {
            continue;
        };
        let Ok(taken) = insns.binary_search_by_key(&pair[1].near_branch_target(), |i| i.ip())
        else {
            continue;
        };
        let (Some(next), Some(taken)) = (getter_after(at + 2), getter_after(taken)) else {
            continue;
        };
        choices.push(if pair[1].mnemonic() == Mnemonic::Je {
            (next, taken, flag, at)
        } else {
            (taken, next, flag, at)
        });
    }
    let &(set, clear, flag, chosen) = match &choices[..] {
        [one] => one,
        _ => {
            return Err(format!(
                "{row:?} chooses between two getters {} times",
                choices.len()
            ));
        }
    };
    if set == clear {
        return Err(format!("the GIF and emoji rows read one getter {set:#x}"));
    }

    let slot = |insn: &Instruction| {
        (
            insn.memory_base(),
            insn.memory_index(),
            insn.memory_displacement64(),
        )
    };
    let writes = |insn: &Instruction, reg: Register| {
        insn.op0_kind() == OpKind::Register
            && insn.op0_register().full_register() == reg.full_register()
            && !matches!(insn.mnemonic(), Mnemonic::Test | Mnemonic::Cmp)
    };
    // Whether `reg`, tested at `at`, holds the bool: the register the getters were chosen by, or
    // a copy read back from the slot that one was spilled to.
    let is_flag = |reg: Register, at: usize| {
        let Some(last) = insns[..at].iter().rev().find(|insn| writes(insn, reg)) else {
            return false;
        };
        if reg == flag && last.ip() < insns[chosen].ip() {
            return true;
        }
        last.mnemonic() == Mnemonic::Mov
            && last.op1_kind() == OpKind::Memory
            && insns[..at].iter().any(|insn| {
                insn.mnemonic() == Mnemonic::Mov
                    && insn.op0_kind() == OpKind::Memory
                    && insn.op1_kind() == OpKind::Register
                    && insn.op1_register().full_register() == flag.full_register()
                    && slot(insn) == slot(last)
            })
    };
    // Whether the row picks the emoji id (`true`) or the GIF id (`false`) with the bool set, at
    // each place it picks one.
    let mut set_is_emoji = Vec::new();
    for (at, pair) in insns.windows(2).enumerate() {
        let (Some(reg), Mnemonic::Cmovne | Mnemonic::Cmove) =
            (tested(&pair[0]), pair[1].mnemonic())
        else {
            continue;
        };
        if pair[1].op1_kind() != OpKind::Register {
            continue;
        }
        let id = |reg: Register| {
            let load = insns[at.saturating_sub(CHOICE)..at]
                .iter()
                .rev()
                .find(|insn| writes(insn, reg))?;
            if load.mnemonic() != Mnemonic::Lea || !load.is_ip_rel_memory_operand() {
                return None;
            }
            let target = load.ip_rel_memory_address() as usize;
            match (gif_ids.contains(&target), emoji_ids.contains(&target)) {
                (true, false) => Some(false),
                (false, true) => Some(true),
                _ => None,
            }
        };
        let (Some(kept), Some(moved)) = (id(pair[1].op0_register()), id(pair[1].op1_register()))
        else {
            continue;
        };
        if kept == moved || !is_flag(reg, at) {
            return Err(format!("{row:?} picks its id by something else at {at}"));
        }
        set_is_emoji.push(if pair[1].mnemonic() == Mnemonic::Cmovne {
            moved
        } else {
            kept
        });
    }
    set_is_emoji.sort_unstable();
    set_is_emoji.dedup();
    let (emoji, gifs) = match crate::one("the row's id", &set_is_emoji)? {
        true => (set, clear),
        false => (clear, set),
    };
    let stickers = sticker_callee(ix, &ix.literal(STICKER_ROW).one("the sticker row")?)?;
    Ok(Getters {
        emoji,
        gifs,
        stickers,
    })
}

/// The emoji and the GIF getter that `row` chooses between on arm64 (macOS Canary 2.0.102242):
///
/// ```text
/// tbz  w20, #0, gifs          ; the emoji row?
/// add  x0, settings, #field
/// bl   animate_emoji
/// b    next
/// gifs:
/// add  x0, settings, #field
/// bl   gif_auto_play
/// next:
/// ...
/// cmp  w20, #0                ; the same bool, maybe back from its stack slot
/// ...
/// csel x22, emoji_id, gif_id, ne
/// ```
///
/// As on x86-64, which getter is which comes from the ids alone.
fn shared_row_arm64(ix: &Index<'_>, row: &Func<'_>) -> Found<(usize, usize)> {
    let (gif_ids, emoji_ids) = (ix.literal_bases(GIF_ROW), ix.literal_bases(EMOJI_ROW));
    let steps = row.steps();
    let getter_after = |at: usize| {
        let callee = steps
            .get(at..)?
            .iter()
            .take(2)
            .find_map(|step| match step.op {
                Op::Call(target) => row.through_outlined(target),
                _ => None,
            })?;
        let func = ix.func(callee).ok()?;
        (getter_kind(ix, &func) == Some(Getter::Bool)).then_some(callee)
    };

    // The getter read with the bool set, the one read with it clear, and where the bool is.
    let mut choices = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let (flag, nonzero, target) = match step.native {
            Native::Arm64(Insn::Tbz {
                rt,
                bit: 0,
                nonzero,
                target,
            })
            | Native::Arm64(Insn::Cbz {
                rt,
                nonzero,
                target,
            }) => (rt, nonzero, target),
            _ => continue,
        };
        let Ok(taken) = steps.binary_search_by_key(&target, |step| step.at) else {
            continue;
        };
        let (Some(next), Some(taken)) = (getter_after(at + 1), getter_after(taken)) else {
            continue;
        };
        choices.push(if nonzero {
            (taken, next, flag, at)
        } else {
            (next, taken, flag, at)
        });
    }
    let &[(set, clear, flag, chosen)] = &choices[..] else {
        return Err(format!(
            "{row:?} chooses between two getters {} times",
            choices.len()
        ));
    };
    if set == clear {
        return Err(format!("the GIF and emoji rows read one getter {set:#x}"));
    }

    // Whether the row picks the emoji id (`true`) or the GIF id with the bool set, at each place
    // it picks one.
    let mut set_is_emoji = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let Native::Arm64(Insn::Other(word)) = step.native else {
            continue;
        };
        let Some((yes, no, when)) = csel(word) else {
            continue;
        };
        let near = &steps[at.saturating_sub(CHOICE)..at];
        let id = |reg: Reg| {
            let load = near.iter().rev().find(|step| step.writes & 1 << reg != 0)?;
            let Op::Addr { target, .. } = load.op else {
                return None;
            };
            match (gif_ids.contains(&target), emoji_ids.contains(&target)) {
                (true, false) => Some(false),
                (false, true) => Some(true),
                _ => None,
            }
        };
        let (Some(yes), Some(no)) = (id(yes), id(no)) else {
            continue;
        };
        let tested = near
            .iter()
            .rposition(|step| sets_flags(ix, step))
            .map(|back| at - near.len() + back)
            .filter(|&test| match steps[test].op {
                Op::Cmp { reg, value: 0 } => holds_flag(ix.isa, &steps, reg, test, flag, chosen),
                _ => false,
            });
        if yes == no || tested.is_none() {
            return Err(format!("{row:?} picks its id by something else at {at}"));
        }
        // `ne`: the bool is set.
        set_is_emoji.push(match when {
            cond::NE => yes,
            cond::EQ => no,
            _ => return Err(format!("{row:?} picks its id by condition {when}")),
        });
    }
    set_is_emoji.sort_unstable();
    set_is_emoji.dedup();
    Ok(if crate::one("the row's id", &set_is_emoji)? {
        (set, clear)
    } else {
        (clear, set)
    })
}

/// `(rn, rm, cond)` of a 64-bit `csel rd, rn, rm, cond`: `rn` where `cond` holds.
pub(crate) fn csel(word: u32) -> Option<(Reg, Reg, u8)> {
    let field = |shift: u32, mask: u32| (word >> shift & mask) as u8;
    (word & 0xFFE0_0C00 == 0x9A80_0000).then(|| (field(5, 31), field(16, 31), field(12, 15)))
}

/// Whether `step` may change the flags a `csel` after it reads: a compare or any other arm64
/// instruction with an `s` form, a conditional or floating-point compare, or a call.
fn sets_flags(ix: &Index<'_>, step: &Step) -> bool {
    let Some(word) = ix.image.read_u32(step.at) else {
        return true;
    };
    crate::index::flow::calls(step)
        // adds, subs: immediate, shifted or extended register.
        || word & 0x3F00_0000 == 0x3100_0000
        || word & 0x3F00_0000 == 0x2B00_0000
        // ands: immediate; ands, bics: shifted register.
        || word & 0x7F80_0000 == 0x7200_0000
        || word & 0x7F00_0000 == 0x6A00_0000
        // adcs, sbcs, ccmn, ccmp.
        || word & 0x3FE0_0000 == 0x3A00_0000
        || word & 0x3FE0_0000 == 0x3A40_0000
        // fcmp, fccmp.
        || word & 0xFF20_FC07 == 0x1E20_2000
        || word & 0xFF20_0C00 == 0x1E20_0400
}

/// Whether `reg` at step `at` holds the bool `flag` held at step `chosen`: it is that register,
/// left alone since, or a copy of it, moved or read back from the slot it was spilled to.
fn holds_flag(isa: Isa, steps: &[Step], reg: Reg, at: usize, flag: Reg, chosen: usize) -> bool {
    let Some(last) = steps[..at].iter().rposition(|step| {
        step.writes & 1 << reg != 0
            || isa.caller_saved() & 1 << reg != 0 && crate::index::flow::calls(step)
    }) else {
        return false;
    };
    if last < chosen {
        return reg == flag;
    }
    let slot = match steps[last].op {
        Op::Move { src, .. } => return holds_flag(isa, steps, src, last, flag, chosen),
        Op::Load {
            base, offset, size, ..
        } if base == isa.sp() => (offset, size),
        Op::LoadPair {
            regs: [first, _],
            base,
            offset,
            size,
        } if base == isa.sp() => {
            let by = if first == reg { 0 } else { isize::from(size) };
            (offset + by, size)
        }
        _ => return false,
    };
    // What the last store to that slot put there.
    steps[..last]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(store, step)| {
            let value = match step.op {
                Op::Store {
                    value: Value::Reg(value),
                    base,
                    offset,
                    size,
                } if base == isa.sp() && (offset, size) == slot => value,
                Op::StorePair {
                    values: [first, second],
                    base,
                    offset,
                    size,
                } if base == isa.sp() && size == slot.1 => {
                    if offset == slot.0 {
                        first
                    } else if offset + isize::from(size) == slot.0 {
                        second
                    } else {
                        return None;
                    }
                }
                _ => return None,
            };
            Some(holds_flag(isa, steps, value, store, flag, chosen))
        })
        == Some(true)
}

/// The patch making `func` answer at once with `answer`, refused when a branch of it lands in the
/// bytes it replaces.
fn entry_patch(ix: &Index<'_>, func: usize, answer: &[u8]) -> Found<CodePatch> {
    let steps = ix.func(func)?.steps();
    let inside = steps.iter().any(|step| match step.op {
        Op::Branch(target) | Op::Jump(target) => (func + 1..func + answer.len()).contains(&target),
        _ => false,
    });
    if inside {
        return Err(format!(
            "a branch of {func:#x} lands in its first {} bytes",
            answer.len()
        ));
    }
    CodePatch::at(ix, func, answer)
}

/// The `animate_emoji` getter answering true.
pub fn emoji_patch(ix: &Index<'_>) -> Found<CodePatch> {
    entry_patch(ix, getters(ix)?.emoji, answer_true(ix))
}

/// The `gif_auto_play` getter answering true.
pub fn gif_patch(ix: &Index<'_>) -> Found<CodePatch> {
    entry_patch(ix, getters(ix)?.gifs, answer_true(ix))
}

/// The `animate_stickers` getter answering 0, "always animate".
pub fn sticker_patch(ix: &Index<'_>) -> Found<CodePatch> {
    entry_patch(ix, getters(ix)?.stickers, answer_zero(ix))
}

/// The id template only the profile header loads: its banner's element id,
/// `profile-banner-now-{}-{}`.
pub const HEADER_BANNER: &[u8] = b"profile-banner-now-";
/// The largest hover gate: 0x3d bytes on Stable 2.0.101652.
const GATE_MAX: usize = 0x60;
/// How many instructions into the gate its `or` may sit.
const GATE_HEAD: usize = 12;

/// The hover gate's `or` and what replaces it, if `func` is the gate.
///
/// Phoenix decides whether a profile's banner (and the hexagon perks modal's) plays without the
/// pointer on it with one small function of the media policy,
/// `(policy, hover_only: bool, hovered: bool) -> bool`:
///
/// ```text
/// mov ebx, r8d                ; hovered
/// mov al, byte [rcx + 0x15]   ; the policy's "animation off" byte
/// or dl, al                   ; hover_only, or off
/// je policy                   ; neither: ask the policy
/// xor al, 1
/// and bl, al                  ; hovered, unless off
/// jmp done
/// policy:
/// call resolve                ; the policy's effective flags
/// cmp byte [flags + 0xd], 1   ; GIFs autoplay (`gif_auto_play`)
/// jne done
/// mov bl, byte [policy + 0x12]
/// done:
/// mov eax, ebx
/// ```
///
/// The profile header passes `hover_only` for the DM's user profile panel while the panel is not
/// hovered, so its banner keeps the still picture there whatever the policy says (#1010); every
/// other caller passes `false`. `or dl, al` becomes `test al, al` (with a `nop` if shorter): the
/// branch then depends on the "off" byte alone, as it does for those other callers, and the
/// panel's banner follows the policy (with AlwaysAnimate on, `gif_auto_play` answers true).
/// `rbx`, `hovered` and the "off" path are left as they are.
///
/// arm64 has the same function (macOS 2.0.102170 and 2.0.102275, see [`arm64_hover_or`]).
fn hover_gate_or(ix: &Index<'_>, func: &Func<'_>) -> Option<(usize, Vec<u8>)> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};
    if func.size() > GATE_MAX {
        return None;
    }
    let mut calls = func.calls();
    calls.dedup();
    if calls.len() != 1 {
        return None;
    }
    if ix.isa == Isa::Aarch64 {
        let code = ix.image.read(func.start, func.size())?;
        let words: Vec<u32> = code
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&word| u32::from_le_bytes(word))
            .collect();
        let (at, patched) = arm64_hover_or(&words)?;
        return Some((func.start + 4 * at, patched.to_le_bytes().to_vec()));
    }
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return None;
    }
    let (policy, hover_only) = (ix.isa.arg(0)?, ix.isa.arg(1)?);
    let gpr = |r: Register| {
        let full = r.full_register();
        full.is_gpr64().then(|| full.number() as u8)
    };
    let byte_reg = |r: Register| {
        r.size() == 1 && !matches!(r, Register::AH | Register::CH | Register::DH | Register::BH)
    };
    let code = ix.image.read(func.start, func.size())?;
    let mut decoder = Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE);
    // The register holding the policy's byte, once loaded.
    let mut off = None;
    for _ in 0..GATE_HEAD {
        if !decoder.can_decode() {
            break;
        }
        let insn = decoder.decode();
        if insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Memory
            && byte_reg(insn.op0_register())
            && insn.memory_index() == Register::None
            && gpr(insn.memory_base()) == Some(policy)
        {
            off = gpr(insn.op0_register());
            continue;
        }
        if insn.mnemonic() != Mnemonic::Or {
            continue;
        }
        let loaded = off?;
        let regs = insn.op0_kind() == OpKind::Register && insn.op1_kind() == OpKind::Register;
        if !regs
            || !byte_reg(insn.op0_register())
            || !byte_reg(insn.op1_register())
            || gpr(insn.op0_register()) != Some(hover_only)
            || gpr(insn.op1_register()) != Some(loaded)
        {
            return None;
        }
        // The `or` decides the branch right after it.
        if !decoder.can_decode() || decoder.decode().mnemonic() != Mnemonic::Je {
            return None;
        }
        // `test r8, r8`: `84 /r` with both operands the loaded register, a REX prefix for
        // `spl`..`dil` and `r8b`..`r15b`.
        let low = loaded & 7;
        let mut test = Vec::with_capacity(3);
        if loaded >= 4 {
            test.push(0x40 | if loaded >= 8 { 0b101 } else { 0 });
        }
        test.extend([0x84, 0xC0 | (low << 3) | low]);
        let len = insn.len();
        if test.len() > len {
            return None;
        }
        test.resize(len, 0x90);
        return Some((insn.ip() as usize, test));
    }
    None
}

/// The `orr` of an arm64 hover gate and what replaces it:
///
/// ```text
/// ldrb w8, [x0, #0x15]   ; the policy's "animation off" byte
/// orr w9, w1, w8         ; hover_only, or off      -> mov w9, w8
/// tbz w9, #0, policy     ; neither: ask the policy
/// eor w8, w8, #1
/// and w19, w19, w8       ; hovered, unless off
/// ```
///
/// The answer keeps its register, and `w8`, which the "off" path reads, stays as it was.
fn arm64_hover_or(code: &[u32]) -> Option<(usize, u32)> {
    code.windows(4)
        .take(GATE_HEAD)
        .enumerate()
        .find_map(|(at, w)| {
            let off = w[0] & 0x1F;
            let either = w[1] & 0x1F;
            let (a, b) = (w[1] >> 5 & 0x1F, w[1] >> 16 & 0x1F);
            let gate = w[0] & 0xFFC0_03E0 == 0x3940_0000
                && w[1] & 0xFFE0_FC00 == 0x2A00_0000
                && off != 1
                && [(a, b), (b, a)].contains(&(1, off))
                && w[2] & 0xFFF8_001F == 0x3600_0000 | either
                // `eor wN, off, #1`
                && w[3] & 0xFFFF_FFE0 == 0x5200_0000 | off << 5;
            // `orr either, wzr, off`
            gate.then_some((at + 1, 0x2A00_03E0 | off << 16 | either))
        })
}

/// The hover gate (see [`hover_gate_or`]): the one callee of the profile header, the function
/// loading [`HEADER_BANNER`], shaped as the gate.
pub fn hover_gate(ix: &Index<'_>) -> Found<usize> {
    let header = ix.literal(HEADER_BANNER).one("the profile header")?;
    let mut gates = header
        .calls()
        .into_iter()
        .filter(|&callee| {
            ix.func(callee)
                .ok()
                .and_then(|f| hover_gate_or(ix, &f))
                .is_some()
        })
        .collect::<Vec<_>>();
    gates.sort_unstable();
    gates.dedup();
    crate::one("the banner's hover gate", &gates)
}

/// AlwaysAnimate on the DM's user profile panel (#1010): the hover gate's `or` made a `test`, so
/// the panel's banner plays without the pointer on it, as on the other profile surfaces.
pub fn hover_patch(ix: &Index<'_>) -> Found<CodePatch> {
    let gate = hover_gate(ix)?;
    let (site, test) =
        hover_gate_or(ix, &ix.func(gate)?).ok_or_else(|| format!("{gate:#x} is no hover gate"))?;
    CodePatch::at(ix, site, &test)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{DataHits, Format, Image, Pdata, Segment};
    use std::borrow::Cow;

    const BASE: usize = 0x1_4000_0000;
    const TEXT: usize = BASE + 0x1000;
    const DATA: usize = BASE + 0x8000;
    const PDATA: usize = BASE + 0x9000;
    /// Room for one stand-in function per slot.
    const SLOT: usize = 0x80;
    /// The action ids, in the data segment.
    const GIF_AT: usize = DATA;
    const EMOJI_AT: usize = DATA + 0x11;

    /// Code with `rel32` operands resolved against where it sits.
    struct Code {
        at: usize,
        bytes: Vec<u8>,
    }

    impl Code {
        fn new(slot: usize) -> Code {
            Code {
                at: TEXT + slot * SLOT,
                bytes: Vec::new(),
            }
        }
        fn raw(mut self, bytes: &[u8]) -> Code {
            self.bytes.extend_from_slice(bytes);
            self
        }
        /// `opcode rel32` reaching `target`.
        fn rel(mut self, opcode: &[u8], target: usize) -> Code {
            self.bytes.extend_from_slice(opcode);
            let next = self.at + self.bytes.len() + 4;
            self.bytes
                .extend((target as i64 - next as i64).to_le_bytes()[..4].iter());
            self
        }
        fn call(self, slot: usize) -> Code {
            self.rel(&[0xE8], TEXT + slot * SLOT)
        }
        /// `lea rdx, [rip + target]`.
        fn lea(self, target: usize) -> Code {
            self.rel(&[0x48, 0x8D, 0x15], target)
        }
    }

    /// A bool setting getter reading `field`: `cmp dword [rcx + 0x100], -1; movzx eax, byte
    /// [rcx + field]; mov edx, 2; cmove eax, edx; cmp al, 2; setne al; ret`.
    fn bool_getter(slot: usize, field: u8) -> Code {
        Code::new(slot)
            .raw(&[0x83, 0xB9, 0x00, 0x01, 0x00, 0x00, 0xFF])
            .raw(&[0x0F, 0xB6, 0x81, field, 0x01, 0x00, 0x00])
            .raw(&[0xBA, 0x02, 0x00, 0x00, 0x00, 0x0F, 0x44, 0xC2])
            .raw(&[0x3C, 0x02, 0x0F, 0x95, 0xC0, 0xC3])
    }

    /// The sticker getter: `cmp dword [rcx + 0x100], -1; mov eax, [rcx + 0x124]; cmp eax, 2;
    /// sete cl; cmp eax, 1; cmove ecx, eax; mov eax, ecx; ret`.
    fn sticker_getter(slot: usize) -> Code {
        Code::new(slot)
            .raw(&[0x83, 0xB9, 0x00, 0x01, 0x00, 0x00, 0xFF])
            .raw(&[0x8B, 0x81, 0x24, 0x01, 0x00, 0x00])
            .raw(&[0x83, 0xF8, 0x02, 0x0F, 0x94, 0xC1])
            .raw(&[0x83, 0xF8, 0x01, 0x0F, 0x44, 0xC8, 0x89, 0xC8, 0xC3])
    }

    /// The stand-in client: three getters, a default helper each for the GIF and emoji rows, the
    /// override reader (a tail call, as on 2.0.101321) and the settings page, which calls the
    /// reader with the kinds 0, 1 and 2 (`xor edx, edx`, `mov dl, 1`, `mov dl, 2`).
    /// `emoji_first` swaps the rows on the page; `kinds` are the reader calls' kinds.
    fn image(emoji_first: bool, kinds: &[u8]) -> Image<'static> {
        let (gif, emoji, sticker, gif_help, emoji_help) = (0, 1, 2, 3, 4);
        let (page, reader, other) = (5, 6, 7);
        let mut rows = [(gif_help, GIF_AT), (emoji_help, EMOJI_AT)];
        if emoji_first {
            rows.reverse();
        }
        let mut page_code = Code::new(page);
        for &kind in kinds {
            page_code = match kind {
                0 => page_code.raw(&[0x31, 0xD2]),
                k => page_code.raw(&[0xB2, k]),
            }
            .call(reader);
        }
        for (help, action) in rows {
            page_code = page_code.call(help).call(other).lea(action);
        }
        let funcs = vec![
            bool_getter(gif, 0x20),
            bool_getter(emoji, 0x23),
            sticker_getter(sticker),
            Code::new(gif_help).call(gif).raw(&[0xC3]),
            Code::new(emoji_help).call(emoji).raw(&[0xC3]),
            page_code.call(sticker).raw(&[0xC3]),
            // `mov eax, edx; movzx edx, word [rcx + 0xa]; jmp other`.
            Code::new(reader)
                .raw(&[0x89, 0xD0, 0x0F, 0xB7, 0x51, 0x0A])
                .rel(&[0xE9], TEXT + other * SLOT),
            Code::new(other).raw(&[0xC3]),
        ];
        let mut data = vec![0u8; 0x80];
        data[..GIF_ACTION.len()].copy_from_slice(GIF_ACTION);
        data[0x11..0x11 + EMOJI_ACTION.len()].copy_from_slice(EMOJI_ACTION);
        build(&funcs, data)
    }

    /// The stand-in image of `funcs`, one per slot, and `data`.
    fn build(funcs: &[Code], data: Vec<u8>) -> Image<'static> {
        let mut text = vec![0xCCu8; funcs.len() * SLOT];
        let mut pdata = Vec::new();
        for f in funcs {
            let off = f.at - TEXT;
            text[off..off + f.bytes.len()].copy_from_slice(&f.bytes);
            pdata.extend(((f.at - BASE) as u32).to_le_bytes());
            pdata.extend(((f.at + f.bytes.len() - BASE) as u32).to_le_bytes());
            pdata.extend(0u32.to_le_bytes());
        }
        let len = pdata.len();
        let seg = |addr, bytes: Vec<u8>, executable| Segment {
            addr,
            bytes: Cow::Owned(bytes),
            executable,
            writable: false,
        };
        Image {
            path: "mock.exe".into(),
            format: Format::Pe,
            build_id: None,
            segments: vec![
                seg(TEXT, text, true),
                seg(DATA, data, false),
                seg(PDATA, pdata, false),
            ],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: Pdata::new(0x8664, BASE, PDATA, len),
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        }
    }

    fn index(emoji_first: bool) -> &'static Index<'static> {
        indexed(emoji_first, &[0, 1, 2])
    }

    fn indexed(emoji_first: bool, kinds: &[u8]) -> &'static Index<'static> {
        let image = Box::leak(Box::new(image(emoji_first, kinds)));
        Box::leak(Box::new(Index::new(image, Isa::X86_64 { win64: true })))
    }

    #[test]
    fn the_getters_come_from_the_settings_rows() {
        let ix = index(false);
        let found = getters(ix);
        assert_eq!(
            found,
            Ok(Getters {
                gifs: TEXT,
                emoji: TEXT + SLOT,
                stickers: TEXT + 2 * SLOT,
            })
        );
        let kind = |slot: usize| getter_kind(ix, &ix.func(TEXT + slot * SLOT).unwrap());
        assert_eq!(kind(0), Some(Getter::Bool));
        assert_eq!(kind(2), Some(Getter::Stickers));
        assert_eq!(kind(3), None, "a helper calls out");
        assert_eq!(kind(6), None, "the override reader tests no settings");
    }

    #[test]
    fn each_patch_answers_animate_at_the_entry() {
        let ix = index(false);
        let yes = [0x6A, 0x01, 0x58, 0xC3];
        for (patch, site) in [(emoji_patch(ix), TEXT + SLOT), (gif_patch(ix), TEXT)] {
            let patch = patch.unwrap();
            assert_eq!((patch.site, patch.len), (site, 4));
            assert_eq!(patch.patched[..4], yes);
        }
        let sticker = sticker_patch(ix).unwrap();
        assert_eq!(sticker.site, TEXT + 2 * SLOT);
        assert_eq!(sticker.patched[..4], [0x6A, 0x00, 0x58, 0xC3]);
        assert_eq!(sticker.shipped[..4], [0x83, 0xB9, 0x00, 0x01]);
    }

    #[test]
    fn rows_in_another_order_are_refused() {
        let ix = index(true);
        assert!(getters(ix).is_err());
        assert!(emoji_patch(ix).is_err());
    }

    /// Canary 2.0.102200: one function draws the GIF and the emoji row, the sticker row is another.
    /// `flag_jump` is the jump over the first getter (`je` 0x74, `jne` 0x75), `cmov` the second
    /// byte of the id's `cmovcc` (`cmovne` 0x45), `reload` the slot the bool is read back from.
    fn shared_index(flag_jump: u8, cmov: u8, reload: u8) -> &'static Index<'static> {
        const STICKER_AT: usize = DATA + 0x30;
        let (gif, emoji, sticker, row, sticker_row) = (0, 1, 2, 3, 4);
        let funcs = vec![
            bool_getter(gif, 0x20),
            bool_getter(emoji, 0x23),
            sticker_getter(sticker),
            Code::new(row)
                // mov r15b, [rdi + 0x50]; mov [rbp + 0x79], r15b; test r15b, r15b; jcc +7
                .raw(&[0x44, 0x8A, 0x7F, 0x50, 0x44, 0x88, 0x7D, 0x79])
                .raw(&[0x45, 0x84, 0xFF, flag_jump, 0x07])
                .call(emoji)
                // jmp +5
                .raw(&[0xEB, 0x05])
                .call(gif)
                // lea rax, [emoji id]; lea rsi, [gif id]
                .rel(&[0x48, 0x8D, 0x05], EMOJI_AT)
                .rel(&[0x48, 0x8D, 0x35], GIF_AT)
                // mov bl, [rbp + reload]; test bl, bl; cmovcc rsi, rax; ret
                .raw(&[0x8A, 0x5D, reload, 0x84, 0xDB])
                .raw(&[0x48, 0x0F, cmov, 0xF0, 0xC3]),
            Code::new(sticker_row)
                .lea(STICKER_AT)
                .call(sticker)
                .raw(&[0xC3]),
        ];
        let mut data = vec![0u8; 0x80];
        data[0x30..0x30 + STICKER_ROW.len()].copy_from_slice(STICKER_ROW);
        // The ids are longer than the actions: the emoji one starts where the GIF one ends.
        data[..GIF_ROW.len()].copy_from_slice(GIF_ROW);
        let emoji = EMOJI_AT - DATA;
        data[emoji..emoji + EMOJI_ROW.len()].copy_from_slice(EMOJI_ROW);
        let image = Box::leak(Box::new(build(&funcs, data)));
        Box::leak(Box::new(Index::new(image, Isa::X86_64 { win64: true })))
    }

    #[test]
    fn one_row_for_gifs_and_emoji_is_told_apart_by_its_id() {
        let (first, second, stickers) = (TEXT, TEXT + SLOT, TEXT + 2 * SLOT);
        let found = |jump, cmov| getters(shared_index(jump, cmov, 0x79));
        let as_built = Ok(Getters {
            gifs: first,
            emoji: second,
            stickers,
        });
        let swapped = Ok(Getters {
            gifs: second,
            emoji: first,
            stickers,
        });
        // je and cmovne, as Canary 2.0.102200 has them; both turned round say the same.
        assert_eq!(found(0x74, 0x45), as_built);
        assert_eq!(found(0x75, 0x44), as_built);
        // One of them turned round: the other getter is the emoji one.
        assert_eq!(found(0x75, 0x45), swapped);
        assert_eq!(found(0x74, 0x44), swapped);
    }

    #[test]
    fn an_id_picked_by_another_bool_says_nothing() {
        assert!(getters(shared_index(0x74, 0x45, 0x7A)).is_err());
    }

    /// Where the header's id template sits.
    const HEADER_AT: usize = DATA + 0x20;

    /// The hover gate as Stable 2.0.101652 compiles it, `or` at `+0xd`, calling `resolve`; `or`
    /// is the two bytes of its `or`.
    fn gate(slot: usize, or: [u8; 2], resolve: usize) -> Code {
        Code::new(slot)
            .raw(&[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x44, 0x89, 0xC3])
            .raw(&[0x8A, 0x41, 0x15])
            .raw(&or)
            .raw(&[0x74, 0x06, 0x34, 0x01, 0x20, 0xC3, 0xEB, 0x1C])
            .raw(&[0x48, 0x89, 0xCE, 0x48, 0x8D, 0x7C, 0x24, 0x28])
            .raw(&[0x48, 0x89, 0xF9, 0x48, 0x89, 0xF2])
            .call(resolve)
            .raw(&[0x80, 0x7F, 0x0D, 0x01, 0x75, 0x03, 0x8A, 0x5E, 0x12])
            .raw(&[0x89, 0xD8, 0x48, 0x83, 0xC4, 0x40, 0x5B, 0x5F, 0x5E, 0xC3])
    }

    /// The header loading its id template and calling a decoy policy helper (`cmp byte [rcx +
    /// 0x15], 0` and a call, no `or`) and the gate, whose `or` is `or`.
    fn gate_index(or: [u8; 2]) -> &'static Index<'static> {
        let (header, decoy, gate_at, resolve) = (0, 1, 2, 3);
        let funcs = vec![
            Code::new(header)
                .lea(HEADER_AT)
                .call(decoy)
                .call(gate_at)
                .raw(&[0xC3]),
            Code::new(decoy)
                .raw(&[0x80, 0x79, 0x15, 0x00, 0x74, 0x03, 0x31, 0xC0, 0xC3])
                .call(resolve)
                .raw(&[0xC3]),
            gate(gate_at, or, resolve),
            Code::new(resolve).raw(&[0xC3]),
        ];
        let mut data = vec![0u8; 0x80];
        data[0x20..0x20 + HEADER_BANNER.len()].copy_from_slice(HEADER_BANNER);
        let image = Box::leak(Box::new(build(&funcs, data)));
        Box::leak(Box::new(Index::new(image, Isa::X86_64 { win64: true })))
    }

    #[test]
    fn the_hover_gate_is_the_headers_callee_that_ors_hover_only_with_the_off_byte() {
        // `or dl, al`.
        let ix = gate_index([0x08, 0xC2]);
        assert_eq!(hover_gate(ix), Ok(TEXT + 2 * SLOT));
        let patch = hover_patch(ix).unwrap();
        assert_eq!((patch.site, patch.len), (TEXT + 2 * SLOT + 0xd, 2));
        assert_eq!(patch.shipped[..2], [0x08, 0xC2]);
        // `test al, al`.
        assert_eq!(patch.patched[..2], [0x84, 0xC0]);
    }

    #[test]
    fn an_arm64_gate_keeps_the_off_byte_and_drops_hover_only() {
        // The gate of macOS 2.0.102170 and 2.0.102275, up to its call.
        let gate = [
            0xD101_03FF, // sub sp, sp, #0x40
            0xA902_4FF4,
            0xA903_7BFD,
            0x9100_C3FD,
            0xAA02_03F3, // mov x19, x2
            0x3940_5408, // ldrb w8, [x0, #0x15]
            0x2A08_0029, // orr w9, w1, w8
            0x3600_0089, // tbz w9, #0
            0x5200_0108, // eor w8, w8, #1
            0x0A08_0273, // and w19, w19, w8
        ];
        // `mov w9, w8`, also with the two operands the other way round.
        assert_eq!(arm64_hover_or(&gate), Some((6, 0x2A08_03E9)));
        let with = |at: usize, word: u32| {
            let mut code = gate;
            code[at] = word;
            arm64_hover_or(&code)
        };
        assert_eq!(with(6, 0x2A01_0109), Some((6, 0x2A08_03E9)));
        // Another argument, a branch on another register, a byte of another argument.
        assert_eq!(with(6, 0x2A08_0049), None);
        assert_eq!(with(7, 0x3600_0088), None);
        assert_eq!(with(5, 0x3940_5448), None);
        assert_eq!(arm64_hover_or(&gate[..8]), None);
    }

    #[test]
    fn an_or_into_another_register_is_no_gate() {
        // `or al, dl`: the result would land in the policy's byte, not in `hover_only`.
        let ix = gate_index([0x08, 0xD0]);
        assert!(hover_gate(ix).is_err());
        assert!(hover_patch(ix).is_err());
    }
}

#[cfg(test)]
mod arm64_tests {
    use std::borrow::Cow;

    use super::*;
    use crate::{
        image::Segment,
        index::test_image::{BASE, arm64_image},
    };

    const NOP: u32 = 0xD503_201F;
    const RET: u32 = 0xD65F_03C0;
    const IDS: usize = BASE + 0x1000;
    /// Where each made-up function starts, in words.
    const GIFS: usize = 0;
    const EMOJI: usize = 10;
    const STICKERS: usize = 20;
    const ROW: usize = 30;
    const STICKER: usize = 50;

    /// What [`getters`] finds in macOS Canary 2.0.102242's rows. `jump` is the jump over the first
    /// getter, `when` the condition the emoji id is picked by, `slot` where the bool is read from.
    fn found(jump: u32, when: u32, slot: u32) -> Found<Getters> {
        let bl = |at: usize, to: usize| 0x9400_0000 | (to.wrapping_sub(at) as u32 & 0x03FF_FFFF);
        let adr = |at: usize, reg: u32, to: usize| {
            let by = (to - BASE - 4 * at) as u32;
            0x1000_0000 | (by & 3) << 29 | by >> 2 << 5 | reg
        };
        let mut words = vec![NOP; 60];
        let mut put = |at: usize, code: &[u32]| words[at..at + code.len()].copy_from_slice(code);
        // ldr x8, [x0, #0x18]; ...; cmp w8, #0; cset w0, ne; ret
        for at in [GIFS, EMOJI] {
            put(at, &[0xF940_0C08, NOP, NOP, NOP, NOP, NOP, NOP]);
            put(at + 7, &[0x7100_011F, 0x1A9F_07E0, RET]);
        }
        // ldr x8, [x0, #0x18]; cmp w8, #1; cmp w8, #2; ...; ret
        put(STICKERS, &[0xF940_0C08, 0x7100_051F, 0x7100_091F]);
        put(STICKERS + 9, &[RET]);
        let gif_id = IDS;
        let emoji_id = IDS + GIF_ROW.len() + 1;
        let sticker_id = emoji_id + EMOJI_ROW.len() + 1;
        let row = [
            0x3941_4014, // ldrb w20, [x0, #0x50]
            jump,        // to the second getter
            bl(ROW + 2, EMOJI),
            0x1400_0002, // b +8
            bl(ROW + 4, GIFS),
            0xB900_13F4, // str w20, [sp, #0x10]
            0x5280_0054, // mov w20, #2
            slot,        // ldr w20, [sp, #slot]
            0x7100_029F, // cmp w20, #0
            adr(ROW + 9, 8, gif_id),
            adr(ROW + 10, 9, emoji_id),
            0x9A88_0136 | when << 12, // csel x22, x9, x8, when
            RET,
        ];
        put(ROW, &row);
        put(
            STICKER,
            &[adr(STICKER, 0, sticker_id), bl(STICKER + 1, STICKERS), RET],
        );
        let mut image = arm64_image(&words, &[GIFS, EMOJI, STICKERS, ROW, STICKER]);
        let ids = [GIF_ROW, EMOJI_ROW, STICKER_ROW].map(|id| [id, b"\0"].concat());
        image.segments.push(Segment {
            addr: IDS,
            bytes: Cow::Owned(ids.concat()),
            executable: false,
            writable: false,
        });
        getters(&Index::new(&image, Isa::Aarch64))
    }

    const TBZ: u32 = 0x3600_0074; // tbz w20, #0, +12
    const TBNZ: u32 = 0x3700_0074;
    const NE: u32 = 1;
    const EQ: u32 = 0;
    const SLOT: u32 = 0xB940_13F4; // ldr w20, [sp, #0x10]

    #[test]
    fn the_arm64_row_is_told_apart_by_its_id() {
        let at = |word: usize| BASE + 4 * word;
        let as_built = Ok(Getters {
            emoji: at(EMOJI),
            gifs: at(GIFS),
            stickers: at(STICKERS),
        });
        let swapped = Ok(Getters {
            emoji: at(GIFS),
            gifs: at(EMOJI),
            stickers: at(STICKERS),
        });
        assert_eq!(found(TBZ, NE, SLOT), as_built);
        assert_eq!(found(TBNZ, EQ, SLOT), as_built);
        assert_eq!(found(TBNZ, NE, SLOT), swapped);
        assert_eq!(found(TBZ, EQ, SLOT), swapped);
    }

    #[test]
    fn an_arm64_id_picked_by_another_bool_says_nothing() {
        // The bool is read back from [sp, #0x14], where nobody put it.
        assert!(found(TBZ, NE, 0xB940_17F4).is_err());
        // It is not read back at all: w20 holds the 2 put there meanwhile.
        assert!(found(TBZ, NE, NOP).is_err());
    }
}

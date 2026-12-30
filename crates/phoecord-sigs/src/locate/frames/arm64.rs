//! GPUI's `Window::refresh` on macOS arm64, read on Stable 2.0.102170 and Canary 2.0.102275.
//!
//! The frame closure the x86-64 search starts from is not told apart here, so this one starts at
//! `WindowInvalidator::set_dirty` itself: it takes the `RefCell` behind the `Rc` mutably (reads
//! the borrow flag, writes -1 to it) and then tests its bool argument. `Window::refresh` is
//! inlined in many of its callers as a byte of the window set to 1 in front of a call with the
//! same window's invalidator and `true`. One caller may set another flag there, so the pair of
//! offsets most of them agree on is taken, and only when it is clearly ahead.

use std::collections::BTreeMap;

use super::{RC_BORROW, WindowRefresh};
use crate::{
    Found,
    arm64::{Insn, add_shifted},
    index::{Index, Isa, Native, Op, Reg, Step, Value},
    only,
};

/// The first two arguments' registers.
const THIS: Reg = 0;
const DIRTY: Reg = 1;
/// How many steps `set_dirty` takes to test its bool.
const HEAD: usize = 24;
/// How many steps before the call an inlined refresh starts.
const BEFORE: usize = 24;
/// How many callers have to agree on the offsets.
const AGREE: usize = 4;

/// Locates [`WindowRefresh`] on arm64.
pub(super) fn window_refresh(ix: &Index<'_>) -> Found<WindowRefresh> {
    let found = ix
        .heads(HEAD, |head| dirties(head).is_some())
        .iter()
        .filter_map(|func| {
            let by_ref = dirties(&func.head(HEAD))?;
            let mut votes = BTreeMap::<(usize, usize), usize>::new();
            for caller in func.callers().iter() {
                let steps = caller.steps();
                for (at, step) in steps.iter().enumerate() {
                    if matches!(step.op, Op::Call(target) if target == func.start)
                        && let Some(pair) =
                            refreshed(ix.isa, &steps[at.saturating_sub(BEFORE)..at], by_ref)
                    {
                        *votes.entry(pair).or_default() += 1;
                    }
                }
            }
            let (invalidator, refreshing) = agreed(&votes)?;
            Some(WindowRefresh {
                set_dirty: func.start,
                invalidator,
                refreshing,
                by_ref,
            })
        })
        .collect::<Vec<_>>();
    only(found, "Window::refresh")
}

/// The pair with at least [`AGREE`] votes and twice as many as any other.
fn agreed(votes: &BTreeMap<(usize, usize), usize>) -> Option<(usize, usize)> {
    let (&pair, &most) = votes.iter().max_by_key(|&(_, &count)| count)?;
    let clear = votes
        .iter()
        .all(|(&other, &count)| other == pair || count * 2 <= most);
    (most >= AGREE && clear).then_some(pair)
}

/// Whether `head` is `set_dirty`'s: the borrow flag read, -1 written to it, then bit 0 of the
/// second argument tested. The answer is whether the first argument is the address of the field
/// holding the `Rc` ([`WindowRefresh::by_ref`]).
fn dirties(head: &[Step]) -> Option<bool> {
    // The register with the `Rc`, once its flag was read through it, and any copy.
    let mut by_ref = None::<Reg>;
    let mut cell = None::<(Reg, bool)>;
    let mut minus_one = 0u32;
    let mut taken = false;
    for step in head {
        if let Native::Arm64(Insn::Tbz { rt, bit: 0, .. }) = step.native
            && rt == DIRTY
        {
            return cell.filter(|_| taken).map(|(_, by_ref)| by_ref);
        }
        if step.writes & 1 << DIRTY != 0 || matches!(step.op, Op::Call(_) | Op::Jump(_) | Op::Ret) {
            return None;
        }
        match step.op {
            Op::Load {
                base,
                offset: RC_BORROW,
                size: 8,
                ..
            } if cell.is_none() && (base == THIS || Some(base) == by_ref) => {
                cell = Some((base, base != THIS));
            }
            Op::Store {
                value: Value::Reg(value),
                base,
                offset: RC_BORROW,
                size: 8,
            } if minus_one & 1 << value != 0 && cell.is_some_and(|(rc, _)| rc == base) => {
                taken = true;
            }
            _ => {}
        }
        minus_one &= !step.writes;
        if by_ref.is_some_and(|rc| step.writes & 1 << rc != 0) {
            by_ref = None;
        }
        match step.op {
            Op::Load {
                reg,
                base: THIS,
                offset: 0,
                size: 8,
            } => by_ref = Some(reg),
            Op::Imm {
                reg,
                value: u64::MAX,
            } => minus_one |= 1 << reg,
            _ => {}
        }
    }
    None
}

/// What a register holds, told by the register it was computed from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Imm(u64),
    /// `base + offset`.
    At(Reg, usize),
    /// The word at `base + offset`.
    Word(Reg, usize),
}

/// The offsets of `invalidator` and `refreshing` in the window, from the steps in front of a call
/// of `set_dirty`: 1 stored to a byte of a window, whose invalidator (its address when `by_ref`)
/// is then the first argument, and 1 the second.
fn refreshed(isa: Isa, before: &[Step], by_ref: bool) -> Option<(usize, usize)> {
    let mut held = [None::<Held>; 32];
    let mut set = None::<(Reg, usize)>;
    for step in before {
        let at = |reg: Reg, offset: usize| match held[usize::from(reg)] {
            Some(Held::At(base, from)) => Some((base, from + offset)),
            Some(_) => None,
            None => Some((reg, offset)),
        };
        let imm = |reg: Reg| match held[usize::from(reg)] {
            Some(Held::Imm(value)) => Some(value),
            _ => None,
        };
        let mut now = None::<(Reg, Held)>;
        match step.op {
            Op::Imm { reg, value } => now = Some((reg, Held::Imm(value))),
            Op::Move { dst, src } => {
                now = Some((dst, held[usize::from(src)].unwrap_or(Held::At(src, 0))));
            }
            Op::Offset { reg, base, offset } => {
                now = usize::try_from(offset)
                    .ok()
                    .and_then(|offset| at(base, offset))
                    .map(|(base, offset)| (reg, Held::At(base, offset)));
            }
            Op::Load {
                reg,
                base,
                offset,
                size: 8,
            } => {
                now = usize::try_from(offset)
                    .ok()
                    .and_then(|offset| at(base, offset))
                    .map(|(base, offset)| (reg, Held::Word(base, offset)));
            }
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 1,
            } if imm(value) == Some(1) => {
                set = usize::try_from(offset)
                    .ok()
                    .and_then(|offset| at(base, offset))
                    .or(set);
            }
            _ => match step.native {
                Native::Arm64(Insn::Other(word)) if stored_byte(word).is_some() => {
                    let (value, base, index) = stored_byte(word)?;
                    if imm(value) == Some(1)
                        && let Some(index) = imm(index).and_then(|i| usize::try_from(i).ok())
                    {
                        set = at(base, index).or(set);
                    }
                }
                Native::Arm64(insn) => {
                    if let Some((reg, base, index, 0)) = add_shifted(insn) {
                        now = imm(index)
                            .and_then(|i| usize::try_from(i).ok())
                            .and_then(|i| at(base, i))
                            .map(|(base, offset)| (reg, Held::At(base, offset)));
                    }
                }
                _ => {}
            },
        }
        let writes = match step.op {
            Op::Call(_) => step.writes | isa.caller_saved(),
            _ => step.writes,
        };
        for reg in 0..32u8 {
            if writes & 1 << reg == 0 {
                continue;
            }
            held[usize::from(reg)] = None;
            // What was told by the register before is not any more.
            for other in &mut held {
                if matches!(other, Some(Held::At(base, _) | Held::Word(base, _)) if *base == reg) {
                    *other = None;
                }
            }
            if set.is_some_and(|(base, _)| base == reg) {
                set = None;
            }
        }
        if let Some((reg, value)) = now
            && !matches!(value, Held::At(base, _) | Held::Word(base, _) if writes & 1 << base != 0)
        {
            held[usize::from(reg)] = Some(value);
        }
    }
    let (window, refreshing) = set?;
    let (base, invalidator) = match held[usize::from(THIS)]? {
        Held::At(base, offset) if by_ref => (base, offset),
        Held::Word(base, offset) if !by_ref => (base, offset),
        _ => return None,
    };
    let dirty = held[usize::from(DIRTY)] == Some(Held::Imm(1));
    (dirty && base == window && invalidator != refreshing).then_some((invalidator, refreshing))
}

/// `(value, base, index)` of `strb wt, [xn, xm]`.
const fn stored_byte(word: u32) -> Option<(Reg, Reg, Reg)> {
    if word & 0xFFE0_FC00 != 0x3820_6800 {
        return None;
    }
    let [low, _, high, _] = word.to_le_bytes();
    Some((
        low & 0x1F,
        ((word >> 5) & 0x1F).to_le_bytes()[0],
        high & 0x1F,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image::{BASE, arm64_functions};

    const RET: u32 = 0xD65F_03C0;
    /// `set_dirty` on Stable: `ldr x8, [x0, #0x10]; cbnz x8, end; mov x19, x0; mov x8, #-1;
    /// str x8, [x0, #0x10]; tbz w1, #0, end; nop; ret`.
    const BY_VALUE: [u32; 8] = [
        0xF940_0808,
        0xB500_00C8,
        0xAA00_03F3,
        0x9280_0008,
        0xF900_0808,
        0x3600_0041,
        0xD503_201F,
        RET,
    ];
    /// And on Canary: `ldr x19, [x0]; ldr x8, [x19, #0x10]; cbnz x8, end; mov x8, #-1;
    /// str x8, [x19, #0x10]; tbz w1, #0, end; nop; ret`.
    const BY_REF: [u32; 8] = [
        0xF940_0013,
        0xF940_0A68,
        0xB500_00A8,
        0x9280_0008,
        0xF900_0A68,
        0x3600_0041,
        0xD503_201F,
        RET,
    ];

    const fn movz(reg: u32, value: u32) -> u32 {
        0x5280_0000 | value << 5 | reg
    }

    /// `set_dirty`, then one function for each of `callers`, whose last word but one is where the
    /// call goes.
    fn found(set_dirty: &[u32], callers: &[Vec<u32>]) -> Found<WindowRefresh> {
        let mut words = set_dirty.to_vec();
        let mut starts = vec![0];
        for caller in callers {
            starts.push(words.len());
            words.extend(caller);
            let back = u32::try_from(words.len()).unwrap();
            words.extend([0x9400_0000 | (0u32.wrapping_sub(back) & 0x03FF_FFFF), RET]);
        }
        arm64_functions(&words, &starts, window_refresh)
    }

    /// `ldr x0, [x20, #0x3980]; add x8, x20, #4, lsl #12; mov w9, #1; strb w9, [x8, #flag];
    /// mov w1, #1`.
    fn far(flag: u32) -> Vec<u32> {
        vec![
            0xF940_0000 | (0x3980 / 8) << 10 | 20 << 5,
            0x9140_0000 | 4 << 10 | 20 << 5 | 8,
            movz(9, 1),
            0x3900_0000 | flag << 10 | 8 << 5 | 9,
            movz(1, 1),
        ]
    }

    /// `ldr x0, [x19, #0x3980]; mov w8, #0x43d0; mov w9, #1; strb w9, [x19, x8]; mov w1, #1`.
    fn indexed() -> Vec<u32> {
        vec![
            0xF940_0000 | (0x3980 / 8) << 10 | 19 << 5,
            movz(8, 0x43D0),
            movz(9, 1),
            0x3820_6800 | 8 << 16 | 19 << 5 | 9,
            movz(1, 1),
        ]
    }

    #[test]
    fn the_offsets_most_callers_agree_on_are_the_windows() {
        let callers = [far(0x3D0), indexed(), far(0x3D0), indexed(), far(0xB88)];
        assert_eq!(
            found(&BY_VALUE, &callers),
            Ok(WindowRefresh {
                set_dirty: BASE,
                invalidator: 0x3980,
                refreshing: 0x43D0,
                by_ref: false,
            })
        );
        // Too few, and two flags that come as often.
        assert!(found(&BY_VALUE, &callers[..3]).is_err());
        let split = [vec![far(0x3D0); 4], vec![far(0xB88); 3]].concat();
        assert!(found(&BY_VALUE, &split).is_err());
    }

    #[test]
    fn canary_hands_over_the_fields_address() {
        // `mov w8, #0x4da0; mov w9, #0x57d2; mov w10, #1; strb w10, [x19, x9]; add x0, x19, x8;
        // mov w1, #1`.
        let caller = vec![
            movz(8, 0x4DA0),
            movz(9, 0x57D2),
            movz(10, 1),
            0x3820_6800 | 9 << 16 | 19 << 5 | 10,
            0x8B00_0000 | 8 << 16 | 19 << 5,
            movz(1, 1),
        ];
        let callers = vec![caller; 4];
        assert_eq!(
            found(&BY_REF, &callers),
            Ok(WindowRefresh {
                set_dirty: BASE,
                invalidator: 0x4DA0,
                refreshing: 0x57D2,
                by_ref: true,
            })
        );
        // The same calls to a function that takes the `Rc` itself.
        assert!(found(&BY_VALUE, &callers).is_err());
    }

    #[test]
    fn a_flag_of_another_window_or_a_false_is_no_refresh() {
        let mut other = far(0x3D0);
        other[1] = 0x9140_0000 | 4 << 10 | 21 << 5 | 8;
        assert!(found(&BY_VALUE, &vec![other; 4]).is_err());
        let mut clean = far(0x3D0);
        clean[4] = movz(1, 0);
        assert!(found(&BY_VALUE, &vec![clean; 4]).is_err());
    }
}

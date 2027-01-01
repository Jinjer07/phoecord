//! Which settings pages the client shows, on macOS arm64.
//!
//! Up to 2.0.101321 `is_page_visible` starts with a compare of the page's range, which
//! [`settings_visibility`](super::settings::settings_visibility) finds. The macOS builds since
//! 2.0.102170 have no such compare to lower: the function is a tree of single compares over
//! `(page, flags)`, where `flags` is eight switches, a byte each, in one register. It calls nothing
//! and reads no memory, so [`page_rule`] runs it here for every page and every set of flags, and
//! says which pages are always shown and which wait for a flag.

use crate::{
    Found,
    arm64::{self, Insn},
    index::{Func, Index, Isa},
    locate::settings,
    only,
};

/// Pages tried, one bit each of [`PageRule`]'s sets. The client has about thirty.
const PAGES: u8 = 64;
/// The bytes of an `is_page_visible` at most (0xe8 on 2.0.102170 and 2.0.102275).
const SMALL: usize = 0x200;
/// How many pages at least must wait for a flag (nine on both builds).
const GATED: u32 = 4;

/// `is_page_visible` and what it answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PageRule {
    pub func: usize,
    /// The pages shown whatever the flags are, by bit.
    pub always: u64,
    /// The pages some flags show and others hide, by bit.
    pub gated: u64,
}

impl PageRule {
    /// How `page` is shown, for the report.
    #[must_use]
    pub const fn shows(&self, page: u8) -> &'static str {
        if page >= PAGES {
            "not known"
        } else if self.always >> page & 1 == 1 {
            "always shown"
        } else if self.gated >> page & 1 == 1 {
            "shown by a flag"
        } else {
            "never shown"
        }
    }
}

/// `is_page_visible` on arm64: the one function the settings sidebar calls that answers yes or no
/// from a page and the flags alone.
pub fn page_rule(ix: &Index<'_>) -> Found<PageRule> {
    if !matches!(ix.isa, Isa::Aarch64) {
        return Err("the page rule is read on arm64 only".to_owned());
    }
    let (sidebar, ..) = settings::sidebar_render(ix)?;
    among(ix, sidebar.calls())
}

/// The one [`PageRule`] among the functions at `callees`.
fn among(ix: &Index<'_>, mut callees: Vec<usize>) -> Found<PageRule> {
    callees.sort_unstable();
    callees.dedup();
    let rules = callees
        .into_iter()
        .filter_map(|callee| rule(ix, &ix.func(callee).ok()?))
        .collect();
    only(rules, "settings page rule")
}

/// What `func` answers for every page, if it is a rule over `(page, flags)`.
fn rule(ix: &Index<'_>, func: &Func<'_>) -> Option<PageRule> {
    if func.size() > SMALL {
        return None;
    }
    let code = ix.image.read(func.start, func.size())?;
    let insns = arm64::decode_all(code, func.start)
        .map(|(_, insn)| insn)
        .collect::<Vec<_>>();
    let (mut always, mut gated) = (0, 0);
    for page in 0..PAGES {
        let (mut shown, mut hidden) = (false, false);
        for set in 0..=u8::MAX {
            if run(&insns, func.start, page, flags(set))? {
                shown = true;
            } else {
                hidden = true;
            }
        }
        always |= u64::from(shown && !hidden) << page;
        gated |= u64::from(shown && hidden) << page;
    }
    (always != 0 && gated.count_ones() >= GATED).then_some(PageRule {
        func: func.start,
        always,
        gated,
    })
}

/// The eight `bool`s of `set`, a byte each, the way a small struct is passed in a register.
fn flags(set: u8) -> u64 {
    (0..8).fold(0, |flags, at| flags | u64::from(set >> at & 1) << (8 * at))
}

/// What the last `cmp` or `tst` left behind.
#[derive(Clone, Copy)]
enum Compared {
    /// The two sides of a `cmp`, sign-extended to 64 bits.
    Sides(i64, i64),
    /// Whether the bits of a `tst` were all clear.
    Clear(bool),
}

/// Whether condition code `cond` holds.
const fn holds(cond: u8, compared: Compared) -> Option<bool> {
    let (left, right) = match compared {
        Compared::Sides(left, right) => (left, right),
        // Only "equal" and "not equal" are asked after a `tst`.
        Compared::Clear(clear) if cond < 2 => return Some(clear == (cond == 0)),
        Compared::Clear(_) => return None,
    };
    let yes = match cond >> 1 {
        0 => left == right,
        1 => left.cast_unsigned() >= right.cast_unsigned(),
        4 => left.cast_unsigned() > right.cast_unsigned(),
        5 => left >= right,
        6 => left > right,
        _ => return None,
    };
    Some(yes == (cond & 1 == 0))
}

/// The answer of the code `insns` at `base` for `page` and `flags`; `None` if it does anything but
/// count with the two.
fn run(insns: &[Insn], base: usize, page: u8, flags: u64) -> Option<bool> {
    let mut regs = [None; 32];
    regs[0] = Some(u64::from(page));
    regs[1] = Some(flags);
    let mut compared = None;
    let mut at = 0;
    // No loops: every step goes forward.
    loop {
        let mut next = at + 1;
        let to = |target: usize| target.checked_sub(base).map(|bytes| bytes / 4);
        match *insns.get(at)? {
            Insn::Ret => {
                return match regs[0]? {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                };
            }
            Insn::B { target } => next = to(target)?,
            Insn::BCond { cond, target } => {
                if holds(cond, compared?)? {
                    next = to(target)?;
                }
            }
            Insn::Cbz {
                rt,
                nonzero,
                target,
            } => {
                // The `w` and `x` forms decode alike: a value they would disagree on is refused.
                let tested = u32::try_from(value(&regs, rt)?).ok()?;
                if (tested != 0) == nonzero {
                    next = to(target)?;
                }
            }
            Insn::Tbz {
                rt,
                bit,
                nonzero,
                target,
            } => {
                if (value(&regs, rt)? >> bit & 1 == 1) == nonzero {
                    next = to(target)?;
                }
            }
            Insn::CmpImm { rn, imm, wide } => {
                let left = value(&regs, rn)?;
                let left = if wide {
                    left.cast_signed()
                } else {
                    i64::from((left as u32).cast_signed())
                };
                compared = Some(Compared::Sides(left, i64::try_from(imm).ok()?));
            }
            Insn::MovZ { rd, imm, .. } => regs[usize::from(rd)] = Some(imm),
            Insn::MovReg { rd, rm, wide } => {
                regs[usize::from(rd)] = Some(narrow(value(&regs, rm)?, wide));
            }
            Insn::Cset { rd, cond } => {
                regs[usize::from(rd)] = Some(u64::from(holds(cond, compared?)?));
            }
            // csel, of 32 bits (Canary 2.0.102345).
            Insn::Other(word) if word & 0xFFE0_0C00 == 0x1A80_0000 => {
                let cond = (word >> 12 & 0xF) as u8;
                let from = if holds(cond, compared?)? { 5 } else { 16 };
                regs[(word & 0x1F) as usize] =
                    Some(narrow(value(&regs, (word >> from & 0x1F) as u8)?, false));
            }
            Insn::Other(word) => match other(word, &regs)? {
                (31, tested) if word & 0x7F80_0000 == 0x7200_0000 => {
                    compared = Some(Compared::Clear(tested == 0));
                }
                (31, _) => return None,
                (rd, result) => regs[rd] = Some(result),
            },
            _ => return None,
        }
        if next <= at {
            return None;
        }
        at = next;
    }
}

/// Register `reg`, where 31 is zero.
fn value(regs: &[Option<u64>; 32], reg: u8) -> Option<u64> {
    if reg == 31 {
        Some(0)
    } else {
        regs[usize::from(reg)]
    }
}

const fn narrow(value: u64, wide: bool) -> u64 {
    if wide { value } else { value & 0xFFFF_FFFF }
}

/// The target register and the result of the forms [`arm64::decode`] leaves alone: `sub` of a
/// constant, `ubfx` and `lsr`, `and` and `tst` with a run of ones, `orr` of two registers.
fn other(word: u32, regs: &[Option<u64>; 32]) -> Option<(usize, u64)> {
    let wide = word >> 31 == 1;
    let rd = (word & 0x1F) as usize;
    let left = narrow(value(regs, (word >> 5 & 0x1F) as u8)?, wide);
    let (immr, imms) = (word >> 16 & 0x3F, word >> 10 & 0x3F);
    let bits = if wide { 64 } else { 32 };
    // The bit that says "64 bits" once more in a bitfield or a mask.
    let same = (word >> 22 & 1 == 1) == wide && immr < bits && imms < bits;
    let result = match word & 0x7F80_0000 {
        0x5100_0000 if word >> 22 & 1 == 0 => left.wrapping_sub(u64::from(word >> 10 & 0xFFF)),
        // ubfm: `immr` is the first bit, `imms` the last.
        0x5300_0000 if same && imms >= immr => left >> immr & (u64::MAX >> (63 - (imms - immr))),
        // and, ands: `imms + 1` ones, turned right by `immr`.
        0x1200_0000 | 0x7200_0000 if same && imms + 1 < bits => {
            let ones = (1u64 << (imms + 1)) - 1;
            left & if wide {
                ones.rotate_right(immr)
            } else {
                u64::from((ones as u32).rotate_right(immr))
            }
        }
        0x2A00_0000 if word & 0x0060_FC00 == 0 => left | value(regs, (word >> 16 & 0x1F) as u8)?,
        _ => return None,
    };
    Some((rd, narrow(result, wide)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image::{BASE, arm64_functions};

    const RET: u32 = 0xD65F_03C0;
    /// `mov w0, #1` and `mov w0, #0`.
    const YES: u32 = 0x5280_0020;
    const NO: u32 = 0x5280_0000;
    /// The conditions "not equal" and "no less".
    const NE: u32 = 1;
    const HS: u32 = 2;

    /// `cmp w<reg>, #value`.
    fn cmp(reg: u32, value: u32) -> u32 {
        0x7100_001F | value << 10 | reg << 5
    }

    /// `b.<cond>` to `words` words further on.
    fn branch(cond: u32, words: u32) -> u32 {
        0x5400_0000 | words << 5 | cond
    }

    /// `ubfx x0, x1, #bit, #1`.
    fn flag(bit: u32) -> u32 {
        0xD340_0020 | bit << 16 | bit << 10
    }

    /// A made-up rule, no client's: page 0 never, 3 by the second flag, 5 unless the fourth is
    /// set, 7 to 9 by the last, the rest always.
    fn made_up() -> Vec<u32> {
        vec![
            0x1200_1C09,               // and w9, w0, #0xff
            0x3400_0000 | 18 << 5 | 9, // cbz w9, the last answer
            cmp(9, 3),
            branch(NE, 3),
            flag(8),
            RET,
            cmp(9, 5),
            branch(NE, 4),
            0xF268_003F, // tst x1, #1 << 24
            0x1A9F_17E0, // cset w0, eq
            RET,
            0x5100_1D28, // sub w8, w9, #7
            cmp(8, 3),
            branch(HS, 4),
            0xD378_FC28, // lsr x8, x1, #56
            0x1200_0100, // and w0, w8, #1
            RET,
            YES,
            RET,
            NO,
            RET,
        ]
    }

    /// The rule among the functions of `words` that start at `starts`.
    fn read(words: &[u32], starts: &[usize]) -> Found<PageRule> {
        let callees = || starts.iter().map(|start| BASE + 4 * start).collect();
        arm64_functions(words, starts, |ix| among(ix, callees()))
    }

    /// Canary 2.0.102345 hides a page by one flag whatever another says.
    #[test]
    fn one_of_two_registers_is_picked() {
        let code = [
            flag(32),    // ubfx x0, x1, #32, #1
            0xF268_003F, // tst x1, #1 << 24
            0x1A80_13E0, // csel w0, wzr, w0, ne
            RET,
        ];
        let code = code
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>();
        let insns = arm64::decode_all(&code, BASE)
            .map(|(_, insn)| insn)
            .collect::<Vec<_>>();
        let shown = |flags| run(&insns, BASE, 25, flags);
        assert_eq!(shown(1 << 32), Some(true));
        assert_eq!(shown(0), Some(false));
        assert_eq!(shown(1 << 32 | 1 << 24), Some(false));
    }

    #[test]
    fn the_rule_says_which_pages_wait_for_a_flag() {
        let rule = read(&made_up(), &[0]).unwrap();
        assert_eq!(rule.func, BASE);
        assert_eq!(rule.gated, 1 << 3 | 1 << 5 | 0b111 << 7);
        assert_eq!(rule.always, !(rule.gated | 1));
        for (page, shown) in [
            (0, "never shown"),
            (8, "shown by a flag"),
            (28, "always shown"),
            (64, "not known"),
        ] {
            assert_eq!(rule.shows(page), shown);
        }
    }

    #[test]
    fn a_function_that_does_more_than_ask_the_flags_is_no_rule() {
        let refused = |at: usize, word: u32| {
            let mut words = made_up();
            words[at] = word;
            let missed = read(&words, &[0]).unwrap_err();
            assert!(missed.contains("matched 0 times"), "{missed}");
        };
        // A read from memory, a register nobody set, a call, a step back.
        refused(14, 0xF940_0028); // ldr x8, [x1]
        refused(14, 0xAA02_03E8); // mov x8, x2
        refused(14, 0x9400_0001); // bl
        refused(18, 0x17FF_FFFF); // b to the word before
        // An answer that is no `bool`.
        refused(17, 0x5280_0040); // mov w0, #2
        // Three pages by a flag are too few: the last range answers yes.
        let mut words = made_up();
        words[15] = YES;
        assert!(read(&words, &[0]).is_err());
    }

    #[test]
    fn two_rules_are_no_answer() {
        let words = made_up();
        let twice = [words.clone(), words].concat();
        let missed = read(&twice, &[0, 21]).unwrap_err();
        assert!(missed.contains("matched 2 times"), "{missed}");
        // Only what is asked about counts.
        let one = arm64_functions(&twice, &[0, 21], |ix| among(ix, vec![BASE + 84, BASE + 84]));
        assert_eq!(one.unwrap().func, BASE + 84);
    }
}

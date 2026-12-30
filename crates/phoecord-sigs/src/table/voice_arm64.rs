//! What FakeDeafen's marks on your own voice row need, read on arm64 (macOS): the counterpart of
//! [`super::voice`]'s x86-64 searches, for the same functions of the same source.
//!
//! The output pointer goes in `x8` there, so each argument sits one register earlier than its
//! place on x86-64: the row builder's member record and the user menu's options come in `x3`, the
//! record of the new list's row values in `x4`. Neither is ever on the stack at the entry.
//!
//! - The icons' function tests its flags one at a time, in front of the key each leads to:
//!   `ldrb w8, [record, #0x74]; tbz w8, #0, past; ..; adrp x0, key`. The server's mute is one of
//!   two that jump to its key.
//! - The user menu's builder copies its options to frame slots first, as on x86-64. The voice
//!   menu's byte is tested by a `cbz` in front of the menu's name, and `csel` picks one optional
//!   id where another is missing.
//!
//! Read on macOS Stable 2.0.102170 and Canary 2.0.102275.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    arm64::{Insn, float_access},
    index::{Index, Isa, Native, Op, Reg, Step, Value, flow},
};

/// The argument the row builder's member record and the user menu's options come in.
pub(super) const RECORD: Reg = 3;
/// The one the new list's row values take their record in.
pub(super) const LIST_RECORD: Reg = 4;
/// `ne`, the condition a `csel` takes the id that is there by.
const NE: u8 = 1;
/// How many steps before a branch the byte it tests may be loaded.
const TESTED: usize = 4;

/// What a register or a frame slot holds of a struct an argument points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// The pointer, this many bytes on.
    At(isize),
    /// The byte at this offset.
    Byte(u64),
    /// The word (8 bytes) at this offset.
    Word(u64),
}

/// [`Held`] by each register and frame slot.
#[derive(Clone)]
struct State {
    regs: [Option<Held>; 32],
    slots: BTreeMap<isize, Held>,
}

/// The [`State`] along the code of a function. Code behind an unconditional jump is only reached
/// by the branches that lead to it, so there it is what it was at the first of them: the icons'
/// function writes the record's register over in each block and tests the next flag through it
/// in the one after.
struct Track {
    isa: Isa,
    now: State,
    incoming: BTreeMap<usize, State>,
    /// The step before ended its path.
    ended: bool,
}

impl Track {
    fn new(isa: Isa, arg: Reg) -> Self {
        let mut regs = [None; 32];
        regs[usize::from(arg)] = Some(Held::At(0));
        Self {
            isa,
            now: State {
                regs,
                slots: BTreeMap::new(),
            },
            incoming: BTreeMap::new(),
            ended: false,
        }
    }

    /// Takes the state `step` is reached with; call before looking at it.
    fn reach(&mut self, step: &Step) {
        if let Some(state) = self.incoming.remove(&step.at)
            && self.ended
        {
            self.now = state;
        }
        self.ended = false;
    }

    fn of(&self, reg: Reg) -> Option<Held> {
        self.now.regs[usize::from(reg)]
    }

    /// What a load of `size` bytes at `[base, #offset]` gives.
    fn loaded(&self, base: Reg, offset: isize, size: u8) -> Option<Held> {
        if base == self.isa.sp() {
            return self.now.slots.get(&offset).copied();
        }
        let Some(Held::At(at)) = self.of(base) else {
            return None;
        };
        let at = u64::try_from(at + offset).ok()?;
        match size {
            1 => Some(Held::Byte(at)),
            8 => Some(Held::Word(at)),
            _ => None,
        }
    }

    fn store(&mut self, base: Reg, offset: isize, value: Option<Reg>, size: u8) {
        if base != self.isa.sp() {
            return;
        }
        let end = offset + isize::from(size);
        self.now.slots.retain(|at, _| !(offset..end).contains(at));
        if let Some(held) = value.filter(|reg| *reg != 31).and_then(|reg| self.of(reg)) {
            self.now.slots.insert(offset, held);
        }
    }

    fn step(&mut self, step: &Step) {
        let mut set = Vec::new();
        match step.op {
            Op::Move { dst, src } => set.push((dst, self.of(src))),
            Op::Offset { reg, base, offset } => {
                if let Some(Held::At(at)) = self.of(base) {
                    set.push((reg, Some(Held::At(at + offset))));
                }
            }
            Op::Load {
                reg,
                base,
                offset,
                size,
            } => set.push((reg, self.loaded(base, offset, size))),
            Op::LoadPair {
                regs: [first, second],
                base,
                offset,
                size,
            } => {
                set.push((first, self.loaded(base, offset, size)));
                set.push((second, self.loaded(base, offset + isize::from(size), size)));
            }
            Op::Store {
                value,
                base,
                offset,
                size,
            } => {
                let value = match value {
                    Value::Reg(reg) => Some(reg),
                    Value::Imm(_) => None,
                };
                self.store(base, offset, value, size);
            }
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size,
            } => {
                self.store(base, offset, Some(first), size);
                self.store(base, offset + isize::from(size), Some(second), size);
            }
            _ => {}
        }
        let lost = if flow::calls(step) {
            step.writes | self.isa.caller_saved()
        } else {
            step.writes
        };
        for (reg, held) in self.now.regs.iter_mut().enumerate() {
            if lost & 1 << reg != 0 {
                *held = None;
            }
        }
        for (reg, held) in set.into_iter().filter(|(reg, _)| *reg != 31) {
            self.now.regs[usize::from(reg)] = held;
        }
        if let Op::Branch(target) | Op::Jump(target) = step.op
            && target > step.at
        {
            self.incoming
                .entry(target)
                .or_insert_with(|| self.now.clone());
        }
        self.ended = matches!(step.op, Op::Jump(_) | Op::Ret) || flow::jumps_away(step);
    }
}

/// What a function does with the struct its argument points to.
#[derive(Debug, Default)]
pub(super) struct Uses {
    /// The offsets it reads one byte at.
    pub bytes: BTreeSet<u64>,
    /// The offsets it reads a word at.
    pub words: BTreeSet<u64>,
    /// The first offset it writes at.
    pub written: Option<isize>,
}

pub(super) fn uses(isa: Isa, steps: &[Step], arg: Reg) -> Uses {
    let mut track = Track::new(isa, arg);
    let mut uses = Uses::default();
    for step in steps {
        track.reach(step);
        let (base, reads) = match step.op {
            Op::Load {
                base, offset, size, ..
            } => (base, [Some((offset, size)), None]),
            Op::LoadPair {
                base, offset, size, ..
            } => (
                base,
                [
                    Some((offset, size)),
                    Some((offset + isize::from(size), size)),
                ],
            ),
            Op::Store { base, offset, .. }
            | Op::StorePair { base, offset, .. }
            | Op::Atomic { base, offset } => {
                if let Some(Held::At(at)) = track.of(base).filter(|_| base != isa.sp()) {
                    uses.written.get_or_insert(at + offset);
                }
                (base, [None; 2])
            }
            _ => (0, [None; 2]),
        };
        if base != isa.sp() {
            for (offset, size) in reads.into_iter().flatten() {
                match track.loaded(base, offset, size) {
                    Some(Held::Byte(at)) => {
                        uses.bytes.insert(at);
                    }
                    Some(Held::Word(at)) => {
                        uses.words.insert(at);
                    }
                    _ => {}
                }
            }
        }
        track.step(step);
    }
    uses
}

/// The register a conditional branch of `step` tests for zero (or its lowest bit), and where it
/// goes.
fn tests(step: &Step) -> Option<(Reg, usize)> {
    match step.native {
        Native::Arm64(
            Insn::Cbz { rt, target, .. }
            | Insn::Tbz {
                rt, bit: 0, target, ..
            },
        ) => Some((rt, target)),
        _ => None,
    }
}

/// The flags in the struct behind `arg` that lead to each of `keys` (its addresses), in the order
/// of `keys`: those tested by the last branch in front of the key, and by every branch to the
/// block the key is in. `None` where the code does not name all of them once.
pub(super) fn leading_to<const N: usize>(
    isa: Isa,
    steps: &[Step],
    arg: Reg,
    keys: &[Vec<usize>; N],
) -> Option<[BTreeSet<u64>; N]> {
    let mut track = Track::new(isa, arg);
    // (the step, the byte tested, where the branch goes)
    let mut tested = Vec::new();
    let mut named: [Vec<usize>; N] = std::array::from_fn(|_| Vec::new());
    for (index, step) in steps.iter().enumerate() {
        track.reach(step);
        if let Some((reg, target)) = tests(step)
            && let Some(Held::Byte(at)) = track.of(reg)
        {
            tested.push((index, at, target));
        }
        if let Op::Addr { target, .. } = step.op {
            for (key, named) in keys.iter().zip(&mut named) {
                if key.contains(&target) {
                    named.push(index);
                }
            }
        }
        track.step(step);
    }
    let mut out: [BTreeSet<u64>; N] = std::array::from_fn(|_| BTreeSet::new());
    for (named, out) in named.iter().zip(&mut out) {
        let [at] = named[..] else { return None };
        let leaves = |step: &Step| {
            matches!(step.op, Op::Jump(_) | Op::Branch(_) | Op::Ret) || tests(step).is_some()
        };
        let before = steps[..at].iter().rposition(leaves)?;
        let block = steps.get(before + 1)?.at;
        out.extend(
            tested
                .iter()
                .filter(|(index, _, target)| *index == before || *target == block)
                .map(|(_, byte, _)| *byte),
        );
        if out.is_empty() {
            return None;
        }
    }
    Some(out)
}

/// The option bytes behind `arg` tested right in front of one of `names` (its addresses):
/// `ldr w8, [its slot]; ..; cbz w8, past; adrp x9, name`.
pub(super) fn place_flags(isa: Isa, steps: &[Step], arg: Reg, names: &[usize]) -> Vec<u64> {
    let mut track = Track::new(isa, arg);
    let mut last = None;
    let mut found = BTreeSet::new();
    for (index, step) in steps.iter().enumerate() {
        track.reach(step);
        if let Some((reg, _)) = tests(step) {
            last = match track.of(reg) {
                Some(Held::Byte(at)) => Some((index, at)),
                _ => None,
            };
        }
        if let Op::Addr { target, .. } = step.op
            && names.contains(&target)
            && let Some((_, at)) = last.filter(|(tested, _)| index - tested <= TESTED)
        {
            found.insert(at);
        }
        track.step(step);
    }
    found.into_iter().collect()
}

/// The offsets behind `arg` of each optional id (a word of 0 or 1, then the id) that a `csel`
/// takes when another one is missing, for two others or more.
pub(super) fn fallbacks(ix: &Index<'_>, steps: &[Step], arg: Reg) -> Vec<u64> {
    let mut track = Track::new(ix.isa, arg);
    let words = uses(ix.isa, steps, arg).words;
    let tag = |held: Option<Held>| match held {
        Some(Held::Word(at)) => at.checked_sub(8).filter(|tag| words.contains(tag)),
        _ => None,
    };
    let mut pairs = BTreeSet::new();
    for step in steps {
        track.reach(step);
        if let Some((there, falls, NE)) = ix
            .image
            .read_u32(step.at)
            .and_then(crate::locate::animate::csel)
            && let (Some(on), Some(falls)) = (tag(track.of(there)), tag(track.of(falls)))
        {
            pairs.insert((falls, on));
        }
        track.step(step);
    }
    let mut found: Vec<u64> = pairs.iter().map(|(falls, _)| *falls).collect();
    found.dedup();
    found.retain(|at| pairs.iter().filter(|(falls, _)| falls == at).count() >= 2);
    found
}

/// Those of `s0` to `s7` (or their wider forms) the function `steps` keeps before it writes them
/// or calls anything: the floats it takes.
pub(super) fn floats_taken(ix: &Index<'_>, steps: &[Step]) -> Vec<Reg> {
    let (mut written, mut taken) = (BTreeSet::new(), BTreeSet::new());
    for step in steps {
        if flow::calls(step) {
            break;
        }
        let Some(word) = ix.image.read_u32(step.at) else {
            break;
        };
        let access = match step.native {
            Native::Arm64(insn) => float_access(insn),
            _ => None,
        };
        if let Some(access) = access {
            for reg in [Some(access.regs.0), access.regs.1].into_iter().flatten() {
                if access.load {
                    written.insert(reg);
                } else if !written.contains(&reg) {
                    taken.insert(reg);
                }
            }
        } else if word & 0xFFE0_FC00 == 0x4EA0_1C00 || word & 0xFF3F_FC00 == 0x1E20_4000 {
            // `mov vD.16b, vN.16b`, `fmov sD, sN`.
            let from = (word >> 5 & 31) as Reg;
            if !written.contains(&from) {
                taken.insert(from);
            }
            written.insert((word & 31) as Reg);
        }
    }
    taken.into_iter().filter(|reg| *reg < 8).collect()
}

#[cfg(test)]
mod tests {
    use super::{LIST_RECORD, RECORD, fallbacks, floats_taken, leading_to, place_flags, uses};
    use crate::index::{
        Isa,
        test_image::{BASE, arm64},
    };
    use std::collections::BTreeSet;

    const RET: u32 = 0xD65F_03C0;
    /// `ldr x9, [sp, #8]`, `str x0, [sp, #8]`.
    const RELOAD: u32 = 0xF940_07E9;
    const SPILL: u32 = 0xF900_07E0;

    /// `ldrb wd, [xn, #at]`.
    fn byte(d: u32, n: u32, at: u32) -> u32 {
        0x3940_0000 | at << 10 | n << 5 | d
    }

    /// `ldp xd, xe, [xn, #at]`.
    fn pair(d: u32, e: u32, n: u32, at: u32) -> u32 {
        0xA940_0000 | (at / 8) << 15 | e << 10 | n << 5 | d
    }

    /// `str xd, [sp, #at]` and `ldr xd, [sp, #at]`.
    fn put(d: u32, at: u32) -> u32 {
        0xF900_03E0 | (at / 8) << 10 | d
    }
    fn get(d: u32, at: u32) -> u32 {
        0xF940_03E0 | (at / 8) << 10 | d
    }

    /// `adr x0, .+4*words`.
    fn adr(words: u32) -> u32 {
        0x1000_0000 | words << 5
    }

    /// `tbz w8, #0, .+4*words` and its `tbnz`.
    fn tbz(words: u32) -> u32 {
        0x3600_0008 | words << 5
    }
    fn tbnz(words: u32) -> u32 {
        tbz(words) | 0x0100_0000
    }

    /// The icons' function in short: the server's deafened flag at `+0x74`, yours at `+0x72`, two
    /// that lead to the server's mute and yours at `+0x71`. Each block writes `x9` over.
    fn icons() -> Vec<u32> {
        vec![
            SPILL,
            RELOAD,
            byte(8, 9, 0x74),
            tbz(4),
            0x5280_01E9,      // mov w9, #0xf
            adr(100),         // word 5: the server's deafened key
            0x1400_000F,      // b end
            byte(8, 9, 0x72), // word 7
            tbz(4),           // to word 12
            0x5280_01E9,      // mov w9, #0xf
            adr(100),         // word 10: your deafened key
            0x1400_000A,      // b end
            byte(8, 9, 0x73), // word 12
            tbnz(7),          // to word 20
            byte(8, 9, 0x77),
            tbnz(5), // to word 20
            byte(8, 9, 0x71),
            tbz(4),      // to the end
            adr(100),    // word 18: your muted key
            0x1400_0002, // b end
            adr(100),    // word 20: the server's muted key
            RET,         // word 21
        ]
    }

    #[test]
    fn each_icons_flag_is_the_one_that_leads_to_its_key() {
        let at = |word: usize| vec![BASE + 4 * (word + 100)];
        let read = |words: &[u32]| {
            arm64(words, |ix| {
                let steps = ix.func(BASE).unwrap().steps();
                leading_to(Isa::Aarch64, &steps, 0, &[at(18), at(20), at(10), at(5)])
            })
        };
        assert_eq!(
            read(&icons()),
            Some([
                BTreeSet::from([0x71]),
                BTreeSet::from([0x73, 0x77]),
                BTreeSet::from([0x72]),
                BTreeSet::from([0x74]),
            ])
        );
        // The flags of another struct say nothing.
        let mut other = icons();
        other[1] = 0xF940_0029; // ldr x9, [x1]
        assert_eq!(read(&other), None);
        // A key named twice does not tell which test is its own.
        let mut twice = icons();
        twice[19] = adr(99);
        assert_eq!(read(&twice), None);
    }

    #[test]
    fn a_struct_is_only_read_where_nothing_is_stored_through_it() {
        let read = |last: u32| {
            arm64(
                &[
                    0xAA04_03F6, // mov x22, x4
                    0xF940_24DC, // ldr x28, [x6, #0x48]: another argument
                    0xF940_249C, // ldr x28, [x4, #0x48]
                    byte(8, 22, 0x71),
                    byte(9, 22, 0x72),
                    last,
                    RET,
                ],
                |ix| uses(Isa::Aarch64, &ix.func(BASE).unwrap().steps(), LIST_RECORD),
            )
        };
        let only = read(0x3900_1FE8); // strb w8, [sp, #7]
        assert_eq!(only.bytes, BTreeSet::from([0x71, 0x72]));
        assert_eq!(only.words, BTreeSet::from([0x48]));
        assert_eq!(only.written, None);
        let stores = read(0x3900_1EC8); // strb w8, [x22, #7]
        assert_eq!(stores.written, Some(7));
    }

    #[test]
    fn the_voice_menu_is_told_by_the_byte_tested_before_its_name() {
        let read = |tested: u32| {
            arm64(
                &[
                    byte(10, 3, 0xB4),
                    byte(9, 3, 0xB6),
                    0x2906_27EA, // stp w10, w9, [sp, #0x30]
                    0xAA1F_03E3, // mov x3, xzr
                    tested,
                    0x3400_006E, // cbz w14, past the name
                    adr(100),
                    RET,
                    RET,
                ],
                |ix| {
                    let steps = ix.func(BASE).unwrap().steps();
                    place_flags(Isa::Aarch64, &steps, RECORD, &[BASE + 4 * 106])
                },
            )
        };
        assert_eq!(read(0xB940_37EE), [0xB6]); // ldr w14, [sp, #0x34]
        assert_eq!(read(0xB940_33EE), [0xB4]); // ldr w14, [sp, #0x30]
        assert_eq!(read(0xB940_3BEE), [0u64; 0]); // ldr w14, [sp, #0x38]
    }

    #[test]
    fn the_voice_menus_channel_is_the_one_two_others_fall_back_on() {
        // Three optional ids at +0x20, +0x30 and +0x70, each id copied to its own slot.
        let copied = [
            pair(11, 9, 3, 0x20),
            put(9, 0x28),
            pair(11, 9, 3, 0x30),
            put(9, 0x38),
            pair(11, 9, 3, 0x70),
            put(9, 0x78),
        ];
        // csel x8, x9, x10, ne: the one in `there`, or the one in `falls`.
        let picks = |there: u32, falls: u32, cond: u32| {
            [get(9, there), get(10, falls), 0x9A8A_0128 | cond << 12]
        };
        let read = |last: &[u32]| {
            let mut words = copied.to_vec();
            words.extend(picks(0x38, 0x78, 1));
            words.extend(last);
            words.push(RET);
            arm64(&words, |ix| {
                fallbacks(ix, &ix.func(BASE).unwrap().steps(), RECORD)
            })
        };
        assert_eq!(read(&picks(0x28, 0x78, 1)), [0x70]);
        assert_eq!(read(&[]), [0u64; 0], "for one other only");
        assert_eq!(read(&picks(0x28, 0x78, 0)), [0u64; 0], "eq picks the other");
        // The slot is written again: it is no longer the options'.
        let mut again = vec![put(0, 0x78)];
        again.extend(picks(0x28, 0x78, 1));
        assert_eq!(read(&again), [0u64; 0]);
    }

    #[test]
    fn a_float_kept_before_the_first_call_is_an_argument() {
        let taken = |words: &[u32]| {
            arm64(words, |ix| {
                floats_taken(ix, &ix.func(BASE).unwrap().steps())
            })
        };
        assert_eq!(taken(&[0xBD00_27E0, RET]), [0]); // str s0, [sp, #0x24]
        assert_eq!(taken(&[0x4EA1_1C28, RET]), [1]); // mov v8.16b, v1.16b
        assert_eq!(taken(&[0x6D00_23E9, RET]), [0u8; 0]); // stp d9, d8, [sp]
        // ldr s0, [x0]; str s0, [sp, #0x24]
        assert_eq!(taken(&[0xBD40_0000, 0xBD00_27E0, RET]), [0u8; 0]);
        // After a call it is what the call left there.
        assert_eq!(taken(&[0x9400_0002, 0xBD00_27E0, RET]), [0u8; 0]);
    }
}

//! How arm64 moves the message row's body ([`super::body`]). Its value is short there, so it goes
//! from place to place by single loads and stores, where x86-64 calls `memcpy`: its size is what
//! those loads cover.

use crate::{
    arm64::{Insn, float_access},
    index::{Isa, Native, Op, Reg, Step, flow},
};

/// Bytes read, `(offset, size)`.
type Reads = Vec<(usize, usize)>;

/// The size of the value the first argument of the function `steps` points at, which the
/// function takes whole before its first call.
pub(super) fn taken(isa: Isa, steps: &[Step]) -> Option<usize> {
    let (reads, _) = reads(steps, 0, isa.arg(0)?);
    covered(&reads, 0)
}

/// Where a closure's value is in what its environment points at, and the value's size: 0 in a
/// plain cell, 8 after a `RefCell`'s flag, a word that is asked for zero.
pub(super) fn taken_from_cell(isa: Isa, steps: &[Step]) -> Option<(usize, usize)> {
    let env = isa.slot_arg(0)?;
    // `ldr cell, [env]`, before anything writes over `env`.
    let (at, cell) = steps
        .iter()
        .enumerate()
        .find_map(|(at, step)| match step.op {
            Op::Load {
                reg,
                base,
                offset: 0,
                size: 8,
            } if base == env => Some((at, reg)),
            _ => None,
        })?;
    if steps[..at]
        .iter()
        .any(|step| flow::calls(step) || step.writes >> env & 1 == 1)
    {
        return None;
    }
    let (reads, flagged) = reads(steps, at + 1, cell);
    let start = if flagged { 8 } else { 0 };
    Some((start, covered(&reads, start)?))
}

/// What the steps from `from` up to the first call read through `pointer` and its copies, and
/// whether the word there is asked for zero.
fn reads(steps: &[Step], from: usize, pointer: Reg) -> (Reads, bool) {
    let mut held = 1u32 << pointer;
    // The registers holding the first word.
    let mut first = 0u32;
    let mut flagged = false;
    let mut found = Vec::new();
    for step in steps[from..].iter().take_while(|step| !flow::calls(step)) {
        let through = |base: Reg| base != 31 && held >> base & 1 == 1;
        let mut copy = None;
        let mut word = None;
        match step.op {
            Op::Load {
                reg,
                base,
                offset,
                size,
            } if through(base) => {
                found.extend(piece(offset, usize::from(size)));
                word = (offset == 0 && size == 8).then_some(reg);
            }
            Op::LoadPair {
                base, offset, size, ..
            } if through(base) => {
                found.extend(piece(offset, 2 * usize::from(size)));
            }
            Op::Move { dst, src } if through(src) => copy = Some(dst),
            _ => {}
        }
        if let Native::Arm64(insn) = step.native {
            if let Insn::Cbz { rt, .. } = insn {
                flagged |= first >> rt & 1 == 1;
            }
            if let Some(access) = float_access(insn)
                && access.load
                && through(access.base)
            {
                let count = 1 + usize::from(access.regs.1.is_some());
                found.extend(piece(access.offset, count * access.size));
            }
        }
        held &= !step.writes;
        first &= !step.writes;
        held |= copy.map_or(0, |reg| 1 << reg);
        first |= word.map_or(0, |reg| 1 << reg);
    }
    (found, flagged)
}

fn piece(offset: isize, size: usize) -> Option<(usize, usize)> {
    Some((usize::try_from(offset).ok()?, size))
}

/// How many bytes `reads` cover from `start` on without a gap.
fn covered(reads: &Reads, start: usize) -> Option<usize> {
    let mut reads = reads.clone();
    reads.sort_unstable();
    let mut end = start;
    for (offset, size) in reads {
        if (start..=end).contains(&offset) {
            end = end.max(offset + size);
        }
    }
    (end > start).then_some(end - start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Segment,
        index::{
            Index,
            test_image::{BASE, arm64, arm64_image},
        },
        table::body::{BODY, BodyClosure, MessageBodyLayout, message_body},
    };

    const RET: u32 = 0xD65F_03C0;
    const NOP: u32 = 0xD503_201F;
    /// `bl` to itself: a call is all it is here for.
    const CALL: u32 = 0x9400_0000;

    /// `ldr x<t>, [x<n>, #at]`.
    fn word(t: u32, n: u32, at: u32) -> u32 {
        0xF940_0000 | (at / 8) << 10 | n << 5 | t
    }

    /// `ldrb w<t>, [x<n>, #at]`.
    fn byte(t: u32, n: u32, at: u32) -> u32 {
        0x3940_0000 | at << 10 | n << 5 | t
    }

    /// `ldp q0, q1, [x<n>, #at]`.
    fn quads(n: u32, at: u32) -> u32 {
        0xAD40_0400 | (at / 16) << 15 | n << 5
    }

    /// `ldur q0, [x<n>, #at]`.
    fn quad(n: u32, at: u32) -> u32 {
        0x3CC0_0000 | at << 12 | n << 5
    }

    /// `mov x<d>, x<m>`.
    fn copy(d: u32, m: u32) -> u32 {
        0xAA00_03E0 | m << 16 | d
    }

    /// `bl` at word `at` to word `to`.
    fn bl(at: usize, to: usize) -> u32 {
        CALL | (to as u32).wrapping_sub(at as u32) & 0x03FF_FFFF
    }

    /// `adr x<d>, target` at word `at`.
    fn adr(d: u32, at: usize, target: usize) -> u32 {
        let by = (target - (BASE + 4 * at)) as u32;
        0x1000_0000 | (by & 3) << 29 | (by >> 2) << 5 | d
    }

    fn taken_by(words: &[u32]) -> Option<usize> {
        arm64(words, |ix| taken(ix.isa, &ix.func(BASE).unwrap().steps()))
    }

    fn cell_of(words: &[u32]) -> Option<(usize, usize)> {
        arm64(words, |ix| {
            taken_from_cell(ix.isa, &ix.func(BASE).unwrap().steps())
        })
    }

    /// A made-up closure whose value of 0x30 bytes is in a plain cell.
    fn plain() -> Vec<u32> {
        vec![
            word(8, 0, 0),
            byte(9, 8, 0),
            word(10, 8, 0x28),
            quad(8, 1),
            quad(8, 0x11),
            quad(8, 0x1C),
            CALL,
            RET,
        ]
    }

    /// [`plain`] with the value in a `RefCell`: its flag is asked for zero first.
    fn borrowed() -> Vec<u32> {
        vec![
            word(20, 0, 0),
            word(8, 20, 0),
            0xB500_0008 | 7 << 5, // cbnz x8, the last word
            byte(8, 20, 8),
            word(9, 20, 0x30),
            quad(20, 9),
            quad(20, 0x19),
            quad(20, 0x24),
            CALL,
            RET,
        ]
    }

    #[test]
    fn the_values_size_is_what_is_read_before_the_first_call() {
        let whole = [word(9, 0, 0x20), quads(0, 0), CALL, word(9, 0, 0x28), RET];
        assert_eq!(taken_by(&whole), Some(0x28));
        // Through a copy of the pointer too, as long as nothing writes over it.
        let copied = [copy(19, 0), quads(19, 0), word(9, 19, 0x20), CALL, RET];
        assert_eq!(taken_by(&copied), Some(0x28));
        let lost = [
            copy(19, 0),
            quads(19, 0),
            copy(19, 2),
            word(9, 19, 0x20),
            CALL,
            RET,
        ];
        assert_eq!(taken_by(&lost), Some(0x20));
        // A gap ends it, and a value not read from its start is none.
        let gap = [word(9, 0, 0x28), quads(0, 0), CALL, RET];
        assert_eq!(taken_by(&gap), Some(0x20));
        let field = [word(9, 0, 0x388), CALL, RET];
        assert_eq!(taken_by(&field), None);
    }

    #[test]
    fn a_cells_value_starts_after_the_flag_that_is_asked_first() {
        assert_eq!(cell_of(&plain()), Some((0, 0x30)));
        assert_eq!(cell_of(&borrowed()), Some((8, 0x30)));
        // The word is only a flag when it is asked for zero.
        let mut words = borrowed();
        words[2] = NOP;
        assert_eq!(cell_of(&words), Some((0, 0x38)));
        // The environment is no longer in its register.
        let mut words = plain();
        words.insert(0, copy(0, 3));
        assert_eq!(cell_of(&words), None);
    }

    /// The body in a made-up image: the builder, a layout method that loads the vtables of
    /// `closures`, the closures, and the render each of them calls first.
    fn find(closures: &[Vec<u32>]) -> Result<MessageBodyLayout, String> {
        const DATA: usize = BASE + 0x1000;
        const VTABLES: usize = DATA + 0x100;
        const RENDER: usize = 32;
        const OTHER: usize = 36;
        let mut words = vec![NOP; 40];
        words[..5].copy_from_slice(&[
            quads(0, 0),
            quad(0, 0x20),
            adr(9, 2, DATA),
            bl(3, OTHER),
            RET,
        ]);
        words[8] = adr(0, 8, DATA);
        for index in 0..closures.len() {
            words[9 + index] = adr(5, 9 + index, VTABLES + 0x40 * index);
        }
        words[9 + closures.len()] = bl(9 + closures.len(), OTHER);
        words[10 + closures.len()] = RET;
        words[RENDER..RENDER + 2].copy_from_slice(&[bl(RENDER, OTHER), RET]);
        words[OTHER..OTHER + 2].copy_from_slice(&[bl(OTHER, RENDER), RET]);
        let mut starts = vec![0, 8, RENDER, OTHER];
        let mut data = vec![0u8; 0x400];
        data[..BODY.len()].copy_from_slice(BODY.as_bytes());
        for (index, closure) in closures.iter().enumerate() {
            let start = words.len();
            starts.push(start);
            words.extend(closure);
            for (at, word) in words.iter_mut().enumerate().skip(start) {
                if *word == CALL {
                    *word = bl(at, RENDER);
                }
            }
            for (slot, value) in [(8, 8), (16, 8), (24, BASE), (32, BASE + 4 * start)] {
                let at = VTABLES - DATA + 0x40 * index + slot;
                data[at..at + 8].copy_from_slice(&(value as u64).to_le_bytes());
            }
        }
        let mut image = arm64_image(&words, &starts);
        image.segments.push(Segment {
            addr: DATA,
            bytes: data.into(),
            executable: false,
            writable: false,
        });
        let ix = Index::new(&image, Isa::Aarch64);
        message_body(&ix, &|at| at - BASE)
    }

    #[test]
    fn the_body_is_found_by_the_closures_that_render_it() {
        let found = find(&[plain(), borrowed()]).unwrap();
        let at = |rva, cell| BodyClosure { rva, cell };
        assert_eq!(found.closures, [at(160, 0), at(192, 8)]);
        assert_eq!((found.render, found.len), (128, 0x30));
        assert_eq!((found.name, found.name_len), (0x1000, BODY.len()));
    }

    #[test]
    fn a_closure_that_takes_another_size_is_not_the_bodys() {
        // Without its last eight bytes.
        let mut shorter = plain();
        shorter[2] = NOP;
        shorter[5] = NOP;
        let found = find(&[shorter.clone(), borrowed()]).unwrap();
        assert_eq!(found.closures.len(), 1);
        let missed = find(&[shorter.clone(), shorter]).unwrap_err();
        assert!(missed.contains("body render closures"), "{missed}");
        // One closure alone does not say which call is the render.
        assert!(find(&[plain()]).is_err());
    }
}

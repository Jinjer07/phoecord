//! SoundboardToVoice's place in the media engine of macOS (arm64), `libdiscord_media_core.dylib`:
//! the counterpart of [`crate::mic_block`], which says what the function does and why a detour
//! after it puts a sound into the outgoing voice.
//!
//! ```text
//! fn process(processor, block: *mut f32, samples: usize, input: *const Input) -> Answer
//! ```
//!
//! The answer is written through `x8`. Read from 2.0.102170 and 2.0.102275. As on Windows nothing
//! is taken for granted. The function is found by its check that the block is `channels * 480`
//! samples for 1 to 8 channels, with the channels read from the processor (a second function has
//! the same check of an argument). Its one caller must pass it a 48 kHz block with an input whose
//! "muted" byte is the engine's own mute flag, and must keep the answer's gate byte as the state
//! it tests together with that flag. Anything else is a miss, and the feature is off.
//!
//! Like [`crate::media_gain_arm64`] it reads the code as it is mapped, without an index.

use crate::{
    Found,
    arm64::{self, Insn, Reg, cond},
    mic_block::{MicBlock, RATE},
};

/// The condition "unsigned higher or same".
const HS: u8 = 2;
/// The stack pointer, or the zero register, as a register number.
const SP: Reg = 31;
/// How far into the function its size check is, in instructions.
const PROLOGUE: usize = 32;
/// How much of the worker is read on either side of the call, in instructions.
const REACH: usize = 1400;
/// The input's size is not known; its bytes read here are near its start.
const INPUT: usize = 0x20;
/// The same of the answer.
const ANSWER: usize = 0x40;

/// Finds [`MicBlock`] in the library's code (`__text`) mapped at `addr`, or says what is missing.
pub fn mic_block(addr: usize, code: &[u8]) -> Found<MicBlock> {
    let words: Vec<u32> = code
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    let checks: Vec<usize> = (0..words.len())
        .filter(|&at| checks_block(&words, at))
        .collect();
    let check = crate::one("microphone block's processing", &checks)?;
    let entries = check.saturating_sub(PROLOGUE)..check;
    let calls: Vec<(usize, usize)> = (0..words.len())
        .filter_map(|at| match insn(&words, at) {
            Insn::Bl { target } if entries.contains(&(target / 4)) => Some((at, target / 4)),
            _ => None,
        })
        .collect();
    let (call, process) = crate::one("call of the microphone block's processing", &calls)?;
    if !saves_first(words[process]) {
        return Err(format!(
            "the processing at {:#x} has no plain entry",
            addr + process * 4
        ));
    }
    let (out, input) = arguments(&words, call)
        .ok_or_else(|| "the block's processing is called in another way".to_owned())?;
    let before = call.saturating_sub(REACH)..call;
    let after = call + 1..words.len().min(call + 1 + REACH);
    if !before
        .clone()
        .any(|at| matches!(insn(&words, at), Insn::MovZ { imm, .. } if imm == u64::from(RATE)))
    {
        return Err(format!("the capture worker does not say {RATE} Hz"));
    }
    if !after.clone().any(|at| makes_32767(&words, at)) {
        return Err("the block is not read as samples from -1 to 1".to_owned());
    }
    let muted: Vec<usize> = before
        .clone()
        .filter_map(|at| muted(&words, before.start, at, input))
        .collect();
    let muted = crate::one("mute flag", &muted)?;
    let open: Vec<usize> = after
        .clone()
        .filter_map(|at| open(&words, at, after.end, out))
        .collect();
    let open = crate::one("gate's answer", &open)?;
    Ok(MicBlock {
        process: addr + process * 4,
        failed: 0,
        open,
        muted,
    })
}

/// The instruction at index `at`, with targets as offsets into the code.
fn insn(words: &[u32], at: usize) -> Insn {
    words
        .get(at)
        .map_or(Insn::Other(0), |&word| arm64::decode(word, at * 4))
}

/// Whether the word at `at` starts the check of the block's size: `sub a, c, #9; cmn a, #8; b.hs
/// next`, `c` loaded from `[x0, _]` before it, and at `next` `lsl t, c, #9; sub t, t, c, lsl #5;
/// cmp t, samples; b.ne`, `samples` being the function's `x2`.
fn checks_block(words: &[u32], at: usize) -> bool {
    // `sub xd, xn, #9`.
    let word = words[at];
    if word & 0xFFFF_FC00 != 0xD100_2400 {
        return false;
    }
    let (a, c) = ((word & 0x1F) as Reg, ((word >> 5) & 0x1F) as Reg);
    let Insn::CmnImm {
        rn,
        imm: 8,
        wide: true,
    } = insn(words, at + 1)
    else {
        return false;
    };
    let Insn::BCond { cond: HS, target } = insn(words, at + 2) else {
        return false;
    };
    let next = target / 4;
    let (shift, sub) = (
        words.get(next).copied().unwrap_or(0),
        words.get(next + 1).copied().unwrap_or(0),
    );
    let t = shift & 0x1F;
    let channels = u32::from(c);
    let Insn::CmpReg {
        rn: size,
        rm: samples,
        wide: true,
    } = insn(words, next + 2)
    else {
        return false;
    };
    let start = at.saturating_sub(PROLOGUE);
    rn == a
        // `lsl xt, xc, #9`.
        && shift & 0xFFFF_FC00 == 0xD377_D800
        && shift >> 5 & 0x1F == channels
        // `sub xt, xt, xc, lsl #5`.
        && sub == 0xCB00_1400 | channels << 16 | t << 5 | t
        && u32::from(size) == t
        && matches!(insn(words, next + 3), Insn::BCond { cond: cond::NE, .. })
        && (start..at).any(|i| {
            matches!(insn(words, i), Insn::Load { rt, rn: 0, size: 8, .. } if rt == c)
        })
        && (start..at).any(|i| {
            matches!(insn(words, i), Insn::MovReg { rd, rm: 2, wide: true } if rd == samples)
        })
}

/// Whether `word` is a function's first: `stp _, _, [sp, #-n]!`, of `x` or `d` registers.
fn saves_first(word: u32) -> bool {
    matches!(word & 0xFFC0_0000, 0xA980_0000 | 0x6D80_0000)
        && (word >> 5) & 0x1F == u32::from(SP)
        && word & 1 << 21 != 0
}

/// Where the caller keeps the answer and the input, as offsets from its `sp`: `x8` and `x3` are
/// addresses in its frame, the processor, the block and its size are loaded.
fn arguments(words: &[u32], call: usize) -> Option<(usize, usize)> {
    let out = frame(words, call, 8)?;
    let input = frame(words, call, 3)?;
    (0..3)
        .all(|reg| {
            matches!(
                last_write(words, call, reg).map(|at| insn(words, at)),
                Some(Insn::Load { size: 8, .. })
            )
        })
        .then_some((out, input))
}

/// The last of the few instructions before `at` that may write `reg`. One not decoded counts when
/// its lowest five bits name the register, where nearly every instruction has its result.
fn last_write(words: &[u32], at: usize, reg: Reg) -> Option<usize> {
    const NEAR: usize = 16;
    (at.saturating_sub(NEAR)..at)
        .rev()
        .find(|&i| match insn(words, i) {
            Insn::Store { .. }
            | Insn::CmpImm { .. }
            | Insn::CmnImm { .. }
            | Insn::CmpReg { .. }
            | Insn::B { .. }
            | Insn::BCond { .. }
            | Insn::Cbz { .. }
            | Insn::Tbz { .. } => false,
            // A call may change any register that is not saved.
            Insn::Bl { .. } | Insn::Blr { .. } => reg < 19,
            _ => words[i] & 0x1F == u32::from(reg),
        })
}

/// The offset from `sp` of the address in `reg` before `at`: `add reg, sp, #a`, with an
/// `add reg, reg, #b` after it when the frame is large.
fn frame(words: &[u32], at: usize, reg: Reg) -> Option<usize> {
    let add = last_write(words, at, reg)?;
    match insn(words, add) {
        Insn::AddImm { rn: SP, imm, .. } => Some(imm),
        Insn::AddImm { rn, imm, .. } if rn == reg => {
            match insn(words, last_write(words, add, reg)?) {
                Insn::AddImm {
                    rn: SP, imm: page, ..
                } => Some(page + imm),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The offset from `sp` of the byte loaded or stored at `[rn, #offset]` before `at`.
fn frame_byte(words: &[u32], at: usize, rn: Reg, offset: usize) -> Option<usize> {
    if rn == SP {
        return Some(offset);
    }
    Some(frame(words, at, rn)? + offset)
}

/// The offset in the input of the "muted" byte, when the word at `at` stores it: a byte loaded
/// from a field of the worker, which the worker set to whether the engine's shared mute flag is
/// not 0.
fn muted(words: &[u32], start: usize, at: usize, input: usize) -> Option<usize> {
    let Insn::Store {
        rt,
        rn,
        offset,
        size: 1,
    } = insn(words, at)
    else {
        return None;
    };
    let within = frame_byte(words, at, rn, offset)?
        .checked_sub(input)
        .filter(|&within| within < INPUT)?;
    let Insn::Load {
        rn: worker,
        offset: field,
        size: 1,
        ..
    } = insn(words, last_write(words, at, rt)?)
    else {
        return None;
    };
    if worker == SP {
        return None;
    }
    (start..at)
        .any(|i| mirrors_flag(words, i, field))
        .then_some(within)
}

/// `ldrb f, [shared, _]; cmp f, #0; cset m, ne; strb m, [worker, #field]`, ending at `at`.
fn mirrors_flag(words: &[u32], at: usize, field: usize) -> bool {
    let Some(first) = at.checked_sub(3) else {
        return false;
    };
    let Insn::Store {
        rt,
        offset,
        size: 1,
        ..
    } = insn(words, at)
    else {
        return false;
    };
    let (load, cmp, set) = (
        insn(words, first),
        insn(words, first + 1),
        insn(words, first + 2),
    );
    offset == field
        && matches!(set, Insn::Cset { rd, cond: cond::NE } if rd == rt)
        && matches!(
            (load, cmp),
            (Insn::Load { rt: flag, size: 1, .. }, Insn::CmpImm { rn, imm: 0, wide: false })
                if rn == flag
        )
}

/// The offset in the answer of the gate's byte, when the word at `at` tests whether the function
/// failed: `cmp failed, #1; b.ne worked`, `failed` read from the answer's start. Otherwise the
/// state is "unknown" (`mov state, #2; b _`), and at `worked` it is the gate's byte. Later the
/// worker looks at the mute flag only when the state is unknown (`cmp state, #2; b.ne _;
/// cbz muted, _`).
fn open(words: &[u32], at: usize, end: usize, out: usize) -> Option<usize> {
    let Insn::CmpImm {
        rn: failed,
        imm: 1,
        wide: false,
    } = insn(words, at)
    else {
        return None;
    };
    let Insn::BCond {
        cond: cond::NE,
        target,
    } = insn(words, at + 1)
    else {
        return None;
    };
    let worked = target / 4;
    if !(at + 4..end).contains(&worked) || !matches!(insn(words, worked - 1), Insn::B { .. }) {
        return None;
    }
    // The failure stays in its register over the calls between.
    (at.saturating_sub(120)..at)
        .any(|i| {
            matches!(
                insn(words, i),
                Insn::Load { rt, rn: SP, offset, size: 4 } if rt == failed && offset == out
            )
        })
        .then_some(())?;
    let Insn::MovZ {
        rd: state, imm: 2, ..
    } = insn(words, worked - 2)
    else {
        return None;
    };
    let gate = (worked..worked + 24).find_map(|i| match insn(words, i) {
        Insn::Load {
            rt,
            rn,
            offset,
            size: 1,
        } if rt == state => frame_byte(words, i, rn, offset),
        _ => None,
    })?;
    let tested = (worked..end).any(|i| {
        matches!(insn(words, i), Insn::CmpImm { rn, imm: 2, wide: false } if rn == state)
            // Constants may be made between the compare and its branch.
            && (i + 1..i + 5)
                .find(|&i| !matches!(insn(words, i), Insn::MovZ { .. } | Insn::MovK { .. }))
                .is_some_and(|i| {
                    matches!(insn(words, i), Insn::BCond { cond: cond::NE, .. })
                        && (i + 1..i + 3).any(|i| matches!(insn(words, i), Insn::Cbz { .. }))
                })
    });
    gate.checked_sub(out)
        .filter(|&gate| tested && (4..ANSWER).contains(&gate))
}

/// `movz w, #0xfe00; movk w, #0x46ff, lsl #16` at `at`: 32767.0, the scale of 16-bit samples.
fn makes_32767(words: &[u32], at: usize) -> bool {
    let Insn::MovK {
        rd,
        imm: 0x46FF,
        shift: 16,
        ..
    } = insn(words, at)
    else {
        return false;
    };
    (at.saturating_sub(4)..at)
        .any(|i| matches!(insn(words, i), Insn::MovZ { rd: low, imm: 0xFE00, .. } if low == rd))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOP: u32 = 0xD503_201F;
    /// Where the made-up library is mapped.
    const AT: usize = 0x4000;
    /// Word indices of the worker's call and of the function.
    const CALL: usize = 60;
    const PROCESS: usize = 400;

    fn set(words: &mut [u32], at: usize, new: &[u32]) {
        words[at..at + new.len()].copy_from_slice(new);
    }

    fn branch(op: u32, from: usize, to: usize) -> u32 {
        op | (((to as i64 - from as i64) as u32) & 0x03FF_FFFF)
    }

    /// `b.cond`, `cond` as in the instruction.
    fn b_cond(cond: u32, from: usize, to: usize) -> u32 {
        0x5400_0000 | (((to - from) as u32) << 5) | cond
    }

    /// `ldrb`/`strb wt, [xn, #offset]`.
    fn ldrb(t: u32, n: u32, offset: u32) -> u32 {
        0x3940_0000 | offset << 10 | n << 5 | t
    }
    fn strb(t: u32, n: u32, offset: u32) -> u32 {
        0x3900_0000 | offset << 10 | n << 5 | t
    }
    /// `add xd, xn, #imm`, and with `lsl #12`.
    fn add(d: u32, n: u32, imm: u32) -> u32 {
        0x9100_0000 | imm << 10 | n << 5 | d
    }
    fn add_page(d: u32, n: u32, imm: u32) -> u32 {
        add(d, n, imm) | 1 << 22
    }
    /// `ldr xt, [xn, #offset]`.
    fn ldr(t: u32, n: u32, offset: u32) -> u32 {
        0xF940_0000 | (offset / 8) << 10 | n << 5 | t
    }

    /// The worker and the function in the shape both builds have them: the input at `sp + 0x1128`,
    /// the answer at `sp + 0x1148`.
    fn library() -> Vec<u32> {
        let mut w = vec![NOP; 500];
        set(
            &mut w,
            4,
            &[
                ldrb(11, 8, 0x232),
                0x7100_017F, // cmp w11, #0
                0x1A9F_07E9, // cset w9, ne
                strb(9, 19, 0xC1D),
            ],
        );
        set(
            &mut w,
            20,
            &[
                ldrb(20, 19, 0xC1D),
                0x1A9F_17EA, // cset w10, eq
                add_page(8, 31, 1),
                add(8, 8, 0xA8),
                strb(20, 8, 0x88),
                strb(10, 8, 0x89),
                0x5297_7002, // mov w2, #0xbb80
            ],
        );
        set(
            &mut w,
            CALL - 7,
            &[
                ldr(0, 19, 0x38),
                add_page(8, 31, 1),
                add(8, 8, 0x148),
                add_page(3, 31, 1),
                add(3, 3, 0x128),
                ldr(1, 31, 0x40),
                ldr(2, 31, 0x78),
                branch(0x9400_0000, CALL, PROCESS),
            ],
        );
        set(
            &mut w,
            80,
            &[
                0xB951_4BF5, // ldr w21, [sp, #0x1148]
                NOP,
                0x7100_06BF, // cmp w21, #1
                b_cond(1, 83, 90),
            ],
        );
        set(
            &mut w,
            88,
            &[
                0x5280_0056, // mov w22, #2
                branch(0x1400_0000, 89, 120),
                add_page(8, 31, 1),
                add(8, 8, 0xA8),
                ldrb(22, 8, 0xD0),
                ldrb(9, 8, 0xD1),
            ],
        );
        set(
            &mut w,
            120,
            &[
                0x529F_C00C, // mov w12, #0xfe00
                0x72A8_DFEC, // movk w12, #0x46ff, lsl #16
                0x7100_0ADF, // cmp w22, #2
                b_cond(1, 123, 130),
                0xB940_73E8, // ldr w8, [sp, #0x70]
                0x3400_0088, // cbz w8
            ],
        );
        set(
            &mut w,
            PROCESS,
            &[
                0x6DB7_33ED, // stp d13, d12, [sp, #-0x90]!
                0xAA02_03F6, // mov x22, x2
                0xAA08_03F8, // mov x24, x8
                ldr(23, 0, 0x488),
                0xD100_26E8, // sub x8, x23, #9
                0xB100_211F, // cmn x8, #8
                b_cond(2, PROCESS + 6, PROCESS + 9),
                NOP,
                NOP,
                0xD377_DAE8, // lsl x8, x23, #9
                0xCB17_1508, // sub x8, x8, x23, lsl #5
                0xEB16_011F, // cmp x8, x22
                b_cond(1, PROCESS + 12, PROCESS + 20),
            ],
        );
        w
    }

    fn find(words: &[u32]) -> Found<MicBlock> {
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        mic_block(AT, &code)
    }

    #[test]
    fn the_function_and_its_bytes_are_found() {
        assert_eq!(
            find(&library()),
            Ok(MicBlock {
                process: AT + PROCESS * 4,
                failed: 0,
                open: 0x30,
                muted: 8,
            })
        );
    }

    #[test]
    fn every_part_of_the_proof_is_needed() {
        // Each is a word of the library that is changed, and what it is changed to.
        let changes = [
            ("the mute flag's test", 6, 0x1A9F_17E9),
            ("the mute field", 7, strb(9, 19, 0xC1E)),
            ("the input's mute byte", 24, strb(10, 8, 0x88)),
            ("the rate", 26, NOP),
            ("the answer's address", CALL - 5, NOP),
            ("the block", CALL - 2, NOP),
            ("the failure", 80, 0xB951_4FF5),
            ("the unknown state", 88, 0x5280_0036),
            ("the gate's byte", 92, ldrb(23, 8, 0xD0)),
            ("the scale", 121, NOP),
            ("the state's test", 122, 0x7100_0ABF),
            ("the look at the mute flag", 125, NOP),
            ("the entry", PROCESS, NOP),
            ("the samples", PROCESS + 1, 0xAA03_03F6),
            (
                "the channels of the processor",
                PROCESS + 3,
                ldr(23, 1, 0x488),
            ),
            ("the most channels", PROCESS + 5, 0xB100_1D1F),
            ("the 480 frames", PROCESS + 10, 0xCB17_1908),
        ];
        for (what, at, word) in changes {
            let mut words = library();
            assert_ne!(words[at], word, "{what}");
            words[at] = word;
            assert!(find(&words).is_err(), "{what}");
        }
    }

    #[test]
    fn a_second_caller_or_function_is_a_miss() {
        let mut words = library();
        words[300] = branch(0x9400_0000, 300, PROCESS);
        assert!(find(&words).is_err());
        let mut words = library();
        let copy = words[PROCESS..PROCESS + 13].to_vec();
        set(&mut words, 450, &copy);
        assert!(find(&words).is_err());
        assert!(find(&[]).is_err());
    }

    /// The real library as a file: `PHOECORD_MEDIA_DYLIB` names it. Its `__TEXT` starts the file at
    /// address 0, so an offset in it is an address; what is before the code is no code that matches.
    #[test]
    #[ignore = "needs PHOECORD_MEDIA_DYLIB"]
    fn the_real_library_has_the_function() {
        let path = std::env::var("PHOECORD_MEDIA_DYLIB").expect("PHOECORD_MEDIA_DYLIB");
        let file = std::fs::read(path).unwrap();
        let started = std::time::Instant::now();
        let at = mic_block(0, &file).unwrap();
        println!("{at:x?} in {} ms", started.elapsed().as_millis());
        assert_eq!((at.failed, at.open, at.muted), (0, 0x30, 8));
    }
}

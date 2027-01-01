//! The function that reads one text frame of the voice gateway, for VoicePing's `others`: which
//! user sends which audio stream (`SPEAKING`, op 5, names a user and their SSRC).
//!
//! The client's call code (`libdiscord`'s `voice` crate) turns each JSON frame the voice server
//! sends into a message with `decode(out, call, text, len, ..)`: its first call is
//! `serde_json::from_str(&value, text, len)`, then it looks up `op`, `d` and `seq`, and its trace
//! line is `voice gateway <-`. Only the text is read at its entry; nothing it does changes.
//!
//! On arm64 `out` is in `x8` and the others are one register down, in both calls alike. Read on
//! Windows Canary 2.0.102280 and Stable 2.0.102170, and on macOS Stable 2.0.102170 and Canary
//! 2.0.102346. Windows x64 and macOS arm64: VoicePing reads the voice engine's packets there.

use crate::{
    Found,
    index::{Index, Isa, Op, Reg},
};

/// The trace line the decoder writes for each frame it reads.
pub const MARK: &[u8] = b"voice gateway <-";

/// `decode(out, call, text, len, ..)`, the entry of the voice gateway's text frame decoder.
pub fn text_decoder(ix: &Index<'_>) -> Found<usize> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true } | Isa::Aarch64) {
        return Err("voice gateway: Windows x64 and macOS arm64 only".into());
    }
    let mut found: Vec<usize> = ix
        .literal(MARK)
        .iter()
        .filter(|f| passes_text_on(ix.isa, &f.head(40)))
        .map(|f| f.start)
        .collect();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [one] => Ok(one),
        _ => Err(format!(
            "voice gateway: {} functions trace `voice gateway <-` and hand their text on, not 1",
            found.len()
        )),
    }
}

/// Whether the first call gets the entry's second and third arguments past its slot as its own
/// first two past the slot, untouched before: `from_str(out, text, len)`.
fn passes_text_on(isa: Isa, steps: &[crate::index::Step]) -> bool {
    let (Some(text), Some(len), Some(to_text), Some(to_len)) = (
        isa.slot_arg(1),
        isa.slot_arg(2),
        isa.slot_arg(0),
        isa.slot_arg(1),
    ) else {
        return false;
    };
    let Some(at) = steps.iter().position(|s| matches!(s.op, Op::Call(_))) else {
        return false;
    };
    // What each register holds at the call: the entry's value of which register, if any.
    let mut holds: [Option<Reg>; 32] = std::array::from_fn(|r| Reg::try_from(r).ok());
    for s in &steps[..at] {
        match s.op {
            Op::Move { dst, src } => holds[usize::from(dst) % 32] = holds[usize::from(src) % 32],
            _ => {
                for (r, held) in holds.iter_mut().enumerate() {
                    if s.writes & (1 << r) != 0 {
                        *held = None;
                    }
                }
            }
        }
    }
    holds[usize::from(to_text) % 32] == Some(text) && holds[usize::from(to_len) % 32] == Some(len)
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

    fn passes(code: &[u8]) -> bool {
        let mut code = code.to_vec();
        let end = code.len();
        code.resize(0x200, 0xc3);
        let img = image(Format::Pe, code);
        let isa = Isa::X86_64 { win64: true };
        passes_text_on(isa, &op::decode(&img, isa, BASE, BASE + end))
    }

    /// `mov rdi, r9; mov r14, rdx; mov rbx, rcx; lea rsi, [rbp+50h]; mov rcx, rsi; mov rdx, r8;
    /// mov r8, r9; call +0x100`: the decoder's own opening.
    const OPENING: [u8; 26] = [
        0x4c, 0x89, 0xcf, // mov rdi, r9
        0x49, 0x89, 0xd6, // mov r14, rdx
        0x48, 0x89, 0xcb, // mov rbx, rcx
        0x48, 0x8d, 0x75, 0x50, // lea rsi, [rbp+50h]
        0x48, 0x89, 0xf1, // mov rcx, rsi
        0x4c, 0x89, 0xc2, // mov rdx, r8
        0x4d, 0x89, 0xc8, // mov r8, r9
        0xe8, 0x00, 0x01, 0x00, // call (the last byte below)
    ];

    #[test]
    fn the_text_and_its_length_are_handed_on() {
        let mut code = OPENING.to_vec();
        code.push(0x00);
        assert!(passes(&code));
    }

    #[test]
    fn a_length_written_over_first_is_not_the_text() {
        // `mov r8, r9` before `mov rdx, r8`: rdx then gets the length.
        let mut code = OPENING[..16].to_vec();
        code.extend([0x4d, 0x89, 0xc8, 0x4c, 0x89, 0xc2, 0xe8, 0, 1, 0, 0]);
        assert!(!passes(&code));
    }

    /// The opening on macOS: `mov x20, x3; mov x23, x2; mov x21, x0; mov x19, x8;
    /// sub x8, x29, #0xa0; mov x0, x1; mov x1, x2; bl`.
    #[test]
    fn arm64_hands_the_same_two_on() {
        const OPENING: [u32; 9] = [
            0xAA03_03F4,
            0xAA02_03F7,
            0xAA00_03F5,
            0xAA08_03F3,
            0xD102_83A8,
            0xAA01_03E0,
            0xAA02_03E1,
            0x9400_0010,
            0xD65F_03C0,
        ];
        let passes = |code: &[u32]| {
            crate::index::test_image::arm64(code, |ix| {
                passes_text_on(ix.isa, &ix.func(BASE).unwrap().steps())
            })
        };
        assert!(passes(&OPENING));
        // The length goes over the text before the text is handed on.
        let mut swapped = OPENING;
        swapped.swap(5, 6);
        assert!(!passes(&swapped));
        assert!(!passes(&[&OPENING[..7], &OPENING[8..]].concat()), "no call");
    }

    #[test]
    fn no_call_is_no_decoder() {
        assert!(!passes(&OPENING[..22]));
    }
}

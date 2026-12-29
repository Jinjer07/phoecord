//! What decides that a message's hover bar shows its extra buttons (copy link, mark unread, pin,
//! thread, ...), which ShowAllMessageButtons makes true with no key held.
//!
//! The client keeps "Shift is held" per window from the window's own "modifiers changed" events
//! (`mana-foundation`'s `window_state.rs`); the chat reads it when it renders and marks the rows
//! it applies to. For the row under the pointer one small function packs what its bar depends on
//! into one word: bit 0 "extra buttons" is the row's Shift mark (`+0x41` of the row's state on
//! 2.0.101989) unless something of the row is open (`+0x3c`), and developer mode and three more
//! flags follow a byte apart. The bar's button list is made from that word alone.
//!
//! The patch drops the Shift mark from bit 0: `and r15b, [rcx + 0x41]` becomes a `nop`, so the
//! bit is "nothing of the row is open". Nothing else sees a held Shift: a click still reads the
//! real one (Shift+click on "Delete" is what skips its question).
//!
//! Located by that shape: a function of a few calls that opens on "load a flag of the first
//! argument, flip it, `and` another flag of the same argument" and packs flags at bits 8, 16, 24
//! and 32. One match on Stable 2.0.101989 and, with System V's first argument register, on Linux
//! x86-64 from 2.0.101989 to 2.0.102198.
//!
//! macOS arm64 (2.0.102170 and 2.0.102275) has the same function with the same offsets: two loads
//! and `bic wF, wMARK, wOPEN`, which the patch makes `mvn wF, wOPEN`. The other flags are picked
//! as constants there, and the last instruction before the frame goes puts bit 0 of `wF` in.

use crate::{
    Found,
    index::{Index, Isa, Op, Reg},
    locate::CodePatch,
    one,
};

/// The most bytes the function takes (0x95 on Stable 2.0.101989).
const MOST: usize = 0x100;
/// How many instructions the flag's load is within: after the pushes and the frame.
const HEAD: usize = 16;
/// The bits the other flags are packed at, as `shl`'s operand.
const PACKED_AT: [u8; 4] = [8, 16, 24, 32];

/// The patch that shows every button of a message's hover bar without Shift.
pub fn expanded_patch(ix: &Index<'_>) -> Found<CodePatch> {
    if ix.isa == Isa::Aarch64 {
        return arm64_patch(ix);
    }
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return Err("the hover bar's extra buttons are only located on x86-64 and arm64".into());
    }
    let state = ix.isa.arg(0).ok_or("no first argument register")?;
    let sites: Vec<usize> = ix
        .heads(HEAD, |head| {
            head.iter()
                .any(|step| matches!(step.op, Op::Load { base, size: 1, .. } if base == state))
        })
        .iter()
        .filter(|func| func.size() <= MOST)
        .filter_map(|func| {
            let code = ix.image.read(func.start, func.size())?;
            packs_flags(code)
                .then(|| shift_mark(code, state))
                .flatten()
                .map(|at| func.start + at)
        })
        .collect();
    let site = one("the hover bar's flags", &sites)?;
    let code = ix
        .image
        .read(site, 4)
        .ok_or_else(|| format!("{site:#x} is unmapped"))?;
    CodePatch::at(ix, site, &skipped(code))
}

/// [`expanded_patch`] on arm64.
fn arm64_patch(ix: &Index<'_>) -> Found<CodePatch> {
    let sites: Vec<(usize, u32)> = ix
        .heads(HEAD, |head| {
            head.iter().any(|step| {
                matches!(
                    step.op,
                    Op::Load {
                        base: 0,
                        size: 1,
                        ..
                    }
                )
            })
        })
        .iter()
        .filter(|func| func.size() <= MOST)
        .filter_map(|func| {
            let code = ix.image.read(func.start, func.size())?;
            let words: Vec<u32> = code
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&word| u32::from_le_bytes(word))
                .collect();
            let (at, patched) = arm64_shift_mark(&words)?;
            Some((func.start + 4 * at, patched))
        })
        .collect();
    let (site, patched) = one("the hover bar's flags", &sites)?;
    CodePatch::at(ix, site, &patched.to_le_bytes())
}

/// Where `code` has the `bic` of `ldrb wM, [x0, #mark]; ldrb wO, [x0, #open]; bic wF, wM, wO`, and
/// the `mvn wF, wO` for it. Only when `wF` ends as bit 0 of a result whose other flags are packed
/// at bits 8, 16, 24 and 32.
fn arm64_shift_mark(code: &[u32]) -> Option<(usize, u32)> {
    let packs = [0x5280_2000, 0x52A0_0020, 0x52A0_2000]
        .iter()
        // `mov wN, #0x100`, `#0x10000` and `#0x1000000`.
        .all(|&flag| code.iter().any(|word| word & !0x1F == flag))
        // `orr xD, xN, xM, lsl #32`.
        && code.iter().any(|word| word & 0xFFE0_FC00 == 0xAA00_8000);
    // The register a `ldrb wN, [x0, #at]` fills.
    let loads = |word: u32| (word & 0xFFC0_03E0 == 0x3940_0000).then_some(word & 0x1F);
    code.windows(3).take(HEAD).enumerate().find_map(|(n, w)| {
        let (mark, open) = (loads(w[0])?, loads(w[1])?);
        let flag = w[2] & 0x1F;
        let bic = 0x0A20_0000 | open << 16 | mark << 5 | flag;
        // `bfxil x0, xF, #0, #1`.
        let bit0 = 0xB340_0000 | flag << 5;
        (packs && mark != open && w[2] == bic && code.contains(&bit0))
            .then_some((n + 2, 0x2A20_03E0 | open << 16 | flag))
    })
}

/// The `and` at the start of `code` as a `nop` of its length: four bytes with a REX prefix, three
/// without, and then the unchanged byte after it, since Windows writes a patch of 1, 2 or 4 bytes.
fn skipped(code: &[u8]) -> [u8; 4] {
    if is_rex(code[0]) {
        [0x0F, 0x1F, 0x40, 0x00]
    } else {
        [0x0F, 0x1F, 0x00, code[3]]
    }
}

fn is_rex(byte: u8) -> bool {
    byte & 0xF0 == 0x40
}

/// Where `code` has the `and r8, [state + mark]` of `mov r8, [state + open]; xor r8, 1; and r8,
/// [state + mark]`, all of one register. `state` is `rcx`, on Linux `rdi`.
fn shift_mark(code: &[u8], state: Reg) -> Option<usize> {
    // `[state + disp8]` with the register of `modrm`.
    let field = |modrm: u8| modrm & 0xC7 == 0x40 | state;
    (0..code.len()).find_map(|start| {
        let rest = &code[start..];
        // `44` for r8b to r15b as the register of a load or an `and`, `41` as `xor`'s operand.
        let (load, flip, and) = match rest {
            [
                0x44,
                0x8A,
                load,
                _,
                0x41,
                0x80,
                flip,
                1,
                0x44,
                0x22,
                and,
                _,
                ..,
            ] => (load, flip, and),
            [0x8A, load, _, 0x80, flip, 1, 0x22, and, _, _, ..] => (load, flip, and),
            _ => return None,
        };
        let same = load == and && field(*load) && *flip == 0xF0 | (load >> 3 & 7);
        same.then_some(start + if rest[0] == 0x44 { 8 } else { 6 })
    })
}

/// Whether `code` shifts something left by each of [`PACKED_AT`]: `shl r, imm8`.
fn packs_flags(code: &[u8]) -> bool {
    PACKED_AT.iter().all(|&bits| {
        code.windows(3)
            .any(|w| w[0] == 0xC1 && w[1] & 0xF8 == 0xE0 && w[2] == bits)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stable 2.0.101989's function, 149 bytes at `0xa2d6160`.
    const FLAGS: &str = "415741565657555348 83ec284c89c74889d6448a793c4180f70144227941498d88f8670000\
                         e891caa80589c34c8bb6e80100004889f94c89f2e882ab9a0289c54889f94c89f2e86580\
                         9a024531f64885c0410f95c64889f94889f2e8c09ba8020fb6c048c1e02041c1e6184909\
                         c6400fb6c5c1e0104c09f00fb6cbc1e1084809c1410fb6c74809c84883c4285b5d5f5e41\
                         5e415fc3";

    /// Linux 2.0.102170's function, 154 bytes.
    const FLAGS_SYSV: &str = "554157415641554154535049 89d74989f6448a6f3c4180f50144226f41488dbaf8670000\
                              ff15f47e4d0789c34d8ba6e80100004c89ff4c89e6ff157fec570789c54c89ff4c89e6ff\
                              15c98858074531e44885c0410f95c44c89ff4c89f6ff15636161070fb6c048c1e02041c1\
                              e4184909c4400fb6c5c1e0104c09e00fb6cbc1e1084809c1410fb6c54809c84883c4085b\
                              415c415d415e415f5dc3";
    const RCX: Reg = 1;
    const RDI: Reg = 7;

    fn bytes(hex: &str) -> Vec<u8> {
        let hex: String = hex.split_whitespace().collect();
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn the_shift_mark_is_found_and_only_it_is_dropped() {
        let code = bytes(FLAGS);
        assert_eq!(code.len(), 0x95);
        assert!(packs_flags(&code));
        let at = shift_mark(&code, RCX).unwrap();
        assert_eq!(at, 0x1A);
        assert_eq!(code[at..at + 4], [0x44, 0x22, 0x79, 0x41]);
        assert_eq!(skipped(&code[at..]), [0x0F, 0x1F, 0x40, 0x00]);
    }

    #[test]
    fn linux_has_the_row_in_rdi() {
        let code = bytes(FLAGS_SYSV);
        assert_eq!(code.len(), 0x9A);
        assert!(packs_flags(&code));
        let at = shift_mark(&code, RDI).unwrap();
        assert_eq!(code[at..at + 4], [0x44, 0x22, 0x6F, 0x41]);
        assert_eq!(skipped(&code[at..]), [0x0F, 0x1F, 0x40, 0x00]);
        // The other system's register holds something else there.
        assert_eq!(shift_mark(&code, RCX), None);
        assert_eq!(shift_mark(&bytes(FLAGS), RDI), None);
    }

    /// macOS 2.0.102170's function up to where its frame goes. 2.0.102275's differs in the calls
    /// and one offset.
    #[rustfmt::skip]
    const FLAGS_ARM64: [u32; 40] = [
        0xA9BC5FF8, 0xA90157F6, 0xA9024FF4, 0xA9037BFD, 0x9100C3FD, 0xAA0203F3, 0xAA0103F4, 0x39410408,
        0x3940F009, 0x0A290118, 0x528CFF08, 0x8B080040, 0x954E1753, 0xAA0003F5, 0xF940F696, 0xAA1303E0,
        0xAA1603E1, 0x953FEFC2, 0xAA0003F7, 0xAA1303E0, 0xAA1603E1, 0x953FE67A, 0xAA0003F6, 0xAA1303E0,
        0xAA1403E1, 0x9542DE36, 0x12001C08, 0x52A02009, 0xF10002DF, 0x9A8903E9, 0xAA088128, 0x710002FF,
        0x52A00029, 0x9A9F1129, 0x710002BF, 0x5280200A, 0x9A9F114A, 0xAA0A0129, 0xAA090100, 0xB3400300,
    ];

    #[test]
    fn arm64_drops_the_mark_from_its_bic() {
        // `bic w24, w8, w9` becomes `mvn w24, w9`.
        assert_eq!(arm64_shift_mark(&FLAGS_ARM64), Some((9, 0x2A29_03F8)));
        // The mark read through another register, the flag of another register put in, no flag at
        // bit 32, or an `and` of the two loads.
        for (at, word) in [
            (7, 0x3941_0428),
            (39, 0xB340_02E0),
            (30, 0xAA08_0128),
            (9, 0x0A09_0118),
        ] {
            let mut other = FLAGS_ARM64;
            other[at] = word;
            assert_eq!(arm64_shift_mark(&other), None, "word {at}");
        }
        use crate::index::test_image::{BASE, arm64_functions};
        let mut words = FLAGS_ARM64.to_vec();
        words.push(0xD65F_03C0); // ret
        let patch = arm64_functions(&words, &[0], expanded_patch).unwrap();
        assert_eq!((patch.site, patch.len), (BASE + 36, 4));
        assert_eq!(patch.shipped[..4], 0x0A29_0118_u32.to_le_bytes());
        assert_eq!(patch.patched[..4], 0x2A29_03F8_u32.to_le_bytes());
    }

    #[test]
    fn a_low_register_keeps_the_byte_after_the_and() {
        // `mov bl, [rcx + 0x3c]; xor bl, 1; and bl, [rcx + 0x41]; push rsi`.
        let code = [0x8A, 0x59, 0x3C, 0x80, 0xF3, 1, 0x22, 0x59, 0x41, 0x56];
        assert_eq!(shift_mark(&code, RCX), Some(6));
        assert_eq!(skipped(&code[6..]), [0x0F, 0x1F, 0x00, 0x56]);
    }

    #[test]
    fn another_register_base_or_packing_is_not_it() {
        let code = bytes(FLAGS);
        let at = shift_mark(&code, RCX).unwrap();
        // Another register is flipped; the `and` reads through `rdx`.
        for (byte, value) in [(at - 2, 0xF6), (at + 2, 0x7A)] {
            let mut other = code.clone();
            other[byte] = value;
            assert_eq!(shift_mark(&other, RCX), None);
        }
        assert_eq!(shift_mark(&code[..at + 2], RCX), None);
        assert!(!packs_flags(&code[..0x60]));
    }
}

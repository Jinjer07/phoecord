//! VolumeBooster's sites in the media engine of macOS (arm64), `libdiscord_media_core.dylib`: the
//! counterpart of [`crate::media_gain`], which says what the four places do.
//!
//! arm64 makes both ceilings in a register, so each site is the instruction that makes one:
//! `movz wN, #0x4348, lsl #16` for the conversion's 200.0 and `fmov sN, #2.0` for the three gain
//! clamps. `clamp(x, 0, 2)` is `fcmp x, #0.0; movi z, #0; fcsel f, z, x, mi; fmov c, #2.0;
//! fcmp f, c; fcsel r, c, f, gt`. Read from 2.0.102170 and 2.0.102275. Three more clamps to 2.0
//! have nothing to do with a participant's gain; nothing here takes them.
//!
//! Like the Windows one it reads the code as it is mapped, without an index: it runs while the
//! library loads.

use crate::{
    Found,
    arm64::{self, Insn},
    media_gain::GainSites,
    table::volume_arm64::{Fp, MAKES_100, MAKES_200, Site},
};

/// The engine library's file name.
pub const MODULE: &str = "libdiscord_media_core.dylib";
/// `fmov sN, #2.0` without `sN`.
pub const MAKES_2: u32 = 0x1E20_1000;

/// How far after a clamp its gain may reach the sink's setter, in instructions.
const REACH: usize = 24;

/// Finds the four sites in the library's code (`__text`) mapped at `addr`, or says which missed.
pub fn gain_sites(addr: usize, code: &[u8]) -> Found<GainSites> {
    let words: Vec<u32> = code
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    let mut conversions = Vec::new();
    let mut clamps = Vec::new();
    for (index, word) in words.iter().enumerate() {
        match word & !0x1F {
            MAKES_200
                if conversion(&Site {
                    code: &words,
                    index,
                }) =>
            {
                conversions.push(addr + index * 4)
            }
            MAKES_2 => clamps.extend(clamp(&words, index)),
            _ => {}
        }
    }
    let conversion = crate::one("volume-to-gain conversion", &conversions)?;
    let to_sink: Vec<&Clamp> = clamps.iter().filter(|c| c.to_sink).collect();
    let stored: Vec<(usize, usize)> = to_sink
        .iter()
        .filter_map(|c| c.stored.map(|field| (c.index, field)))
        .collect();
    let (set_gain, field) = crate::one("gain clamp of SetUserVolume", &stored)?;
    let rebinds: Vec<usize> = to_sink
        .iter()
        .filter(|c| c.stored.is_none())
        .map(|c| c.index)
        .collect();
    let rebind = crate::one("gain clamp of a sink's rebind", &rebinds)?;
    // The clamp of the stored gain, read from the same field.
    let creates: Vec<usize> = clamps
        .iter()
        .filter(|c| !c.to_sink && c.reads == Some(field))
        .map(|c| c.index)
        .collect();
    let create = crate::one("gain clamp of a new sink", &creates)?;
    let at = |index: usize| addr + index * 4;
    Ok(GainSites {
        conversion,
        set_gain: at(set_gain),
        rebind: at(rebind),
        create: at(create),
    })
}

/// `clamp(volume, 0, 200) / 100`.
fn conversion(site: &Site<'_>) -> bool {
    let Some(volume) = site.floored(-1).and_then(|(_, floor)| site.capped(floor)) else {
        return false;
    };
    let hundred = site.word(4);
    hundred & !0x1F == MAKES_100
        && matches!(
            (site.at(5), site.at(6)),
            (Fp::FromGp { d, n }, Fp::Div { n: v, m, .. })
                if u32::from(n) == hundred & 0x1F && (v, m) == (volume, d)
        )
}

/// A `clamp(x, 0, 2)`.
struct Clamp {
    /// The word that makes `2.0`.
    index: usize,
    /// How far below its register `x` is read from, when it is a field of an entry.
    reads: Option<usize>,
    /// The same of where the result is stored right after the clamp.
    stored: Option<usize>,
    /// Whether the result is the gain of a call to the sink's setter.
    to_sink: bool,
}

fn clamp(code: &[u32], index: usize) -> Option<Clamp> {
    let site = Site { code, index };
    let Fp::Imm { d: ceiling, .. } = site.at(0) else {
        return None;
    };
    let (x, floor) = site.floored(-1)?;
    let result = site.capped_by(ceiling, floor, 1)?;
    // `sub xA, entry, #field; ldr x, [xA]` before it, `sub xA, entry, #field; str r, [xA]` after.
    let field = |sub: isize, access: u32, register: u8| {
        let (rd, field) = sub_imm(site.word(sub))?;
        (site.word(sub + 1) == access | u32::from(rd) << 5 | u32::from(register)).then_some(field)
    };
    Some(Clamp {
        index,
        reads: field(-5, LOAD, x),
        stored: field(3, STORE, result),
        to_sink: feeds_setter(code, index + 3, result),
    })
}

/// `ldr sT, [xN]` and `str sT, [xN]`, without the registers.
const LOAD: u32 = 0xBD40_0000;
const STORE: u32 = 0xBD00_0000;

/// `sub xD, xN, #imm`: `xD` and the immediate.
fn sub_imm(word: u32) -> Option<(u8, usize)> {
    (word & 0xFFC0_0000 == 0xD100_0000)
        .then_some(((word & 0x1F) as u8, ((word >> 10) & 0xFFF) as usize))
}

/// Whether the gain in `result` is the `s0` of a call to the sink's setter soon after `from`.
fn feeds_setter(code: &[u32], from: usize, result: u8) -> bool {
    let mut gain = result == 0;
    for (index, &word) in code.iter().enumerate().skip(from).take(REACH) {
        // `mov v0.16b, vN.16b`.
        if word & 0xFFE0_FC1F == 0x4EA0_1C00 {
            let (n, m) = ((word >> 5) & 0x1F, (word >> 16) & 0x1F);
            gain = n == m && n == u32::from(result);
            continue;
        }
        match arm64::decode(word, index * 4) {
            Insn::Bl { target } => {
                if gain && is_setter(code, target / 4) {
                    return true;
                }
                // A call may change `s0`.
                gain = false;
            }
            Insn::B { .. } | Insn::Ret => return false,
            _ => {}
        }
    }
    false
}

/// The sink's gain setter: `fminnm s0, s0, s0; movi v1, #0; fmaxnm s0, s0, s1; str s0, [x0, #a];
/// ldr s1, [x0, #b]; fmul s0, s0, s1; str s0, [x0, #c]; ret`.
fn is_setter(code: &[u32], at: usize) -> bool {
    let Some(&[quiet, zero, floor, set, scale, scaled, store, ret]) =
        at.checked_add(8).and_then(|end| code.get(at..end))
    else {
        return false;
    };
    // The offset within the sink is not compared.
    let field = |word: u32| word & !(0xFFF << 10);
    [quiet, zero, floor, scaled, ret]
        == [
            0x1E20_7800,
            0x6F00_E401,
            0x1E21_6800,
            0x1E21_0800,
            0xD65F_03C0,
        ]
        && [field(set), field(scale), field(store)] == [STORE, LOAD | 1, STORE]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDR: usize = 0x1_0000;
    const NOP: u32 = 0xD503_201F;
    const RET: u32 = 0xD65F_03C0;
    const SETTER: usize = 0x80;

    fn bl(from: usize, to: usize) -> u32 {
        0x9400_0000 | ((to as i32 - from as i32) as u32 & 0x3FF_FFFF)
    }

    /// The engine's four places as they stand on 2.0.102170, and the setter.
    fn engine() -> Vec<u32> {
        let mut code = vec![NOP; 0x100];
        let mut put = |at: usize, words: &[u32]| code[at..at + words.len()].copy_from_slice(words);
        put(
            0x08,
            &[
                0x1E20_2008, // fcmp s0, #0.0
                0x6F00_E401, // movi v1.2d, #0
                0x1E20_4C20, // fcsel s0, s1, s0, mi
                0x52A8_6908, // movz w8, #0x4348, lsl #16
                0x1E27_0101, // fmov s1, w8
                0x1E21_2000, // fcmp s0, s1
                0x1E20_CC20, // fcsel s0, s1, s0, gt
                0x52A8_5908, // movz w8, #0x42c8, lsl #16
                0x1E27_0101, // fmov s1, w8
                0x1E21_1801, // fdiv s1, s0, s1
                RET,
            ],
        );
        put(
            0x20,
            &[
                0x1E20_2108, // fcmp s8, #0.0
                0x6F00_E400, // movi v0.2d, #0
                0x1E28_4C00, // fcsel s0, s0, s8, mi
                0x1E20_1001, // fmov s1, #2.0
                0x1E21_2000, // fcmp s0, s1
                0x1E20_CC28, // fcsel s8, s1, s0, gt
                0xD10A_9328, // sub x8, x25, #0x2a4
                0xBD00_0108, // str s8, [x8]
                bl(0x28, 0xF0),
                0x4EA8_1D00, // mov v0.16b, v8.16b
                bl(0x2A, SETTER),
                RET,
            ],
        );
        put(
            0x40,
            &[
                0x1E20_2008, // fcmp s0, #0.0
                0x6F00_E401, // movi v1.2d, #0
                0x1E20_4C20, // fcsel s0, s1, s0, mi
                0x1E20_1001, // fmov s1, #2.0
                0x1E21_2000, // fcmp s0, s1
                0x1E20_CC20, // fcsel s0, s1, s0, gt
                0x9101_0100, // add x0, x8, #0x40
                bl(0x47, SETTER),
                RET,
            ],
        );
        put(
            0x60,
            &[
                0xD10A_9368, // sub x8, x27, #0x2a4
                0xBD40_0100, // ldr s0, [x8]
                0x1E20_2008, // fcmp s0, #0.0
                0x6F00_E401, // movi v1.2d, #0
                0x1E20_4C20, // fcsel s0, s1, s0, mi
                0x1E20_1001, // fmov s1, #2.0
                0x1E21_2000, // fcmp s0, s1
                0x1E20_CC20, // fcsel s0, s1, s0, gt
                bl(0x68, 0xF0),
                RET,
            ],
        );
        put(
            SETTER,
            &[
                0x1E20_7800, // fminnm s0, s0, s0
                0x6F00_E401, // movi v1.2d, #0
                0x1E21_6800, // fmaxnm s0, s0, s1
                0xBD02_A000, // str s0, [x0, #0x2a0]
                0xBD42_A401, // ldr s1, [x0, #0x2a4]
                0x1E21_0800, // fmul s0, s0, s1
                0xBD02_9800, // str s0, [x0, #0x298]
                RET,
            ],
        );
        code
    }

    fn find(code: &[u32]) -> Found<GainSites> {
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        gain_sites(ADDR, &bytes)
    }

    #[test]
    fn the_four_places_are_told_apart() {
        let at = |index: usize| ADDR + index * 4;
        assert_eq!(
            find(&engine()),
            Ok(GainSites {
                conversion: at(0x0B),
                set_gain: at(0x23),
                rebind: at(0x43),
                create: at(0x65),
            })
        );
    }

    #[test]
    fn a_place_that_is_not_there_is_said() {
        for (gone, what) in [
            (0x11, "conversion"),
            (0x27, "SetUserVolume"),
            (0x47, "rebind"),
            (0x60, "new sink"),
            (SETTER + 5, "SetUserVolume"),
        ] {
            let mut code = engine();
            code[gone] = NOP;
            let error = find(&code).unwrap_err();
            assert!(error.contains(what), "{gone:#x}: {error}");
        }
        // Another field than the one the gain is stored in.
        let mut code = engine();
        code[0x60] = 0xD10A_8368; // sub x8, x27, #0x2a0
        assert!(find(&code).unwrap_err().contains("new sink"));
    }
}

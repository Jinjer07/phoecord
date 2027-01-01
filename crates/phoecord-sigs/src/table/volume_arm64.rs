//! The 200 % volume ceiling on arm64 (macOS), the counterpart of [`super::volume`]'s x86-64
//! searches.
//!
//! x86-64 loads the ceiling from a constant in memory; arm64 makes it in a register,
//! `movz wN, #0x4348, lsl #16; fmov sM, wN`. The value of each name is the `movz`: its 16
//! immediate bits are the upper half of the `f32`, so whoever raises the ceiling there can only
//! write one whose lower half is zero (500.0 and 1000.0 are).
//!
//! `max(v, 0)` and `min(v, 200)` are a compare and an `fcsel` where the client wrote a comparison
//! and an `fmaxnm`/`fminnm` where it called `f32::min` and `f32::max`; which one it is belongs to
//! each shape below. Register numbers are not compared with fixed ones, only with each other.

use crate::{
    Found,
    arm64::{self, Insn},
    index::{Index, Op},
};

/// `movz wN, #0x4348, lsl #16`, the upper half of `200.0`, without `wN`.
pub(crate) const MAKES_200: u32 = 0x52A8_6900;
/// The same for `100.0`.
pub(crate) const MAKES_100: u32 = 0x52A8_5900;
/// The same for `1.0`.
const MAKES_1: u32 = 0x52A7_F000;

const MI: u8 = 4;
const HI: u8 = 8;
const LS: u8 = 9;
const GT: u8 = 12;
const EQ: u8 = 0;

/// The single precision instructions the shapes are made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fp {
    /// `fmov sD, wN`.
    FromGp {
        d: u8,
        n: u8,
    },
    /// `fmov wD, sN`.
    ToGp {
        n: u8,
    },
    /// `fmov sD, #value`.
    Imm {
        d: u8,
        value: f32,
    },
    /// `movi vD.2d, #0`.
    Zero {
        d: u8,
    },
    /// `ldr sD, [xN, #offset]`.
    Load {
        d: u8,
    },
    Add {
        d: u8,
        n: u8,
        m: u8,
    },
    Mul {
        d: u8,
        n: u8,
        m: u8,
    },
    Div {
        d: u8,
        n: u8,
        m: u8,
    },
    Max {
        d: u8,
        n: u8,
        m: u8,
    },
    Min {
        d: u8,
        n: u8,
        m: u8,
    },
    /// `fcmp sN, #0.0`.
    CmpZero {
        n: u8,
    },
    /// `fcmp sN, sM`.
    Cmp {
        n: u8,
        m: u8,
    },
    /// `fcsel sD, sN, sM, cond`.
    Csel {
        d: u8,
        n: u8,
        m: u8,
        cond: u8,
    },
    Other,
}

pub(crate) fn fp(word: u32) -> Fp {
    let d = (word & 0x1F) as u8;
    let n = ((word >> 5) & 0x1F) as u8;
    let m = ((word >> 16) & 0x1F) as u8;
    match word {
        _ if word & 0xFFFF_FC00 == 0x1E27_0000 => Fp::FromGp { d, n },
        _ if word & 0xFFFF_FC00 == 0x1E26_0000 => Fp::ToGp { n },
        _ if word & 0xFFE0_1FE0 == 0x1E20_1000 => Fp::Imm {
            d,
            value: expand(((word >> 13) & 0xFF) as u8),
        },
        _ if word & 0xFFFF_FFE0 == 0x6F00_E400 => Fp::Zero { d },
        _ if word & 0xFFC0_0000 == 0xBD40_0000 => Fp::Load { d },
        _ if word & 0xFFE0_FC00 == 0x1E20_2800 => Fp::Add { d, n, m },
        _ if word & 0xFFE0_FC00 == 0x1E20_0800 => Fp::Mul { d, n, m },
        _ if word & 0xFFE0_FC00 == 0x1E20_1800 => Fp::Div { d, n, m },
        _ if word & 0xFFE0_FC00 == 0x1E20_6800 => Fp::Max { d, n, m },
        _ if word & 0xFFE0_FC00 == 0x1E20_7800 => Fp::Min { d, n, m },
        _ if word & 0xFFFF_FC1F == 0x1E20_2008 => Fp::CmpZero { n },
        _ if word & 0xFFE0_FC1F == 0x1E20_2000 => Fp::Cmp { n, m },
        _ if word & 0xFFE0_0C00 == 0x1E20_0C00 => Fp::Csel {
            d,
            n,
            m,
            cond: ((word >> 12) & 0xF) as u8,
        },
        _ => Fp::Other,
    }
}

/// The `f32` an `fmov`'s 8 immediate bits stand for (`VFPExpandImm`).
fn expand(imm: u8) -> f32 {
    let imm = u32::from(imm);
    let exponent = if imm & 0x40 == 0 { 0x80 } else { 0x7C } | ((imm >> 4) & 3);
    f32::from_bits((imm >> 7) << 31 | exponent << 23 | (imm & 0xF) << 19)
}

/// The words around one place that makes `200.0`, `at(0)` being the `movz`.
pub(crate) struct Site<'c> {
    pub(crate) code: &'c [u32],
    pub(crate) index: usize,
}

impl Site<'_> {
    pub(crate) fn word(&self, delta: isize) -> u32 {
        self.index
            .checked_add_signed(delta)
            .and_then(|at| self.code.get(at))
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn at(&self, delta: isize) -> Fp {
        fp(self.word(delta))
    }

    /// The float register the `fmov` right after the `movz` puts the ceiling in.
    fn ceiling(&self) -> Option<u8> {
        let made = self.word(0);
        match self.at(1) {
            Fp::FromGp { d, n } if made & !0x1F == MAKES_200 && u32::from(n) == made & 0x1F => {
                Some(d)
            }
            _ => None,
        }
    }

    /// `v` when the three instructions ending `before` the `movz` are `fcmp v, #0.0;
    /// movi z, #0; fcsel f, z, v, mi`, with the register `f` of `max(v, 0)`.
    pub(crate) fn floored(&self, before: isize) -> Option<(u8, u8)> {
        match (self.at(before - 2), self.at(before - 1), self.at(before)) {
            (Fp::CmpZero { n: v }, Fp::Zero { d: zero }, Fp::Csel { d, n, m, cond: MI })
                if n == zero && m == v =>
            {
                Some((v, d))
            }
            _ => None,
        }
    }

    /// The register `min(floor, ceiling)` goes to when the two instructions after the `fmov` are
    /// `fcmp floor, ceiling; fcsel d, ceiling, floor, gt`.
    pub(crate) fn capped(&self, floor: u8) -> Option<u8> {
        self.capped_by(self.ceiling()?, floor, 2)
    }

    /// [`Site::capped`] with the ceiling in the register `ceiling` and the compare `after` words
    /// on.
    pub(crate) fn capped_by(&self, ceiling: u8, floor: u8, after: isize) -> Option<u8> {
        match (self.at(after), self.at(after + 1)) {
            (
                Fp::Cmp { n, m },
                Fp::Csel {
                    d,
                    n: a,
                    m: b,
                    cond: GT,
                },
            ) if (n, m) == (floor, ceiling) && (a, b) == (ceiling, floor) => Some(d),
            _ => None,
        }
    }

    /// The user's and the stream's clamp: `v.max(0).min(200)`, then a compare of the result with
    /// zero and a branch past the conversion when it is not above it.
    fn clamp(&self) -> bool {
        let Some(volume) = self.floored(-1).and_then(|(_, floor)| self.capped(floor)) else {
            return false;
        };
        matches!(self.at(4), Fp::Zero { .. })
            && self.at(5) == Fp::CmpZero { n: volume }
            && matches!(arm64::decode(self.word(6), 0), Insn::BCond { cond: LS, .. })
    }

    /// The voice driver's clamp: the volume's bits are taken between the floor and the ceiling,
    /// for the check that it is a number (100 % when it is not).
    fn engine(&self) -> bool {
        let Fp::ToGp { n: volume } = self.at(-1) else {
            return false;
        };
        self.floored(-2)
            .is_some_and(|(v, floor)| v == volume && self.capped(floor).is_some())
            && self.word(6) & !0x1F == MAKES_100
    }

    /// The volume slider of the menus: `ldr s2, [value]; movz; fmov s1; add x8, slot; movi v0;
    /// bl`, the slider's minimum, maximum and value, then its step `1.0` stored in the slider.
    /// One other slider goes up to 200, a component of its own with no step of `1.0`.
    fn menu_slider(&self) -> bool {
        self.at(-1) == Fp::Load { d: 2 }
            && self.ceiling() == Some(1)
            && self.at(3) == Fp::Zero { d: 0 }
            && matches!(arm64::decode(self.word(4), 0), Insn::Bl { .. })
            && self.word(5) & !0x1F == MAKES_1
    }

    /// The stream slider's keys: `min(v + 10, 200)` and `max(v - 10, 0)`, one of them picked by
    /// the direction compared before.
    fn stream_keys(&self) -> bool {
        let (
            Some(ceiling),
            Fp::Imm {
                d: ten,
                value: 10.0,
            },
            Fp::Add { d: up, n: v, m },
        ) = (self.ceiling(), self.at(-2), self.at(-1))
        else {
            return false;
        };
        let (
            Fp::Min {
                d: capped,
                n,
                m: with,
            },
            Fp::Imm {
                d: less,
                value: -10.0,
            },
            Fp::Add {
                d: down,
                n: from,
                m: by,
            },
        ) = (self.at(2), self.at(3), self.at(4))
        else {
            return false;
        };
        let (
            Fp::Zero { d: zero },
            Fp::Max {
                d: floored,
                n: a,
                m: b,
            },
        ) = (self.at(5), self.at(6))
        else {
            return false;
        };
        m == ten
            && (n, with) == (up, ceiling)
            && (from, by) == (v, less)
            && (a, b) == (down, zero)
            && matches!(self.at(7), Fp::Csel { n, m, cond: EQ, .. } if (n, m) == (capped, floored))
    }

    /// The stream slider's drag: a part of the maximum, handed to the function called next.
    fn dragged(&self) -> bool {
        let Some(ceiling) = self.ceiling() else {
            return false;
        };
        matches!(self.at(2), Fp::Mul { d: 0, n, m } if (n == ceiling) != (m == ceiling))
            && matches!(arm64::decode(self.word(3), 0), Insn::Bl { .. })
    }

    /// The stream slider's fill: the volume compared with `100.0` and with zero for its icon,
    /// then divided by the maximum.
    fn stream_fill(&self) -> bool {
        let Some(ceiling) = self.ceiling() else {
            return false;
        };
        let Fp::Div { d: part, n: v, m } = self.at(2) else {
            return false;
        };
        m == ceiling
            && self.at(-2) == Fp::CmpZero { n: v }
            && csel(self.word(-1)) == Some(HI)
            && matches!(self.at(-6), Fp::Cmp { n, .. } if n == v)
            && self.word(-8) & !0x1F == MAKES_100
            && self.at(4) == Fp::CmpZero { n: part }
    }
}

/// The condition of `csel wD, wN, wM, cond`.
fn csel(word: u32) -> Option<u8> {
    (word & 0xFFE0_0C00 == 0x1A80_0000).then_some(((word >> 12) & 0xF) as u8)
}

/// Every place that makes `200.0`, with how far the shapes look around it.
struct Sites {
    found: Vec<(usize, Vec<u32>)>,
}

/// How many instructions before and after the `movz` a shape reads.
const AROUND: usize = 8;

impl Sites {
    fn of(ix: &Index<'_>) -> Self {
        let mut found = Vec::new();
        for segment in ix.image.segments.iter().filter(|s| s.executable) {
            let words = segment
                .bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| u32::from_le_bytes(*word))
                .collect::<Vec<_>>();
            for (index, word) in words.iter().enumerate() {
                if word & !0x1F == MAKES_200 && index >= AROUND {
                    let around = &words[index - AROUND..words.len().min(index + AROUND + 1)];
                    found.push((segment.addr + index * 4, around.to_vec()));
                }
            }
        }
        found.sort_unstable();
        Self { found }
    }

    /// The addresses of the `movz` of the places `shape` accepts, in address order.
    fn matching(&self, shape: fn(&Site<'_>) -> bool) -> Vec<usize> {
        self.found
            .iter()
            .filter(|(_, code)| {
                shape(&Site {
                    code,
                    index: AROUND,
                })
            })
            .map(|&(at, _)| at)
            .collect()
    }
}

/// The seven volume names, as [`super::volume::names`] orders them.
pub(super) fn names(ix: &Index<'_>) -> [(&'static str, Found<usize>); 10] {
    let sites = Sites::of(ix);
    let clamping = sites.matching(|site| site.clamp());
    let clamps = user_and_stream(ix, &clamping);
    let slider = menu_slider(ix, &sites);
    let renewal = slider
        .clone()
        .and_then(|slider| renewal(ix, &sites, slider, &clamping));
    let [renew, user, stream] = RENEWAL;
    let part = |at: usize| renewal.clone().map(|parts| parts[at]);
    let one = |shape: fn(&Site<'_>) -> bool, what: &str| crate::one(what, &sites.matching(shape));
    let keys = one(|site| site.stream_keys(), "stream slider keys");
    [
        ("volume_user_ceiling", clamps.clone().map(|(user, _)| user)),
        ("volume_stream_ceiling", clamps.map(|(_, stream)| stream)),
        ("volume_engine_ceiling", engine(ix, &sites)),
        ("volume_menu_slider_call", slider),
        ("volume_stream_slider_drag", drag(ix, &sites, &keys)),
        (
            "volume_stream_slider_fill",
            one(|site| site.stream_fill(), "stream slider fill"),
        ),
        ("volume_stream_slider_keys", keys),
        (renew, part(0)),
        (user, part(1)),
        (stream, part(2)),
    ]
}

/// The menus' slider where it is made. Since Canary 2.0.102344 the same slider is made once more,
/// in a closure nothing calls by its address ([`renewal`]).
fn menu_slider(ix: &Index<'_>, sites: &Sites) -> Found<usize> {
    let mut found = sites.matching(|site| site.menu_slider());
    if found.len() > 1 {
        found.retain(|&site| callers(ix, site).is_ok_and(|callers| !callers.is_empty()));
    }
    crate::one("volume menu slider", &found)
}

/// The names of [`renewal`]'s three places.
pub(super) const RENEWAL: [&str; 3] = [
    "volume_menu_slider_renew",
    "volume_menu_user_compare",
    "volume_menu_stream_compare",
];

/// Since Canary 2.0.102344 the menu keeps its slider and, when the volume is no longer the
/// slider's, makes it again with the same maximum in a closure. Before it compares the two it
/// clamps the slider's own, a user's and a stream's in a function each, which only the menu calls.
/// Returns the closure's maximum, then the user's and the stream's clamp.
fn renewal(ix: &Index<'_>, sites: &Sites, slider: usize, clamping: &[usize]) -> Found<[usize; 3]> {
    let [menu] = callers(ix, slider)?[..] else {
        return Err("the volume menu slider has more than one caller".into());
    };
    let steps = ix.func(menu)?.steps();
    let mut renewed = sites.matching(|site| site.menu_slider());
    renewed.retain(|&site| {
        site != slider
            && ix.function(site).is_some_and(|closure| {
                steps.iter().any(|step| {
                    // The closure's vtable: drop, size and align, then its calls.
                    matches!(step.op, Op::Addr { target, .. } if (3..6).any(|slot| {
                        ix.image.read_usize(target + slot * 8) == Some(closure.start)
                    }))
                })
            })
    });
    let renew = crate::one("renewed volume menu slider", &renewed)?;
    let (mut user, mut stream) = (Vec::new(), Vec::new());
    for &site in clamping {
        if callers(ix, site)? != [menu] {
            continue;
        }
        // A volume next to the shipped one counts as it: a user's is 100 %, a stream's 18 %.
        let func = ix
            .function(site)
            .ok_or("a volume clamp is in no function")?;
        let full = (func.start..func.start + func.size())
            .step_by(4)
            .filter_map(|at| ix.image.read_u32(at))
            .any(|word| word & !0x1F == MAKES_100);
        if full { &mut user } else { &mut stream }.push(site);
    }
    Ok([
        renew,
        crate::one("volume menu user compare", &user)?,
        crate::one("volume menu stream compare", &stream)?,
    ])
}

/// The functions that call the one `site` is in.
fn callers(ix: &Index<'_>, site: usize) -> Found<Vec<usize>> {
    let func = ix
        .function(site)
        .ok_or("a volume ceiling is in no function")?;
    Ok(func.flat_callers().iter().map(|f| f.start).collect())
}

/// The two clamps that set a volume, told apart by who calls them: one function sets either, and
/// it is the stream's only caller; the user's has others. The menu's clamps ([`renewal`]) have the
/// menu alone.
fn user_and_stream(ix: &Index<'_>, clamps: &[usize]) -> Found<(usize, usize)> {
    let called = clamps
        .iter()
        .map(|&site| Ok((site, callers(ix, site)?)))
        .collect::<Found<Vec<_>>>()?;
    let mut pairs = Vec::new();
    for (user, others) in &called {
        for (stream, mine) in &called {
            if matches!(mine[..], [only] if others.len() > 1 && others.contains(&only)) {
                pairs.push((*user, *stream));
            }
        }
    }
    match pairs[..] {
        [pair] => Ok(pair),
        _ => Err(format!(
            "the volume clamps' callers do not tell the user's from the stream's: {called:x?}"
        )),
    }
}

/// The voice driver's clamp in the function that goes on to set the volume. The same clamp stands
/// in a function of its own too, which calls nothing.
fn engine(ix: &Index<'_>, sites: &Sites) -> Found<usize> {
    let mut found = sites.matching(|site| site.engine());
    found.retain(|&site| {
        ix.function(site)
            .is_some_and(|func| !func.calls().is_empty())
    });
    crate::one("volume engine clamp", &found)
}

/// The drag ends in the two calls the keys end in, the slider's measure into a volume and the
/// volume into the stream's, as on x86-64.
fn drag(ix: &Index<'_>, sites: &Sites, keys: &Found<usize>) -> Found<usize> {
    let keys = ix
        .function(keys.clone()?)
        .ok_or("the stream slider's keys are in no function")?;
    let set = keys.calls();
    let mut found = sites.matching(|site| site.dragged());
    found.retain(|&site| {
        ix.function(site).is_some_and(|func| {
            let after = super::volume::calls_after(&func, site);
            after.len() == 2 && set.windows(2).any(|two| two == after)
        })
    });
    crate::one("stream slider drag", &found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image::{BASE, arm64_functions};

    const RET: u32 = 0xD65F_03C0;
    const NOP: u32 = 0xD503_201F;
    /// fmov s2, w8.
    const TO_S2: u32 = 0x1E27_0102;
    const BL: u32 = 0x9400_0001;

    /// Whether `shape` accepts the `movz` at word `index` of `code`.
    fn is(shape: fn(&Site<'_>) -> bool, code: &[u32], index: usize) -> bool {
        shape(&Site { code, index })
    }

    /// Each word but the `movz` replaced in turn by a `nop`: what a shape reads must all be there.
    fn needs_all(shape: fn(&Site<'_>) -> bool, code: &[u32], index: usize, unread: &[usize]) {
        assert!(is(shape, code, index));
        for at in (0..code.len()).filter(|at| !unread.contains(at)) {
            let mut other = code.to_vec();
            other[at] = NOP;
            assert!(!is(shape, &other, index), "word {at}");
        }
    }

    const CLAMP: [u32; 10] = [
        0x1E20_2008,   // fcmp s0, #0.0
        0x6F00_E401,   // movi v1.2d, #0
        0x1E20_4C20,   // fcsel s0, s1, s0, mi
        MAKES_200 | 8, // movz w8, #0x4348, lsl #16
        TO_S2,         // fmov s2, w8
        0x1E22_2000,   // fcmp s0, s2
        0x1E20_CC40,   // fcsel s0, s2, s0, gt
        0x6F00_E401,   // movi v1.2d, #0
        0x1E20_2008,   // fcmp s0, #0.0
        0x5400_0049,   // b.ls +2
    ];

    #[test]
    fn the_immediates_of_fmov_expand() {
        assert_eq!(fp(0x1E24_9001), Fp::Imm { d: 1, value: 10.0 });
        assert_eq!(fp(0x1E34_9001), Fp::Imm { d: 1, value: -10.0 });
        assert_eq!(fp(0x1E2E_1001), Fp::Imm { d: 1, value: 1.0 });
    }

    #[test]
    fn a_clamp_is_told_whole() {
        needs_all(|site| site.clamp(), &CLAMP, 3, &[]);
        // fcsel s0, s0, s2, gt: the larger of the two.
        let mut larger = CLAMP;
        larger[6] = 0x1E22_CC00;
        assert!(!is(|site| site.clamp(), &larger, 3));
    }

    #[test]
    fn the_engines_clamp_checks_the_number_before() {
        let code = [
            0x1E20_2008,   // fcmp s0, #0.0
            0x6F00_E401,   // movi v1.2d, #0
            0x1E20_4C21,   // fcsel s1, s1, s0, mi
            0x1E26_0009,   // fmov w9, s0
            MAKES_200 | 8, // movz w8, #0x4348, lsl #16
            TO_S2,         // fmov s2, w8
            0x1E22_2020,   // fcmp s1, s2
            0x1E21_CC41,   // fcsel s1, s2, s1, gt
            NOP,
            NOP,
            MAKES_100 | 8, // movz w8, #0x42c8, lsl #16
        ];
        needs_all(|site| site.engine(), &code, 4, &[8, 9]);
    }

    #[test]
    fn the_menus_slider_is_told_by_its_step() {
        let code = [
            0xBD40_0102,   // ldr s2, [x8]
            MAKES_200 | 8, // movz w8, #0x4348, lsl #16
            0x1E27_0101,   // fmov s1, w8
            NOP,           // add x8, slot
            0x6F00_E400,   // movi v0.2d, #0
            BL,
            MAKES_1 | 8, // movz w8, #0x3f80, lsl #16
        ];
        needs_all(|site| site.menu_slider(), &code, 1, &[3]);
    }

    #[test]
    fn the_stream_sliders_keys_step_by_ten() {
        let code = [
            0x1E24_9001,   // fmov s1, #10.0
            0x1E21_2801,   // fadd s1, s0, s1
            MAKES_200 | 8, // movz w8, #0x4348, lsl #16
            TO_S2,         // fmov s2, w8
            0x1E22_7821,   // fminnm s1, s1, s2
            0x1E34_9002,   // fmov s2, #-10.0
            0x1E22_2800,   // fadd s0, s0, s2
            0x6F00_E402,   // movi v2.2d, #0
            0x1E22_6800,   // fmaxnm s0, s0, s2
            0x1E20_0C20,   // fcsel s0, s1, s0, eq
        ];
        needs_all(|site| site.stream_keys(), &code, 2, &[]);
    }

    #[test]
    fn a_drag_hands_a_part_of_the_maximum_on() {
        // movz; fmov s2, w8; fmul s0, s0, s2; bl
        let code = [MAKES_200 | 8, TO_S2, 0x1E22_0800, BL];
        needs_all(|site| site.dragged(), &code, 0, &[]);
        // fmul s0, s0, s1: something else.
        assert!(!is(
            |site| site.dragged(),
            &[MAKES_200 | 8, TO_S2, 0x1E21_0800, BL],
            0
        ));
    }

    #[test]
    fn the_stream_sliders_fill_is_a_part_of_the_maximum() {
        let code = [
            MAKES_100 | 8, // movz w8, #0x42c8, lsl #16
            0x1E27_0101,   // fmov s1, w8
            0x1E21_2000,   // fcmp s0, s1
            NOP,
            NOP,
            NOP,
            0x1E20_2008,   // fcmp s0, #0.0
            0x1A89_8108,   // csel w8, w8, w9, hi
            MAKES_200 | 8, // movz w8, #0x4348, lsl #16
            TO_S2,         // fmov s2, w8
            0x1E22_1800,   // fdiv s0, s0, s2
            NOP,
            0x1E20_2008, // fcmp s0, #0.0
        ];
        needs_all(|site| site.stream_fill(), &code, 8, &[1, 3, 4, 5, 11]);
    }

    #[test]
    fn the_streams_clamp_is_the_one_a_single_function_calls() {
        // Functions of 16 words: 0 calls both clamps, 1 the user's alone, then the clamps 2 and 3.
        let program = |second: u32| {
            let mut words = vec![0x9400_0020, 0x9400_002F, RET];
            words.resize(16, NOP);
            words.extend([second, RET]);
            for _ in 0..2 {
                words.resize(words.len().next_multiple_of(16), NOP);
                words.extend(CLAMP);
                words.push(RET);
            }
            arm64_functions(&words, &[0, 16, 32, 48], |ix| {
                let [(_, user), (_, stream), ..] = names(ix);
                (user, stream)
            })
        };
        let clamp = |func: usize| Ok(BASE + (func * 16 + 3) * 4);
        assert_eq!(program(0x9400_0010), (clamp(2), clamp(3)));
        assert_eq!(program(0x9400_0020), (clamp(3), clamp(2)));
        // Neither has a second caller.
        let (user, stream) = program(NOP);
        assert!(user.is_err() && stream.is_err());
    }

    /// Canary 2.0.102344: the menu (function 0) makes its slider, and makes it again in a closure
    /// whose vtable it loads, after a clamp of a user's or a stream's volume of its own.
    #[test]
    fn the_menus_renewed_slider_is_told_from_its_first() {
        let bl = |from: usize, to: usize| 0x9400_0000 | (to - from) as u32;
        let slider = |at: usize| {
            [
                0xBD40_0102,   // ldr s2, [x8]
                MAKES_200 | 8, // movz w8, #0x4348, lsl #16
                0x1E27_0101,   // fmov s1, w8
                NOP,
                0x6F00_E400, // movi v0.2d, #0
                bl(at + 5, 144),
                MAKES_1 | 8, // movz w8, #0x3f80, lsl #16
                RET,
            ]
        };
        let program = |closure: usize| {
            let mut words = Vec::new();
            let mut put = |at: usize, code: &[u32]| {
                words.resize(at, NOP);
                words.extend_from_slice(code);
            };
            let vtable = 0x9100_00A5 | (160 * 4) << 10; // add x5, x5, vtable
            let menu = [0x9000_0005, vtable, bl(2, 112), bl(3, 80), bl(4, 96), RET];
            put(0, &menu);
            // Sets either volume; then a user's alone.
            put(16, &[bl(16, 48), bl(17, 64), RET]);
            put(32, &[bl(32, 48), RET]);
            put(48, &[&CLAMP[..], &[RET]].concat());
            put(64, &[&CLAMP[..], &[RET]].concat());
            put(80, &[&CLAMP[..], &[MAKES_100 | 8, RET]].concat());
            put(96, &[&CLAMP[..], &[RET]].concat());
            put(112, &slider(112));
            put(128, &slider(128));
            put(144, &[RET]);
            let word = (BASE + closure * 4) as u64;
            put(
                160,
                &[
                    0,
                    0,
                    24,
                    0,
                    8,
                    0,
                    NOP,
                    NOP,
                    word as u32,
                    (word >> 32) as u32,
                ],
            );
            let starts = [0, 16, 32, 48, 64, 80, 96, 112, 128, 144, 160];
            arm64_functions(&words, &starts, |ix| {
                let found = names(ix);
                [
                    "volume_user_ceiling",
                    "volume_stream_ceiling",
                    "volume_menu_slider_call",
                ]
                .into_iter()
                .chain(RENEWAL)
                .map(|name| {
                    let (_, at) = found.iter().find(|(n, _)| *n == name).unwrap();
                    at.as_ref().ok().map(|at| (at - BASE) / 4)
                })
                .collect::<Vec<_>>()
            })
        };
        let first = [Some(51), Some(67), Some(113)];
        let renewed = [Some(129), Some(83), Some(99)];
        assert_eq!(program(128), [first, renewed].concat());
        // The vtable is another closure's.
        assert_eq!(program(144), [first, [None; 3]].concat());
    }
}

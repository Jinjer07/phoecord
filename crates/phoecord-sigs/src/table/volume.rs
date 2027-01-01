//! Signature-table names of the instructions that load a slider's or clamp's ceiling: the 200 %
//! volume ceiling (VolumeBooster, 2.3.16) and the avatar crop slider's maximum zoom
//! (UnlockedAvatarZoom, P.56), found structurally (see [`super`]).
//!
//! Each name's value is the instruction itself (the AOB table's names point a fixed offset before
//! it, or at a call into it). Every site loads a `f32` constant through `[rip + disp32]`: the ones
//! holding `200.0` (or `2.0`), told apart by the instructions around the load. Register choices
//! and frame offsets are not compared, so a build that only renames registers or moves a field
//! still matches. On 0.1.0.2498 each value is the instruction the AOB table's match plus the
//! loader's offset gives.
//!
//! arm64 makes the ceiling in a register instead of loading it: [`super::volume_arm64`] finds the
//! same seven volume names there, and three of a slider the menu makes again.
//!
//! One exception: since Canary 2.0.101584 the avatar crop slider's range is one 64-bit
//! immediate, `mov r64, 0x40000000_3F800000` (the minimum `1.0` and the maximum `2.0`), and
//! that instruction is the value ([`packed_avatar_zoom`]).

use crate::{
    Found,
    index::{Func, Index, Isa, Op},
};
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use std::collections::HashMap;

/// Every name of this area with the RVA of its instruction (`rva` turns an address into one), or
/// why it missed.
pub fn names(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Vec<(String, Found<usize>)> {
    let volume = if ix.isa == Isa::Aarch64 {
        super::volume_arm64::names(ix).to_vec()
    } else {
        let renewal = super::volume_arm64::RENEWAL.map(|name| {
            let why = "the menu's renewed slider is looked for on arm64 only";
            (name, Err(why.to_owned()))
        });
        volume_names(ix).into_iter().chain(renewal).collect()
    };
    let zoom = one(
        Loads::of(ix, 2.0).matching(avatar_zoom),
        "avatar crop slider",
    )
    .or_else(|loaded| packed_avatar_zoom(ix).map_err(|packed| format!("{loaded}; {packed}")));
    volume
        .into_iter()
        .chain([("avatar_crop_zoom_slider_call", zoom)])
        .map(|(name, value)| (name.to_owned(), value.map(rva)))
        .collect()
}

fn one(sites: Vec<usize>, what: &str) -> Found<usize> {
    crate::one(what, &sites)
}

/// The seven names of the volume ceiling on x86-64.
fn volume_names(ix: &Index<'_>) -> [(&'static str, Found<usize>); 7] {
    let ceiling = Loads::of(ix, 200.0);
    let clamps = ceiling.matching(clamp);
    let pick = |found: &Found<Vec<usize>>, at: usize, what: &str| -> Found<usize> {
        match found {
            Ok(sites) if sites.len() == 2 => Ok(sites[at]),
            Ok(sites) => Err(format!("{what} matched {} times, not 2", sites.len())),
            Err(e) => Err(e.clone()),
        }
    };
    let keys = one(ceiling.matching(stream_keys), "stream slider keys");
    let drag = one(ceiling.matching(stream_drag), "stream slider drag").or_else(|shape| {
        drag_beside_keys(ix, &ceiling, &keys).map_err(|calls| format!("{shape}; {calls}"))
    });
    [
        // The user's clamp comes before the stream's in the voice store's code.
        (
            "volume_user_ceiling",
            pick(&Ok(clamps.clone()), 0, "volume clamp"),
        ),
        (
            "volume_stream_ceiling",
            pick(&Ok(clamps), 1, "volume clamp"),
        ),
        (
            "volume_engine_ceiling",
            one(ceiling.matching(engine_clamp), "volume engine clamp"),
        ),
        (
            "volume_menu_slider_call",
            one(ceiling.matching(menu_slider), "volume menu slider"),
        ),
        ("volume_stream_slider_drag", drag),
        (
            "volume_stream_slider_fill",
            one(ceiling.matching(stream_fill), "stream slider fill"),
        ),
        ("volume_stream_slider_keys", keys),
    ]
}

/// The decoded instructions of the functions that load one `f32` constant, and where in them.
struct Loads {
    /// Each load: the function's instructions and the load's index among them.
    sites: Vec<(std::rc::Rc<Vec<Instruction>>, usize)>,
}

impl Loads {
    /// Every `[rip + disp32]` load of a 4-aligned read-only `f32` equal to `value`.
    fn of(ix: &Index<'_>, value: f32) -> Loads {
        let mut functions = HashMap::<usize, std::rc::Rc<Vec<Instruction>>>::new();
        let mut sites = Vec::new();
        for segment in &ix.image.segments {
            if segment.executable || segment.writable {
                continue;
            }
            let bytes = &segment.bytes;
            let mut at = 0;
            while at + 4 <= bytes.len() {
                let word = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
                if f32::from_le_bytes(word).to_bits() == value.to_bits() {
                    let constant = segment.addr + at;
                    for (site, _) in ix.loads_of(constant..constant + 1) {
                        let Some(func) = ix.function(site) else {
                            continue;
                        };
                        let code = functions
                            .entry(func.start)
                            .or_insert_with(|| std::rc::Rc::new(decode(ix, func.start, func.end)))
                            .clone();
                        if let Some(index) = code.iter().position(|insn| insn.ip() as usize == site)
                            && reads(&code[index], constant)
                        {
                            sites.push((code, index));
                        }
                    }
                }
                at += 4;
            }
        }
        Loads { sites }
    }

    /// The addresses of the loads `shape` accepts (it is handed the function's instructions and
    /// the load's index), in address order.
    fn matching(&self, shape: fn(&[Instruction], usize) -> bool) -> Vec<usize> {
        let mut found = self
            .sites
            .iter()
            .filter(|(code, at)| shape(code, *at))
            .map(|(code, at)| code[*at].ip() as usize)
            .collect::<Vec<_>>();
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// The instructions of the function `start..end`, decoded straight through.
fn decode(ix: &Index<'_>, start: usize, end: usize) -> Vec<Instruction> {
    let Some(code) = ix.image.read(start, end.saturating_sub(start)) else {
        return Vec::new();
    };
    let mut decoder = Decoder::with_ip(64, code, start as u64, DecoderOptions::NONE);
    let mut out = Vec::new();
    while decoder.can_decode() {
        out.push(decoder.decode());
    }
    out
}

/// Whether `insn` reads `constant` through `[rip + disp32]`.
fn reads(insn: &Instruction, constant: usize) -> bool {
    (0..insn.op_count()).any(|op| insn.op_kind(op) == OpKind::Memory)
        && insn.is_ip_rel_memory_operand()
        && insn.ip_rel_memory_address() as usize == constant
}

/// The instruction `delta` places from `at`, if any.
fn near(code: &[Instruction], at: usize, delta: isize) -> Option<&Instruction> {
    at.checked_add_signed(delta).and_then(|at| code.get(at))
}

fn is(code: &[Instruction], at: usize, delta: isize, mnemonic: Mnemonic) -> bool {
    near(code, at, delta).is_some_and(|insn| insn.mnemonic() == mnemonic)
}

/// `xmm = xmm` registers of a two-register instruction.
fn regs(insn: &Instruction) -> Option<(Register, Register)> {
    (insn.op_count() == 2
        && insn.op0_kind() == OpKind::Register
        && insn.op1_kind() == OpKind::Register)
        .then(|| (insn.op0_register(), insn.op1_register()))
}

/// The user's and the stream's clamp: `test r8, r8; jne; xorps a, a; xorps b, b; maxss b, v;
/// movss c, [200]; minss c, b; xorps; ucomiss`. Linux builds compare two pointers instead
/// (`cmp r15, rbx; je`) and take `v` straight from the stack (`maxss b, [rsp+4]`).
fn clamp(code: &[Instruction], at: usize) -> bool {
    let load = &code[at];
    let Some(floor) = near(code, at, -1)
        .filter(|insn| insn.op_count() == 2 && insn.op0_kind() == OpKind::Register)
        .map(|insn| insn.op0_register())
    else {
        return false;
    };
    load.code() == Code::Movss_xmm_xmmm32
        && is(code, at, -1, Mnemonic::Maxss)
        && is(code, at, -2, Mnemonic::Xorps)
        && is(code, at, -3, Mnemonic::Xorps)
        && (is(code, at, -4, Mnemonic::Jne) || is(code, at, -4, Mnemonic::Je))
        && (is(code, at, -5, Mnemonic::Test) || is(code, at, -5, Mnemonic::Cmp))
        && near(code, at, 1).and_then(regs) == Some((load.op0_register(), floor))
        && is(code, at, 1, Mnemonic::Minss)
        && is(code, at, 2, Mnemonic::Xorps)
        && is(code, at, 3, Mnemonic::Ucomiss)
}

/// The voice driver's clamp: `movss c, [rip]; jmp; xorps a, a; maxss a, v; movss c, [200];
/// minss c, a`, right after a check of the volume's bits.
fn engine_clamp(code: &[Instruction], at: usize) -> bool {
    let load = &code[at];
    load.code() == Code::Movss_xmm_xmmm32
        && is(code, at, -1, Mnemonic::Maxss)
        && is(code, at, -2, Mnemonic::Xorps)
        && is(code, at, -3, Mnemonic::Jmp)
        && near(code, at, -4).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.is_ip_rel_memory_operand()
                && insn.op0_register() == load.op0_register()
        })
        && is(code, at, 1, Mnemonic::Minss)
        && near(code, at, 1).is_some_and(|insn| insn.op0_register() == load.op0_register())
}

/// The volume slider of the menus: `movss xmm3, [rbx]; movss xmm2, [200]; xorps xmm1, xmm1;
/// call`, the slider's value, maximum and minimum. The System V call of Linux builds puts them
/// one register lower: `movss xmm2, [r12]; movss xmm1, [200]; xorps xmm0, xmm0; call`.
fn menu_slider(code: &[Instruction], at: usize) -> bool {
    let (value, max) = match code[at].op0_register() {
        Register::XMM1 => (Register::XMM2, Register::XMM1),
        _ => (Register::XMM3, Register::XMM2),
    };
    slider_args(code, at, max)
        && near(code, at, -1).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == value
                && insn.op1_kind() == OpKind::Memory
                && !insn.is_ip_rel_memory_operand()
        })
        && is(code, at, 1, Mnemonic::Xorps)
        && is(code, at, 2, Mnemonic::Call)
}

/// Whether the load at `at` is `movss reg, [rip + ...]`.
fn slider_args(code: &[Instruction], at: usize, reg: Register) -> bool {
    code[at].code() == Code::Movss_xmm_xmmm32 && code[at].op0_register() == reg
}

/// The stream volume slider's drag: `call; mov r, rax; mov r, rdx; mulss v, [200];
/// movaps xmm0, v; call`. Linux builds read the value into `xmm0` first and multiply it there:
/// `call; mov r, rax; mov r, rdx; movss xmm0, [rsp+..]; mulss xmm0, [200]; call`.
fn stream_drag(code: &[Instruction], at: usize) -> bool {
    let load = &code[at];
    if load.mnemonic() != Mnemonic::Mulss {
        return false;
    }
    let windows = is(code, at, -1, Mnemonic::Mov)
        && is(code, at, -2, Mnemonic::Mov)
        && is(code, at, -3, Mnemonic::Call)
        && near(code, at, 1)
            .and_then(regs)
            .is_some_and(|(dst, src)| dst == Register::XMM0 && src == load.op0_register())
        && is(code, at, 2, Mnemonic::Call);
    let linux = load.op0_register() == Register::XMM0
        && near(code, at, -1).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == Register::XMM0
                && insn.op1_kind() == OpKind::Memory
                && !insn.is_ip_rel_memory_operand()
        })
        && is(code, at, -2, Mnemonic::Mov)
        && is(code, at, -3, Mnemonic::Mov)
        && is(code, at, -4, Mnemonic::Call)
        && is(code, at, 1, Mnemonic::Call);
    windows || linux
}

/// The stream volume slider's drag by what becomes of the value, for Canary 2.0.102253, whose drag
/// is a listener that holds the stream and the client itself and so looks neither up before the
/// `mulss`. The dragged part of the track times the maximum goes to the function that turns the
/// slider's measure into a volume, and the volume to the one that sets the stream's. The slider's
/// keys end in the same two calls, which no other use of the ceiling does.
fn drag_beside_keys(ix: &Index<'_>, ceiling: &Loads, keys: &Found<usize>) -> Found<usize> {
    let keys = ix
        .function(keys.clone()?)
        .ok_or("the stream slider's keys are in no function")?;
    let set = keys.calls();
    let mut found = ceiling
        .sites
        .iter()
        .filter(|(code, at)| hands_product_on(code, *at))
        .map(|(code, at)| code[*at].ip() as usize)
        .filter(|&site| {
            ix.function(site)
                .is_some_and(|func| set.windows(2).any(|two| two == calls_after(&func, site)))
        })
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    crate::one("stream slider drag by the keys' calls", &found)
}

/// The functions the two calls after `site` in `func` go to.
pub(super) fn calls_after(func: &Func<'_>, site: usize) -> Vec<usize> {
    func.calls_at()
        .into_iter()
        .filter(|&(at, _)| at > site)
        .take(2)
        .map(|(_, callee)| callee)
        .collect()
}

/// Whether the instruction at `at` is `mulss v, [..]` and the call right after it takes the
/// product: `v` is `xmm0`, or `movaps xmm0, v` stands between them.
fn hands_product_on(code: &[Instruction], at: usize) -> bool {
    if code[at].mnemonic() != Mnemonic::Mulss {
        return false;
    }
    let product = code[at].op0_register();
    if product == Register::XMM0 {
        return is(code, at, 1, Mnemonic::Call);
    }
    is(code, at, 1, Mnemonic::Movaps)
        && near(code, at, 1).and_then(regs) == Some((Register::XMM0, product))
        && is(code, at, 2, Mnemonic::Call)
}

/// The stream volume slider's fill: `ucomiss; ... cmovb; ... divss xmm0, [200]; movaps v, xmm0`.
/// Linux builds keep the result on the stack instead: `movss [rsp+..], xmm0`.
fn stream_fill(code: &[Instruction], at: usize) -> bool {
    code[at].mnemonic() == Mnemonic::Divss
        && code[at].op0_register() == Register::XMM0
        && (1..=3).any(|back| is(code, at, -back, Mnemonic::Cmovb))
        && (2..=5).any(|back| is(code, at, -back, Mnemonic::Ucomiss))
        && (is(code, at, 1, Mnemonic::Movaps) || is(code, at, 1, Mnemonic::Movss))
}

/// The stream volume slider's step up: `test r8, r8; je; addss v, [rip]; minss v, [200]; jmp`.
/// The direction is a flag, or an enum the build compares (`cmp r, 2; jne`), the step's branch
/// then being the other way round.
fn stream_keys(code: &[Instruction], at: usize) -> bool {
    code[at].mnemonic() == Mnemonic::Minss
        && near(code, at, -1).is_some_and(|insn| {
            insn.mnemonic() == Mnemonic::Addss
                && insn.op0_register() == code[at].op0_register()
                && insn.is_ip_rel_memory_operand()
        })
        && (is(code, at, -2, Mnemonic::Je) || is(code, at, -2, Mnemonic::Jne))
        && (is(code, at, -3, Mnemonic::Test) || is(code, at, -3, Mnemonic::Cmp))
        && is(code, at, 1, Mnemonic::Jmp)
}

/// The avatar crop slider: `movss xmm3, [rbx]; movss xmm1, [1.0]; movss xmm2, [2.0]; call`, the
/// value, minimum and maximum; the load of the maximum.
fn avatar_zoom(code: &[Instruction], at: usize) -> bool {
    slider_args(code, at, Register::XMM2)
        && near(code, at, -1).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == Register::XMM1
                && insn.is_ip_rel_memory_operand()
        })
        && near(code, at, -2).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == Register::XMM3
                && !insn.is_ip_rel_memory_operand()
        })
        && is(code, at, 1, Mnemonic::Call)
}

/// The avatar crop slider's minimum and maximum as one immediate, `1.0` in the low half and
/// `2.0` in the high half, as the slider's state stores them side by side.
pub const PACKED_AVATAR_ZOOM: u64 = (2.0f32.to_bits() as u64) << 32 | 1.0f32.to_bits() as u64;
/// The label the crop slider's state is built with, next to its range.
const AVATAR_ZOOM_LABEL: &[u8] = b"IMAGE_UPLOAD_SCALE_A11Y_LABEL";
/// The slider's step, `0.05`, stored as an immediate in the same function.
const AVATAR_ZOOM_STEP: u64 = 0x3CCC_CCCD;

/// Since Canary 2.0.101584 the crop slider's state is built in a function of its own: it
/// stores the value, then `mov r64, PACKED_AVATAR_ZOOM` into the range's two fields, then the
/// step `0.05`, and loads [`AVATAR_ZOOM_LABEL`]. The `mov` is the one instruction of that
/// function with that immediate.
fn packed_avatar_zoom(ix: &Index<'_>) -> Found<usize> {
    if ix.isa == Isa::Aarch64 {
        return packed_avatar_zoom_arm64(ix);
    }
    let mut found = Vec::new();
    for func in ix.literal(AVATAR_ZOOM_LABEL).iter() {
        let code = decode(ix, func.start, func.end);
        let step = code.iter().any(|insn| {
            (0..insn.op_count()).any(|op| {
                matches!(
                    insn.op_kind(op),
                    OpKind::Immediate32 | OpKind::Immediate32to64
                ) && insn.immediate(op) == AVATAR_ZOOM_STEP
            })
        });
        if step {
            found.extend(
                code.iter()
                    .filter(|insn| packs_zoom(insn))
                    .map(|insn| insn.ip() as usize),
            );
        }
    }
    found.sort_unstable();
    found.dedup();
    crate::one("packed avatar crop range", &found)
}

/// [`packed_avatar_zoom`] on arm64, which builds the range in a register with `mov` and `movk`
/// (Stable 2.0.102170): the first instruction of the ones making [`PACKED_AVATAR_ZOOM`], in the
/// function that loads the label and also makes the step.
fn packed_avatar_zoom_arm64(ix: &Index<'_>) -> Found<usize> {
    let mut found = Vec::new();
    for func in ix.literal(AVATAR_ZOOM_LABEL).iter() {
        let steps = func.steps();
        let makes = |value: u64| {
            steps
                .iter()
                .any(|step| matches!(step.op, Op::Imm { value: v, .. } if v == value))
        };
        if !makes(AVATAR_ZOOM_STEP) {
            continue;
        }
        for (at, step) in steps.iter().enumerate() {
            let Op::Imm {
                reg,
                value: PACKED_AVATAR_ZOOM,
            } = step.op
            else {
                continue;
            };
            let first = steps[..at]
                .iter()
                .rev()
                .take_while(|before| matches!(before.op, Op::Imm { reg: r, .. } if r == reg))
                .last()
                .unwrap_or(step);
            found.push(first.at);
        }
    }
    found.sort_unstable();
    found.dedup();
    crate::one("packed avatar crop range", &found)
}

/// Whether `insn` is `mov r64, PACKED_AVATAR_ZOOM`.
fn packs_zoom(insn: &Instruction) -> bool {
    insn.code() == Code::Mov_r64_imm64 && insn.immediate64() == PACKED_AVATAR_ZOOM
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image::{BASE, DATA, call, rip, x86_functions};

    /// The drag as Canary 2.0.102253 has it, `mulss xmm0, [200]` and two calls, told by the keys,
    /// which end in the same two.
    #[test]
    fn the_drag_ends_in_the_calls_the_keys_end_in() {
        const VOLUME: usize = BASE + 0x400;
        const SET: usize = BASE + 0x500;
        const OTHER: usize = BASE + 0x600;
        const MAX: usize = DATA + 4;
        let code = |at: usize, parts: &[(&[u8], Option<usize>)]| {
            let mut code = Vec::new();
            for &(bytes, to) in parts {
                match to {
                    Some(to) => code.extend(rip(bytes, BASE + at + code.len(), to)),
                    None => code.extend(bytes),
                }
            }
            code.push(0xc3);
            (at, code)
        };
        const CALL: &[u8] = &[0xe8];
        const MULSS_XMM0: &[u8] = &[0xf3, 0x0f, 0x59, 0x05];
        let keys = code(
            0,
            &[
                (&[0x48, 0x83, 0xff, 0x02, 0x75, 0x12], None), // cmp rdi, 2; jne +12h
                (&[0xf3, 0x0f, 0x58, 0x35], Some(DATA)),       // addss xmm6, [10]
                (&[0xf3, 0x0f, 0x5d, 0x35], Some(MAX)),        // minss xmm6, [200]
                (&[0xeb, 0x00], None),                         // jmp +0
                (&[0x0f, 0x28, 0xc6], None),                   // movaps xmm0, xmm6
                (CALL, Some(VOLUME)),
                (CALL, Some(SET)),
            ],
        );
        let drag = |at: usize, set: usize| {
            code(
                at,
                &[
                    (MULSS_XMM0, Some(MAX)),
                    (CALL, Some(VOLUME)),
                    (CALL, Some(set)),
                ],
            )
        };
        let found = |second: usize| {
            let mut functions = vec![keys.clone(), drag(0x100, SET), drag(0x200, second)];
            functions.extend([VOLUME, SET, OTHER].map(|at| (at - BASE, vec![0xc3])));
            let data = [10.0f32, 200.0].map(f32::to_le_bytes).concat();
            x86_functions(&functions, &data, |ix| {
                let ceiling = Loads::of(ix, 200.0);
                assert_eq!(ceiling.matching(stream_drag), []);
                let keys = crate::one("keys", &ceiling.matching(stream_keys));
                assert_eq!(keys, Ok(BASE + 14));
                drag_beside_keys(ix, &ceiling, &keys)
            })
        };
        assert_eq!(found(OTHER), Ok(BASE + 0x100));
        assert!(found(SET).is_err());
        // The product has to be what the call takes.
        let taken = |code: &[u8]| {
            let mut decoder = Decoder::with_ip(64, code, 0, DecoderOptions::NONE);
            hands_product_on(&decoder.iter().collect::<Vec<_>>(), 0)
        };
        let mulss_xmm6 = [0xf3, 0x0f, 0x59, 0x35, 0, 0, 0, 0];
        let call = call(0, 0x100);
        assert!(taken(
            &[&mulss_xmm6[..], &[0x0f, 0x28, 0xc6], &call].concat()
        ));
        assert!(!taken(
            &[&mulss_xmm6[..], &[0x0f, 0x28, 0xc7], &call].concat()
        ));
        assert!(!taken(&[&mulss_xmm6[..], &call].concat()));
    }

    #[test]
    fn the_packed_range_is_one_then_two() {
        assert_eq!(PACKED_AVATAR_ZOOM, 0x4000_0000_3F80_0000);
        // `mov rax, 0x400000003F800000`, as on Canary 2.0.101917 (0x14e596b36).
        let code = [0x48, 0xB8, 0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x40];
        let insn = Decoder::with_ip(64, &code, 0x1000, DecoderOptions::NONE).decode();
        assert!(packs_zoom(&insn));
        let mut other = code;
        other[9] = 0x41;
        let insn = Decoder::with_ip(64, &other, 0x1000, DecoderOptions::NONE).decode();
        assert!(!packs_zoom(&insn));
    }
}

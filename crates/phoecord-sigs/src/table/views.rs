//! The struct layouts the view wraps read (`hooks::view_layout`, `hooks::image_zoom`), decoded
//! from the code that reads them (see [`super`]).
//!
//! On 0.1.0.2498 each decoded value equals the hand-written one (`LAYOUT_2498` of both modules).
//! Two are not decoded: `ProfileView`'s user id is read nowhere near its render (the render and the
//! functions two calls down never name `+0x10a0` on 0.1.0.2498, the offset found live), and the
//! member row's fields belong to `MemberRowView`, which the render copies whole; Discord 2.0.x has
//! no `MemberRowView` at all.

use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

use crate::{
    Found, arm64,
    index::{Func, Index, Isa, Native, Op, Step, flow},
    locate, one,
};

/// `TypingIndicator`'s type name, whose render reads the leading fields.
const TYPING: &[u8] = b"discord_desktop_chat::chat::typing::TypingIndicator";
/// `MemberRowView`'s type name (0.1.0.2208 to 0.1.0.2498).
const MEMBER_ROW: &[u8] = b"discord_desktop_channel_members::member_row_view::MemberRowView";
/// Where 0.1.0.2208 keeps `TypingIndicator`'s server tag, which the render compares with 2 (no
/// typers at all) first (`hooks::typing::GUILD`).
const TYPING_GUILD: usize = 0x18;
/// The media viewer's animation ids, each loaded right before the field it animates is read.
const ZOOM_ID: &[u8] = b"mv-zoom";
const PAN_ID: &[u8] = b"mv-ox";
/// The media viewer's type name.
const VIEWER: &[u8] = b"discord_desktop_media_viewer::view::Viewer";
/// The anchored tooltip's type name: its code reads the window's mouse position.
const TOOLTIP: &[u8] = b"mana_gpui::components::anchored_tooltip::AutoShow";
/// A `Window` field: every other 8-byte vector load those functions make is below this.
const WINDOW_FIELD_MIN: u64 = 0x1000;

/// What `hooks::view_layout::ViewLayout` holds, each decoded on its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewLayoutFound {
    pub profile_user: Found<usize>,
    pub member_user: Found<usize>,
    pub member_element: Found<usize>,
    pub typing_shift: Found<usize>,
    /// The member the profile's roles section draws, in `ProfileView`
    /// ([`locate::profile_roles::roles_member`]).
    pub roles_member: Found<locate::profile_roles::RolesMember>,
}

/// What `hooks::image_zoom::ViewerLayout` holds that code tells (whether a written zoom is taken
/// is a live fact, not decoded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewerLayoutFound {
    /// `Viewer`'s zoom (`f32`).
    pub zoom: usize,
    /// Where the pan (two `f32`, x then y) is kept.
    pub pan: Pan,
    /// The mouse in `Window` (two `f32`); `None` on macOS, where it is not read.
    pub window_mouse: Option<usize>,
}

/// Where the media viewer keeps its pan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Pan {
    /// In `Viewer` itself, at this offset (0.1.0.2498 to Stable 2.0.101321).
    Field(usize),
    /// In an entity of its own (Canary 2.0.101584): `Viewer` holds the entity's id at `id` (the
    /// version, then the slot index, as `EntityMap::get` takes them), the entity's state is the
    /// type whose `TypeId` is `type_id`, and the pan sits at `offset` in that state.
    Entity {
        id: usize,
        type_id: [u8; 16],
        offset: usize,
    },
}

/// The view wraps' layout; never `Err` itself, each field says why it missed.
pub fn view_layout(ix: &Index<'_>) -> Found<ViewLayoutFound> {
    let member = if ix.text(MEMBER_ROW).is_empty() {
        "MemberRowView is not in this build (2.0.x: dom_list rows, drawn on through `member nodes`)"
    } else {
        "not decoded: MemberRowView's render copies the view whole"
    };
    Ok(ViewLayoutFound {
        profile_user: Err("not decoded: ProfileView's user id is read outside its render".into()),
        member_user: Err(member.to_owned()),
        member_element: Err(member.to_owned()),
        typing_shift: typing_shift(ix),
        roles_member: locate::profile_roles::roles_member(ix),
    })
}

/// How far `TypingIndicator`'s leading fields sit from 0.1.0.2208's: the render's first 8-byte
/// read of its view that it compares with 2 is the server tag.
fn typing_shift(ix: &Index<'_>) -> Found<usize> {
    const HEAD: usize = 40;
    let gpui = locate::gpui::gpui(ix)?;
    // Only read: on macOS Canary 2.0.102275 the code generic over the view, whose closures hold
    // the body, does as well as the render.
    // Canary 2.0.102299 runs the body in a traced render, whose closures hold the view.
    let render = locate::views::view_render_or_generic(ix, TYPING, gpui.div_into_any)
        .or_else(|err| locate::views::view_traced_render(ix, TYPING).map_err(|_| err))?;
    let view = ix.isa.slot_arg(0).ok_or("no view argument register")?;
    match server_tag(ix, render, view, HEAD) {
        Ok(found) => Ok(found),
        // Canary 2.0.101329 moved the body into a callee the render hands its view to, still in
        // the second argument.
        Err(callee) => match callee.map(|callee| server_tag(ix, callee, view, HEAD)) {
            Some(Ok(found)) => Ok(found),
            _ => wrapped_server_tag(ix, render, HEAD),
        },
    }
    .and_then(|offset| {
        offset
            .checked_sub(TYPING_GUILD)
            .ok_or_else(|| format!("TypingIndicator's server tag at {offset:#x}"))
    })
}

/// The server tag where the render's body sits inside tracing closures (Canary 2.0.102253 and
/// 2.0.102263): the view goes down in their captures, and the body takes it in its first
/// argument. The closures and the body are made for this render alone, so only functions with one
/// caller are looked at, level by level; the first level that compares such a word tells it.
fn wrapped_server_tag(ix: &Index<'_>, render: usize, head: usize) -> Found<usize> {
    /// How deep the body may be: 6 calls on both builds.
    const DEPTH: usize = 8;
    let args = [0, 1].map(|n| ix.isa.arg(n));
    let mut seen = vec![render];
    let mut level = vec![render];
    for _ in 0..DEPTH {
        let mut below = level
            .iter()
            .filter_map(|&at| ix.func(at).ok())
            .flat_map(|func| func.calls())
            .filter(|at| !seen.contains(at))
            .collect::<Vec<_>>();
        below.sort_unstable();
        below.dedup();
        below.retain(|&at| {
            ix.func(at)
                .is_ok_and(|func| func.callers().one("closure caller").is_ok())
        });
        let mut tags = below
            .iter()
            .flat_map(|&at| {
                args.into_iter()
                    .flatten()
                    .filter_map(move |arg| server_tag(ix, at, arg, head).ok().map(|tag| (at, tag)))
            })
            .collect::<Vec<_>>();
        tags.dedup_by_key(|(_, tag)| *tag);
        if !tags.is_empty() {
            return crate::only(tags, "typing server tag").map(|(_, tag)| tag);
        }
        seen.extend(&below);
        level = below;
    }
    Err("TypingIndicator's render and what it alone calls compare no view word with 2".into())
}

/// The offset of the first 8-byte word of the view (in `view` at `func`'s entry) that `func`
/// compares with 2 within `head` steps, or the first function it calls with the view still in
/// `view`.
fn server_tag(
    ix: &Index<'_>,
    func: usize,
    view: crate::index::Reg,
    head: usize,
) -> Result<usize, Option<usize>> {
    let steps = ix.func(func).map_err(|_| None)?.steps();
    let steps = &steps[..steps.len().min(head)];
    let mut holds: u32 = 1 << view;
    let mut passes = None;
    for (at, step) in steps.iter().enumerate() {
        if let Op::Call(callee) = step.op
            && passes.is_none()
            && holds & 1 << view != 0
        {
            passes = Some(callee);
        }
        if let Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } = step.op
            && holds & 1 << base != 0
            && steps[at + 1..]
                .iter()
                .take(2)
                .any(|next| next.op == Op::Cmp { reg, value: 2 })
        {
            return usize::try_from(offset).map_err(|_| None);
        }
        let moved = match step.op {
            Op::Move { dst, src } if holds & 1 << src != 0 => Some(dst),
            _ => None,
        };
        holds &= !step.writes;
        if let Some(dst) = moved {
            holds |= 1 << dst;
        }
    }
    Err(passes)
}

/// The media viewer's zoom and pan and the window's mouse.
pub fn viewer_layout(ix: &Index<'_>) -> Found<ViewerLayoutFound> {
    let render = one("media viewer zoom id loader", &loaders(ix, ZOOM_ID))?;
    let render = ix.func(render)?;
    let (zoom, pan) = match field_after(ix, &render, ZOOM_ID) {
        Ok(zoom) => {
            let pan = match field_after(ix, &render, PAN_ID) {
                Ok(offset) => Pan::Field(offset),
                // Canary 2.0.101584 animates the pan two calls down, from an entity of its own.
                Err(field) => {
                    pan_entity(ix, &render).map_err(|entity| format!("{field}; {entity}"))?
                }
            };
            (zoom, pan)
        }
        // Canary 2.0.101722 animates the zoom down there too.
        Err(field) => stage(ix).map_err(|stage| format!("{field}; {stage}"))?,
    };
    let window_mouse = match ix.isa {
        Isa::Aarch64 => None,
        _ => Some(window_mouse(ix)?),
    };
    Ok(ViewerLayoutFound {
        zoom,
        pan,
        window_mouse,
    })
}

/// Where the media viewer keeps the entries it shows and which one is on screen: `Viewer` holds
/// a `Vec` of entries (its pointer at `entries`, its length at `len`, each `stride` bytes) and the
/// shown entry's index (a `usize` at `index`). Read off the small function the viewer's render
/// calls for the entry on screen (Windows Stable 2.0.102170 and Canary 2.0.102280):
/// `add rcx, I; call G; mov rdx, [rsi + len]; cmp rax, rdx; jae ..; imul rax, rax, stride;
/// add rax, [rsi + entries]`, where `G` is `mov rax, [rcx + K]; ret` (the index at `I + K`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct ViewerEntries {
    pub index: usize,
    pub entries: usize,
    pub len: usize,
    pub stride: usize,
}

/// [`ViewerEntries`], from the callees of the viewer's render (x86-64 only: the lens that reads
/// it is Windows').
pub fn viewer_entries(ix: &Index<'_>) -> Found<ViewerEntries> {
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return Err("the viewer's entries are not read on this ISA".to_owned());
    }
    let gpui = locate::gpui::gpui(ix)?;
    let render = ix.func(locate::views::view_render(ix, VIEWER, gpui.div_into_any)?)?;
    let mut calls = render.calls();
    calls.sort_unstable();
    calls.dedup();
    let read = |at: u64, len: usize| ix.image.read(usize::try_from(at).ok()?, len);
    let found = calls
        .into_iter()
        .filter_map(|callee| entries_shape(read(callee as u64, 64)?, callee as u64, &read))
        .collect::<Vec<_>>();
    crate::only(found, "the viewer's entry on screen")
}

/// [`ViewerEntries`] from the head of a function at `ip` (`code`), the shape [`ViewerEntries`]
/// describes, with `read` for the index getter's code. `None` for any other function.
fn entries_shape<'a>(
    code: &[u8],
    ip: u64,
    read: &impl Fn(u64, usize) -> Option<&'a [u8]>,
) -> Option<ViewerEntries> {
    const BOUND: u64 = 0x10000;
    let mut decoder = Decoder::with_ip(64, code, ip, DecoderOptions::NONE);
    let mut added = None;
    let mut index = None;
    let mut len: Option<(Register, Register, u64)> = None;
    let mut compared = false;
    let mut stride = None;
    for _ in 0..16 {
        if !decoder.can_decode() {
            return None;
        }
        let insn = decoder.decode();
        match insn.mnemonic() {
            Mnemonic::Add
                if index.is_none()
                    && insn.op_count() == 2
                    && insn.op0_kind() == OpKind::Register
                    && insn.op0_register().is_gpr64()
                    && matches!(
                        insn.op1_kind(),
                        OpKind::Immediate32to64 | OpKind::Immediate8to64
                    ) =>
            {
                added = Some(insn.immediate(1));
            }
            Mnemonic::Call if index.is_none() => {
                let base = added?;
                let target = insn.near_branch_target();
                let mut getter =
                    Decoder::with_ip(64, read(target, 16)?, target, DecoderOptions::NONE);
                let load = getter.decode();
                let ret = getter.decode();
                if load.mnemonic() != Mnemonic::Mov
                    || load.op0_register() != Register::RAX
                    || load.op1_kind() != OpKind::Memory
                    || load.memory_index() != Register::None
                    || ret.mnemonic() != Mnemonic::Ret
                {
                    return None;
                }
                index = Some(base.checked_add(load.memory_displacement64())?);
            }
            Mnemonic::Mov
                if index.is_some()
                    && len.is_none()
                    && insn.op0_kind() == OpKind::Register
                    && insn.op0_register().is_gpr64()
                    && insn.op1_kind() == OpKind::Memory
                    && insn.memory_index() == Register::None =>
            {
                len = Some((
                    insn.op0_register(),
                    insn.memory_base(),
                    insn.memory_displacement64(),
                ));
            }
            Mnemonic::Cmp if len.is_some() => {
                let (reg, _, _) = len?;
                let regs = [insn.op0_register(), insn.op1_register()];
                compared = regs.contains(&Register::RAX) && regs.contains(&reg);
            }
            Mnemonic::Jae | Mnemonic::Jbe | Mnemonic::Jb | Mnemonic::Ja if compared => {}
            Mnemonic::Imul
                if compared
                    && insn.op_count() == 3
                    && insn.op0_register() == Register::RAX
                    && insn.op1_register() == Register::RAX =>
            {
                stride = Some(insn.immediate(2));
            }
            Mnemonic::Add if stride.is_some() => {
                let (_, base, len) = len?;
                if insn.op0_register() != Register::RAX
                    || insn.op1_kind() != OpKind::Memory
                    || insn.memory_base() != base
                    || insn.memory_index() != Register::None
                {
                    return None;
                }
                let entries = insn.memory_displacement64();
                let (index, stride) = (index?, stride?);
                let fits = [index, len, entries].iter().all(|&at| at < BOUND)
                    && (0x20..BOUND).contains(&stride);
                return fits.then_some(ViewerEntries {
                    index: index as usize,
                    entries: entries as usize,
                    len: len as usize,
                    stride: stride as usize,
                });
            }
            Mnemonic::Push | Mnemonic::Sub | Mnemonic::Mov | Mnemonic::Nop => {}
            _ => return None,
        }
    }
    None
}

/// The functions that load `id`.
fn loaders(ix: &Index<'_>, id: &[u8]) -> Vec<usize> {
    dedup(
        ix.text(id)
            .into_iter()
            .flat_map(|hit| {
                ix.loaders(hit..hit + 1)
                    .iter()
                    .map(|f| f.start)
                    .collect::<Vec<_>>()
            })
            .collect(),
    )
}

/// The zoom and pan where one function animates both (Windows Canary 2.0.101722 to 2.0.101917):
/// `fn(out, state, zoom, x, y, ..)`, with the zoom in the third argument's float register and the
/// pan's `x` in the fourth's, which hands each on to its own animation. The viewer's render calls it
/// with the zoom read from the viewer and the pan from its entity, as [`pan_entity`] describes.
///
/// System V counts the floats apart, so on Linux they are the first two float registers, and the
/// function keeps them in its frame, no xmm register living through a call there (read on 2.0.101989
/// to 2.0.102198). macOS arm64 does the same ([`stage_arm64`]).
fn stage(ix: &Index<'_>) -> Found<(usize, Pan)> {
    if ix.isa == Isa::Aarch64 {
        return stage_arm64(ix);
    }
    let Isa::X86_64 { win64 } = ix.isa else {
        return Err("the function animating zoom and pan is not read on this ISA".to_owned());
    };
    let (zoom_arg, pan_arg) = if win64 {
        (Register::XMM2, Register::XMM3)
    } else {
        (Register::XMM0, Register::XMM1)
    };
    let zooms = animators(ix, ZOOM_ID, 2);
    let pans = animators(ix, PAN_ID, 2);
    let both = zooms
        .iter()
        .copied()
        .filter(|start| pans.contains(start))
        .collect::<Vec<_>>();
    let stage = ix.func(one("the function animating zoom and pan", &both)?)?;
    let taken = |animators: &[usize]| float_handed(ix, &stage, animators, [zoom_arg, pan_arg]);
    let floats = (taken(&zooms), taken(&pans));
    if floats != (Some(zoom_arg), Some(pan_arg)) {
        return Err(format!("the zoom and pan are animated from {floats:?}"));
    }
    // Another view animates its picture with the same function, so the render is told by its type.
    let gpui = locate::gpui::gpui(ix)?;
    let render = ix.func(locate::views::view_render(ix, VIEWER, gpui.div_into_any)?)?;
    let window = before_call(&render, &[stage.start])?;
    let (viewer, zoom) =
        float_read(ix, &window, zoom_arg).ok_or("no zoom read into the animation")?;
    let (state, x) = float_read(ix, &window, pan_arg).ok_or("no pan read into the animation")?;
    let reads_y = window.iter().any(|step| {
        x86(ix, step).is_some_and(|insn| {
            matches!(insn.mnemonic(), Mnemonic::Movss | Mnemonic::Movd)
                && insn.op0_register().is_xmm()
                && insn.memory_base() == state
                && insn.memory_displacement64() == x + 4
        })
    });
    if !reads_y {
        return Err(format!("the pan reads {state:?}+{x:#x} alone"));
    }
    let (owner, pan) = entity_pan(ix, &window, state, x)?;
    if gpr(viewer) != Some(owner) {
        return Err(format!(
            "the zoom is read from {viewer:?}, the pan's entity from register {owner}"
        ));
    }
    Ok((usize::try_from(zoom).map_err(|_| "the zoom's offset")?, pan))
}

/// [`stage`] on macOS arm64 (Stable 2.0.102170, Canary 2.0.102275): the zoom in `s0`, the pan in
/// `s1` and `s2`, and the pan's entity checked against a `TypeId` built from immediates.
fn stage_arm64(ix: &Index<'_>) -> Found<(usize, Pan)> {
    let zooms = animators(ix, ZOOM_ID, 2);
    let pans = animators(ix, PAN_ID, 2);
    let both = zooms
        .iter()
        .copied()
        .filter(|start| pans.contains(start))
        .collect::<Vec<_>>();
    let stage = ix.func(one("the function animating zoom and pan", &both)?)?;
    let floats = (
        float_handed_arm64(&stage, &zooms),
        float_handed_arm64(&stage, &pans),
    );
    if floats != (Some(0), Some(1)) {
        return Err(format!("the zoom and pan are animated from {floats:?}"));
    }
    let gpui = locate::gpui::gpui(ix)?;
    let render = ix.func(locate::views::view_render(ix, VIEWER, gpui.div_into_any)?)?;
    let window = before_call(&render, &[stage.start])?;
    viewer_fields_arm64(&window)
}

/// The zoom and the pan's entity from the steps of the viewer's render that lead to its call of
/// the function animating them.
fn viewer_fields_arm64(window: &[Step]) -> Found<(usize, Pan)> {
    // Each float is the last one loaded into its argument register before the call.
    let read = |arg: crate::index::Reg| {
        window.iter().rev().find_map(|step| {
            let access = float_access_of(step).filter(|access| access.load && access.size == 4)?;
            if access.regs.0 == arg {
                Some((access.base, access.offset))
            } else {
                (access.regs.1 == Some(arg)).then_some((access.base, access.offset + 4))
            }
        })
    };
    let (viewer, zoom) = read(0).ok_or("no zoom read into the animation")?;
    let (state, x) = read(1).ok_or("no pan read into the animation")?;
    if read(2) != Some((state, x + 4)) {
        return Err(format!("the pan reads register {state}+{x:#x} alone"));
    }
    let (owner, id, lookup) = entity_lookup(window, state, 1)?;
    if owner != viewer {
        return Err(format!(
            "the zoom is read from register {viewer}, the pan's entity from register {owner}"
        ));
    }
    let type_id =
        type_id_arm64(&window[lookup + 1..]).ok_or("no type check of the pan's entity")?;
    Ok((
        usize::try_from(zoom).map_err(|_| "the zoom's offset")?,
        Pan::Entity {
            id,
            type_id,
            offset: usize::try_from(x).map_err(|_| "the pan's offset")?,
        },
    ))
}

/// `step`'s load or store of floating-point registers, on arm64.
const fn float_access_of(step: &Step) -> Option<arm64::FloatAccess> {
    match step.native {
        Native::Arm64(insn) => arm64::float_access(insn),
        _ => None,
    }
}

/// [`float_handed`] on arm64: the number of the float argument `func` hands on in `s0`. Callers
/// keep it over a call in `v8` to `v15`.
fn float_handed_arm64(func: &Func<'_>, callees: &[usize]) -> Option<u8> {
    // What each vector register holds: the argument that came in it.
    let mut holds: [Option<u8>; 32] =
        std::array::from_fn(|n| u8::try_from(n).ok().filter(|&n| n < 8));
    for step in func.steps() {
        if flow::calls(&step) {
            if matches!(step.op, Op::Call(callee) if callees.contains(&callee)) {
                return holds[0];
            }
            for (n, held) in holds.iter_mut().enumerate() {
                if !(8..16).contains(&n) {
                    *held = None;
                }
            }
            continue;
        }
        if let Some(access) = float_access_of(&step) {
            if access.load {
                holds[usize::from(access.regs.0)] = None;
                if let Some(second) = access.regs.1 {
                    holds[usize::from(second)] = None;
                }
            }
            continue;
        }
        let Native::Arm64(arm64::Insn::Other(word)) = step.native else {
            continue;
        };
        let reg = |at: u32| ((word >> at) & 31) as usize;
        // `mov vd.16b, vn.16b` (`orr` of a register with itself), `fmov sd, sn`.
        let copy = word & 0xBFE0_FC00 == 0x0EA0_1C00 && reg(5) == reg(16)
            || word & 0xFFFF_FC00 == 0x1E20_4000;
        // Any other data processing on vector registers: the low register is written.
        let written = word & 0x0E00_0000 == 0x0E00_0000;
        if copy {
            holds[reg(0)] = holds[reg(5)];
        } else if written {
            holds[reg(0)] = None;
        }
    }
    None
}

/// The `TypeId` the 16 bytes a call returned on the stack are compared with: each half loaded,
/// and `eor`ed with a constant.
pub(crate) fn type_id_arm64(steps: &[Step]) -> Option<[u8; 16]> {
    use arm64::Insn;
    /// The stack pointer's number as a base.
    const SP: crate::index::Reg = 31;
    let mut slot = None;
    let mut words = [None::<isize>; 32];
    let mut constants = [None::<u64>; 32];
    let mut halves = std::collections::BTreeMap::new();
    for step in steps {
        let Native::Arm64(insn) = step.native else {
            return None;
        };
        if flow::calls(step) {
            words = [None; 32];
            constants = [None; 32];
            continue;
        }
        match (insn, step.op) {
            (Insn::MovZ { rd, imm, .. }, _) => {
                words[usize::from(rd)] = None;
                constants[usize::from(rd)] = Some(imm);
            }
            (Insn::MovK { rd, imm, shift, .. }, _) => {
                let kept = &mut constants[usize::from(rd)];
                *kept = kept.map(|value| value & !(0xFFFF << shift) | u64::from(imm) << shift);
            }
            (
                _,
                Op::Load {
                    reg,
                    base: SP,
                    offset,
                    size: 8,
                },
            ) => {
                words[usize::from(reg)] = Some(offset);
                constants[usize::from(reg)] = None;
            }
            (
                _,
                Op::LoadPair {
                    regs: [first, second],
                    base: SP,
                    offset,
                    size: 8,
                },
            ) => {
                for (reg, offset) in [(first, offset), (second, offset + 8)] {
                    words[usize::from(reg)] = Some(offset);
                    constants[usize::from(reg)] = None;
                }
            }
            // `eor xd, xn, xm` with no shift.
            (Insn::Other(word), _) if word & 0xFFE0_FC00 == 0xCA00_0000 => {
                let reg = |at: u32| ((word >> at) & 31) as usize;
                let (n, m) = (reg(5), reg(16));
                let half = words[n]
                    .zip(constants[m])
                    .or_else(|| words[m].zip(constants[n]));
                if let Some((offset, value)) = half {
                    halves.insert(offset, value);
                    slot = Some(slot.map_or(offset, |low: isize| low.min(offset)));
                }
                words[reg(0)] = None;
                constants[reg(0)] = None;
            }
            _ => {
                for n in 0..31 {
                    if step.writes & 1 << n != 0 {
                        words[n] = None;
                        constants[n] = None;
                    }
                }
            }
        }
        if halves.len() == 2 {
            let low = slot?;
            let mut id = [0; 16];
            id[..8].copy_from_slice(&halves.get(&low)?.to_le_bytes());
            id[8..].copy_from_slice(&halves.get(&(low + 8))?.to_le_bytes());
            return Some(id);
        }
    }
    None
}

/// Which of `func`'s own float arguments `args`, the first of them being where a callee takes its
/// own, it hands to the first of `callees` it calls. Followed through register moves and through the
/// stack slots a System V function spills them to.
fn float_handed(
    ix: &Index<'_>,
    func: &Func<'_>,
    callees: &[usize],
    args: [Register; 2],
) -> Option<Register> {
    let win64 = matches!(ix.isa, Isa::X86_64 { win64: true });
    let mut holds = std::collections::HashMap::from(args.map(|arg| (arg, arg)));
    // The slots holding an argument, by their distance from the stack pointer at entry.
    let mut slots = std::collections::HashMap::<i64, Register>::new();
    let mut depth = 0i64;
    for step in func.steps() {
        if flow::calls(&step) {
            if matches!(step.op, Op::Call(callee) if callees.contains(&callee)) {
                return holds.get(&args[0]).copied();
            }
            // Only Win64's `xmm6` and up live through a call.
            holds.retain(|&reg, _| win64 && reg as u32 >= Register::XMM6 as u32);
            continue;
        }
        let Some(insn) = x86(ix, &step) else {
            continue;
        };
        let slot = |insn: &iced_x86::Instruction| {
            (insn.memory_base() == Register::RSP && insn.memory_index() == Register::None)
                .then(|| insn.memory_displacement64().cast_signed() - depth)
        };
        if insn.op0_register().is_xmm() {
            let moves = matches!(insn.mnemonic(), Mnemonic::Movaps | Mnemonic::Movss);
            let source = if !moves || insn.op_count() != 2 {
                None
            } else if insn.op1_register().is_xmm() {
                holds.get(&insn.op1_register()).copied()
            } else {
                slot(&insn).and_then(|at| slots.get(&at).copied())
            };
            match source {
                Some(arg) => holds.insert(insn.op0_register(), arg),
                None => holds.remove(&insn.op0_register()),
            };
        } else if insn.op0_kind() == OpKind::Memory
            && let Some(at) = slot(&insn)
        {
            let end = at + i64::try_from(insn.memory_size().size()).unwrap_or(i64::MAX / 2);
            slots.retain(|&held, _| held + 4 <= at || end <= held);
            if insn.mnemonic() == Mnemonic::Movss
                && let Some(&arg) = holds.get(&insn.op1_register())
            {
                slots.insert(at, arg);
            }
        }
        depth -= i64::from(insn.stack_pointer_increment());
        if insn.op0_register() == Register::RSP
            && matches!(
                insn.op1_kind(),
                OpKind::Immediate8to64 | OpKind::Immediate32to64
            )
        {
            let by = insn.immediate(1).cast_signed();
            match insn.mnemonic() {
                Mnemonic::Sub => depth += by,
                Mnemonic::Add => depth -= by,
                _ => {}
            }
        }
    }
    None
}

/// The steps of `render` leading to its first call of one of `callees`.
fn before_call(render: &Func<'_>, callees: &[usize]) -> Found<Vec<crate::index::Step>> {
    const BACK: usize = 40;
    let steps = render.steps();
    let call = steps
        .iter()
        .position(|step| matches!(step.op, Op::Call(c) if callees.contains(&c)))
        .ok_or("the viewer render calls nothing that animates mv-ox")?;
    Ok(steps[call.saturating_sub(BACK)..call].to_vec())
}

/// The base and displacement of the last `movss` or `movd` from memory into `xmm` in `window`.
fn float_read(
    ix: &Index<'_>,
    window: &[crate::index::Step],
    xmm: Register,
) -> Option<(Register, u64)> {
    window.iter().rev().find_map(|step| {
        let insn = x86(ix, step)?;
        (matches!(insn.mnemonic(), Mnemonic::Movss | Mnemonic::Movd)
            && insn.op0_register() == xmm
            && insn.op1_kind() == OpKind::Memory)
            .then(|| (insn.memory_base(), insn.memory_displacement64()))
    })
}

fn dedup(mut v: Vec<usize>) -> Vec<usize> {
    v.sort_unstable();
    v.dedup();
    v
}

/// `(base, displacement)` of `step`'s memory operand, when `step` is an x86 `mnemonic` reading
/// memory through a general-purpose register other than the stack and frame pointers.
fn operand(ix: &Index<'_>, step: &crate::index::Step, mnemonics: &[Mnemonic]) -> Option<u64> {
    let Native::X86(mnemonic) = step.native else {
        return None;
    };
    if !mnemonics.contains(&mnemonic) {
        return None;
    }
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    let base = insn.memory_base();
    let vector = insn.op0_register().is_xmm();
    (vector
        && base.is_gpr64()
        && ![Register::RSP, Register::RBP, Register::RIP].contains(&base)
        && insn.memory_index() == Register::None)
        .then(|| insn.memory_displacement64())
}

/// The first `f32` the viewer render reads from a pointer right after it loads the animation id
/// `id` (`lea rdx, [id]`, a call, `movss xmm1, [viewer + field]`).
fn field_after(ix: &Index<'_>, render: &Func<'_>, id: &[u8]) -> Found<usize> {
    const REACH: usize = 12;
    let what = String::from_utf8_lossy(id);
    let hits = ix.text(id);
    let steps = render.steps();
    let load = steps
        .iter()
        .position(|step| matches!(step.op, Op::Addr { target, .. } if hits.contains(&target)))
        .ok_or_else(|| format!("the viewer render loads no {what}"))?;
    steps[load + 1..]
        .iter()
        .take(REACH)
        .find_map(|step| operand(ix, step, &[Mnemonic::Movss]))
        .and_then(|disp| usize::try_from(disp).ok())
        .ok_or_else(|| format!("no field read after {what}"))
}

/// The pan kept in an entity of its own (Canary 2.0.101584): the render looks the entity up by
/// the id in `Viewer` (`mov edx,[viewer+id]; mov r8d,[viewer+id+4]; call EntityMap::get`), checks
/// its type against a 16-byte `TypeId` (`pcmpeqb xmm0,[type id]`), reads the pan from it into the
/// second and third float arguments (`movss xmm1,[state+offset]; movss xmm2,[state+offset+4]`)
/// and calls the function that animates it under `mv-ox`, at most two calls above its loader.
fn pan_entity(ix: &Index<'_>, render: &Func<'_>) -> Found<Pan> {
    let window = before_call(render, &animators(ix, PAN_ID, 2))?;
    // The two floats, each the last load into its argument register before the call.
    let (Some((base, x)), Some((base_y, y))) = (
        float_read(ix, &window, Register::XMM1),
        float_read(ix, &window, Register::XMM2),
    ) else {
        return Err("no pan read into the animation's float arguments".into());
    };
    if base != base_y || y != x + 4 || !base.is_gpr64() {
        return Err(format!(
            "the pan reads {base:?}+{x:#x} and {base_y:?}+{y:#x}"
        ));
    }
    entity_pan(ix, &window, base, x).map(|(_, pan)| pan)
}

/// The entity whose state `base` points to at the end of `window`, with the pan at `x` in it, and
/// the register of the view that holds the entity's id.
fn entity_pan(
    ix: &Index<'_>,
    window: &[crate::index::Step],
    base: Register,
    x: u64,
) -> Found<(crate::index::Reg, Pan)> {
    let base_reg = gpr(base).ok_or("the pan's base is no general-purpose register")?;
    let id_reg = ix.isa.arg(1).ok_or("no second argument register")?;
    let (owner, id, lookup) = entity_lookup(window, base_reg, id_reg)?;
    // The type check between the lookup and the pan.
    let type_id = window[lookup..]
        .iter()
        .find_map(|step| {
            let insn = x86(ix, step)?;
            (insn.mnemonic() == Mnemonic::Pcmpeqb && insn.is_ip_rel_memory_operand())
                .then(|| insn.ip_rel_memory_address())
        })
        .and_then(|at| ix.image.read(usize::try_from(at).ok()?, 16))
        .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
        .ok_or("no type check of the pan's entity")?;
    let offset = usize::try_from(x).map_err(|_| "the pan's offset")?;
    Ok((
        owner,
        Pan::Entity {
            id,
            type_id,
            offset,
        },
    ))
}

/// The entity lookup in `window` whose result lands in `base_reg`: the view's register and the
/// offset in it of the id handed over in `id_reg`, and the call's place.
fn entity_lookup(
    window: &[Step],
    base_reg: crate::index::Reg,
    id_reg: crate::index::Reg,
) -> Found<(crate::index::Reg, usize, usize)> {
    let moved = window
        .iter()
        .rposition(|step| {
            step.op
                == Op::Move {
                    dst: base_reg,
                    src: 0,
                }
        })
        .ok_or("the pan's base is not the result of a call")?;
    let lookup = window[..moved]
        .iter()
        .rposition(|step| matches!(step.op, Op::Call(_)))
        .ok_or("no entity lookup before the pan")?;
    let (owner, id) = window[..lookup]
        .iter()
        .rev()
        .take(4)
        .find_map(|step| match step.op {
            Op::Load {
                reg,
                base,
                offset,
                size: 4,
            } if reg == id_reg => Some((base, usize::try_from(offset).ok()?)),
            _ => None,
        })
        .ok_or("the entity lookup takes no id from the viewer")?;
    Ok((owner, id, lookup))
}

/// The functions that load `id`, and those up to `depth` calls above them.
fn animators(ix: &Index<'_>, id: &[u8], depth: usize) -> Vec<usize> {
    let mut found = loaders(ix, id);
    let mut layer = found.clone();
    for _ in 0..depth {
        let mut next = Vec::new();
        for &f in &layer {
            for site in ix.call_sites(f) {
                if let Some((start, _)) = ix.image.function_bounds(site)
                    && !found.contains(&start)
                {
                    next.push(start);
                }
            }
        }
        next = dedup(next);
        found.extend(&next);
        layer = next;
    }
    found
}

/// `step` decoded by iced, on an x86 build.
fn x86(ix: &Index<'_>, step: &crate::index::Step) -> Option<iced_x86::Instruction> {
    let Native::X86(_) = step.native else {
        return None;
    };
    let code = ix.image.read(step.at, usize::from(step.len))?;
    Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}

/// The index's number of a 64-bit general-purpose register.
fn gpr(reg: Register) -> Option<crate::index::Reg> {
    reg.is_gpr64()
        .then(|| crate::index::Reg::try_from(reg as u32 - Register::RAX as u32).ok())
        .flatten()
}

/// The one `Window` offset the anchored tooltip's functions read 8 bytes from into a vector
/// register: the mouse position, `x` then `y`.
fn window_mouse(ix: &Index<'_>) -> Found<usize> {
    let funcs = dedup(
        ix.text(TOOLTIP)
            .into_iter()
            .flat_map(|hit| {
                ix.loaders(hit..hit + 1)
                    .iter()
                    .map(|f| f.start)
                    .collect::<Vec<_>>()
            })
            .collect(),
    );
    let mut found = Vec::new();
    for start in funcs {
        let Ok(func) = ix.func(start) else {
            continue;
        };
        found.extend(
            func.steps()
                .iter()
                .filter_map(|step| operand(ix, step, &[Mnemonic::Movq, Mnemonic::Movsd]))
                .filter(|&disp| (WINDOW_FIELD_MIN..0x10_0000).contains(&disp))
                .filter_map(|disp| usize::try_from(disp).ok()),
        );
    }
    one("window mouse position", &dedup(found))
}

/// The voice user row's element id and the format of its trigger's id, both loaded by the builder
/// of a voice user's row under a voice channel.
const VOICE_ROW_ID: &[u8] = b"vu-row";
const VOICE_TRIGGER_ID: &[u8] = b"voice-user-trigger-";
/// Where `hooks::voice_user_card` reads the row's user id in the fifth argument's struct.
pub const VOICE_ROW_USER: usize = 0x48;

/// This area's table names with their RVAs (`rva` turns an address into one), or why each missed.
pub fn names(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Vec<(String, Found<usize>)> {
    // Both are entries the loader puts an inline hook on, so one that cannot be hooked misses.
    let hooked = |at: usize| locate::hookable(ix, at).map(|_| at);
    // The render without the wrapper says that the render returns the stack itself, so a wrapper
    // that is there but cannot be hooked takes the render with it.
    let panel = locate::user_panel::user_panels(ix).and_then(|p| {
        hooked(p.render)?;
        p.wrap.map(|wrap| hooked(wrap.wrapper)).transpose()?;
        Ok(p)
    });
    vec![
        ("voice_user_row".to_owned(), voice_user_row(ix).map(rva)),
        (
            "user_panel_render".to_owned(),
            panel.clone().map(|p| rva(p.render)),
        ),
        (
            "user_panel_wrap".to_owned(),
            panel.and_then(|p| match (p.wrap, p.node) {
                (Some(wrap), _) => Ok(rva(wrap.wrapper)),
                (None, Some(node)) => Err(format!(
                    "the render gives a UI node: drawn on where the call at {:#x} makes its element",
                    rva(node.call)
                )),
                (None, None) => Err(
                    "the render returns the stack itself: drawn on once the render is back"
                        .to_owned(),
                ),
            }),
        ),
    ]
}

/// The builder of a voice user's row (`voice_user_row`): the one function loading both `vu-row`
/// and `voice-user-trigger-{}-{}`, which reads the row's user id at [`VOICE_ROW_USER`] of its
/// fifth argument's struct first, as the hook does.
pub fn voice_user_row(ix: &Index<'_>) -> Found<usize> {
    let loaders = |needle: &[u8]| {
        dedup(
            ix.text(needle)
                .into_iter()
                .flat_map(|hit| {
                    ix.loaders(hit..hit + 1)
                        .iter()
                        .map(|f| f.start)
                        .collect::<Vec<_>>()
                })
                .collect(),
        )
    };
    let triggers = loaders(VOICE_TRIGGER_ID);
    let both = loaders(VOICE_ROW_ID)
        .into_iter()
        .filter(|start| triggers.contains(start))
        .collect::<Vec<_>>();
    let func = one("voice user row builder", &both)?;
    let user = fifth_arg_read(ix, func)?;
    if user != VOICE_ROW_USER {
        return Err(format!(
            "the voice user row reads its user at {user:#x} of the fifth argument, not {VOICE_ROW_USER:#x}"
        ));
    }
    Ok(func)
}

/// The offset of the first 8-byte read through the fifth argument (a stack argument, `[rsp + 0x28]`
/// at the entry), from a prologue of pushes, `sub rsp, n` and `lea rbp, [rsp + m]`.
///
/// The head reaches far enough for builds that spill the other arguments and load a later stack
/// argument first, leaving the fifth's load and its first read some 50 instructions in.
fn fifth_arg_read(ix: &Index<'_>, func: usize) -> Found<usize> {
    const HEAD: usize = 96;
    // System V passes the fifth argument in a register (`r8`; Linux 2.0.101989 copies it to `r12`).
    // The first of the five is the return slot, which arm64 takes in `x8`: there the record is in
    // `x3` (macOS 2.0.102170 copies it to `x19`).
    if let Some(arg) = ix.isa.slot_arg(3) {
        return register_arg_read(ix.isa, &ix.func(func)?.head(HEAD), arg).ok_or_else(|| {
            "no read through the fifth argument's register in the voice user row's head".to_owned()
        });
    }
    let code = ix
        .image
        .read(func, 0x400)
        .ok_or("the voice user row is not readable")?;
    let head = Decoder::with_ip(64, code, func as u64, DecoderOptions::NONE)
        .into_iter()
        .take(HEAD)
        .collect::<Vec<_>>();
    let slot = super::voice::stack_slot(&head, super::voice::ARG5);
    let mut arg = None;
    for insn in head.iter().filter(|insn| insn.mnemonic() == Mnemonic::Mov) {
        if insn.memory_base() == Register::RBP
            && insn.op0_register().is_gpr64()
            && Some(insn.memory_displacement64() as i64) == slot
        {
            arg = Some(insn.op0_register());
        } else if arg.is_some_and(|reg| insn.memory_base() == reg) && insn.op0_register().is_gpr64()
        {
            return usize::try_from(insn.memory_displacement64())
                .map_err(|_| "a negative offset".to_owned());
        }
    }
    Err("no read through the fifth argument in the voice user row's head".to_owned())
}

/// The offset of the first 8-byte read in `steps` (a function's head) through a register holding
/// what `arg` held on entry, copies and spills followed.
fn register_arg_read(isa: Isa, steps: &[Step], arg: u8) -> Option<usize> {
    let mut read = None;
    flow::follow(isa, steps, arg, |step, holds| {
        if let Op::Load {
            base,
            offset,
            size: 8,
            ..
        } = step.op
            && read.is_none()
            && holds(base)
        {
            read = Some(offset);
        }
    });
    usize::try_from(read?).ok()
}

/// What PhoeCord's message header decorations need on a build whose headers are UI nodes
/// (Discord 2.0.x, the reference mod `headers`): the `call rel32`s adding the author's name to a header
/// row (`child_node(row, name) -> row`), the node functions that add text after it
/// ([`locate::header::node_text`]), and the name producers taking the name's colour
/// ([`locate::header::name_color`]). All RVAs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeaderNodes {
    /// The `call rel32`s of `child_node` adding the name to a header row, one per display mode.
    pub sites: Vec<usize>,
    /// `child_node(node, child) -> node`.
    pub child_node: usize,
    /// `node_new`, `text_color` and `push_text`; `None` where [`locate::header::node_text`]
    /// missed (only the name's colour is then changed).
    pub text: Option<HeaderText>,
    /// The producers taking the name's colour, an `Option<Hsla>` passed by pointer; empty where
    /// [`locate::header::name_color`] missed.
    pub name_color: Vec<usize>,
    /// Which argument of theirs the colour is, from 0: 3, or 2 since Canary 2.0.102263.
    #[serde(default = "fourth")]
    pub name_color_arg: usize,
}

/// [`HeaderNodes::name_color_arg`] up to Canary 2.0.102253.
const fn fourth() -> usize {
    3
}

/// [`locate::header::NodeText`] as RVAs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeaderText {
    /// `node_new() -> node`.
    pub node_new: usize,
    /// `text_color(node, rgba) -> node`.
    pub text_color: usize,
    /// `push_text(node, &SmolStr) -> node`.
    pub push_text: usize,
}

/// [`HeaderNodes`] where message headers are UI nodes; `rva` turns an address into an RVA.
/// 0.1.0.2498's headers are GPUI elements and miss here.
pub fn header_nodes(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<HeaderNodes> {
    let header = locate::header::message_header(ix)?;
    let text = locate::header::node_text(ix, &header)
        .ok()
        .map(|text| HeaderText {
            node_new: rva(text.new),
            text_color: rva(text.color),
            push_text: rva(text.push),
        });
    let (name_color, name_color_arg) = locate::header::name_color(ix, &header).map_or_else(
        |_| (Vec::new(), fourth()),
        |found| (found.producers.into_iter().map(rva).collect(), found.arg),
    );
    if text.is_none() && name_color.is_empty() {
        return Err(
            "neither the header's text functions nor its name colour were found".to_owned(),
        );
    }
    // Where the pieces go: on the name's own line where that call is found, else after the call
    // the header's own locator names.
    let sites = locate::header::name_line(ix, &header)
        .unwrap_or_else(|_| header.sites.iter().map(|site| site.site).collect());
    Ok(HeaderNodes {
        sites: sites.into_iter().map(rva).collect(),
        child_node: rva(header.child_node),
        text,
        name_color,
        name_color_arg,
    })
}

/// What the member list's decorations need on a build whose rows are UI nodes (Discord 2.0.x):
/// the member name builder, the calls of it and the calls adding its node to the row
/// ([`locate::rows::member_row`]'s `MemberName::Builder`), and the node functions the message
/// header uses to add text ([`locate::header::node_text`]). All RVAs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemberNodes {
    /// `builder(user_id, ..) -> node`, reading `stack_args` words from the stack.
    pub builder: usize,
    /// The builder's other copies, which macOS arm64 keeps ([`locate::rows::MemberName::Builder`]):
    /// a hook on the builder has to be on each of them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<usize>,
    pub stack_args: usize,
    /// The `call rel32`s of the builder in the row renderers.
    pub sites: Vec<usize>,
    /// The `call rel32`s adding the built name to its row, `add(row, &parts) -> row`.
    pub adds: Vec<usize>,
    /// On arm64, where a hook goes on a function's entry: the functions `adds` call. Empty where
    /// one of them has another caller or an entry (the builders' too) cannot be hooked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_funcs: Vec<usize>,
    /// `child_node(node, child) -> node`.
    pub child_node: usize,
    /// `node_new() -> node`.
    pub node_new: usize,
    /// `text_color(node, rgba) -> node`.
    pub text_color: usize,
    /// `push_text(node, &SmolStr) -> node`.
    pub push_text: usize,
    /// `style_mut(&mut node)`, the node's `StyleRefinement`: what lets a staff tag give way
    /// before the name. `None` leaves the tag as wide as its text.
    #[serde(default)]
    pub style: Option<usize>,
    /// The message header's node SVG leaf (`new` and `push` as RVAs): the client's bundled
    /// icons as nodes. `None` leaves the platform marks as text glyphs.
    pub svg: Option<locate::header::NodeSvg>,
    /// The renderers whose row item says whether the member is on a phone, with its offsets
    /// ([`locate::rows::row_phones`]; functions as RVAs). Empty where none was decoded.
    pub phones: Vec<locate::rows::RowPhone>,
    /// What gives a node of the row a tooltip and a click ([`locate::row_mark`]; functions as
    /// RVAs). `None` leaves the voice badge a picture.
    #[serde(default)]
    pub mark: Option<locate::row_mark::RowMark>,
}

/// [`MemberNodes`] where the member row builds its name with a node builder; `rva` turns an
/// address into an RVA. 0.1.0.2498's rows are GPUI views and miss here.
pub fn member_nodes(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<MemberNodes> {
    let row = locate::rows::member_row(ix)?;
    let locate::rows::MemberName::Builder {
        sites,
        stack_args,
        adds,
        copies,
    } = row.name
    else {
        return Err("the member row adds its name as a GPUI element (no node builder)".to_owned());
    };
    let header = locate::header::message_header(ix)?;
    let text = locate::header::node_text(ix, &header)?;
    let builders: Vec<usize> = std::iter::once(row.func).chain(copies.clone()).collect();
    let add_funcs = hooked_adds(ix, &builders, &adds);
    Ok(MemberNodes {
        add_funcs: add_funcs.into_iter().map(rva).collect(),
        builder: rva(row.func),
        copies: copies.into_iter().map(rva).collect(),
        stack_args,
        sites: sites.into_iter().map(rva).collect(),
        adds: adds.into_iter().map(rva).collect(),
        child_node: rva(header.child_node),
        node_new: rva(text.new),
        text_color: rva(text.color),
        push_text: rva(text.push),
        style: locate::header::node_style(ix, &text).ok().map(rva),
        mark: header
            .svg
            .as_ref()
            .ok()
            .and_then(|svg| locate::row_mark::row_mark(ix, row.func, svg.new).ok())
            .map(|mark| mark.map(rva)),
        svg: header.svg.ok().map(|svg| locate::header::NodeSvg {
            new: rva(svg.new),
            push: rva(svg.push),
            ..svg
        }),
        phones: locate::rows::row_phones(ix, row.func)
            .into_iter()
            .map(|row| locate::rows::RowPhone {
                func: rva(row.func),
                ..row
            })
            .collect(),
    })
}

/// [`MemberNodes::add_funcs`] of the calls `adds`.
fn hooked_adds(ix: &Index<'_>, builders: &[usize], adds: &[usize]) -> Vec<usize> {
    if ix.isa != crate::index::Isa::Aarch64 {
        return Vec::new();
    }
    let mut funcs: Vec<usize> = ix
        .all_calls()
        .filter(|(site, _)| adds.contains(site))
        .map(|(_, func)| func)
        .collect();
    funcs.sort_unstable();
    funcs.dedup();
    let sites = funcs.iter().flat_map(|&func| ix.call_sites(func));
    let mut hooked = builders.iter().chain(&funcs);
    if sites.count() == adds.len() && hooked.all(|&func| locate::entry_hookable(ix, func).is_ok()) {
        funcs
    } else {
        Vec::new()
    }
}

/// [`locate::rows::row_owners`] of the rows calling the member name builder or its copy, the
/// functions as RVAs.
pub fn row_owners(
    ix: &Index<'_>,
    rva: &dyn Fn(usize) -> usize,
) -> Found<Vec<locate::rows::RowOwner>> {
    if ix.isa != Isa::Aarch64 {
        return Err("read on arm64 only (x86-64: `member nodes`' phones)".to_owned());
    }
    let row = locate::rows::member_row(ix)?;
    let locate::rows::MemberName::Builder { copies, .. } = &row.name else {
        return Err("the member list's rows have no name builder".to_owned());
    };
    let builders: Vec<usize> = std::iter::once(row.func)
        .chain(copies.iter().copied())
        .collect();
    let rows = locate::rows::row_owners(ix, &builders)?;
    Ok(rows
        .into_iter()
        .map(|row| locate::rows::RowOwner {
            func: rva(row.func),
            ..row
        })
        .collect())
}

/// The DM list's row on Discord 2.0.x as `hooks::dm_name` hooks it (Windows x86-64): the call
/// adding the box around the recipient's name to the row, `Div::child(sret, div, &name)`
/// ([`locate::rows::dm_row`], the reference mod DM member decoration), the island that hands the detour
/// the row's frame as a fourth argument, and where in that frame the recipient's
/// `Option<UserId>` lies (unset for a group DM). The site is an RVA.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DmName {
    pub site: usize,
    /// `mov r9, <frame register>`, run in front of the detour. Empty on arm64.
    pub island: Vec<u8>,
    /// The offset of the `Option`'s tag (0: none), in the frame or in the props of `entries`.
    pub some: usize,
    /// The offset of the user id, beside `some`.
    pub user: usize,
    /// Where a `Div` keeps its children on this build (`hooks::element::CHILDREN` must agree).
    pub children: usize,
    /// arm64, where the recipient is read from the row's props.
    #[serde(default)]
    pub entries: Option<DmEntries>,
    /// Where the row is built of UI nodes (Canary 2.0.102293 on): `site` adds the name box's node
    /// to its parent with this `child_node(parent, child) -> parent`, as an RVA. The marks are
    /// then nodes too, made with the member list's node functions (`MemberNodes`).
    #[serde(default)]
    pub node: Option<usize>,
}

/// The two functions `hooks::dm_name` hooks on arm64, as RVAs. The row's props name the
/// recipient, and the call at [`DmName::site`] is told from every other of the same function by
/// where it returns to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DmEntries {
    /// The row's renderer, with its props in the argument [`DmEntries::props`].
    pub row: usize,
    /// `Div::child::<AnyElement>`, the call's target; on a row of nodes ([`DmName::node`]) the
    /// same `child_node`.
    pub child: usize,
    /// Which of the row's arguments past its return slot holds the props, from 0: the second (1)
    /// on `Div` rows, the first (0) on macOS Canary 2.0.102295's row of nodes.
    #[serde(default = "props_second")]
    pub props: usize,
}

/// [`DmEntries::props`] where an older answer names none.
const fn props_second() -> usize {
    1
}

/// [`DmName`] where the DM row hands its frame to an island (Win64): the row's `Div::child` call
/// takes three arguments, so the fourth register is free for the frame. On arm64 the recipient
/// stays in the row's props, and [`DmEntries`] tells what to hook.
pub fn dm_name(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<DmName> {
    // The detour gets the caller's frame behind the call's own three arguments: the fourth register
    // of the build's convention.
    let handed = match ix.isa {
        Isa::X86_64 { win64: true } => Register::R9,
        Isa::X86_64 { win64: false } => Register::RCX,
        Isa::Aarch64 => return dm_name_arm64(ix, rva),
        _ => return Err("the DM name hook is x86-64 and arm64 only".to_owned()),
    };
    let row = locate::rows::dm_row(ix)?;
    let locate::rows::Recipient::Frame(frame) = row.recipient else {
        return Err("the DM row's recipient is not in its frame".to_owned());
    };
    if frame == locate::Frame::Stack && !same_stack(ix, row.func, row.site, row.user)? {
        return Err(
            "the DM row's stack pointer moved between the recipient and the call".to_owned(),
        );
    }
    Ok(DmName {
        site: rva(row.site),
        island: frame.island(handed),
        some: row.some,
        user: row.user,
        children: div_children(ix)?,
        entries: None,
        node: row.node.map(rva),
    })
}

fn dm_name_arm64(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<DmName> {
    let row = locate::rows::dm_row(ix)?;
    let locate::rows::Recipient::Props { child, arg } = row.recipient else {
        return Err("the DM row's recipient is not in its props".to_owned());
    };
    Ok(DmName {
        site: rva(row.site),
        island: Vec::new(),
        some: row.some,
        user: row.user,
        children: div_children(ix)?,
        entries: Some(DmEntries {
            row: rva(row.func),
            child: rva(child),
            props: arg,
        }),
        node: row.node.map(rva),
    })
}

/// Where a `Div` keeps its children.
fn div_children(ix: &Index<'_>) -> Found<usize> {
    let gpui = locate::gpui::gpui(ix)?;
    Ok(locate::gpui_layout::gpui_layouts(ix, &gpui)?.div.children)
}

/// Whether the stack pointer at the call at `site` is where it was when the row wrote its
/// recipient to `[rsp + user]`: the slots are read from the call's stack pointer.
fn same_stack(ix: &Index<'_>, func: usize, site: usize, user: usize) -> Found<bool> {
    let steps = ix.func(func)?.flat_steps();
    let regs = locate::regs_of(ix, &steps);
    let sp = ix.isa.sp();
    let level = |at: usize| match regs[at][usize::from(sp)] {
        flow::Val::Stack(level) => Some(level),
        _ => None,
    };
    let call = steps
        .iter()
        .position(|step| step.at == site)
        .and_then(level)
        .ok_or("the DM row's stack pointer at the call is not known")?;
    let mut stores = steps.iter().enumerate().filter(|(_, step)| {
        matches!(step.op, Op::Store { base, offset, size: 8, .. }
            if base == sp && usize::try_from(offset) == Ok(user))
    });
    Ok(stores.any(|(at, _)| level(at) == Some(call)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, arm64, arm64_functions, arm64_image, image},
        },
    };

    /// Windows Stable 2.0.102170's function for the viewer's entry on screen, and its getter.
    #[test]
    fn the_viewers_entry_on_screen_is_read_off_its_function() {
        let code: &[u8] = &[
            0x56, // push rsi
            0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
            0x48, 0x89, 0xce, // mov rsi, rcx
            0x48, 0x81, 0xc1, 0xf0, 0x04, 0, 0, // add rcx, 0x4f0
            0xe8, 0x1b, 0, 0, 0, // call +0x1b (ip 0x1014 + 0x1b = 0x102f... see below)
            0x48, 0x8b, 0x96, 0x20, 0x02, 0, 0, // mov rdx, [rsi + 0x220]
            0x48, 0x39, 0xd0, // cmp rax, rdx
            0x73, 0x14, // jae
            0x48, 0x69, 0xc0, 0xf8, 0x02, 0, 0, // imul rax, rax, 0x2f8
            0x48, 0x03, 0x86, 0x18, 0x02, 0, 0, // add rax, [rsi + 0x218]
        ];
        const IP: u64 = 0x1000;
        // The call ends at IP + 0x14; its target is IP + 0x14 + 0x1b = IP + 0x2f.
        let getter: &[u8] = &[0x48, 0x8b, 0x41, 0x08, 0xc3]; // mov rax, [rcx + 8]; ret
        let read = |at: u64, len: usize| -> Option<&[u8]> {
            (at == IP + 0x2f).then(|| &getter[..len.min(getter.len())])
        };
        assert_eq!(
            entries_shape(code, IP, &read),
            Some(ViewerEntries {
                index: 0x4f8,
                entries: 0x218,
                len: 0x220,
                stride: 0x2f8,
            })
        );
        // Another getter: not this function.
        let other: &[u8] = &[0x48, 0x8b, 0x41, 0x08, 0x90, 0xc3];
        let read = |at: u64, len: usize| -> Option<&[u8]> {
            (at == IP + 0x2f).then(|| &other[..len.min(other.len())])
        };
        assert_eq!(entries_shape(code, IP, &read), None);
        // The pointer read from another base than the length.
        let mut bent = code.to_vec();
        let at = bent.len() - 5;
        bent[at] = 0x87; // add rax, [rdi + 0x218]
        let read = |at: u64, len: usize| -> Option<&[u8]> {
            (at == IP + 0x2f).then(|| &getter[..len.min(getter.len())])
        };
        assert_eq!(entries_shape(&bent, IP, &read), None);
    }

    /// The fifth argument's first read in the System V function `code`.
    fn sysv_read(code: &[u8]) -> Option<usize> {
        let isa = Isa::X86_64 { win64: false };
        let img = image(Format::Elf, code.to_vec());
        let steps = op::decode(&img, isa, BASE, BASE + code.len());
        register_arg_read(isa, &steps, isa.arg(4)?)
    }

    /// macOS Stable 2.0.102170's row, its frame and the theme's counts left out.
    #[test]
    fn an_arm64_voice_row_reads_its_user_through_a_copy_of_x3() {
        let read = |words: &[u32]| arm64(words, |ix| fifth_arg_read(ix, BASE));
        let row = [
            0xAA07_03F6, // mov x22, x7
            0xF900_1BE4, // str x4, [sp, #0x30]
            0xAA03_03F3, // mov x19, x3
            0xF940_00E0, // ldr x0, [x7]
            0x9400_0004, // bl +0x10
            0xF940_1008, // ldr x8, [x0, #0x20]
            0xF940_2668, // ldr x8, [x19, #0x48]
            0xD65F_03C0, // ret
            0xD65F_03C0, // ret
        ];
        assert_eq!(read(&row), Ok(VOICE_ROW_USER));
        // A row that keeps `x4` instead reads its user from something else.
        let mut other = row;
        other[2] = 0xAA04_03F3; // mov x19, x4
        assert!(read(&other).is_err());
    }

    #[test]
    fn a_system_v_voice_row_reads_its_user_through_a_copy_of_r8() {
        // mov r12, r8; call +0; mov r8, [rax + 0x30]; mov rcx, [r8 + 0x10]; mov rax, [r12 + 0x48]
        let row = [
            0x4d, 0x89, 0xc4, 0xe8, 0, 0, 0, 0, 0x4c, 0x8b, 0x40, 0x30, 0x49, 0x8b, 0x48, 0x10,
            0x49, 0x8b, 0x44, 0x24, 0x48,
        ];
        assert_eq!(sysv_read(&row), Some(0x48));
        // Without the copy the call loses the argument, and `r8` is another value by its read.
        assert_eq!(sysv_read(&row[3..16]), None);
    }

    /// `read` over the function `code` at [`BASE`], in an image where [`CALLEE`] is the next one.
    fn function<T>(win64: bool, code: &[u8], read: impl Fn(&Index<'_>, &Func<'_>) -> T) -> T {
        let mut bytes = code.to_vec();
        bytes.resize(CALLEE - BASE, 0xCC);
        bytes.extend([0xC3; 16]);
        // The list of function starts: `BASE`, then the callee.
        let list = BASE + bytes.len();
        bytes.extend([1, 0x80, 0x01]);
        let mut img = image(Format::MachO, bytes);
        img.function_starts = Some(crate::image::FunctionStarts::new(list, 3, BASE - 1));
        let ix = Index::new(&img, Isa::X86_64 { win64 });
        let func = ix.func(BASE).unwrap();
        read(&ix, &func)
    }

    const CALLEE: usize = BASE + 0x80;

    /// `call CALLEE` as the `at`th byte of the function.
    fn call(at: usize) -> [u8; 5] {
        let rel = i32::try_from(CALLEE - (BASE + at + 5))
            .unwrap()
            .to_le_bytes();
        [0xE8, rel[0], rel[1], rel[2], rel[3]]
    }

    const SYSV: [Register; 2] = [Register::XMM0, Register::XMM1];
    const WIN64: [Register; 2] = [Register::XMM2, Register::XMM3];

    #[test]
    fn a_system_v_float_is_followed_through_its_spill() {
        // sub rsp, 18h; movss [rsp+10h], xmm1; movss [rsp+0Ch], xmm0; push rax;
        // movss xmm0, [rsp+18h]; call CALLEE: the slot of `xmm1`, one push further off.
        let mut code = vec![0x48, 0x83, 0xEC, 0x18];
        code.extend([0xF3, 0x0F, 0x11, 0x4C, 0x24, 0x10]);
        code.extend([0xF3, 0x0F, 0x11, 0x44, 0x24, 0x0C, 0x50]);
        code.extend([0xF3, 0x0F, 0x10, 0x44, 0x24, 0x18]);
        code.extend(call(code.len()));
        code.push(0xC3);
        let handed = |code: &[u8]| {
            function(false, code, |ix, func| {
                float_handed(ix, func, &[CALLEE], SYSV)
            })
        };
        assert_eq!(handed(&code), Some(Register::XMM1));
        // mov [rsp+10h], eax; movss xmm0, [rsp+10h]: the slot holds something else.
        let mut lost = code[..16].to_vec();
        lost.extend([0x89, 0x44, 0x24, 0x10]);
        lost.extend([0xF3, 0x0F, 0x10, 0x44, 0x24, 0x10]);
        lost.extend(call(lost.len()));
        lost.push(0xC3);
        assert_eq!(handed(&lost), None);
    }

    #[test]
    fn a_win64_float_is_followed_through_a_register_a_call_keeps() {
        let through = |save: [u8; 4], back: [u8; 4], win64: bool, args| {
            let mut code = save.to_vec();
            // `call rax`: another call than the one looked for.
            code.extend([0xFF, 0xD0]);
            code.extend(back);
            code.extend(call(code.len()));
            code.push(0xC3);
            function(win64, &code, |ix, func| {
                float_handed(ix, func, &[CALLEE], args)
            })
        };
        // movaps xmm6, xmm3 / movaps xmm2, xmm6.
        let (save, back) = ([0x0F, 0x28, 0xF3, 0x90], [0x0F, 0x28, 0xD6, 0x90]);
        assert_eq!(through(save, back, true, WIN64), Some(Register::XMM3));
        // movaps xmm6, xmm1 / movaps xmm0, xmm6: System V keeps no xmm register.
        let (save, back) = ([0x0F, 0x28, 0xF1, 0x90], [0x0F, 0x28, 0xC6, 0x90]);
        assert_eq!(through(save, back, false, SYSV), None);
    }

    #[test]
    fn a_system_v_frame_is_read_where_the_stack_pointer_has_not_moved() {
        // sub rsp, 20h; mov [rsp+8], rcx; call CALLEE, with or without a push before the call.
        let build = |push: bool| {
            let mut code = vec![0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0x4C, 0x24, 0x08];
            if push {
                code.push(0x50);
            }
            let site = BASE + code.len();
            code.extend(call(code.len()));
            code.push(0xC3);
            function(false, &code, |ix, _| same_stack(ix, BASE, site, 8))
        };
        assert_eq!(build(false), Ok(true));
        assert_eq!(build(true), Ok(false));
    }

    /// A made-up render on arm64 up to its call of the animation: the entity of `[x20, #0x120]`
    /// looked up, its type compared, the pan read from it and the zoom from the view.
    const RENDER: [u32; 25] = [
        0xF940_0268, // ldr x8, [x19]
        0xB941_2281, // ldr w1, [x20, #0x120]
        0xB941_2682, // ldr w2, [x20, #0x124]
        0x9100_A100, // add x0, x8, #0x28
        0x9400_0015, // bl
        0xAA00_03F6, // mov x22, x0
        0xB400_0260, // cbz x0
        0xF940_0C29, // ldr x9, [x1, #0x18]
        0x9101_03E8, // add x8, sp, #0x40
        0xD63F_0120, // blr x9
        0xA944_27E8, // ldp x8, x9, [sp, #0x40]
        0xD284_422A, // mov x10, #0x2211
        0xF2A8_866A, // movk x10, #0x4433, lsl #16
        0xF2CC_CAAA, // movk x10, #0x6655, lsl #32
        0xF2F1_0EEA, // movk x10, #0x8877, lsl #48
        0xCA0A_0129, // eor x9, x9, x10
        0xD280_402A, // mov x10, #0x0201
        0xF2A0_806A, // movk x10, #0x0403, lsl #16
        0xF2C0_C0AA, // movk x10, #0x0605, lsl #32
        0xF2E1_00EA, // movk x10, #0x0807, lsl #48
        0xCA0A_0108, // eor x8, x8, x10
        0xAA09_0108, // orr x8, x8, x9
        0xB500_0068, // cbnz x8
        0x2D46_0AC1, // ldp s1, s2, [x22, #0x30]
        0xBD41_5E80, // ldr s0, [x20, #0x15c]
    ];

    fn arm64_steps(words: &[u32]) -> Vec<Step> {
        let img = arm64_image(words, &[0]);
        op::decode(&img, Isa::Aarch64, BASE, BASE + 4 * words.len())
    }

    #[test]
    fn an_arm64_viewers_zoom_and_pan_are_read_before_the_animation() {
        assert_eq!(
            viewer_fields_arm64(&arm64_steps(&RENDER)),
            Ok((
                0x15C,
                Pan::Entity {
                    id: 0x120,
                    type_id: [
                        1, 2, 3, 4, 5, 6, 7, 8, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88
                    ],
                    offset: 0x30,
                }
            ))
        );
        // ldr s1, [x22, #0x30]: no second float, so not a pan.
        let mut alone = RENDER;
        alone[23] = 0xBD40_32C1;
        assert!(viewer_fields_arm64(&arm64_steps(&alone)).is_err());
        // The type is not compared.
        let mut unchecked = RENDER;
        unchecked[20] = 0xD503_201F;
        assert!(viewer_fields_arm64(&arm64_steps(&unchecked)).is_err());
        // The zoom comes from another object than the entity's id: ldr s0, [x19, #0x15c].
        let mut other = RENDER;
        other[24] = 0xBD41_5E60;
        assert!(viewer_fields_arm64(&arm64_steps(&other)).is_err());
    }

    #[test]
    fn an_arm64_float_is_followed_over_a_call() {
        let code = [
            0x4EA2_1C48, // mov v8, v2
            0x4EA1_1C29, // mov v9, v1
            0x4EA0_1C0A, // mov v10, v0
            0x4EAA_1D40, // mov v0, v10
            0x9400_0004, // bl the first
            0x4EA9_1D20, // mov v0, v9
            0x9400_0003, // bl the second
            0xD65F_03C0, // ret
            0xD65F_03C0, // the first
            0xD65F_03C0, // the second
        ];
        arm64_functions(&code, &[0, 8, 9], |ix| {
            let func = ix.func(BASE).unwrap();
            let handed = |callee: usize| float_handed_arm64(&func, &[BASE + 4 * callee]);
            assert_eq!((handed(8), handed(9)), (Some(0), Some(1)));
        });
    }
}

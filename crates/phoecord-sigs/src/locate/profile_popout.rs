//! The client's own "open a user's profile popout at a point", which needs no view of the
//! caller: it takes the window, the app and a block of arguments, and defers the open to the
//! workspace.
//!
//! The chain is walked from the popout's element id. Functions loading `"profile-"` build the
//! popout; their callers put it on the workspace; the callers of those are the closures a
//! deferred update runs, and each sits behind three hops of boxed closures (a vtable slot, then
//! the function loading that vtable). The point form keeps a 0x40-byte argument block in a
//! 0x68-byte box, which tells it from the form anchored to an element's bounds (0x70).
//!
//! Builds with a wider argument block (2.0.101321: 0x78 bytes in a 0xa0-byte box) are not
//! matched: their arguments are laid out differently, so they must not be called as these.
//!
//! On macOS (Stable 2.0.102170, Canary 2.0.102275) the chain and the box are the same. The
//! workspace closure compares the `TypeId` with two constants built in registers instead of 16
//! bytes of the image; the same bytes are also in the image's data, and that place is the answer.

use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{Func, Index, Isa, Op},
    table::views::type_id_arm64,
};

/// The popout's element id prefix.
const ID_PREFIX: &[u8] = b"profile-";
/// Where a Rust `dyn FnOnce` vtable keeps its call, after drop, size and align and sometimes
/// `call_mut`.
const CALL_SLOTS: [usize; 3] = [0x18, 0x20, 0x28];
/// How many boxed closures lie between the workspace closure and the opener.
const HOPS: usize = 3;
/// The opener's box: the arguments and the window's handle (arm64 allocates the same).
const BOXED_ARGS: u64 = 0x68;

/// The opener, and what a caller of it must know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfilePopout {
    /// `fn(&mut Window, &mut App, *const Args)`.
    pub open: usize,
    /// The 16 bytes of the workspace's `TypeId`, as the client's downcast compares them.
    pub workspace_type: usize,
}

pub fn profile_popout(ix: &Index<'_>) -> Found<ProfilePopout> {
    if !matches!(ix.isa, Isa::X86_64 { .. } | Isa::Aarch64) {
        return Err("the profile popout is located on x86-64 and arm64 only".into());
    }
    let ids: Vec<usize> = ix
        .strs()
        .iter()
        .filter(|s| s.len == ID_PREFIX.len() && ix.image.read(s.ptr, s.len) == Some(ID_PREFIX))
        .map(|s| s.slot)
        .collect();
    let mut builders = Vec::new();
    for slot in ids {
        builders.extend(ix.loaders(slot..slot + 1).iter().map(|f| f.start));
    }
    let closures = ix.funcs(builders).callers().callers();

    // On arm64 a lone branch is in the index, as a function that calls its target.
    let thunks = match ix.isa {
        Isa::Aarch64 => Vec::new(),
        _ => jump_thunks(ix),
    };
    let mut found = Vec::new();
    for closure in closures.iter() {
        let Some(workspace_type) = downcast_type(ix, closure) else {
            continue;
        };
        let mut level = vec![closure.start];
        for _ in 0..HOPS {
            level = hop(ix, &thunks, &level);
        }
        for start in level {
            let boxes_args = ix.func(start).is_ok_and(|func| {
                func.steps()
                    .iter()
                    .any(|step| matches!(step.op, Op::Imm { value, .. } if value == BOXED_ARGS))
            });
            if boxes_args {
                found.push(ProfilePopout {
                    open: start,
                    workspace_type,
                });
            }
        }
    }
    found.sort_unstable_by_key(|p| (p.open, p.workspace_type));
    found.dedup();
    let opens: Vec<usize> = found.iter().map(|p| p.open).collect();
    crate::one("profile popout opener", &opens)?;
    Ok(found[0])
}

/// The functions loading a vtable whose call slot holds one of `targets`, their callers, or a
/// jump to them.
fn hop(ix: &Index<'_>, thunks: &[(usize, usize)], targets: &[usize]) -> Vec<usize> {
    let mut entries = Vec::new();
    for &target in targets {
        entries.push(target);
        entries.extend(
            ix.call_sites(target)
                .into_iter()
                .filter_map(|site| ix.function(site).map(|f| f.start)),
        );
        entries.extend(
            thunks
                .iter()
                .filter(|&&(_, to)| to == target)
                .map(|&(at, _)| at),
        );
    }
    let mut next: Vec<usize> = entries
        .into_iter()
        .flat_map(|entry| ix.image.pointers_to(entry))
        .flat_map(|slot| CALL_SLOTS.map(|at| slot.wrapping_sub(at)))
        .flat_map(|vtable| {
            ix.loaders(vtable..vtable + 1)
                .iter()
                .map(|f| f.start)
                .collect::<Vec<_>>()
        })
        .collect();
    next.sort_unstable();
    next.dedup();
    next
}

/// Every lone `jmp rel32` on a 16-byte boundary between functions, `(at, to)`: a thunk that
/// only a vtable names has no unwind data and no caller, so the index does not list it.
fn jump_thunks(ix: &Index<'_>) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for segment in ix.image.segments.iter().filter(|s| s.executable) {
        let skip = segment.addr.wrapping_neg() % 16;
        for at in (skip..segment.bytes.len().saturating_sub(5)).step_by(16) {
            if segment.bytes[at] != 0xE9 || segment.bytes[at + 5] != 0xCC {
                continue;
            }
            let mut rel = [0; 4];
            rel.copy_from_slice(&segment.bytes[at + 1..at + 5]);
            let from = segment.addr + at;
            if let Some(to) = (from + 5).checked_add_signed(i32::from_le_bytes(rel) as isize) {
                found.push((from, to));
            }
        }
    }
    found
}

/// The constant `func` compares a `TypeId` with: its `pcmpeqb xmm, [rip + _]`, if it makes
/// exactly one. On arm64, where the image's data has the 16 bytes `func` builds in registers.
fn downcast_type(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
    if matches!(ix.isa, Isa::Aarch64) {
        let id = type_id_arm64(&func.steps())?;
        return ix.image.find_data(&id).first().copied();
    }
    let mut targets = func.steps().into_iter().filter_map(|step| {
        let bytes = ix.image.read(step.at, 8)?;
        let insn = Decoder::with_ip(64, bytes, step.at as u64, DecoderOptions::NONE).decode();
        (insn.mnemonic() == Mnemonic::Pcmpeqb
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_base() == Register::RIP)
            .then(|| insn.memory_displacement64() as usize)
    });
    let first = targets.next()?;
    targets.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Segment,
        index::test_image::{BASE, DATA, arm64_image},
    };

    /// The `TypeId` the made-up workspace closure compares with.
    const TYPE: [u8; 16] = *b"0123456789abcdef";
    /// In the data: the id's `&str`, the bytes of [`TYPE`], then a vtable per hop.
    const ID: usize = 0x00;
    const TYPE_AT: usize = 0x20;
    const VTABLES: [usize; HOPS] = [0x40, 0x80, 0xC0];
    /// Each made-up function's size in words.
    const SIZE: usize = 24;
    const NOP: u32 = 0xD503_201F;
    const RET: u32 = 0xD65F_03C0;

    /// `adrp x0, _; add x0, x0, _` of what is at `at` in the data, the page after the code.
    fn load(at: usize) -> [u32; 2] {
        [0xB000_0000, 0x9100_0000 | (at as u32) << 10]
    }

    /// `bl` (or `b`) from word `from` to function `to`.
    fn branch(opcode: u32, from: usize, to: usize) -> u32 {
        let by = (to * SIZE) as i32 - from as i32;
        opcode | by.cast_unsigned() & 0x03FF_FFFF
    }

    /// `movz` and three `movk` that build `value` in `x<reg>`.
    fn constant(reg: u32, value: &[u8]) -> Vec<u32> {
        (0u32..)
            .zip(value.chunks(2))
            .map(|(n, half)| {
                let opcode = if n == 0 { 0xD280_0000 } else { 0xF280_0000 };
                let half = u32::from(u16::from_le_bytes([half[0], half[1]]));
                opcode | n << 21 | half << 5 | reg
            })
            .collect()
    }

    /// The search over a made-up chain whose last functions allocate boxes of `boxes` bytes and
    /// whose workspace closure compares with `compared`.
    fn search(boxes: &[u32], compared: &[u8; 16]) -> Found<ProfilePopout> {
        const BL: u32 = 0x9400_0000;
        const B: u32 = 0x1400_0000;
        let at = |func: usize, word: usize| func * SIZE + word;
        // 0 builds the popout, 1 puts it on the workspace, 2 is a `type_id` helper.
        let mut functions = vec![load(ID).to_vec(), vec![branch(BL, at(1, 0), 0)], vec![NOP]];
        // 3, the workspace closure: ldp x8, x9, [sp]; the constants; two `eor`s.
        let mut closure = vec![branch(BL, at(3, 0), 2), 0xA940_27E8];
        closure.extend(constant(10, &compared[..8]));
        closure.extend(constant(11, &compared[8..]));
        closure.extend([0xCA0A_0108, 0xCA0B_0129]);
        closure.push(branch(BL, at(3, closure.len()), 1));
        functions.push(closure);
        // 4, the lone branch the first vtable names, then the boxed closures.
        functions.push(vec![branch(B, at(4, 0), 3)]);
        functions.push(load(VTABLES[0]).to_vec());
        functions.push(load(VTABLES[1]).to_vec());
        for size in boxes {
            // mov w1, size
            let mut opener = vec![0x5280_0001 | size << 5];
            opener.extend(load(VTABLES[2]));
            functions.push(opener);
        }
        let starts: Vec<usize> = (0..functions.len()).map(|n| n * SIZE).collect();
        let mut words = Vec::new();
        for mut function in functions {
            function.resize(SIZE - 1, NOP);
            function.push(RET);
            words.extend(function);
        }

        let mut data = vec![0u8; 0x200];
        let mut put = |at: usize, bytes: &[u8]| data[at..at + bytes.len()].copy_from_slice(bytes);
        put(ID, &(DATA + 0x180).to_le_bytes());
        put(ID + 8, &ID_PREFIX.len().to_le_bytes());
        put(0x180, ID_PREFIX);
        put(TYPE_AT, &TYPE);
        for ((vtable, slot), func) in VTABLES.into_iter().zip(CALL_SLOTS).zip([4, 5, 6]) {
            put(vtable + slot, &(BASE + at(func, 0) * 4).to_le_bytes());
        }
        let mut image = arm64_image(&words, &starts);
        assert!(image.segments[0].bytes.len() <= DATA - BASE);
        image.segments.push(Segment {
            addr: DATA,
            bytes: data.into(),
            executable: false,
            writable: false,
        });
        profile_popout(&Index::new(&image, Isa::Aarch64))
    }

    #[test]
    fn the_arm64_opener_is_three_boxed_closures_from_the_workspace() {
        let found = search(&[0x68], &TYPE).unwrap();
        assert_eq!(
            found,
            ProfilePopout {
                open: BASE + 7 * SIZE * 4,
                workspace_type: DATA + TYPE_AT,
            }
        );
        // The form anchored to an element's bounds has a larger box, and is passed over.
        assert_eq!(
            search(&[0x70, 0x68], &TYPE).unwrap().open,
            found.open + SIZE * 4
        );
    }

    #[test]
    fn another_box_type_or_a_second_opener_is_no_match_on_arm64() {
        assert!(search(&[0x70], &TYPE).is_err());
        assert!(search(&[0xA0], &TYPE).is_err());
        assert!(search(&[0x68, 0x68], &TYPE).is_err());
        assert!(search(&[0x68], b"0123456789abcdeX").is_err());
    }
}

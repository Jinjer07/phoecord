//! Where the message box's draft is on macOS arm64, for CharacterCounter: the editor `Entity` in
//! the chat pane (`composer_input::message_box`), the `TypeId` such an `Entity` carries and the
//! text in the editor's state.
//!
//! The last two are read off the editor's `InputHandler::selected_text_range`
//! ([`super::text_selection`]). Its closure first compares the state's type with a constant, two
//! 64-bit halves put in registers, and then turns both ends of the selection into UTF-16 with a
//! helper that opens on the text:
//!
//! ```text
//! mov x9, x0 ; ldrb w10, [x0, #..] ; ldr x0, [x0, #TEXT] ; ldr x1, [x9, #TEXT + 8]
//! ```
//!
//! `TEXT` is `0x38` on 2.0.102170 and `0x58` on 2.0.102275, so it is never a constant of ours.

use crate::{
    Found,
    arm64::{Insn, decode},
    image::{Format, Image},
    index::Index,
    locate::{gpui::composer_input, text_selection},
};

/// How many instructions before the closure's first read its type check is looked for in, and how
/// many of the helper's first ones read the text.
const CHECK: usize = 24;
const HEAD: usize = 12;

/// The draft's place, as offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ComposerDraft {
    /// The editor's `Entity<RichTextState>` in the chat pane, which the button row's render and
    /// the message box's both take first.
    pub editor: usize,
    /// In the editor's state: the text's pointer, its length in the word after it.
    pub text: usize,
    /// The halves of `TypeId::of::<RichTextState>()`, in no order.
    pub type_id: [u64; 2],
}

/// Locates [`ComposerDraft`].
pub fn composer_draft(ix: &Index<'_>) -> Found<ComposerDraft> {
    if ix.image.format != Format::MachO {
        return Err("read on macOS arm64 only".to_owned());
    }
    let (text, type_id) = state(ix.image)?;
    let editor = composer_input::message_box(ix)?.editor;
    Ok(ComposerDraft {
        editor,
        text,
        type_id,
    })
}

fn insn(image: &Image<'_>, at: usize) -> Option<Insn> {
    let word = image.read(at, 4)?.try_into().ok()?;
    Some(decode(u32::from_le_bytes(word), at))
}

/// The text's offset and the type's halves, the one answer of every selection read.
fn state(image: &Image<'_>) -> Found<(usize, [u64; 2])> {
    let mut found = text_selection::arm64_reads(image)
        .iter()
        .filter_map(|read| Some((text(image, read.helper)?, type_id(image, read.at)?)))
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [one] => Ok(one),
        _ => Err(format!(
            "the editor's text matched {} places: {found:x?}",
            found.len()
        )),
    }
}

/// The two neighbouring words the helper at `helper` loads from its state first.
fn text(image: &Image<'_>, helper: usize) -> Option<usize> {
    // The registers that hold the state.
    let mut state = 1_u32;
    let mut words = Vec::new();
    for n in 0..HEAD {
        match insn(image, helper + 4 * n)? {
            Insn::MovReg { rd, rm, wide: true } => {
                let held = state & (1 << rm) != 0;
                state = state & !(1 << rd) | u32::from(held) << rd;
            }
            Insn::Load {
                rt,
                rn,
                offset,
                size,
            } => {
                if size == 8 && state & (1 << rn) != 0 {
                    words.push(offset);
                }
                state &= !(1 << rt);
            }
            Insn::Bl { .. } | Insn::B { .. } => break,
            _ => {}
        }
    }
    match words[..] {
        [text, len] if len == text + 8 => Some(text),
        _ => None,
    }
}

/// The two 64-bit constants put in registers right before `at`.
fn type_id(image: &Image<'_>, at: usize) -> Option<[u64; 2]> {
    let mut halves = Vec::new();
    // The register being filled, its value and which 16-bit parts it has.
    let mut open: Option<(u8, u64, u8)> = None;
    for at in (at.checked_sub(4 * CHECK)?..at).step_by(4) {
        match (insn(image, at)?, open) {
            (
                Insn::MovZ {
                    rd,
                    imm,
                    wide: true,
                },
                _,
            ) if imm <= 0xFFFF => open = Some((rd, imm, 1)),
            (
                Insn::MovK {
                    rd,
                    imm,
                    shift,
                    wide: true,
                },
                Some((reg, value, parts)),
            ) if reg == rd => {
                let value = value | u64::from(imm) << shift;
                let parts = parts | 1 << (shift / 16);
                open = Some((rd, value, parts));
                if parts == 0b1111 {
                    halves.push(value);
                    open = None;
                }
            }
            _ => open = None,
        }
    }
    <[u64; 2]>::try_from(halves).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image::arm64_image;

    const HALVES: [u64; 2] = [0x8BF3_2E88_3A31_2C59, 0x9936_6005_F835_D561];

    /// `mov x10, #value`, in four parts.
    fn put(value: u64) -> [u32; 4] {
        std::array::from_fn(|part| {
            let imm = (value >> (16 * part)) as u32 & 0xFFFF;
            let op = if part == 0 { 0xD280_0000 } else { 0xF280_0000 };
            op | (part as u32) << 21 | imm << 5 | 10
        })
    }

    /// The closure and its helper as 2.0.102275 has them, the helper reading the text at `text`
    /// and its length at `len`.
    fn image(text: u32, len: u32) -> Image<'static> {
        const NOP: u32 = 0xD503_201F;
        let mut words = vec![NOP; 16];
        words.push(0xA940_27E8); // ldp x8, x9, [sp]
        words.extend(put(HALVES[0]));
        words.push(0xCA0A_0129); // eor x9, x9, x10
        words.extend(put(HALVES[1]));
        words.push(0xCA0A_0108); // eor x8, x8, x10
        words.extend([NOP; 3]);
        let read = words.len();
        let helper = read + 10;
        words.extend([
            0xF940_0281 | (0x1F0 / 8) << 10,          // ldr x1, [x20, #0x1f0]
            0xAA14_03E0,                              // mov x0, x20
            0x9400_0000 | (helper - read - 2) as u32, // bl helper
            0xAA00_03F5,                              // mov x21, x0
            0xF940_0281 | (0x1F8 / 8) << 10,          // ldr x1, [x20, #0x1f8]
            0xAA14_03E0,                              // mov x0, x20
            0x9400_0000 | (helper - read - 6) as u32, // bl helper
            0xAA00_03F6,                              // mov x22, x0
            0x3940_0297 | 0x60A << 10,                // ldrb w23, [x20, #0x60a]
            0xD65F_03C0,                              // ret
        ]);
        words.extend([
            0xAA01_03E8,                    // mov x8, x1
            0xAA00_03E9,                    // mov x9, x0
            0x3940_000A | 0x604 << 10,      // ldrb w10, [x0, #0x604]
            0xF940_0000 | (text / 8) << 10, // ldr x0, [x0, #text]
            0xF940_0121 | (len / 8) << 10,  // ldr x1, [x9, #len]
            0xF940_0002,                    // ldr x2, [x0]: the text itself
            0xD65F_03C0,                    // ret
        ]);
        words.extend([NOP; 8]);
        arm64_image(&words, &[0, helper])
    }

    #[test]
    fn the_text_and_the_type_are_read_off_the_selection() {
        assert_eq!(state(&image(0x58, 0x60)), Ok((0x58, HALVES)));
        assert_eq!(state(&image(0x38, 0x40)), Ok((0x38, HALVES)));
    }

    #[test]
    fn a_helper_that_reads_no_text_is_refused() {
        let err = state(&image(0x58, 0x70)).unwrap_err();
        assert!(err.contains("matched 0 places"), "{err}");
    }
}

//! The check the Up arrow (`chat::EditLastMessage`) asks of each message, on macOS arm64.
//!
//! The store walks the messages of the open channel from the newest, 16-byte items of a message and
//! a flag, and takes the first one that this check calls yours and editable; `s/old/new` asks the
//! same check. Read on Stable 2.0.102170 and Canary 2.0.102275 from the action down to the walk:
//! the listener that compares the action's type id, the chat pane's function, the store's walk.
//!
//! The Windows locator (`table::misc`, `last_editable_pick`) looks for an older build's small
//! predicate of the walk. Here the walk has it inlined, and the one function of that shape finds a
//! message you just sent by its nonce, oldest first, so it is not used.

use std::collections::BTreeSet;

use crate::{
    Found,
    arm64::Insn,
    index::{Func, Index, Isa, Native, Op, Step},
    only,
};

/// The sizes the check may have.
const SIZE: std::ops::Range<usize> = 0x60..0x200;

/// `check(message, user) -> bool`: whether `user` may edit the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EditLast {
    pub check: usize,
    /// Where the message it is given has its id.
    pub id: usize,
}

/// `check` as an address.
pub fn edit_last(ix: &Index<'_>) -> Found<EditLast> {
    if ix.isa != Isa::Aarch64 {
        return Err("the check of the Up arrow is read on arm64 only".into());
    }
    // It starts with the message's flags, a word far into it.
    let checks = ix.heads(1, |head| {
        head.iter().any(|step| {
            matches!(
                step.op,
                Op::Load {
                    base: 0,
                    offset: 0x100..,
                    size: 8,
                    ..
                }
            )
        })
    });
    let found = checks
        .iter()
        .filter(|func| SIZE.contains(&func.size()))
        .flat_map(|func| walked(func).into_iter().map(|id| (func.start, id)))
        .collect();
    let (check, id) = only(found, "walk that asks for the last editable message")?;
    Ok(EditLast { check, id })
}

/// The id's offsets in the walks that ask `check`.
fn walked(check: &Func<'_>) -> Vec<usize> {
    let callers = check.callers();
    callers
        .iter()
        .filter_map(|walk| message_id(&walk.steps(), check.start))
        .collect()
}

/// In a walk that steps back by one item, asks `check` about the message in it and then compares the
/// item's flag with 1 and 2: where that message has its id, counted from what `check` is given.
fn message_id(steps: &[Step], check: usize) -> Option<usize> {
    const NEAR: usize = 4;
    steps.iter().enumerate().find_map(|(n, step)| {
        let Native::Arm64(Insn::Writeback {
            rt: message,
            imm: -0x10,
            load: true,
            ..
        }) = step.native
        else {
            return None;
        };
        let after = &steps[n + 1..];
        let asked = after
            .iter()
            .take(NEAR)
            .position(|step| step.op == Op::Call(check))?;
        let given = after[..asked].iter().find_map(|step| match step.op {
            Op::Offset {
                reg: 0,
                base,
                offset,
            } if base == message => Some(offset),
            _ => None,
        })?;
        let after = &after[asked + 1..];
        let flag = after.iter().find_map(|step| match step.op {
            Op::Load {
                reg,
                offset: -8,
                size: 1,
                ..
            } => Some(reg),
            _ => None,
        })?;
        let compared = |with| {
            after.iter().any(
                |step| matches!(step.op, Op::Cmp { reg, value } if reg == flag && value == with),
            )
        };
        if !compared(1) || !compared(2) {
            return None;
        }
        let words = after
            .iter()
            .filter_map(|step| match step.op {
                Op::Load {
                    base,
                    offset,
                    size: 8,
                    ..
                } if base == message => Some(offset),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        match words.into_iter().collect::<Vec<_>>()[..] {
            [id] => usize::try_from(id.checked_sub(given)?).ok(),
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::{
        image::{Format, FunctionStarts, Segment},
        index::test_image::{BASE, image},
    };

    /// The walk's loop as both builds write it, then padding up to the check.
    const WALK: [u32; 13] = [
        0xF85F_0F19, // ldr x25, [x24, #-0x10]!
        0x9100_4320, // add x0, x25, #0x10
        0xAA13_03E1, // mov x1, x19
        0x9400_000D, // bl check
        0x3600_0100, // tbz w0, #0, the ret
        0x385F_838A, // ldurb w10, [x28, #-0x8]
        0x7100_055F, // cmp w10, #0x1
        0x7100_095F, // cmp w10, #0x2
        0x3948_832A, // ldrb w10, [x25, #0x220]
        0xF940_FF28, // ldr x8, [x25, #0x1f8]
        0xF940_FF29, // ldr x9, [x25, #0x1f8]
        0xD503_201F, // nop
        0xD65F_03C0, // ret
    ];

    fn read(walk: &[u32]) -> Found<EditLast> {
        let mut words = walk.to_vec();
        words.resize(16, 0xD503_201F);
        words.push(0xF941_080A); // ldr x10, [x0, #0x210]
        words.resize(16 + 0x1f, 0xD503_201F);
        words.push(0xD65F_03C0);
        let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut img = image(Format::MachO, bytes);
        img.segments.push(Segment {
            addr: BASE + 0x400,
            bytes: Cow::Borrowed(&[1, 0x40, 0x80, 1]),
            executable: false,
            writable: false,
        });
        img.function_starts = Some(FunctionStarts::new(BASE + 0x400, 4, BASE - 1));
        edit_last(&Index::new(&img, Isa::Aarch64))
    }

    #[test]
    fn the_check_and_the_id_are_read_from_the_walk() {
        assert_eq!(
            read(&WALK),
            Ok(EditLast {
                check: BASE + 0x40,
                id: 0x1e8,
            })
        );
    }

    #[test]
    fn another_walk_is_refused() {
        for (at, word) in [
            (0, 0xF841_0F19),  // ldr x25, [x24, #0x10]!: oldest first
            (7, 0xD503_201F),  // the flag is not compared with 2
            (10, 0xF941_0329), // ldr x9, [x25, #0x200]: which word is the id?
        ] {
            let mut walk = WALK;
            walk[at] = word;
            assert!(read(&walk).is_err(), "{at}");
        }
    }
}

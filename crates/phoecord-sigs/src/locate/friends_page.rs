//! The Friends page's list: where its rows are gathered, how a row says who it is, and the text of
//! the page's tabs.
//!
//! `nav\friends.rs` draws the list (search field, headings, rows) in one function, the only one
//! that loads the `friends-search-results` id. It keeps what it last drew beside a key (the typed
//! text, two flags, the tab) and gathers the rows again when the key differs: the people of the tab
//! in the order of their names, those the typed text leaves out dropped, in one `Vec`. Headings
//! with their counts, the anniversaries above the friends and the virtual list are all built from
//! that `Vec` afterwards, so an order given to it as it returns is what is drawn, clicked and
//! stepped through.
//!
//! What a row holds is read from the code that uses it:
//! - the function that picks the friends for the anniversaries compares the relationship's byte
//!   with 1 (a friend) and reads the user's id;
//! - the gathering copies the status and the relationship from the list's item, one byte after the
//!   other ([`copies_bytes_side_by_side`]).
//!
//! The tabs' texts come from one function that branches on the tab's number, through a jump table
//! or, on arm64, by comparing ([`compared_case`]); which number is which tab is read from the keys
//! its cases load.
//!
//! Windows and Linux x86-64, and macOS arm64, whose loads and compares are read as one
//! ([`crate::locate::fold_compares`]).

use crate::{
    Found,
    arm64::Insn,
    index::{Func, Index, Isa, Native, Op, Step, Value},
    one, only,
};

/// The id of the line that says how many people the search found, which only the list draws.
const RESULTS: &[u8] = b"friends-search-results";
/// The key of the All tab's text, which only the tabs' texts load.
const ALL: &[u8] = b"ALL_TAB_LABEL";
/// A friend's relationship type.
const FRIEND: u64 = 1;
/// The largest function that gathers the rows or one row of them.
const GATHER: usize = 0x800;
/// The largest function the list hands its key and rows to.
const CACHE: usize = 0x2000;
/// The largest function that gives a tab its text, and the most tabs it may have.
const LABEL: usize = 0x600;
const TABS: usize = 16;

/// The list and its rows; `list`, `gather` and the label's `text` are addresses.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FriendsPage {
    /// `list(out, page, window, cx) -> out` draws the list.
    pub list: usize,
    /// `gather(out, rows) -> out` writes the `Vec` of rows (capacity, pointer, length) into `out`.
    pub gather: usize,
    /// A `bool` of the key beside what the page last drew. Turned over, it makes the page gather
    /// its rows again; nothing else reads it.
    pub key: usize,
    /// Where the page keeps that key's first word, all ones while it has none.
    pub kept: usize,
    pub row_size: usize,
    /// The row's user id, status byte and relationship byte.
    pub user: usize,
    pub status: usize,
    pub relationship: usize,
    /// The tabs' texts; a miss leaves the order alone.
    pub label: Found<TabLabel>,
}

/// `text(out, tab) -> out` writes a tab's text, a `SharedString`, into `out`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TabLabel {
    pub text: usize,
    pub online: u8,
    pub all: u8,
    pub pending: u8,
    pub blocked: u8,
}

pub fn friends_page(ix: &Index<'_>) -> Found<FriendsPage> {
    let list = loader(ix, RESULTS, usize::MAX)?;
    super::floats::no_floats(ix, list.start)?;
    let steps = crate::locate::fold_compares(list.steps());
    let mut keys = cache_key(&steps);
    if keys.is_empty() && ix.isa == Isa::Aarch64 {
        keys = offset_cache_key(&steps);
    }
    let mut callees = list.calls();
    let (kept, key) = match only(keys, "friends page cache key") {
        Ok(found) => found,
        Err(why) => {
            let (helper, found) = cache_helper(ix, &list).ok_or(why)?;
            callees.extend(helper.calls());
            found
        }
    };
    callees.sort_unstable();
    callees.dedup();
    let callees = callees
        .into_iter()
        .filter_map(|at| ix.func(at).ok())
        .collect::<Vec<_>>();
    let ids_in = |funcs: &[Func<'_>]| {
        funcs
            .iter()
            .flat_map(|func| friend_ids(&crate::locate::fold_compares(func.steps())))
            .collect::<Vec<_>>()
    };
    // macOS Canary 2.0.102299 picks the friends and gathers the rows one call further down, or
    // in the list itself.
    let deeper = || {
        let mut deeper = callees
            .iter()
            .flat_map(|func| func.calls())
            .collect::<Vec<_>>();
        deeper.sort_unstable();
        deeper.dedup();
        let mut funcs = vec![list];
        funcs.extend(deeper.into_iter().filter_map(|at| ix.func(at).ok()));
        funcs
    };
    let mut rows = ids_in(&callees);
    if rows.is_empty() && ix.isa == Isa::Aarch64 {
        rows = ids_in(&deeper());
    }
    let (row_size, user, relationship) = only(rows, "friends page row")?;
    let gathers_in = |funcs: &[Func<'_>]| {
        funcs
            .iter()
            .filter(|func| func.size() <= GATHER)
            .filter(|func| gathers(ix, func, row_size))
            .map(|func| func.start)
            .collect::<Vec<_>>()
    };
    let mut gathers = gathers_in(&callees);
    if gathers.is_empty() && ix.isa == Isa::Aarch64 {
        gathers = gathers_in(&deeper());
        gathers.sort_unstable();
        gathers.dedup();
    }
    let gather = one("friends page rows", &gathers)?;
    super::floats::no_floats(ix, gather)?;
    let field = |offset: isize| usize::try_from(offset).map_err(|e| e.to_string());
    let relationship = field(relationship)?;
    let status = relationship
        .checked_sub(1)
        .ok_or("a friends page row starts with its relationship")?;
    let user = field(user)?;
    if !user.is_multiple_of(8) || user + 8 > status || relationship >= row_size {
        return Err("friends page row fields overlap".into());
    }
    Ok(FriendsPage {
        list: list.start,
        gather,
        key: field(key)?,
        kept: field(kept)?,
        row_size,
        user,
        status,
        relationship,
        label: tab_label(ix),
    })
}

/// The function the list hands its page to first, which compares the page's key and gathers the
/// rows when it differs (Canary 2.0.102299 on), with the key's place in the page.
fn cache_helper<'ix>(ix: &'ix Index<'ix>, list: &Func<'ix>) -> Option<(Func<'ix>, (isize, isize))> {
    let page = ix.isa.arg(1)?;
    let first = ix.isa.arg(0)?;
    let steps = crate::locate::seeded_steps(ix, list.steps(), &[(page, 0)]);
    let regs = crate::locate::regs_of(ix, &steps);
    // Handed the page itself, or (where the list keeps the page in its frame, Linux) a function
    // only the list calls.
    let mut helpers = steps
        .iter()
        .enumerate()
        .filter_map(|(n, step)| match step.op {
            Op::Call(callee) => {
                let handed = crate::locate::arg_offset(regs[n][usize::from(first)]) == Some(0);
                let only_list = || {
                    ix.func(callee).is_ok_and(|func| {
                        let callers = func.flat_callers();
                        !callers.iter().any(|caller| caller.start != list.start)
                    })
                };
                (handed || only_list()).then_some(callee)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    helpers.sort_unstable();
    helpers.dedup();
    let found = helpers
        .into_iter()
        .filter_map(|at| ix.func(at).ok())
        .filter(|func| func.size() <= CACHE)
        .filter_map(|func| {
            let steps = crate::locate::fold_compares(func.steps());
            let key = only(cache_key(&steps), "friends page cache key").ok()?;
            // The key is the page's own: the first argument the helper is handed.
            let seeded = crate::locate::seeded_steps(ix, steps, &[(first, 0)]);
            let regs = crate::locate::regs_of(ix, &seeded);
            let own = seeded.iter().enumerate().any(|(n, step)| match step.op {
                Op::CmpMem {
                    base,
                    offset,
                    size: 8,
                    value: u64::MAX,
                } => {
                    offset == key.0
                        && crate::locate::arg_offset(regs[n][usize::from(base)]) == Some(0)
                }
                _ => false,
            });
            own.then_some((func, key))
        })
        .collect::<Vec<_>>();
    match <[_; 1]>::try_from(found) {
        Ok([one]) => Some(one),
        Err(_) => None,
    }
}

/// The one function of at most `size` bytes that loads the text `needle`.
fn loader<'ix>(ix: &'ix Index<'ix>, needle: &[u8], size: usize) -> Found<Func<'ix>> {
    let sites = ix
        .text(needle)
        .into_iter()
        .flat_map(|at| ix.loads_of(at..at + 1))
        .map(|(site, _)| site)
        .collect::<Vec<_>>();
    ix.funcs(sites)
        .filter(|func| func.size() <= size)
        .one(&String::from_utf8_lossy(needle))
}

/// Where the page's key starts and the key's first `bool`: a word of the page is
/// compared with all ones (no key), then the first byte after it is read to be compared.
fn cache_key(steps: &[Step]) -> Vec<(isize, isize)> {
    /// How far past the comparison the byte is read, and how long the key is.
    const NEXT: usize = 6;
    const KEY: isize = 0x40;
    steps
        .iter()
        .enumerate()
        .filter_map(|(n, step)| {
            let Op::CmpMem {
                base: page,
                offset: kept,
                size: 8,
                value: u64::MAX,
            } = step.op
            else {
                return None;
            };
            steps[n + 1..]
                .iter()
                .take(NEXT)
                .find_map(|step| match step.op {
                    Op::Load {
                        base,
                        offset,
                        size: 1,
                        ..
                    } if base == page && (kept + 8..kept + KEY).contains(&offset) => {
                        Some((kept, offset))
                    }
                    _ => None,
                })
        })
        .collect()
}

/// [`cache_key`] where the word is read through its address, `add a, page, #kept; ..; ldr w, [a];
/// cmn w, #1` (macOS Canary 2.0.102299).
fn offset_cache_key(steps: &[Step]) -> Vec<(isize, isize)> {
    /// How far before the comparison the address is made.
    const BEFORE: usize = 12;
    const NEXT: usize = 6;
    const KEY: isize = 0x40;
    steps
        .iter()
        .enumerate()
        .filter_map(|(n, step)| {
            let Op::CmpMem {
                base: at,
                offset: 0,
                size: 8,
                value: u64::MAX,
            } = step.op
            else {
                return None;
            };
            let (page, kept) = steps[n.saturating_sub(BEFORE)..n]
                .iter()
                .rev()
                // The load the comparison folds stays in front of it.
                .filter(|step| {
                    !matches!(step.op, Op::Load { reg, base, offset: 0, size: 8 }
                        if reg == at && base == at)
                })
                .find(|step| step.writes & (1 << at) != 0)
                .and_then(|step| match step.op {
                    Op::Offset { reg, base, offset } if reg == at && base != at => {
                        Some((base, offset))
                    }
                    _ => None,
                })?;
            steps[n + 1..]
                .iter()
                .take(NEXT)
                .find_map(|step| match step.op {
                    Op::Load {
                        base,
                        offset,
                        size: 1,
                        ..
                    } if base == page && (kept + 8..kept + KEY).contains(&offset) => {
                        Some((kept, offset))
                    }
                    _ => None,
                })
        })
        .collect()
}

/// The row's size and the places of its user id and relationship, in a function that walks rows,
/// takes the friends (relationship 1, first word 0) and reads their ids.
fn friend_ids(steps: &[Step]) -> Vec<(usize, isize, isize)> {
    const NEAR: usize = 8;
    steps
        .iter()
        .enumerate()
        .filter_map(|(n, step)| {
            let Op::CmpMem {
                base: row,
                offset: relationship,
                size: 1,
                value: FRIEND,
            } = step.op
            else {
                return None;
            };
            let near = &steps[n + 1..steps.len().min(n + 1 + NEAR)];
            near.iter().find(|step| {
                matches!(step.op, Op::CmpMem { base, offset: 0, size: 8, value: 0 } if base == row)
            })?;
            let size = steps.iter().find_map(|step| match step.op {
                Op::Offset { reg, base, offset } if reg == row && base == row => {
                    usize::try_from(offset).ok()
                }
                _ => None,
            })?;
            let user = steps[n + 1..].iter().find_map(|step| match step.op {
                Op::Load {
                    base,
                    offset,
                    size: 8,
                    ..
                } if base == row && offset > 0 => Some(offset),
                _ => None,
            })?;
            Some((size, user, relationship))
        })
        .collect()
}

/// Whether `func` gathers rows of `row_size` bytes: it can write an empty `Vec` (a dangling pointer
/// of the rows' alignment, 8), and it, or the step it calls for the next row, copies the item's status and relationship side by
/// side.
fn gathers(ix: &Index<'_>, func: &Func<'_>, row_size: usize) -> bool {
    let own = func.steps();
    has_constant(&own, row_size as u64)
        && writes_empty_vec(&own)
        && std::iter::once(own)
            .chain(
                func.calls()
                    .into_iter()
                    .filter_map(|at| ix.func(at).ok())
                    .filter(|next| next.size() <= GATHER)
                    .map(|next| next.steps()),
            )
            .any(|steps| copies_bytes_side_by_side(&steps))
}

/// Whether `steps` write the pointer of an empty `Vec` of 8-aligned items into its second word.
/// arm64 stores it as one pair with the capacity, which is read as two stores.
fn writes_empty_vec(steps: &[Step]) -> bool {
    let single = steps
        .iter()
        .flat_map(|step| match step.op {
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size,
            } => {
                let store = |value, offset, writes| Step {
                    op: Op::Store {
                        value: Value::Reg(value),
                        base,
                        offset,
                        size,
                    },
                    writes,
                    ..*step
                };
                let second = store(second, offset + isize::from(size), step.writes);
                [Some(store(first, offset, 0)), Some(second)]
            }
            _ => [Some(*step), None],
        })
        .flatten()
        .collect::<Vec<_>>();
    crate::locate::imm_stores(&single)
        .iter()
        .any(|&(value, size, _, offset)| value == 8 && size == 8 && offset == 8)
}

fn has_constant(steps: &[Step], value: u64) -> bool {
    steps.iter().any(|step| match step.op {
        Op::Imm { value: v, .. }
        | Op::Store {
            value: Value::Imm(v),
            ..
        } => v == value,
        Op::Offset { offset, .. } => offset.unsigned_abs() as u64 == value,
        _ => false,
    })
}

/// Whether `steps` read two bytes that lie side by side through one register.
fn copies_bytes_side_by_side(steps: &[Step]) -> bool {
    let bytes = steps
        .iter()
        .filter_map(|step| match step.op {
            Op::Load {
                base,
                offset,
                size: 1,
                ..
            } => Some((base, offset)),
            _ => None,
        })
        .collect::<Vec<_>>();
    bytes
        .iter()
        .any(|&(base, offset)| bytes.contains(&(base, offset + 1)))
}

/// The tabs' texts and the numbers of the tabs that get a count.
fn tab_label(ix: &Index<'_>) -> Found<TabLabel> {
    let text = loader(ix, ALL, LABEL)?;
    let steps = text.steps();
    let cases = if ix.isa == Isa::Aarch64 {
        (0..TABS)
            .map_while(|tab| compared_case(&steps, tab))
            .collect::<Vec<_>>()
    } else {
        let table = only(tables(&steps), "friends tabs jump table")?;
        (0..TABS)
            .map_while(|n| {
                let to = ix.image.read_u32(table + 4 * n)? as i32;
                let case = table.checked_add_signed(to as isize)?;
                (text.start..text.end).contains(&case).then_some(case)
            })
            .collect()
    };
    let tab = |key: &[u8]| {
        let keys = ix.text(key);
        let numbers = cases
            .iter()
            .enumerate()
            .filter(|&(_, &case)| loads_one_of(&steps, case, &keys))
            .filter_map(|(n, _)| u8::try_from(n).ok())
            .collect::<Vec<_>>();
        one(&String::from_utf8_lossy(key), &numbers)
    };
    Ok(TabLabel {
        text: text.start,
        online: tab(b"STATUS_ONLINE")?,
        all: tab(ALL)?,
        pending: tab(b"PENDING")?,
        blocked: tab(b"BLOCKED")?,
    })
}

/// Where arm64 code that compares the tab's number with one constant after another goes for `tab`:
/// the first instruction there that is no compare of it and no branch. `None` when a branch asks
/// something else.
fn compared_case(steps: &[Step], tab: usize) -> Option<usize> {
    const MOST: usize = 4 * TABS;
    let (mut n, number) = steps
        .iter()
        .enumerate()
        .find_map(|(n, step)| match step.native {
            Native::Arm64(Insn::CmpImm { rn: reg, .. } | Insn::Cbz { rt: reg, .. }) => {
                Some((n, reg))
            }
            _ => None,
        })?;
    let mut with = None;
    for _ in 0..MOST {
        let step = steps.get(n)?;
        let Native::Arm64(insn) = step.native else {
            return None;
        };
        let to = match insn {
            Insn::CmpImm { rn, imm, .. } if rn == number => {
                with = Some(imm);
                None
            }
            Insn::BCond { cond, target } => {
                let with = with?;
                let holds = match cond {
                    0 => tab == with,
                    1 => tab != with,
                    2 | 10 => tab >= with,
                    3 | 11 => tab < with,
                    8 | 12 => tab > with,
                    9 | 13 => tab <= with,
                    _ => return None,
                };
                holds.then_some(target)
            }
            Insn::Cbz {
                rt,
                nonzero,
                target,
            } if rt == number => ((tab != 0) == nonzero).then_some(target),
            Insn::B { target } => Some(target),
            _ => return Some(step.at),
        };
        n = match to {
            Some(to) => steps.binary_search_by_key(&to, |step| step.at).ok()?,
            None => n + 1,
        };
    }
    None
}

/// The tables of 4-byte offsets `steps` jump through: an address, then a load from it by index.
fn tables(steps: &[Step]) -> Vec<usize> {
    const NEAR: usize = 4;
    steps
        .iter()
        .enumerate()
        .filter_map(|(n, step)| {
            let Op::Addr { reg, target } = step.op else {
                return None;
            };
            steps[n + 1..]
                .iter()
                .take(NEAR)
                .any(|step| {
                    matches!(step.op, Op::LoadIndexed { base, scale: 4, size: 4, .. } if base == reg)
                })
                .then_some(target)
        })
        .collect()
}

/// Whether the case at `case`, up to the jump that ends it, loads one of `keys`.
fn loads_one_of(steps: &[Step], case: usize, keys: &[usize]) -> bool {
    let from = steps.partition_point(|step| step.at < case);
    steps[from..]
        .iter()
        .take_while(|step| !matches!(step.op, Op::Jump(_) | Op::Ret))
        .any(|step| matches!(step.op, Op::Addr { target, .. } if keys.contains(&target)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{Native, Reg};

    const ROW: Reg = 1;
    const PAGE: Reg = 2;
    const OTHER: Reg = 3;

    const fn step(at: usize, op: Op) -> Step {
        Step {
            at,
            len: 1,
            op,
            writeback: None,
            writes: 0,
            native: Native::X86(iced_x86::Mnemonic::Nop),
        }
    }

    const fn load(base: Reg, offset: isize, size: u8) -> Op {
        Op::Load {
            reg: OTHER,
            base,
            offset,
            size,
        }
    }

    const fn cmp(base: Reg, offset: isize, size: u8, value: u64) -> Op {
        Op::CmpMem {
            base,
            offset,
            size,
            value,
        }
    }

    fn steps(ops: &[Op]) -> Vec<Step> {
        ops.iter().zip(1..).map(|(&op, at)| step(at, op)).collect()
    }

    #[test]
    fn the_key_is_the_first_byte_read_after_an_empty_one_was_ruled_out() {
        let code = [
            cmp(PAGE, 0x450, 8, u64::MAX),
            Op::Branch(0x100),
            load(ROW, 0x460, 1),
            load(PAGE, 0x480, 1),
            load(PAGE, 0x481, 1),
        ];
        assert_eq!(cache_key(&steps(&code)), [(0x450, 0x480)]);
        // Another word than all ones, and a byte that is not of the key.
        let other = [cmp(PAGE, 0x450, 8, 0), load(PAGE, 0x480, 1)];
        assert!(cache_key(&steps(&other)).is_empty());
        let far = [cmp(PAGE, 0x450, 8, u64::MAX), load(PAGE, 0x7b0, 1)];
        assert!(cache_key(&steps(&far)).is_empty());
    }

    #[test]
    fn a_friends_row_gives_its_size_and_fields() {
        let next = Op::Offset {
            reg: ROW,
            base: ROW,
            offset: 0x70,
        };
        let code = [
            next,
            cmp(ROW, 0x6a, 1, FRIEND),
            Op::Branch(1),
            cmp(ROW, 0, 8, 0),
            Op::Branch(1),
            load(ROW, 0x60, 8),
        ];
        assert_eq!(friend_ids(&steps(&code)), [(0x70, 0x60, 0x6a)]);
        // Without the step to the next row it is no list.
        assert!(friend_ids(&steps(&code[1..])).is_empty());
        // Without the first word it may be any list with a byte of 1.
        assert!(friend_ids(&steps(&[next, code[1], code[5]])).is_empty());
    }

    #[test]
    fn two_bytes_of_one_item_lie_side_by_side() {
        let side = [load(ROW, 0x48, 1), load(ROW, 0x49, 1)];
        assert!(copies_bytes_side_by_side(&steps(&side)));
        let apart = [load(ROW, 0x48, 1), load(PAGE, 0x49, 1), load(ROW, 0x4a, 1)];
        assert!(!copies_bytes_side_by_side(&steps(&apart)));
    }

    #[test]
    fn an_empty_vec_points_at_its_alignment() {
        let store = |value, offset| Op::Store {
            value,
            base: OTHER,
            offset,
            size: 8,
        };
        assert!(writes_empty_vec(&steps(&[store(Value::Imm(8), 8)])));
        let others = [store(Value::Imm(0), 8), store(Value::Imm(8), 0x10)];
        assert!(!writes_empty_vec(&steps(&others)));
        assert!(!writes_empty_vec(&steps(&[store(Value::Reg(0), 8)])));
        // arm64: `mov w8, #8`, `stp xzr, x8, [x3]`.
        let imm = Op::Imm { reg: 8, value: 8 };
        let pair = |offset| Op::StorePair {
            values: [31, 8],
            base: OTHER,
            offset,
            size: 8,
        };
        assert!(writes_empty_vec(&steps(&[imm, pair(0)])));
        assert!(!writes_empty_vec(&steps(&[imm, pair(8)])));
        assert!(!writes_empty_vec(&steps(&[pair(0)])));
    }

    /// The branches of the tabs' texts as both macOS builds write them; each case is one `ret`.
    #[test]
    fn compares_lead_to_a_tabs_case() {
        use crate::image::{Format, FunctionStarts, Segment};
        use crate::index::test_image::{BASE, image};
        const CODE: [u32; 16] = [
            0x1200_1C09, // and w9, w0, #0xff
            0x7100_093F, // cmp w9, #0x2
            0x5400_00AC, // b.gt 7
            0x3400_0129, // cbz w9, 12
            0x7100_053F, // cmp w9, #0x1
            0x5400_0101, // b.ne 13
            0xD65F_03C0, // ret: 1
            0x7100_0D3F, // cmp w9, #0x3
            0x5400_00C0, // b.eq 14
            0x7100_113F, // cmp w9, #0x4
            0x5400_00A1, // b.ne 15
            0xD65F_03C0, // ret: 4
            0xD65F_03C0, // ret: 0
            0xD65F_03C0, // ret: 2
            0xD65F_03C0, // ret: 3
            0xD65F_03C0, // ret: the others
        ];
        let bytes = CODE.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut img = image(Format::MachO, bytes);
        img.segments.push(Segment {
            addr: BASE + 0x400,
            bytes: std::borrow::Cow::Borrowed(&[1, 0x40]),
            executable: false,
            writable: false,
        });
        img.function_starts = Some(FunctionStarts::new(BASE + 0x400, 2, BASE - 1));
        let ix = Index::new(&img, Isa::Aarch64);
        let steps = ix.func(BASE).unwrap().steps();
        let cases = (0..7).map(|tab| compared_case(&steps, tab).map(|at| (at - BASE) / 4));
        assert_eq!(
            cases.collect::<Vec<_>>(),
            [12, 6, 13, 14, 11, 15, 15].map(Some)
        );
        // Nothing is compared: no case.
        assert_eq!(compared_case(&steps[11..], 0), None);
    }

    #[test]
    fn a_case_ends_at_its_jump() {
        let addr = |target| Op::Addr { reg: OTHER, target };
        let code = steps(&[addr(0x500), Op::Jump(9), addr(0x600), Op::Ret]);
        assert!(loads_one_of(&code, 1, &[0x500]));
        assert!(!loads_one_of(&code, 1, &[0x600]));
        assert!(loads_one_of(&code, 3, &[0x600]));
    }
}

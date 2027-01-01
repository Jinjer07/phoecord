//! Phoenix's pending message actions, which delete your own message on 2498
//! and 2.0.100825.
//!
//! Deleting a message from the menu first records a pending delete
//! (`libdiscord.pending_message_actions`, kept across restarts), which takes
//! the row off the screen right away, then sends the request and, once the
//! server confirms it, removes the message from the store. Neither step goes
//! through the gateway registry, so the runtime hooks both to keep a message a
//! plugin's `MESSAGE_DELETE` hook keeps.

use crate::{
    Found,
    index::{Func, Index, Isa},
};

const KEY: &[u8] = b"libdiscord.pending_message_actions";
/// What the save logs. Its load logs nothing of the kind.
const SAVE: &[u8] = b"pending message actions";
/// The routes every call to [`PendingDelete::record`] builds its request from.
const ENDPOINTS: &str = "http/src/endpoints.rs";
/// The client's message operations, which remove a deleted message.
const MESSAGES: &str = "client/src/ops/messages.rs";
/// The startup replay of actions a previous run left pending.
const REFUSED: &[u8] = b"a pending message edit or delete was refused";

/// The two functions a delete of your own message runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingDelete {
    /// `fn(store, channel: u64, message: u64, action: *mut Action) -> (tag,
    /// id)`, Rust's pair return in the first two return registers. It owns
    /// `*action`, whose first word is `-1` for a delete, and returns tag `0`
    /// when it recorded nothing, which every caller handles.
    pub record: usize,
    /// `fn(store, channel: u64, message: u64)`, which takes a confirmed
    /// delete's message out of the store. The startup replay calls it too.
    /// 0 where it is inlined into its callers (Linux Stable 2.0.101321): only
    /// the record is found. On macOS arm64 the replay has it inlined instead
    /// ([`removal_past_replay`]).
    pub remove: usize,
    /// A copy of `remove` only the startup replay calls (macOS x86-64
    /// 2.0.101557), with `remove`'s signature.
    pub replay_remove: Option<usize>,
}

/// Locates [`PendingDelete`].
///
/// The action list's load and save are the two functions that name its
/// storage key, directly or through a stored `&str` (Windows), the save also
/// naming the list in its log. `record` is the one function calling both that
/// calls no other such function (the others resolve actions by id through a
/// shared helper), whose callers build a request from `http/src/endpoints.rs`
/// (all but one async body on macOS from 2.0.101056) and none of which is
/// such a function. `remove` is the one function that can panic in
/// `client/src/ops/messages.rs` and has two callers, the startup replay and a
/// function a caller of `record` calls.
pub fn pending_delete(ix: &Index<'_>) -> Found<PendingDelete> {
    let keyed = key_users(ix);
    let save = keyed
        .iter()
        .filter(|func| names(ix, func, SAVE))
        .copied()
        .collect::<Vec<_>>();
    let [save] = save[..] else {
        return Err(format!("pending actions save matched {} times", save.len()));
    };
    let mut load = keyed
        .iter()
        .filter(|func| func.start != save.start)
        .copied()
        .collect::<Vec<_>>();
    if load.len() > 1 {
        // Canary 2.0.101584: a large body that names the key itself also
        // calls the load, so the load is the one calling no other key user.
        let starts = keyed.iter().map(|func| func.start).collect::<Vec<_>>();
        load.retain(|func| {
            !func
                .calls()
                .iter()
                .any(|callee| *callee != func.start && starts.contains(callee))
        });
    }
    let [load] = load[..] else {
        return Err(format!("pending actions load matched {} times", load.len()));
    };
    // Linux arm64 calls through outlined stubs.
    let both = load.flat_callers().and(&save.flat_callers());
    let starts = both.iter().map(|func| func.start).collect::<Vec<_>>();
    let routed = ix
        .source(ENDPOINTS)
        .iter()
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let record = both
        .filter(|func| {
            let callers = func.flat_callers();
            !func.calls().iter().any(|callee| starts.contains(callee))
                && callers.iter().any(|caller| routed.contains(&caller.start))
                && !callers.iter().any(|caller| starts.contains(&caller.start))
        })
        .one("pending action record")?;

    let replay = ix.literal(REFUSED).one("pending action replay")?;
    let replayed = replay.calls();
    let mut steps = record
        .flat_callers()
        .iter()
        .flat_map(Func::calls)
        .collect::<Vec<_>>();
    steps.sort_unstable();
    steps.dedup();
    let messages = ix
        .source(MESSAGES)
        .iter()
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let mut removes = steps
        .iter()
        .filter_map(|&step| ix.func(step).ok())
        .flat_map(|step| step.calls())
        .filter(|callee| replayed.contains(callee) && messages.contains(callee))
        .filter(|&callee| {
            ix.func(callee).is_ok_and(|func| {
                let callers = func.callers();
                callers.len() == 2
                    && callers.iter().any(|caller| caller.start == replay.start)
                    && callers
                        .iter()
                        .all(|caller| caller.start == replay.start || steps.contains(&caller.start))
            })
        })
        .collect::<Vec<_>>();
    removes.sort_unstable();
    removes.dedup();
    if removes.is_empty() {
        removes = confirmed_removes(ix, &replay, &replayed, &messages, &steps);
    }
    if removes.is_empty() && ix.isa == Isa::Aarch64 {
        let shared = replayed
            .iter()
            .copied()
            .filter(|callee| messages.contains(callee))
            .collect::<Vec<_>>();
        removes = removal_past_replay(ix, &replay, &record, &shared);
    }
    let remove = match removes[..] {
        [remove] => remove,
        // Linux Stable 2.0.101321: the steps reach the removal through a wrapper
        // ([`wrapped_removes`]); where none is found either, only the record can be hooked and
        // `remove` is 0.
        [] => match wrapped_removes(ix, &replay, &messages, &steps)[..] {
            [wrapper] => wrapper,
            [] => {
                return Ok(PendingDelete {
                    record: record.start,
                    remove: 0,
                    replay_remove: None,
                });
            }
            ref more => {
                return Err(format!(
                    "pending delete removal wrapper matched {} times",
                    more.len()
                ));
            }
        },
        _ => {
            return Err(format!(
                "pending delete removal matched {} times",
                removes.len()
            ));
        }
    };
    let replay_remove = replay_copy(ix, &replay, &replayed, &messages, remove)?;
    Ok(PendingDelete {
        record: record.start,
        remove,
        replay_remove,
    })
}

/// The removal where its confirm wrapper is inlined (macOS x86-64
/// 2.0.101557): its callers are the startup replay, functions in the record's
/// flow and the confirm paths, which that flow doesn't reach. The replay's
/// other message operations are called only from the replay and that flow.
/// The removal as the steps reach it on Linux Stable 2.0.101321: a function of `messages.rs`
/// that only the replay and one wrapper outside it call, the wrapper being called by a step. The
/// wrapper passes `(store, channel, message)` on unchanged and then tells the store's listeners,
/// so it is what is hooked (with the removal's signature). The replay's own call is not followed
/// by the call graph from the replay's side, so the callee is found from its callers.
fn wrapped_removes(
    ix: &Index<'_>,
    replay: &Func<'_>,
    messages: &[usize],
    steps: &[usize],
) -> Vec<usize> {
    let mut wrappers = messages
        .iter()
        .filter_map(|&callee| {
            let callers = ix.func(callee).ok()?.callers();
            let callers = callers.iter().collect::<Vec<_>>();
            let [a, b] = callers[..] else {
                return None;
            };
            let wrapper = match (a.start == replay.start, b.start == replay.start) {
                (true, false) => b,
                (false, true) => a,
                _ => return None,
            };
            (!messages.contains(&wrapper.start)
                && wrapper
                    .callers()
                    .iter()
                    .any(|caller| steps.contains(&caller.start)))
            .then_some(wrapper.start)
        })
        .collect::<Vec<_>>();
    wrappers.sort_unstable();
    wrappers.dedup();
    wrappers
}

fn confirmed_removes(
    ix: &Index<'_>,
    replay: &Func<'_>,
    replayed: &[usize],
    messages: &[usize],
    steps: &[usize],
) -> Vec<usize> {
    let mut removes = replayed
        .iter()
        .copied()
        .filter(|callee| messages.contains(callee))
        .filter(|&callee| {
            ix.func(callee).is_ok_and(|func| {
                let callers = func.callers();
                let others = callers
                    .iter()
                    .filter(|caller| caller.start != replay.start)
                    .collect::<Vec<_>>();
                callers.iter().any(|caller| caller.start == replay.start)
                    && others.iter().any(|caller| steps.contains(&caller.start))
                    && others.iter().any(|caller| !steps.contains(&caller.start))
            })
        })
        .collect::<Vec<_>>();
    removes.sort_unstable();
    removes.dedup();
    removes
}

/// The removal where the replay has it inlined (macOS arm64, Stable 2.0.102170 and Canary
/// 2.0.102275 to 2.0.102345). Once the server answers, a caller of `record` calls a step that
/// resolves the action, with the message operations the replay uses too (`shared`), and the step
/// calls the removal; where the step knew of no action, the caller calls the removal itself. So it is
/// the one function every such step calls that some caller of `record` calls too and nothing else
/// does, and the replay calls all it calls.
fn removal_past_replay(
    ix: &Index<'_>,
    replay: &Func<'_>,
    record: &Func<'_>,
    shared: &[usize],
) -> Vec<usize> {
    /// Fewer calls would say little about the copy in the replay.
    const CALLS: usize = 3;
    let senders = record.flat_callers();
    let mut steps = senders
        .iter()
        .flat_map(Func::calls)
        .filter(|&step| {
            ix.func(step).is_ok_and(|func| {
                let calls = func.calls();
                shared.iter().filter(|&op| calls.contains(op)).count() >= 2
            })
        })
        .collect::<Vec<_>>();
    steps.sort_unstable();
    steps.dedup();
    let Some(first) = steps.first().and_then(|&step| ix.func(step).ok()) else {
        return Vec::new();
    };
    let senders = senders.iter().map(|func| func.start).collect::<Vec<_>>();
    let replayed = replay.calls();
    let mut removes = first
        .calls()
        .into_iter()
        .filter(|callee| !shared.contains(callee))
        .filter(|&callee| {
            ix.func(callee).is_ok_and(|func| {
                let callers = func.flat_callers();
                let calls = func.calls();
                steps
                    .iter()
                    .all(|&step| callers.iter().any(|caller| caller.start == step))
                    && callers.iter().any(|caller| senders.contains(&caller.start))
                    && callers
                        .iter()
                        .all(|c| senders.contains(&c.start) || steps.contains(&c.start))
                    && calls.len() >= CALLS
                    && calls.iter().all(|call| replayed.contains(call))
            })
        })
        .collect::<Vec<_>>();
    removes.sort_unstable();
    removes.dedup();
    removes
}

/// The replayed `messages.rs` function only the replay calls whose calls are
/// `remove`'s with at most one left out, a second copy of the removal, or
/// `None` when no function is.
fn replay_copy(
    ix: &Index<'_>,
    replay: &Func<'_>,
    replayed: &[usize],
    messages: &[usize],
    remove: usize,
) -> Found<Option<usize>> {
    let calls = ix.func(remove)?.calls();
    let mut copies = replayed
        .iter()
        .copied()
        .filter(|&callee| callee != remove && messages.contains(&callee))
        .filter(|&callee| {
            ix.func(callee).is_ok_and(|func| {
                let theirs = func.calls();
                func.callers()
                    .iter()
                    .all(|caller| caller.start == replay.start)
                    && theirs.len() + 1 >= calls.len()
                    && theirs.iter().all(|call| calls.contains(call))
            })
        })
        .collect::<Vec<_>>();
    copies.sort_unstable();
    copies.dedup();
    match copies[..] {
        [] => Ok(None),
        [copy] => Ok(Some(copy)),
        _ => Err(format!(
            "pending delete removal has {} replay copies",
            copies.len()
        )),
    }
}

/// The functions that load the storage key's first byte or a stored `&str` of
/// it. macOS pools the storage keys, so loads of the key before it fall
/// within a literal's reach of this one.
fn key_users<'ix>(ix: &'ix Index<'ix>) -> Vec<Func<'ix>> {
    let mut found = Vec::new();
    for hit in ix.text(KEY) {
        found.extend(ix.loaders(hit..hit + 1));
        for slot in ix.strs_over(hit) {
            if slot.ptr == hit && slot.len == KEY.len() {
                found.extend(ix.loaders(slot.slot..slot.slot + 1));
            }
        }
    }
    found.sort_unstable_by_key(|func| func.start);
    found.dedup_by_key(|func| func.start);
    found
}

/// Whether `func` loads the literal holding `needle`.
fn names(ix: &Index<'_>, func: &Func<'_>, needle: &[u8]) -> bool {
    ix.literal(needle)
        .iter()
        .any(|named| named.start == func.start)
}

#[cfg(test)]
mod tests {
    use super::removal_past_replay;
    use crate::index::test_image::{BASE, arm64_functions};

    const OPS: [usize; 2] = [100, 110];
    const REMOVE: usize = 90;
    const PARTS: [usize; 3] = [120, 130, 140];

    /// The replay (word 0), the record (20), its two callers (30 and 40), the two steps they hand the
    /// answer to (50 and 70), the removal and what they call. The second caller calls the removal
    /// itself; `replay` is what the replay calls and `other` a function of something else (150).
    fn found(replay: &[usize], other: usize) -> Vec<usize> {
        let mut words = vec![0xD503_201Fu32; 170]; // nop
        let mut put = |at: usize, calls: &[usize]| {
            words[at] = 0xA9BF_7BFD; // stp x29, x30, [sp, #-16]!
            for (i, &to) in calls.iter().enumerate() {
                let from = at + 1 + i;
                let by = (to.wrapping_sub(from) as u32) & 0x03FF_FFFF;
                words[from] = 0x9400_0000 | by; // bl
            }
            words[at + 1 + calls.len()] = 0xA8C1_7BFD; // ldp x29, x30, [sp], #16
            words[at + 2 + calls.len()] = 0xD65F_03C0; // ret
        };
        put(0, replay);
        put(20, &[]);
        put(30, &[20, 50]);
        put(40, &[20, 70, REMOVE]);
        put(50, &[OPS[0], OPS[1], REMOVE, 160]);
        put(70, &[OPS[0], OPS[1], REMOVE, 160]);
        put(REMOVE, &PARTS);
        for at in OPS.into_iter().chain(PARTS).chain([160]) {
            put(at, &[]);
        }
        put(150, &[other]);
        let starts = [0, 20, 30, 40, 50, 70, 90, 100, 110, 120, 130, 140, 150, 160];
        arm64_functions(&words, &starts, |ix| {
            let func = |word: usize| ix.func(BASE + word * 4).unwrap();
            removal_past_replay(ix, &func(0), &func(20), &OPS.map(|op| BASE + op * 4))
                .into_iter()
                .map(|at| (at - BASE) / 4)
                .collect()
        })
    }

    #[test]
    fn the_removal_is_what_the_steps_and_a_sender_call_and_the_replay_repeats() {
        let whole = [OPS[0], OPS[1], PARTS[0], PARTS[1], PARTS[2]];
        assert_eq!(found(&whole, 160), [REMOVE]);
        // Something else removes with it too.
        assert!(found(&whole, REMOVE).is_empty());
        // The replay does not do all it does.
        assert!(found(&whole[..4], 160).is_empty());
    }
}

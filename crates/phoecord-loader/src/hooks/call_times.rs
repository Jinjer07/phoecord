//! Since when a user is in their voice channel, for CallTimer's hover card on macOS (#1657): the
//! plugin runs in the proxy and the loader sees no gateway event, so each user is asked about
//! (`call.user.get`) off the thread that draws the channel list. [`Card`] is the card over the
//! layer of a voice row ([`super::voice_row_over`]), with the last answer.

use super::ProcessMemory;
use super::ask::{self, Asked};
use super::element::Builders;
use super::guard::LogFn;
use super::voice_row_over::Layer;
use super::voice_user_card::{List, decorate};
use crate::ipc::Msg;
use crate::ui::call_timer::Format;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How old an answer gets before it is asked again, at the row's next draw.
const STALE: Duration = Duration::from_secs(5);
/// The same of a user with no time.
const RETRY: Duration = Duration::from_secs(3);
/// Two answers this far apart are the same join: each is counted back from its own arrival.
const SAME: Duration = Duration::from_secs(1);

/// Since when each user asked about is in their channel.
pub type Times = Arc<Asked<u64, Instant>>;

/// Starts the thread that asks the proxy.
pub fn start() -> std::io::Result<Times> {
    ask::spawn_telling(
        "phoecord-call-times",
        STALE,
        RETRY,
        fetch,
        |_, last, now| {
            // The row was drawn with the answer before.
            if moved(last, now) {
                crate::hooks::element_rules::refresh::want_frame();
            }
        },
    )
}

fn fetch(user: u64) -> Option<Option<Instant>> {
    let name = crate::pipe::current_pipe_name().ok()?;
    match crate::pipe::request(&name, &Msg::CallUserGet { id: 1, user }).ok()? {
        Msg::CallUserValue { millis, .. } => {
            Some(millis.and_then(|m| Instant::now().checked_sub(Duration::from_millis(m))))
        }
        _ => None,
    }
}

/// Whether `now` says something else than `last`: another join, or none.
fn moved(last: Option<Instant>, now: Option<Instant>) -> bool {
    match (last, now) {
        (Some(last), Some(now)) => {
            let apart = now.saturating_duration_since(last) + last.saturating_duration_since(now);
            apart > SAME
        }
        (last, now) => last != now,
    }
}

/// CallTimer's card over the layer of a voice row.
pub struct Card {
    builders: Builders,
    format: Format,
    times: Times,
    log: LogFn,
    drawn: AtomicBool,
}

impl Card {
    /// # Safety
    /// `builders` (with text, styling and layout) must be the client's own functions.
    pub unsafe fn new(builders: Builders, format: Format, times: Times, log: LogFn) -> Card {
        Card {
            builders,
            format,
            times,
            log,
            drawn: AtomicBool::new(false),
        }
    }
}

impl Layer for Card {
    unsafe fn draw(&self, user: Option<u64>, out: usize) {
        let now = Instant::now();
        let Some(since) = user.and_then(|user| self.times.get(user, now)) else {
            return;
        };
        if !self.drawn.swap(true, Ordering::AcqRel) {
            (self.log)("call timer: drawing a hover card in the new channel list");
        }
        let elapsed = |_| Some(now.saturating_duration_since(since));
        // SAFETY: `new`'s contract: the builders are the client's own; forwarded from the
        // caller's: the layer's element has just been written to `out`, on this thread.
        unsafe {
            decorate(
                &self.builders,
                &ProcessMemory,
                out,
                user,
                elapsed,
                self.format,
                List::New,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_join_or_none_is_drawn_again() {
        let now = Instant::now();
        let at = |ms| Some(now + Duration::from_millis(ms));
        assert!(!moved(None, None));
        assert!(!moved(at(0), at(400)) && !moved(at(400), at(0)));
        assert!(moved(at(0), at(5_000)) && moved(at(5_000), at(0)));
        assert!(moved(None, at(0)) && moved(at(0), None));
    }
}

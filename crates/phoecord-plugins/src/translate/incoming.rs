//! "Translate new messages here" (#1582): the new messages of a chat the user switched it on for
//! are translated by themselves, shown as a click on "Translate" shows them.
//!
//! The switch is kept per channel in the kv store ([`KV_CHATS`]) and is off everywhere at first.
//! It is an entry of the channel's menu and of a DM's user menu; which of "Translate new
//! messages here" and "Stop translating new messages here" is drawn is decided by the menu gate
//! ([`crate::menu_gate`]).
//!
//! A new message of such a chat waits in a short queue ([`QUEUE`], the oldest go) until the chat
//! is on screen ([`shown_channel_with`], else the channel the client loaded or typed in last).
//! A timer takes one at a time, the newest first, [`GAP_MS`] apart; after a failed request the
//! pause doubles ([`PAUSE_MS`] up to [`LONGEST_PAUSE_MS`]) and one notification says so.
//! Message text is never logged.

use super::*;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

/// The channels the switch is on for, in the plugin's kv store.
pub(super) const KV_CHATS: &str = "newChats";
/// Whether the user once said yes to sending a chat's messages to Google.
pub(super) const KV_CONFIRMED: &str = "newChatsConfirmed";
/// The channel menu's two entries; the menu gate draws one of them.
pub const MENU_CHAT_ON: &str = "translate_new_on";
pub const MENU_CHAT_OFF: &str = "translate_new_off";
/// The same in a DM's user menu.
pub const MENU_DM_ON: &str = "translate_dm_on";
pub const MENU_DM_OFF: &str = "translate_dm_off";
/// The one-time confirmation's modal id and its button that says yes.
pub(super) const CONFIRM: &str = "new_chat_confirm";
pub(super) const CONFIRM_YES: &str = "yes";
const CONFIRM_NO: &str = "no";
/// The timer's tag.
const TICK: &str = "incoming";
/// Messages of one chat that wait; the oldest go first.
const QUEUE: usize = 10;
/// Before the first request, so that the client has the message.
const SOON_MS: u64 = 300;
/// Between two requests.
const GAP_MS: u64 = 700;
/// Between two looks at which channel is on screen, while nothing can be translated.
const LOOK_MS: u64 = 1_000;
/// The pause after a failed request, doubled by each further one.
const PAUSE_MS: u64 = 5_000;
const LONGEST_PAUSE_MS: u64 = 10 * 60 * 1_000;
/// Requests for one message before it is left alone.
const TRIES: u8 = 2;
/// A timer this late does not come any more (the plugin was off when it was due).
const LOST: Duration = Duration::from_secs(2);
/// New messages remembered, so that none is translated twice.
const DONE: usize = 4_000;
/// Discord's `EPHEMERAL` message flag: only you see it.
const EPHEMERAL: i64 = 64;

/// The channel on screen; `None` while that is not known.
pub type ShownChannel = fn() -> Option<u64>;

static SHOWN: OnceLock<ShownChannel> = OnceLock::new();

/// Said once: how to ask which channel is on screen.
pub fn shown_channel_with(shown: ShownChannel) {
    let _ = SHOWN.set(shown);
}

#[derive(Clone)]
struct Waiting {
    id: u64,
    source: CachedText,
    tries: u8,
}

/// What the switch needs to remember, beside the translations.
pub(super) struct Chats {
    loaded: bool,
    on: BTreeSet<u64>,
    /// The other person of each one-to-one DM, by channel.
    dms: BTreeMap<u64, u64>,
    blocked: HashSet<u64>,
    queues: BTreeMap<u64, VecDeque<Waiting>>,
    /// The new messages taken up, with a hash of the text that was.
    done: Bounded<u64, u64>,
    /// When the pending timer is due.
    due: Option<Instant>,
    /// A request is on its way.
    busy: bool,
    failures: u32,
    paused_until: Option<Instant>,
    /// The channel on screen at the last look.
    looked: Option<u64>,
    /// The channel the client loaded or typed in last.
    guessed: Option<u64>,
    /// The chat the confirmation is open for.
    asking: Option<u64>,
}

impl Default for Chats {
    fn default() -> Self {
        Chats {
            loaded: false,
            on: BTreeSet::new(),
            dms: BTreeMap::new(),
            blocked: HashSet::new(),
            queues: BTreeMap::new(),
            done: Bounded::new(DONE),
            due: None,
            busy: false,
            failures: 0,
            paused_until: None,
            looked: None,
            guessed: None,
            asking: None,
        }
    }
}

impl Chats {
    fn push(&mut self, channel: u64, waiting: Waiting) {
        let queue = self.queues.entry(channel).or_default();
        queue.retain(|w| w.id != waiting.id);
        queue.push_back(waiting);
        while queue.len() > QUEUE {
            queue.pop_front();
        }
    }

    fn forget(&mut self, id: u64) {
        for queue in self.queues.values_mut() {
            queue.retain(|w| w.id != id);
        }
        self.queues.retain(|_, queue| !queue.is_empty());
    }

    /// The plugin is off: nothing waits any more. The switches stay.
    pub(super) fn stop(&mut self) {
        self.queues.clear();
        self.due = None;
        self.failures = 0;
        self.paused_until = None;
    }
}

impl Translations {
    pub(super) fn chats(&self) -> MutexGuard<'_, Chats> {
        self.chats.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether new messages of `channel` are translated.
    pub fn translates_new(&self, channel: u64) -> bool {
        self.chats().on.contains(&channel)
    }

    /// The channels the switch is on for.
    pub fn new_chats(&self) -> Vec<u64> {
        self.chats().on.iter().copied().collect()
    }

    /// The one-to-one DMs known, as [`crate::menu_gate::pair`]s of the person and the channel:
    /// those with the switch on, or those without.
    pub fn dm_pairs(&self, on: bool) -> Vec<u64> {
        let chats = self.chats();
        chats
            .dms
            .iter()
            .filter(|(channel, _)| chats.on.contains(channel) == on)
            .map(|(&channel, &user)| crate::menu_gate::pair(user, channel))
            .collect()
    }
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Whether there is anything to translate: a word that is not a link, a mention, an emoji or code
/// (a spoiler's text is not counted either).
pub(super) fn has_something(text: &str) -> bool {
    static NOT_A_WORD: OnceLock<regex::Regex> = OnceLock::new();
    let other = NOT_A_WORD.get_or_init(|| {
        regex::Regex::new(r"(?i)^(?::[a-z0-9_~+-]+:|(?:www\.|discord\.gg/)\S*)$")
            .expect("static word filter")
    });
    MarkupParts::new(text, message_markup())
        .words()
        .flat_map(str::split_whitespace)
        .any(|word| word.chars().any(char::is_alphabetic) && !other.is_match(word))
}

/// Google's codes, and the other spellings of some of them.
fn normal(language: &str) -> String {
    let code = match language.to_ascii_lowercase().as_str() {
        "he" => "iw",
        "jv" => "jw",
        "fil" => "tl",
        "nb" | "nn" => "no",
        "in" => "id",
        "zh" => "zh-CN",
        _ => language_code(language).unwrap_or(language),
    };
    code.to_ascii_lowercase()
}

/// Whether the answer says there was nothing to do: the message is in the target language
/// already, or came back as it was.
pub(super) fn unchanged(answer: &Translation, original: &str, to: &str) -> bool {
    normal(&answer.source_language) == normal(to) || answer.text.trim() == original.trim()
}

/// The text of a new message of somebody else that is to be translated.
fn worth(message: &Val) -> Option<CachedText> {
    let kind = message.get("type").and_then(Val::as_i64).unwrap_or(0);
    let flags = message.get("flags").and_then(Val::as_i64).unwrap_or(0);
    if !matches!(kind, 0 | 19) || flags & EPHEMERAL != 0 {
        return None;
    }
    // An embed that is not a bot's own is a link's preview.
    message_content(message)
        .filter(|c| (!c.is_embed() || c.nested.is_some()) && has_something(&c.text))
}

/// The other person of a one-to-one DM object.
fn recipient(channel: &Val) -> Option<(u64, u64)> {
    if channel.get("type").and_then(Val::as_i64) != Some(1) {
        return None;
    }
    let id = channel.id_at(&["id"])?;
    let first = |key: &str| channel.get(key).and_then(|l| l.as_list().first());
    let user = first("recipient_ids")
        .and_then(Val::snowflake)
        .or_else(|| first("recipients")?.id_at(&["id"]))?;
    Some((id, user))
}

impl Translate {
    /// Takes the switches from the store, once.
    pub(super) fn load_chats(&self, host: &dyn Host) {
        let mut chats = self.translations.chats();
        if chats.loaded {
            return;
        }
        chats.loaded = true;
        if let Some(kept) = host.kv_get(KV_CHATS) {
            chats
                .on
                .extend(kept.as_list().iter().filter_map(Val::snowflake));
            drop(chats);
            crate::menu_gate::changed();
        }
    }

    /// Who is in the DMs, who is blocked and the names the window shows.
    pub(super) fn people(&self, name: &str, data: &Val) {
        let mut changed = false;
        match name {
            "READY" => {
                let mut messages = self.translations.lock();
                for user in data.get("users").map(Val::as_list).unwrap_or_default() {
                    remember_user(&mut messages.users, user);
                }
                drop(messages);
                let mut chats = self.translations.chats();
                for channel in data
                    .get("private_channels")
                    .map(Val::as_list)
                    .unwrap_or_default()
                {
                    if let Some((id, user)) = recipient(channel) {
                        changed |= chats.dms.insert(id, user) != Some(user);
                    }
                }
                for relation in data
                    .get("relationships")
                    .map(Val::as_list)
                    .unwrap_or_default()
                {
                    if relation.get("type").and_then(Val::as_i64) == Some(2)
                        && let Some(id) = relation.id_at(&["id"])
                    {
                        chats.blocked.insert(id);
                    }
                }
            }
            "CHANNEL_CREATE" => {
                if let Some((id, user)) = recipient(data) {
                    changed = self.translations.chats().dms.insert(id, user) != Some(user);
                    let mut messages = self.translations.lock();
                    for user in data.get("recipients").map(Val::as_list).unwrap_or_default() {
                        remember_user(&mut messages.users, user);
                    }
                }
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" | "RELATIONSHIP_REMOVE" => {
                if let Some(id) = data.id_at(&["id"]) {
                    let mut chats = self.translations.chats();
                    if name != "RELATIONSHIP_REMOVE"
                        && data.get("type").and_then(Val::as_i64) == Some(2)
                    {
                        chats.blocked.insert(id);
                    } else {
                        chats.blocked.remove(&id);
                    }
                }
            }
            _ => {}
        }
        if changed {
            crate::menu_gate::changed();
        }
    }

    /// A new message: kept for its turn when its chat has the switch on.
    pub(super) fn arrived(&self, host: &mut dyn Host, message: &Val) {
        let (Some(id), Some(channel)) = (message.id_at(&["id"]), message.id_at(&["channel_id"]))
        else {
            return;
        };
        let Some(author) = message.id_at(&["author", "id"]) else {
            return;
        };
        let mine = host.self_ids().contains(&author);
        // A DM that was not listed when the plugin was switched on.
        if !mine
            && message.get("guild_id").is_none()
            && message.get("channel_type").and_then(Val::as_i64) == Some(1)
            && self.translations.chats().dms.insert(channel, author) != Some(author)
        {
            crate::menu_gate::changed();
        }
        if mine {
            return;
        }
        {
            let chats = self.translations.chats();
            if !chats.on.contains(&channel)
                || chats.blocked.contains(&author)
                || chats.done.get(&id).is_some()
            {
                return;
            }
        }
        let Some(mut source) = worth(message) else {
            return;
        };
        source.author = Some(author);
        let mut chats = self.translations.chats();
        chats.done.insert(id, hash(&source.text));
        chats.push(
            channel,
            Waiting {
                id,
                source,
                tries: 0,
            },
        );
        drop(chats);
        self.arm(host, SOON_MS);
    }

    /// An edit of a message taken up before: its new text is translated, once.
    pub(super) fn edited(&self, host: &mut dyn Host, message: &Val) {
        let (Some(id), Some(channel)) = (message.id_at(&["id"]), message.id_at(&["channel_id"]))
        else {
            return;
        };
        let previous = self.translations.lock().contents.get(&id).cloned();
        if Translations::omits_nested_text(message, previous.as_ref()) {
            return;
        }
        // Updates that only add an embed or button row say nothing about the text.
        let has_source = message.get("content").is_some()
            || message.get("message_snapshots").is_some()
            || (message.get("components").is_some()
                && previous
                    .as_ref()
                    .is_some_and(|c| c.origin == SourceOrigin::Component));
        if !has_source {
            return;
        }
        let mut chats = self.translations.chats();
        let Some(&before) = chats.done.get(&id) else {
            return;
        };
        if !chats.on.contains(&channel) {
            return;
        }
        let Some(mut source) = message_content(message).filter(|c| has_something(&c.text)) else {
            chats.forget(id);
            return;
        };
        let now = hash(&source.text);
        if now == before {
            return;
        }
        chats.done.insert(id, now);
        // A partial update does not name its author.
        source.author = source
            .author
            .or_else(|| previous.as_ref().and_then(|c| c.author));
        chats.push(
            channel,
            Waiting {
                id,
                source,
                tries: 0,
            },
        );
        drop(chats);
        self.arm(host, SOON_MS);
    }

    /// Deleted messages do not wait.
    pub(super) fn gone(&self, event: &Val) {
        let mut chats = self.translations.chats();
        if let Some(id) = event.id_at(&["id"]) {
            chats.forget(id);
        } else if let Some(ids) = event.get("ids") {
            for id in ids.as_list().iter().filter_map(Val::snowflake) {
                chats.forget(id);
            }
        }
    }

    /// The channel of a history page or a typing notice: the guess where the screen is not known.
    pub(super) fn opened(&self, method: &str, route: &str) {
        if let Some(channel) = crate::jump_to_top::channel_of(method, route) {
            self.translations.chats().guessed = Some(channel);
        }
    }

    fn on_screen(&self) -> Option<u64> {
        self.shown
            .or_else(|| SHOWN.get().copied())
            .and_then(|shown| shown())
            .or_else(|| self.translations.chats().guessed)
    }

    /// Sets the timer, unless one is coming or a request is out (which sets it when it is done).
    fn arm(&self, host: &mut dyn Host, after_ms: u64) {
        let mut chats = self.translations.chats();
        let now = Instant::now();
        if chats.busy || chats.due.is_some_and(|due| now < due + LOST) {
            return;
        }
        chats.due = Some(now + Duration::from_millis(after_ms));
        drop(chats);
        if let Err(e) = host.schedule_as_event(after_ms, TICK) {
            self.translations.chats().due = None;
            host.log(&format!("translate: no timer ({e})"));
        }
    }

    /// The timer: at most one message of the chat on screen.
    pub(super) fn tick(&self, host: &mut dyn Host, tag: &str) {
        if tag != TICK {
            return;
        }
        let shown = self.on_screen();
        let (channel, waiting) = {
            let mut chats = self.translations.chats();
            chats.due = None;
            if chats.busy {
                return;
            }
            chats.queues.retain(|_, queue| !queue.is_empty());
            if chats.queues.is_empty() {
                return;
            }
            let now = Instant::now();
            if let Some(until) = chats.paused_until.filter(|&until| until > now) {
                drop(chats);
                let left = u64::try_from((until - now).as_millis()).unwrap_or(LONGEST_PAUSE_MS);
                return self.arm(host, left);
            }
            // A chat just opened may still be loading: one gap more.
            let opened = chats.looked != shown;
            chats.looked = shown;
            let Some(channel) = shown.filter(|c| chats.queues.contains_key(c)) else {
                drop(chats);
                return self.arm(host, LOOK_MS);
            };
            if opened {
                drop(chats);
                return self.arm(host, GAP_MS);
            }
            let Some(waiting) = chats.queues.get_mut(&channel).and_then(VecDeque::pop_back) else {
                return;
            };
            chats.busy = true;
            (channel, waiting)
        };
        let error = self.translate_new(host, channel, &waiting);
        let mut chats = self.translations.chats();
        chats.busy = false;
        let mut notice = None;
        match error {
            None => {
                chats.failures = 0;
                chats.paused_until = None;
            }
            Some(error) => {
                chats.failures += 1;
                let pause = PAUSE_MS
                    .saturating_mul(1 << (chats.failures - 1).min(16))
                    .min(LONGEST_PAUSE_MS);
                chats.paused_until = Some(Instant::now() + Duration::from_millis(pause));
                if chats.failures == 1 {
                    notice = Some(error);
                }
                let tries = waiting.tries + 1;
                let newer = chats
                    .queues
                    .get(&channel)
                    .is_some_and(|q| q.iter().any(|w| w.id == waiting.id));
                if tries < TRIES && chats.on.contains(&channel) && !newer {
                    chats.push(channel, Waiting { tries, ..waiting });
                }
            }
        }
        let more = chats.queues.values().any(|queue| !queue.is_empty());
        drop(chats);
        if let Some(error) = notice {
            // Only the status: a network error may carry the address, which holds the text.
            let why = if error.starts_with("HTTP ") {
                error
            } else {
                "network".into()
            };
            let title = host.t("translate-new-failed-title", &[]);
            let body = host.t("translate-new-failed", &[("error", &why)]);
            host.notify(&title, &body);
        }
        if more {
            self.arm(host, GAP_MS);
        }
    }

    /// Translates one waiting message as the menu's "Translate" does; the request's error.
    fn translate_new(
        &self,
        host: &mut dyn Host,
        channel: u64,
        waiting: &Waiting,
    ) -> Option<String> {
        let id = waiting.id;
        {
            let mut messages = self.translations.lock();
            // Translated by a click meanwhile, or deleted.
            if messages.deleted.get(&id).is_some() || messages.entries.get(&id).is_some() {
                return None;
            }
            if messages.contents.get(&id).is_none() {
                messages.cache_text(id, waiting.source.clone());
            }
            if messages.channels.get(&id).is_none() {
                messages.channels.insert(id, channel);
            }
        }
        let (from, to) = (
            setting(host, "receivedInput", "auto"),
            target(host, channel),
        );
        let rows = self.translations.in_rows();
        let local = rows
            && host
                .setting("replaceText")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
        match self.translate_message(host, channel, id, &from, &to, local, true) {
            Asked::Done(Err(error)) => {
                host.log("translate: provider failed");
                Some(error)
            }
            Asked::Done(Ok(tr)) => {
                // Without rows the answer goes into the chat, as a click's does.
                if !rows && !unchanged(&tr, &waiting.source.text, &to) {
                    let text = answer(host, Ok(tr));
                    host.emit_dispatch(local_message(channel, &text));
                }
                None
            }
            Asked::Refused(_) | Asked::NoText => None,
        }
    }

    /// A click on "Translate new messages here": asks once before the first chat.
    pub(super) fn turn_on(&self, host: &mut dyn Host, channel: u64) {
        if channel == 0 {
            return;
        }
        if host.kv_get(KV_CONFIRMED).and_then(|v| v.as_bool()) != Some(true) {
            self.translations.chats().asking = Some(channel);
            let modal = Modal::new(CONFIRM, host.t("new-chat-confirm-title", &[]))
                .text(host.t("new-chat-confirm-body", &[]))
                .button(
                    ModalButton::new(CONFIRM_YES, host.t("new-chat-confirm-yes", &[]))
                        .tone(ButtonTone::Primary),
                )
                .button(ModalButton::new(
                    CONFIRM_NO,
                    host.t("new-chat-confirm-no", &[]),
                ));
            match host.open_modal(modal) {
                Ok(()) => return,
                Err(e) => {
                    host.log(&format!("translate: no window ({e})"));
                    let body = host.t("new-chat-confirm-body", &[]);
                    host.notify("Translate", &body);
                }
            }
        }
        self.switch(host, channel, true);
    }

    /// The confirmation's "yes".
    pub(super) fn confirmed(&self, host: &mut dyn Host) {
        let Some(channel) = self.translations.chats().asking.take() else {
            return;
        };
        host.kv_set(KV_CONFIRMED, Val::Bool(true));
        self.switch(host, channel, true);
    }

    pub(super) fn switch(&self, host: &mut dyn Host, channel: u64, on: bool) {
        let kept = {
            let mut chats = self.translations.chats();
            let changed = if on {
                chats.on.insert(channel)
            } else {
                chats.queues.remove(&channel);
                chats.on.remove(&channel)
            };
            if !changed {
                return;
            }
            Val::List(chats.on.iter().map(|c| Val::Str(c.to_string())).collect())
        };
        host.kv_set(KV_CHATS, kept);
        crate::menu_gate::changed();
    }

    /// The window's lines of the chats with the switch on; a click switches one off.
    pub(super) fn chat_lines(&self, host: &dyn Host, mut modal: Modal) -> Modal {
        let chats: Vec<(u64, Option<u64>)> = {
            let chats = self.translations.chats();
            chats
                .on
                .iter()
                .take(100)
                .map(|&c| (c, chats.dms.get(&c).copied()))
                .collect()
        };
        if chats.is_empty() {
            return modal;
        }
        modal = modal.with(ModalItem::Muted(host.t("window-new-chats", &[])));
        for (channel, user) in chats {
            let messages = self.translations.lock();
            let name = match user {
                Some(user) => messages.users.get(&user).map(|n| format!("@{n}")),
                None => messages.names.get(&channel).map(|n| format!("#{n}")),
            };
            drop(messages);
            modal = modal.with(ModalItem::Entry {
                action: format!("chat:{channel}"),
                label: format!("{}  ✕", name.unwrap_or_else(|| channel.to_string())),
                color: None,
                icon: None,
                selected: false,
            });
        }
        modal
    }
}

#[cfg(test)]
#[path = "incoming_tests.rs"]
mod tests;

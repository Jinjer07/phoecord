//! "Translate new messages here": the switch, what is translated, how fast, and what stops it.

use super::*;
use crate::testutil::{DuringFetch, Rec, j};
use std::sync::Arc;

const HELLO: &str = r#"{"translation":"Hello","sourceLanguage":"fr"}"#;

fn url(text: &str) -> String {
    format!(
        "https://{HOST}/v1/translate?params.client=gtx&dataTypes=TRANSLATION&key={GOOGLE_KEY}\
         &query.sourceLanguage=auto&query.targetLanguage=en&query.text={text}"
    )
}

/// Translate with channel 8 on screen and rows that can show translations.
fn plugin() -> (Arc<Translations>, Translate) {
    let model = Arc::new(Translations::default());
    model.show_in_rows();
    let mut p = Translate::with_model(model.clone());
    p.shown = Some(|| Some(8));
    (model, p)
}

/// A host that said yes before, with the switch on for channel 8.
fn host() -> Rec {
    let mut h = Rec {
        self_id: Some(1),
        ..Rec::default()
    };
    h.kv_set(KV_CONFIRMED, Val::Bool(true));
    h.kv_set(KV_CHATS, Val::List(vec![Val::Str("8".into())]));
    h
}

fn gateway(p: &Translate, h: &mut dyn Host, name: &str, d: &str) {
    let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
    let event = Event::Dispatch {
        name,
        payload: &mut payload,
        extra: &mut Vec::new(),
    };
    assert_eq!(p.on_event(h, event), Verdict::Pass);
}

fn message(id: u64, channel: u64, author: u64, text: &str) -> String {
    format!(
        r#"{{"id":"{id}","channel_id":"{channel}","guild_id":"7","content":"{text}","author":{{"id":"{author}","username":"a"}}}}"#
    )
}

fn say(p: &Translate, h: &mut dyn Host, id: u64, text: &str) {
    gateway(p, h, "MESSAGE_CREATE", &message(id, 8, 3, text));
}

fn tick(p: &Translate, h: &mut dyn Host) {
    let mut payload = Rec::timer_frame(TICK);
    let event = Event::Dispatch {
        name: TIMER_EVENT,
        payload: &mut payload,
        extra: &mut Vec::new(),
    };
    p.on_event(h, event);
}

/// The timer as often as it is set, at most `most` times.
fn run(p: &Translate, h: &mut Rec, most: usize) {
    for _ in 0..most {
        if p.translations.chats().due.is_none() {
            return;
        }
        tick(p, h);
    }
}

fn menu(p: &Translate, h: &mut Rec, entry: &str) {
    let event = UiEvent::ChannelMenuAction {
        entry,
        channel_id: 8,
        guild_id: None,
    };
    p.on_event(h, Event::Ui(event));
}

fn asked(h: &Rec) -> Vec<String> {
    let text = |url: &str| url.rsplit("query.text=").next().unwrap().to_string();
    h.fetch_calls.iter().map(|(u, ..)| text(u)).collect()
}

#[test]
fn a_new_message_of_a_chat_with_the_switch_on_is_translated_in_place() {
    let (model, p) = plugin();
    let mut h = host().answer_fetch("GET", &url("Bonjour"), 200, HELLO);
    say(&p, &mut h, 5, "Bonjour");
    assert!(h.fetch_calls.is_empty(), "not while the message comes in");
    run(&p, &mut h, 5);
    assert_eq!(asked(&h), ["Bonjour"]);
    assert!(matches!(
        model.get(5),
        Some(MessageTranslation::Translated { native: true, text, .. }) if text == "Hello"
    ));
    let frame = h.dispatched.last().unwrap();
    assert_eq!(frame.str_at(&["d", "content"]), Some("Hello"));
    assert!(h.sent.is_empty() && h.rest_calls.is_empty());
    assert!(!h.logs.join(" ").contains("Bonjour"));
    // The same message again asks nothing.
    say(&p, &mut h, 5, "Bonjour");
    run(&p, &mut h, 5);
    assert_eq!(h.fetch_calls.len(), 1);
}

#[test]
fn it_is_off_at_first_and_asks_once_before_the_first_chat() {
    let (model, p) = plugin();
    let mut h = Rec {
        self_id: Some(1),
        draws_modals: true,
        ..Rec::default()
    };
    say(&p, &mut h, 5, "Bonjour");
    assert!(h.scheduled.is_empty() && h.fetch_calls.is_empty());

    menu(&p, &mut h, MENU_CHAT_ON);
    assert_eq!(h.modals.last().unwrap().id, CONFIRM);
    assert!(!model.translates_new(8), "nothing before the yes");
    p.on_event(
        &mut h,
        Event::Ui(UiEvent::ModalAction {
            modal: CONFIRM,
            action: CONFIRM_YES,
        }),
    );
    assert!(model.translates_new(8));
    assert_eq!(
        h.kv_get(KV_CHATS),
        Some(Val::List(vec![Val::Str("8".into())]))
    );

    menu(&p, &mut h, MENU_CHAT_OFF);
    assert!(!model.translates_new(8));
    menu(&p, &mut h, MENU_CHAT_ON);
    assert!(model.translates_new(8));
    assert_eq!(h.modals.len(), 1, "asked once");
}

#[test]
fn the_switch_is_read_back_from_the_store_and_listed_in_the_window() {
    let (model, p) = plugin();
    let mut h = host();
    h.draws_modals = true;
    menu(&p, &mut h, MENU_WINDOW);
    assert_eq!(model.new_chats(), [8]);
    let listed = |h: &Rec| {
        h.modals
            .last()
            .unwrap()
            .body
            .iter()
            .any(|i| matches!(i, ModalItem::Entry { action, .. } if action == "chat:8"))
    };
    assert!(listed(&h));
    p.on_event(
        &mut h,
        Event::Ui(UiEvent::ModalAction {
            modal: WINDOW,
            action: "chat:8",
        }),
    );
    assert!(model.new_chats().is_empty());
    assert!(!listed(&h));
}

#[test]
fn your_own_blocked_and_wordless_messages_are_not_sent() {
    let (_, p) = plugin();
    let mut h = host();
    gateway(
        &p,
        &mut h,
        "RELATIONSHIP_ADD",
        r#"{"id":"4","type":2,"user":{"id":"4"}}"#,
    );
    gateway(&p, &mut h, "MESSAGE_CREATE", &message(10, 8, 1, "Bonjour"));
    gateway(&p, &mut h, "MESSAGE_CREATE", &message(11, 8, 4, "Bonjour"));
    gateway(&p, &mut h, "MESSAGE_CREATE", &message(12, 9, 3, "Bonjour"));
    for (id, text) in [
        (13, "https://example.com/bonjour"),
        (14, "<@3> <:wave:55> :smile: 123 !!"),
        (15, "```rust fn main() {}```"),
        (16, ""),
    ] {
        say(&p, &mut h, id, text);
    }
    assert!(h.scheduled.is_empty());
    assert!(p.translations.chats().queues.is_empty());
}

#[test]
fn a_message_in_your_language_is_left_as_it_is() {
    let (model, p) = plugin();
    let mut h = host().answer_fetch(
        "GET",
        &url("Hello"),
        200,
        r#"{"translation":"Hello","sourceLanguage":"en"}"#,
    );
    say(&p, &mut h, 5, "Hello");
    run(&p, &mut h, 5);
    assert_eq!(asked(&h), ["Hello"]);
    assert_eq!(model.get(5), None);
    assert!(h.dispatched.is_empty() && h.notes.is_empty());
}

#[test]
fn a_flood_keeps_the_newest_and_goes_one_at_a_time() {
    let (_, p) = plugin();
    let mut h = host();
    for i in 0..30 {
        h = h.answer_fetch("GET", &url(&format!("mot{i}")), 200, HELLO);
    }
    for i in 0..30_u64 {
        say(&p, &mut h, 100 + i, &format!("mot{i}"));
    }
    assert_eq!(h.scheduled.len(), 1, "one timer for all of them");
    // The first look only finds the chat open.
    tick(&p, &mut h);
    tick(&p, &mut h);
    assert_eq!(asked(&h), ["mot29"]);
    run(&p, &mut h, 60);
    let newest: Vec<String> = (20..30).rev().map(|i| format!("mot{i}")).collect();
    assert_eq!(asked(&h), newest);
    assert!(h.scheduled[1..].iter().all(|(ms, _)| *ms >= GAP_MS));
}

#[test]
fn only_the_chat_on_screen_is_translated() {
    let (_, mut p) = plugin();
    p.shown = Some(|| Some(9));
    let mut h = host().answer_fetch("GET", &url("Bonjour"), 200, HELLO);
    say(&p, &mut h, 5, "Bonjour");
    run(&p, &mut h, 4);
    assert!(h.fetch_calls.is_empty());
    p.shown = Some(|| Some(8));
    run(&p, &mut h, 4);
    assert_eq!(asked(&h), ["Bonjour"]);
}

#[test]
fn an_error_pauses_says_so_once_and_tries_a_message_twice() {
    let (model, p) = plugin();
    let mut h = host().answer_fetch("GET", &url("Bonjour"), 429, "{}");
    say(&p, &mut h, 5, "Bonjour");
    tick(&p, &mut h);
    tick(&p, &mut h);
    assert_eq!(h.fetch_calls.len(), 1);
    assert_eq!(
        model.get(5),
        None,
        "no error under a message nobody clicked"
    );
    // While paused the timer asks nothing.
    tick(&p, &mut h);
    assert_eq!(h.fetch_calls.len(), 1);
    assert!(h.scheduled.last().unwrap().0 > GAP_MS);
    for _ in 0..4 {
        p.translations.chats().paused_until = None;
        tick(&p, &mut h);
    }
    assert_eq!(h.fetch_calls.len(), 2);
    assert_eq!(h.notes.len(), 1);
    assert!(h.notes[0].1.contains("429") && !h.notes[0].1.contains("Bonjour"));
    assert_eq!(p.translations.chats().failures, 2);
}

#[test]
fn an_edit_is_translated_anew_and_a_deleted_message_is_not() {
    let (_, p) = plugin();
    let mut h = host()
        .answer_fetch("GET", &url("Bonjour"), 200, HELLO)
        .answer_fetch("GET", &url("Bonsoir"), 200, HELLO);
    say(&p, &mut h, 5, "Bonjour");
    run(&p, &mut h, 5);
    gateway(
        &p,
        &mut h,
        "MESSAGE_UPDATE",
        r#"{"id":"5","channel_id":"8","content":"Bonsoir"}"#,
    );
    run(&p, &mut h, 5);
    assert_eq!(asked(&h), ["Bonjour", "Bonsoir"]);
    say(&p, &mut h, 6, "Bonjour");
    gateway(
        &p,
        &mut h,
        DELETED_MESSAGES,
        r#"{"id":"6","channel_id":"8"}"#,
    );
    run(&p, &mut h, 5);
    assert_eq!(h.fetch_calls.len(), 2);
}

/// What happened while the answer was on its way: the translation must not be shown.
fn while_asked(during: impl Fn(&Translate, &mut Rec)) -> (Arc<Translations>, Rec) {
    let (model, p) = plugin();
    let mut h = host().answer_fetch("GET", &url("Bonjour"), 200, HELLO);
    say(&p, &mut h, 5, "Bonjour");
    tick(&p, &mut h);
    tick(
        &p,
        &mut DuringFetch {
            rec: &mut h,
            during: Box::new(|h| during(&p, h)),
        },
    );
    assert_eq!(asked(&h), ["Bonjour"]);
    (model, h)
}

#[test]
fn a_deletion_or_the_switch_going_off_meanwhile_drops_the_answer() {
    let (model, h) = while_asked(|p, h| {
        gateway(p, h, DELETED_MESSAGES, r#"{"id":"5","channel_id":"8"}"#);
    });
    assert!(model.get(5).is_none() && h.dispatched.is_empty());
    let (model, h) = while_asked(|p, h| menu(p, h, MENU_CHAT_OFF));
    assert!(model.get(5).is_none() && h.dispatched.is_empty());
    let (model, h) = while_asked(|p, h| {
        gateway(
            p,
            h,
            "MESSAGE_UPDATE",
            r#"{"id":"5","channel_id":"8","content":"Bonsoir"}"#,
        );
    });
    assert!(model.get(5).is_none() && h.dispatched.is_empty());
}

#[test]
fn turning_a_chat_or_the_plugin_off_empties_the_queue() {
    let (model, p) = plugin();
    let mut h = host();
    say(&p, &mut h, 5, "Bonjour");
    menu(&p, &mut h, MENU_CHAT_OFF);
    run(&p, &mut h, 5);
    menu(&p, &mut h, MENU_CHAT_ON);
    say(&p, &mut h, 6, "Bonjour");
    model.disable();
    run(&p, &mut h, 5);
    tick(&p, &mut h);
    assert!(h.fetch_calls.is_empty());
    assert!(model.translates_new(8), "the switch itself stays");
}

#[test]
fn a_dm_has_the_switch_in_its_menu() {
    let (model, p) = plugin();
    let mut h = host();
    gateway(
        &p,
        &mut h,
        "READY",
        r#"{"private_channels":[{"id":"8","type":1,"recipient_ids":["3"]},{"id":"20","type":1,"recipient_ids":["4"]},{"id":"21","type":3,"recipient_ids":["3","4"]}],"relationships":[{"id":"4","type":2}],"users":[{"id":"3","username":"ann"}]}"#,
    );
    let pair = crate::menu_gate::pair;
    assert_eq!(model.dm_pairs(true), [pair(3, 8)]);
    assert_eq!(model.dm_pairs(false), [pair(4, 20)]);
    p.on_event(
        &mut h,
        Event::Ui(UiEvent::UserMenuAction {
            entry: MENU_DM_ON,
            user_id: 4,
            guild_id: None,
            channel_id: Some(20),
        }),
    );
    assert_eq!(model.new_chats(), [8, 20]);
    assert!(model.dm_pairs(false).is_empty());
}

#[test]
fn a_click_takes_over_a_translation_nobody_sees_yet() {
    let (_, p) = plugin();
    let mut messages = p.translations.lock();
    messages.reserve(5, 8).ok().unwrap();
    assert!(messages.reserve(5, 8).is_err());
    messages.entries.get_mut(&5).unwrap().quiet = true;
    assert!(messages.reserve(5, 8).is_ok());
}

#[test]
fn the_same_language_has_several_names() {
    let tr = |language: &str, text: &str| Translation {
        text: text.into(),
        source_language: language.into(),
    };
    for (from, to) in [("he", "iw"), ("nb", "no"), ("zh", "zh-CN"), ("EN", "en")] {
        assert!(unchanged(&tr(from, "x"), "y", to), "{from} {to}");
    }
    assert!(unchanged(&tr("fr", "ok"), " ok ", "en"));
    assert!(!unchanged(&tr("fr", "Hello"), "Bonjour", "en"));
}

#[test]
fn components_v2_partial_updates_keep_queued_and_edits_retranslate() {
    let (_, p) = plugin();
    let mut h = host()
        .answer_fetch("GET", &url("Bonjour"), 200, HELLO)
        .answer_fetch("GET", &url("Bonsoir"), 200, HELLO);
    gateway(
        &p,
        &mut h,
        "MESSAGE_CREATE",
        r#"{"id":"5","channel_id":"8","content":"","author":{"id":"99","bot":true},"components":[{"type":17,"components":[{"type":10,"content":"Bonjour"}]}]}"#,
    );
    // Partial update omitting `components` must not drop the queued translation.
    gateway(
        &p,
        &mut h,
        "MESSAGE_UPDATE",
        r#"{"id":"5","channel_id":"8","content":"","embeds":[]}"#,
    );
    run(&p, &mut h, 5);
    assert_eq!(asked(&h), ["Bonjour"]);

    // Components-only edit must re-translate.
    gateway(
        &p,
        &mut h,
        "MESSAGE_UPDATE",
        r#"{"id":"5","channel_id":"8","components":[{"type":17,"components":[{"type":10,"content":"Bonsoir"}]}]}"#,
    );
    run(&p, &mut h, 5);
    assert_eq!(asked(&h), ["Bonjour", "Bonsoir"]);
}

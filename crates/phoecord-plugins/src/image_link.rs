//! ImageLink: never hide a link to a picture, even when it is all the message says (Vencord:
//! ImageLink).
//!
//! Ported from Vencord `src/plugins/imageLink/index.ts` (GPL-3.0-or-later, Copyright (c) 2024
//! Vendicated and contributors; authors Kyuuhachi, Sqaaakoi). Discord hides a link in the text
//! when the message has an embed of a simple type (`image` or `gifv`) whose `url` is that link
//! (`SimpleEmbedTypes.has(embed.type) && isEmbedInline(embed)`); Vencord makes that test false.
//!
//! Phoenix decides in native code, with nothing to patch from here. So the embed is made not to
//! match: in new and edited messages, forwarded ones (`message_snapshots`) and loaded history,
//! the `url` of each `image` or `gifv` embed whose link is in the text gets an empty fragment
//! (`#`), which opens the same page. The text itself is untouched, so editing your own message
//! is not affected. A link that already has a fragment is left. No settings.
//!
//! The iPhone's old client compares no addresses: it hides the link of a message that is one link
//! and nothing else, and has one simple embed. There such a text gets [`TAIL`] behind the link
//! ([`more_than_a_link`]), so it is not only a link any more; the picture stays as it was. The
//! tail is taken out again of what the user sends or edits ([`without_tail`]).

use crate::clear_urls::is_message_send;
use crate::iphone::Iphone;
use crate::state::dispatch_data_mut;
use phoecord_core::route::lists_messages;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

pub const PLUGIN_ID: &str = "image_link";

const EVENTS: &[&str] = &["MESSAGE_CREATE", "MESSAGE_UPDATE"];
/// Discord's `SimpleEmbedTypes`.
const SIMPLE: &[&str] = &["image", "gifv"];
/// A space, which ends the link, and a zero-width space, which the client does not trim.
const TAIL: &str = " \u{200b}";

pub struct ImageLink {
    manifest: Manifest,
    iphone: Iphone,
}

impl ImageLink {
    pub fn new() -> ImageLink {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ImageLink",
            env!("CARGO_PKG_VERSION"),
            "Never hide image links in messages, even if it's the only content",
        );
        m.authors = vec!["Kyuuhachi".into(), "Sqaaakoi".into()];
        m.vencord = Some("ImageLink".into());
        ImageLink {
            manifest: m,
            iphone: Iphone::default(),
        }
    }
}

impl Default for ImageLink {
    fn default() -> Self {
        Self::new()
    }
}

/// Makes `message`'s simple embeds stop matching the links in its text; whether any changed.
pub fn keep_links(message: &mut Val) -> bool {
    let mut changed = false;
    if let Some(list) = message
        .get_mut("message_snapshots")
        .and_then(Val::as_list_mut)
    {
        for s in list.iter_mut() {
            if let Some(m) = s.get_mut("message") {
                changed |= keep_links(m);
            }
        }
    }
    let Some(content) = message.str_at(&["content"]).map(str::to_string) else {
        return changed;
    };
    let Some(embeds) = message.get_mut("embeds").and_then(Val::as_list_mut) else {
        return changed;
    };
    for e in embeds.iter_mut() {
        let simple = e.str_at(&["type"]).is_some_and(|t| SIMPLE.contains(&t));
        let Some(url) = e.str_at(&["url"]).filter(|_| simple).map(str::to_string) else {
            continue;
        };
        if url.is_empty() || url.contains('#') || !content.contains(&url) {
            continue;
        }
        e.set("url", Val::Str(format!("{url}#")));
        changed = true;
    }
    changed
}

/// Puts [`TAIL`] behind the text of `message`, and of the messages it forwards, where the old
/// client would hide it: one link alone, with one simple embed. Whether any changed.
pub fn more_than_a_link(message: &mut Val) -> bool {
    let mut changed = false;
    if let Some(list) = message
        .get_mut("message_snapshots")
        .and_then(Val::as_list_mut)
    {
        for s in list.iter_mut() {
            if let Some(m) = s.get_mut("message") {
                changed |= more_than_a_link(m);
            }
        }
    }
    let one_simple = matches!(
        message.get("embeds").map(Val::as_list),
        Some([e]) if e.str_at(&["type"]).is_some_and(|t| SIMPLE.contains(&t))
    );
    let Some(content) = message.str_at(&["content"]).filter(|_| one_simple) else {
        return changed;
    };
    let text = content.trim();
    let masked = text.starts_with('[') && text.ends_with(')');
    let alone = text.contains("://") && !text.contains(char::is_whitespace);
    if !(alone || masked) {
        return changed;
    }
    let new = format!("{text}{TAIL}");
    message.set("content", Val::Str(new));
    true
}

/// `text` without [`TAIL`]; `None` when it has none. A word typed right behind it keeps the space;
/// where a space or a new line follows, or nothing, it goes with the tail.
pub fn without_tail(text: &str) -> Option<String> {
    let mut parts = text.split(TAIL);
    let mut out = parts.next()?.to_string();
    let mut found = false;
    for part in parts {
        found = true;
        if part.starts_with(|c: char| !c.is_whitespace()) {
            out.push(' ');
        }
        out.push_str(part);
    }
    found.then_some(out)
}

impl ImageLink {
    fn incoming(&self, message: &mut Val) -> bool {
        let kept = keep_links(message);
        (self.iphone.is() && more_than_a_link(message)) | kept
    }
}

impl Plugin for ImageLink {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => EVENTS.contains(name),
            EventKind::RestResponse { method, route } => lists_messages(method, route),
            EventKind::RestRequest { method, route } => {
                self.iphone.is() && is_message_send(method, route)
            }
            event => Iphone::wants(event),
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, _: &mut dyn Host, event: Event<'_>) -> Verdict {
        self.iphone.see(&event);
        let changed = match event {
            Event::Dispatch { name, payload, .. } if EVENTS.contains(&name) => {
                self.incoming(dispatch_data_mut(payload))
            }
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } if self.iphone.is() && is_message_send(method, route) => {
                let new = body.str_at(&["content"]).and_then(without_tail);
                let changed = new.is_some();
                if let Some(new) = new {
                    body.set("content", Val::Str(new));
                }
                changed
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if lists_messages(method, route) => body
                .as_list_mut()
                .map(|list| list.iter_mut().fold(false, |c, m| self.incoming(m) | c))
                .unwrap_or(false),
            _ => false,
        };
        if changed {
            Verdict::Changed
        } else {
            Verdict::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    const PNG: &str = "https://example.com/a.png";

    fn msg(content: &str, kind: &str, url: &str) -> Val {
        j(&format!(
            r#"{{"content":"{content}","embeds":[{{"type":"{kind}","url":"{url}","thumbnail":{{"url":"{url}"}}}}]}}"#
        ))
    }

    fn url_of(m: &Val) -> String {
        m.at(&["embeds"]).unwrap().as_list()[0]
            .str_at(&["url"])
            .unwrap()
            .to_string()
    }

    #[test]
    fn a_picture_link_in_the_text_stops_matching_its_embed() {
        for kind in ["image", "gifv"] {
            let mut m = msg(PNG, kind, PNG);
            assert!(keep_links(&mut m), "{kind}");
            assert_eq!(url_of(&m), format!("{PNG}#"));
            assert_eq!(m.str_at(&["content"]), Some(PNG));
            let thumb = m.at(&["embeds"]).unwrap().as_list()[0]
                .str_at(&["thumbnail", "url"])
                .map(str::to_string);
            assert_eq!(thumb.as_deref(), Some(PNG));
            assert!(!keep_links(&mut m), "a second pass changes nothing");
        }
    }

    #[test]
    fn other_embeds_links_elsewhere_and_fragments_are_left() {
        let mut rich = msg(PNG, "rich", PNG);
        assert!(!keep_links(&mut rich));
        let mut elsewhere = msg("hello", "image", PNG);
        assert!(!keep_links(&mut elsewhere));
        let frag = "https://example.com/a.png#x";
        let mut fragment = msg(frag, "image", frag);
        assert!(!keep_links(&mut fragment));
        let mut no_text = j(r#"{"embeds":[{"type":"image","url":"https://e.com/a.png"}]}"#);
        assert!(!keep_links(&mut no_text));
    }

    #[test]
    fn on_an_iphone_a_lone_link_is_not_alone() {
        let shown = format!("{PNG} \u{200b}");
        let text = |content: &str, kind: &str| {
            let mut m = msg(content, kind, PNG);
            let changed = more_than_a_link(&mut m);
            assert_eq!(changed, m.str_at(&["content"]) != Some(content));
            m.str_at(&["content"]).unwrap().to_string()
        };
        assert_eq!(text(PNG, "image"), shown);
        assert_eq!(text(PNG, "gifv"), shown);
        // The client hides it whatever the embed's address is.
        assert_eq!(text("https://a.b/c", "image"), "https://a.b/c \u{200b}");
        assert_eq!(
            text("[my cat](https://a.b/c)", "image"),
            "[my cat](https://a.b/c) \u{200b}"
        );
        for (content, kind) in [
            (PNG, "rich"),
            ("look https://a.b/c", "image"),
            ("hello", "image"),
            ("", "image"),
            // Once is enough.
            (shown.as_str(), "image"),
        ] {
            assert_eq!(text(content, kind), content);
        }
        let mut two = msg(PNG, "image", PNG);
        let embed = two.at(&["embeds"]).unwrap().as_list()[0].clone();
        two.get_mut("embeds")
            .unwrap()
            .as_list_mut()
            .unwrap()
            .push(embed);
        assert!(!more_than_a_link(&mut two));
    }

    #[test]
    fn the_tail_is_for_an_iphone_only_and_is_never_sent() {
        let p = ImageLink::new();
        let mut h = crate::testutil::Rec::default();
        let incoming = |h: &mut crate::testutil::Rec| {
            let mut payload = j(&format!(
                r#"{{"t":"MESSAGE_UPDATE","d":{}}}"#,
                msg(PNG, "image", PNG).to_json()
            ));
            p.on_event(
                h,
                Event::Dispatch {
                    name: "MESSAGE_UPDATE",
                    payload: &mut payload,
                    extra: &mut Vec::new(),
                },
            );
            payload.str_at(&["d", "content"]).unwrap().to_string()
        };
        let route = "/channels/2/messages/3";
        let edit = EventKind::RestRequest {
            method: "PATCH",
            route,
        };
        assert_eq!(incoming(&mut h), PNG, "before any IDENTIFY");
        for os in crate::iphone::OTHERS {
            // Also after an iPhone was there.
            crate::iphone::identify(&p, "iOS");
            crate::iphone::identify(&p, os);
            assert_eq!(incoming(&mut h), PNG, "{os}");
            assert!(!p.wants(&edit), "{os}");
        }
        crate::iphone::identify(&p, "iOS");
        let shown = incoming(&mut h);
        assert_eq!(shown, format!("{PNG} \u{200b}"));
        assert!(p.wants(&edit));
        for (typed, sent, verdict) in [
            (shown.clone(), PNG.to_string(), Verdict::Changed),
            (
                format!("{shown}cat"),
                format!("{PNG} cat"),
                Verdict::Changed,
            ),
            (
                format!("{shown} cat"),
                format!("{PNG} cat"),
                Verdict::Changed,
            ),
            (
                format!("{shown}\ncat"),
                format!("{PNG}\ncat"),
                Verdict::Changed,
            ),
            ("hello".into(), "hello".into(), Verdict::Pass),
        ] {
            let mut body = Val::map();
            body.set("content", Val::Str(typed));
            let v = p.on_event(
                &mut h,
                Event::RestRequest {
                    method: "PATCH",
                    route,
                    body: Some(&mut body),
                },
            );
            assert_eq!(v, verdict);
            assert_eq!(body.str_at(&["content"]), Some(sent.as_str()));
        }
    }

    #[test]
    fn forwards_and_history_are_covered() {
        let p = ImageLink::new();
        let mut h = crate::testutil::Rec::default();
        let mut payload = j(&format!(
            r#"{{"t":"MESSAGE_CREATE","d":{{"content":"","message_snapshots":[{{"message":{}}}]}}}}"#,
            msg(PNG, "image", PNG).to_json()
        ));
        let mut extra = Vec::new();
        let v = p.on_event(
            &mut h,
            Event::Dispatch {
                name: "MESSAGE_CREATE",
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        assert!(matches!(v, Verdict::Changed));
        let route = "/channels/2/messages?limit=50";
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route
        }));
        let mut body = j(&format!("[{}]", msg(PNG, "gifv", PNG).to_json()));
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body: &mut body,
            },
        );
        assert!(matches!(v, Verdict::Changed));
        assert_eq!(url_of(&body.as_list()[0]), format!("{PNG}#"));
    }
}

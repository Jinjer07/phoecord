//! FakeProfileThemes: profile theme colours hidden in a bio (Vencord: FakeProfileThemes).
//!
//! Ported from Vencord `src/plugins/fakeProfileThemes/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! Vendicated and contributors; itself a port of Alyxia's Vendetta plugin). A user without Nitro
//! writes `[#rrggbb,#rrggbb]` into their bio as invisible "tag" characters (each ASCII character
//! shifted by `0xE0000`, see [`encode`]). This plugin finds that text in the bio of
//! `GET /users/{id}/profile`, fills `theme_colors` with `[primary, accent]` and sets
//! `premium_type` to 2, as Vencord does, because the client shows a theme only on a Nitro profile.
//!
//! Settings (`[plugins.fake_profile_themes]`), as Vencord's:
//! - `nitroFirst` (default `true`): keep the real Nitro colours when a profile has both; `false`
//!   prefers the colours hidden in the bio.
//!
//! Not ported: the colour pickers and the "Copy 3y3" button of Vencord's settings page (UI, Phase 2).
//! [`encode`] is here so the future settings tab and tests share one implementation.
//! Only `user_profile.bio` is read; a per-server bio does not carry a fake theme.
//! Order matters when `no_profile_themes` is also on: it runs after this plugin and removes
//! everyone else's colours, fake ones included, as Vencord does.
//!
//! On an iPhone the old client draws the hidden characters as a row of boxes behind the bio's text,
//! so there they are taken out of other people's bios once read ([`without_theme`]). Your own bio
//! keeps them: the client may save what it was given, and the theme would be gone for everyone.

use crate::iphone::Iphone;
use crate::no_profile_themes::{PROFILES, profile_route};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

pub struct FakeProfileThemes {
    manifest: Manifest,
    iphone: Iphone,
}

impl FakeProfileThemes {
    pub fn new() -> FakeProfileThemes {
        FakeProfileThemes {
            manifest: {
                let mut m = Manifest::new(
                    "fake_profile_themes",
                    "FakeProfileThemes",
                    env!("CARGO_PKG_VERSION"),
                    "Shows profile theme colours that people hide in their bio",
                );
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("FakeProfileThemes".into());
                m
            },
            iphone: Iphone::default(),
        }
    }
}

impl Default for FakeProfileThemes {
    fn default() -> Self {
        Self::new()
    }
}

/// Invisible text for a bio: a space, then `[#primary,#accent]` as tag characters.
#[allow(dead_code)] // used by tests now and by the settings tab in Phase 2
pub fn encode(primary: u32, accent: u32) -> String {
    let message = format!("[#{primary:06x},#{accent:06x}]");
    let encoded: String = message
        .chars()
        .filter(|c| (0x20..=0x7f).contains(&(*c as u32)))
        .filter_map(|c| char::from_u32(c as u32 + 0xE0000))
        .collect();
    format!(" {encoded}")
}

/// The colours hidden in a bio, if any: `[#1-6 hex digits,#1-6 hex digits]` written in tag characters.
pub fn decode(bio: &str) -> Option<[i64; 2]> {
    // Like Vencord's DecodeRegex, the tag characters must follow each other: any other character
    // ends a run, and each run is searched on its own.
    let is_tag = |c: char| (0xE0000..=0xE007F).contains(&(c as u32));
    bio.split(|c: char| !is_tag(c))
        .filter(|run| !run.is_empty())
        .find_map(|run| {
            let ascii: String = run
                .chars()
                .filter_map(|c| char::from_u32(c as u32 - 0xE0000))
                .collect();
            first_pair(&ascii)
        })
}

/// `bio` without the colours hidden in it and the space [`encode`] puts before them; `None` when
/// there are none. Other tag characters stay: the flags of England, Scotland and Wales are made of
/// them.
fn without_theme(bio: &str) -> Option<String> {
    // One ASCII byte for each character, so that a position in one is a position in the other.
    let ascii: String = bio
        .chars()
        .map(|c| match c as u32 {
            tag @ 0xE0000..=0xE007F => (tag - 0xE0000) as u8 as char,
            _ => '\0',
        })
        .collect();
    let mut kept = String::with_capacity(bio.len());
    let mut skip = 0;
    let mut found = false;
    for (i, c) in bio.chars().enumerate() {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let pair = ascii[i..].strip_prefix("[#");
        if let Some(pair) = pair.filter(|p| parse_pair(p).is_some()) {
            // What is left of the pair after `[`: `#`, and up to its `]`.
            skip = 1 + pair.find(']').map_or(0, |end| end + 1);
            found = true;
            if kept.ends_with(' ') {
                kept.pop();
            }
        } else {
            kept.push(c);
        }
    }
    found.then_some(kept)
}

/// Takes the hidden colours out of each bio of a profile answer.
fn clean_bios(body: &mut Val) -> bool {
    let mut changed = false;
    for part in ["user", "user_profile", "guild_member_profile"] {
        let Some(part) = body.get_mut(part) else {
            continue;
        };
        if let Some(bio) = part.str_at(&["bio"]).and_then(without_theme) {
            part.set("bio", Val::Str(bio));
            changed = true;
        }
    }
    changed
}

/// Fills `theme_colors` from the bio. `nitro_first`: not when the profile has real ones.
fn show_theme(body: &mut Val, nitro_first: bool) -> bool {
    let Some(profile) = body.get_mut(PROFILES[0]) else {
        return false;
    };
    let has_nitro_colors = profile
        .get("theme_colors")
        .is_some_and(|c| !matches!(c, Val::Null));
    if nitro_first && has_nitro_colors {
        return false;
    }
    let Some([primary, accent]) = profile.str_at(&["bio"]).and_then(decode) else {
        return false;
    };
    profile.set(
        "theme_colors",
        Val::List(vec![Val::Int(primary), Val::Int(accent)]),
    );
    // Vencord's `premiumType: 2`: without Nitro the client ignores `theme_colors`.
    body.set("premium_type", Val::Int(2));
    true
}

/// `[#` hex `,#` hex `]`, the first occurrence.
fn first_pair(ascii: &str) -> Option<[i64; 2]> {
    let mut rest = ascii;
    while let Some(start) = rest.find("[#") {
        rest = &rest[start + 2..];
        if let Some(colors) = parse_pair(rest) {
            return Some(colors);
        }
    }
    None
}

/// `rrggbb,#rrggbb]…` → both numbers.
fn parse_pair(s: &str) -> Option<[i64; 2]> {
    let (first, rest) = hex_run(s)?;
    let rest = rest.strip_prefix(",#")?;
    let (second, rest) = hex_run(rest)?;
    rest.starts_with(']').then_some([first, second])
}

/// 1–6 hex digits at the start of `s`, and what follows them.
fn hex_run(s: &str) -> Option<(i64, &str)> {
    let n = s.chars().take_while(|c| c.is_ascii_hexdigit()).count();
    if !(1..=6).contains(&n) {
        return None;
    }
    Some((i64::from_str_radix(&s[..n], 16).ok()?, &s[n..]))
}

impl Plugin for FakeProfileThemes {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        Iphone::wants(event)
            || matches!(event, EventKind::RestResponse { method, route }
                if profile_route(method, route).is_some())
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        self.iphone.see(&event);
        let Event::RestResponse {
            method,
            route,
            status: 200,
            body,
        } = event
        else {
            return Verdict::Pass;
        };
        let Some(owner) = profile_route(method, route) else {
            return Verdict::Pass;
        };
        let nitro_first = host
            .setting("nitroFirst")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let mut changed = show_theme(body, nitro_first);
        // Until the gateway says who "me" is, the bio could be your own.
        if self.iphone.is() && host.self_id().is_some_and(|me| me != owner) {
            changed |= clean_bios(body);
        }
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
    use crate::no_profile_themes::NoProfileThemes;
    use crate::testutil::{Cfg, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    fn profile(bio: &str, colors: &str) -> Val {
        let mut v = j(&format!(
            r#"{{"user":{{"id":"7"}},"user_profile":{{"theme_colors":{colors}}}}}"#
        ));
        v.get_mut("user_profile")
            .unwrap()
            .set("bio", Val::Str(bio.into()));
        v
    }

    #[test]
    fn encode_and_decode_round_trip() {
        let bio = format!("hello{}", encode(0xff8800, 0x0a0b0c));
        assert!(bio.chars().skip(5).skip(1).all(|c| (c as u32) >= 0xE0000));
        assert_eq!(decode(&bio), Some([0xff8800, 0x0a0b0c]));
        assert_eq!(decode(&encode(0, 0)), Some([0, 0]));
    }

    #[test]
    fn decode_follows_vencords_regex() {
        let tag = |s: &str| -> String {
            s.chars()
                .map(|c| char::from_u32(c as u32 + 0xE0000).unwrap())
                .collect()
        };
        assert_eq!(decode(&tag("[#fff,#A")), None);
        assert_eq!(decode(&tag("[#fff,#abc]")), Some([0xfff, 0xabc]));
        assert_eq!(decode(&tag("x[#12,#34]y[#56,#78]")), Some([0x12, 0x34]));
        assert_eq!(decode(&tag("[#1234567,#34]")), None);
        assert_eq!(decode(&tag("[#zz,#34]")), None);
        // The brackets must be tag characters; plain text does not count.
        assert_eq!(decode("[#ffffff,#000000]"), None);
        assert_eq!(decode(""), None);
        // Plain text inside the hidden part breaks it, as in Vencord's regex.
        assert_eq!(decode(&format!("{}x{}", tag("[#12,"), tag("#34]"))), None);
        assert_eq!(
            decode(&format!("{}x{}", tag("[#1,"), tag("[#5,#6]"))),
            Some([5, 6])
        );
        // A broken first match does not hide a good second one.
        assert_eq!(decode(&tag("[#gg,#1][#1,#2]")), Some([1, 2]));
    }

    #[test]
    fn matching_rule() {
        let p = FakeProfileThemes::new();
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/7/profile"
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/7"
        }));
        assert!(!p.wants(&EventKind::RestRequest {
            method: "GET",
            route: "/users/7/profile"
        }));
    }

    #[test]
    fn fills_theme_colors_from_the_bio() {
        let chain = Chain::new(vec![Box::new(FakeProfileThemes::new())]);
        let mut host = Cfg::default();
        let mut body = profile(&format!("hi{}", encode(0x112233, 0x445566)), "null");
        let out = chain.rest_response(&mut host, "GET", "/users/7/profile", 200, &mut body);
        assert_eq!(out, Outcome::Changed);
        assert_eq!(
            body.at(&["user_profile", "theme_colors"]),
            Some(&Val::List(vec![Val::Int(0x112233), Val::Int(0x445566)]))
        );
        assert_eq!(body.get("premium_type"), Some(&Val::Int(2)));
    }

    #[test]
    fn nitro_first_decides_a_conflict() {
        let chain = Chain::new(vec![Box::new(FakeProfileThemes::new())]);
        let bio = encode(1, 2);

        let mut host = Cfg::default(); // default: Nitro colours win
        let mut body = profile(&bio, "[9,9]");
        assert_eq!(
            chain.rest_response(&mut host, "GET", "/users/7/profile", 200, &mut body),
            Outcome::Untouched
        );

        let mut host = Cfg::default().with("nitroFirst", Val::Bool(false));
        let mut body = profile(&bio, "[9,9]");
        assert_eq!(
            chain.rest_response(&mut host, "GET", "/users/7/profile", 200, &mut body),
            Outcome::Changed
        );
        assert_eq!(
            body.at(&["user_profile", "theme_colors"]),
            Some(&Val::List(vec![Val::Int(1), Val::Int(2)]))
        );
    }

    #[test]
    fn plain_bios_and_errors_are_untouched() {
        let chain = Chain::new(vec![Box::new(FakeProfileThemes::new())]);
        let mut host = Cfg::default();
        let mut body = profile("just text", "null");
        assert_eq!(
            chain.rest_response(&mut host, "GET", "/users/7/profile", 200, &mut body),
            Outcome::Untouched
        );
        let mut body = profile(&encode(1, 2), "null");
        assert_eq!(
            chain.rest_response(&mut host, "GET", "/users/7/profile", 403, &mut body),
            Outcome::Untouched
        );
    }

    #[test]
    fn only_the_hidden_colours_leave_a_bio() {
        let theme = encode(0xff0000, 0x0000ff);
        let clean = |bio: &str| without_theme(bio);
        assert_eq!(clean(&format!("test{theme}")).as_deref(), Some("test"));
        assert_eq!(clean(&format!("a{theme} b")).as_deref(), Some("a b"));
        assert_eq!(
            clean(&format!("a{theme}\n{theme}é")).as_deref(),
            Some("a\né")
        );
        assert_eq!(clean(theme.trim_start()).as_deref(), Some(""));
        assert_eq!(clean("plain [#ff0000,#0000ff] é"), None);
        assert_eq!(clean(""), None);
        // The flag of England: a black flag and the tag characters of "gbeng" and "cancel".
        let england = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}";
        assert_eq!(clean(england), None);
        assert_eq!(
            clean(&format!("{england}{theme}")).as_deref(),
            Some(england)
        );
    }

    #[test]
    fn the_hidden_colours_leave_other_peoples_bios_on_an_iphone_only() {
        let bio = format!("test{}", encode(1, 2));
        let shown = |p: &FakeProfileThemes, me: Option<u64>, colors: &str| {
            let mut host = Cfg {
                me,
                ..Cfg::default()
            };
            let mut body = profile(&bio, colors);
            body.get_mut("user")
                .unwrap()
                .set("bio", Val::Str(bio.as_str().into()));
            let event = Event::RestResponse {
                method: "GET",
                route: "/users/7/profile",
                status: 200,
                body: &mut body,
            };
            p.on_event(&mut host, event);
            let of = |part| body.str_at(&[part, "bio"]).unwrap().to_string();
            assert_eq!(of("user"), of("user_profile"));
            (
                of("user"),
                body.at(&["user_profile", "theme_colors"]).cloned(),
            )
        };
        let fake = Some(Val::List(vec![Val::Int(1), Val::Int(2)]));

        let p = FakeProfileThemes::new();
        assert_eq!(shown(&p, Some(9), "null"), (bio.clone(), fake.clone()));
        for os in crate::iphone::OTHERS {
            crate::iphone::identify(&p, "iOS");
            crate::iphone::identify(&p, os);
            assert_eq!(shown(&p, Some(9), "null"), (bio.clone(), fake.clone()));
        }
        crate::iphone::identify(&p, "iOS");
        assert_eq!(shown(&p, Some(9), "null"), ("test".into(), fake.clone()));
        // Real Nitro colours win, and the boxes go all the same.
        let nitro = Some(Val::List(vec![Val::Int(9), Val::Int(9)]));
        assert_eq!(shown(&p, Some(9), "[9,9]"), ("test".into(), nitro));
        // Your own bio, or one that could be.
        assert_eq!(shown(&p, Some(7), "null"), (bio.clone(), fake.clone()));
        assert_eq!(shown(&p, None, "null"), (bio.clone(), fake));
    }

    #[test]
    fn with_no_profile_themes_nobody_elses_fake_theme_shows() {
        let chain = Chain::new(vec![
            Box::new(FakeProfileThemes::new()),
            Box::new(NoProfileThemes::new()),
        ]);
        let mut host = Cfg {
            me: Some(1),
            ..Cfg::default()
        };
        let mut body = profile(&encode(1, 2), "null");
        chain.rest_response(&mut host, "GET", "/users/7/profile", 200, &mut body);
        assert_eq!(body.at(&["user_profile", "theme_colors"]), Some(&Val::Null));
    }
}

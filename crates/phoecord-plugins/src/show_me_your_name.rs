//! ShowMeYourName: the username next to a nickname (Vencord: ShowMeYourName).
//!
//! Adapted from Vencord `src/plugins/showMeYourName/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 rini; authors Rini, TheKodeToad, rae). Vencord rewrites the author's name in a message
//! header as the username and, after it in a quieter style, the name shown (or the other way
//! round), when the two differ.
//!
//! Here the plugin feeds [`shared_names`] (what users are called, from the gateway) and keeps its
//! settings there; [`text`] says what to draw for one name. The loader draws it where Vencord
//! does, at a message's author (task 2.3.13). Traffic is never changed.
//!
//! Settings (`[plugins.show_me_your_name]`), as in Vencord: `mode` (`0` username then the name
//! shown, `1` the name shown then username, `2` username only, `3` the name shown only) and
//! `displayNames` (the display name instead of the username). Not ported: `inReplies` (replies
//! are not drawn by PhoeCord), `friendNicknames` and the streamer-mode shortening.

use crate::names::{Names, Who, shared_names};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::Arc;

const PLUGIN_ID: &str = "show_me_your_name";

/// The order of the two names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Username, then the name shown (Vencord's default).
    #[default]
    UserNick,
    /// The name shown, then the username.
    NickUser,
    /// The username alone.
    User,
    /// The name shown alone.
    Nick,
}

impl Mode {
    fn from_val(v: Option<Val>) -> Mode {
        match v.as_ref().and_then(Val::as_i64) {
            Some(1) => Mode::NickUser,
            Some(2) => Mode::User,
            Some(3) => Mode::Nick,
            _ => Mode::UserNick,
        }
    }
}

/// The plugin's settings, as it last read them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    /// The display name stands for the username.
    pub display_names: bool,
}

impl Options {
    pub fn read(host: &dyn Host) -> Options {
        Options {
            mode: Mode::from_val(host.setting("mode")),
            display_names: host
                .setting("displayNames")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }
    }
}

/// A name as this plugin draws it: `first`, then `second` in a quieter style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameText {
    pub first: String,
    pub second: Option<String>,
}

/// What to draw for `who`, as Vencord does: the two names only when they differ (case aside),
/// else the name shown (in every mode but [`Mode::User`]).
pub fn text(who: &Who, options: Options) -> NameText {
    let shown = who.shown();
    let user = if options.display_names {
        who.user
            .global_name
            .as_deref()
            .unwrap_or(&who.user.username)
    } else {
        &who.user.username
    };
    let same = shown.to_lowercase() == user.to_lowercase();
    let (first, second) = match options.mode {
        _ if same && options.mode != Mode::User => (shown, None),
        Mode::UserNick => (user, Some(shown)),
        Mode::NickUser => (shown, Some(user)),
        Mode::Nick => (shown, None),
        Mode::User => (user, None),
    };
    NameText {
        first: first.to_string(),
        second: second.map(str::to_string),
    }
}

pub struct ShowMeYourName {
    manifest: Manifest,
    names: Arc<Names>,
}

impl ShowMeYourName {
    pub fn new() -> ShowMeYourName {
        ShowMeYourName::with_model(shared_names())
    }

    /// The plugin, keeping what it learns in `names`.
    pub fn with_model(names: Arc<Names>) -> ShowMeYourName {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ShowMeYourName",
            env!("CARGO_PKG_VERSION"),
            "Show usernames next to nicknames",
        );
        m.authors = vec!["Rini".into(), "TheKodeToad".into(), "rae".into()];
        m.vencord = Some("ShowMeYourName".into());
        ShowMeYourName { manifest: m, names }
    }
}

impl Default for ShowMeYourName {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ShowMeYourName {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if crate::state::is_one_of(name, crate::names::EVENTS))
    }

    /// The names come from the gateway: without this the loader never decodes it and the
    /// model stays empty.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event {
            self.names.set_show_me_your_name(Options::read(host));
            self.names.observe(name, payload);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::User;

    fn who(username: &str, global: Option<&str>, nick: Option<&str>) -> Who {
        Who {
            user: User {
                username: username.into(),
                global_name: global.map(str::to_string),
            },
            nick: nick.map(str::to_string),
        }
    }

    fn opts(mode: Mode, display_names: bool) -> Options {
        Options {
            mode,
            display_names,
        }
    }

    #[test]
    fn the_two_names_in_the_order_of_the_mode() {
        let w = who("bob", Some("Bob B"), Some("Bobby"));
        let t = text(&w, opts(Mode::UserNick, false));
        assert_eq!(
            (t.first.as_str(), t.second.as_deref()),
            ("bob", Some("Bobby"))
        );
        let t = text(&w, opts(Mode::NickUser, false));
        assert_eq!(
            (t.first.as_str(), t.second.as_deref()),
            ("Bobby", Some("bob"))
        );
        let t = text(&w, opts(Mode::User, false));
        assert_eq!((t.first.as_str(), t.second), ("bob", None));
        let t = text(&w, opts(Mode::NickUser, true));
        assert_eq!(t.second.as_deref(), Some("Bob B"));
    }

    #[test]
    fn one_name_when_both_are_the_same_case_aside() {
        let w = who("bob", None, Some("Bob"));
        let t = text(&w, opts(Mode::UserNick, false));
        assert_eq!(
            (t.first.as_str(), t.second),
            ("Bob", None),
            "the name shown"
        );
        let t = text(&w, opts(Mode::User, false));
        assert_eq!((t.first.as_str(), t.second), ("bob", None));
        let t = text(&who("bob", None, Some("Bobby")), opts(Mode::Nick, false));
        assert_eq!((t.first.as_str(), t.second), ("Bobby", None));
    }

    #[test]
    fn the_settings_are_read_and_kept_in_the_model() {
        let names = Arc::new(Names::default());
        let plugin = ShowMeYourName::with_model(names.clone());
        let mut host = crate::testutil::Cfg::default()
            .with("mode", Val::Int(1))
            .with("displayNames", Val::Bool(true));
        let mut payload = crate::testutil::j(r#"{"user":{"id":"1","username":"me"}}"#);
        let mut extra = Vec::new();
        plugin.on_event(
            &mut host,
            Event::Dispatch {
                name: "READY",
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        assert_eq!(names.show_me_your_name(), Some(opts(Mode::NickUser, true)));
    }
}

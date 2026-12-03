//! RoleColorEverywhere: a member's role colour where Discord leaves the name plain (Vencord:
//! RoleColorEverywhere).
//!
//! Adapted from Vencord `src/plugins/roleColorEverywhere/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) 2022 Vendicated and contributors; authors KingFish, lewisakura, AutumnVN, Kyuuhachi,
//! jamesbt365). Vencord adds the member's highest coloured role's colour in mentions, the member
//! list's role headers, voice channels and other lists.
//!
//! Here the plugin feeds [`shared_names`] (roles and their colours, from the gateway) and keeps
//! its settings there; [`color`] says which colour a name gets. The loader draws it where a name
//! is (task 2.3.13). Traffic is never changed.
//!
//! Setting (`[plugins.role_color_everywhere]`), as in Vencord: `chatMentions` (on). Not ported:
//! `memberList` (role headers, which PhoeCord does not draw; the client colours the member
//! list's names itself), `voiceUsers`, `reactorsList`, `pollResults` (lists PhoeCord does not
//! draw), `colorChatMessages` and `messageSaturation`.

use crate::names::{Names, Place, shared_names};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use std::sync::Arc;

const PLUGIN_ID: &str = "role_color_everywhere";

/// The plugin's settings, as it last read them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub chat_mentions: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            chat_mentions: true,
        }
    }
}

impl Options {
    pub fn read(host: &dyn Host) -> Options {
        Options {
            chat_mentions: host
                .setting("chatMentions")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
        }
    }
}

/// The colour (`0xRRGGBB`) of `user`'s name at `place` on server `guild`: their highest coloured
/// role's, in a mention when the setting says so. `None` anywhere else (the client colours an
/// author and a member-list name itself), outside a server, or when none of their roles has a
/// colour.
pub fn color(
    names: &Names,
    options: Options,
    place: Place,
    guild: Option<u64>,
    user: u64,
) -> Option<u32> {
    let on = match place {
        Place::Mention => options.chat_mentions,
        Place::Chat | Place::MemberList | Place::DmHeader => false,
    };
    if !on {
        return None;
    }
    names.role_color(guild?, user)
}

pub struct RoleColorEverywhere {
    manifest: Manifest,
    names: Arc<Names>,
}

impl RoleColorEverywhere {
    pub fn new() -> RoleColorEverywhere {
        RoleColorEverywhere::with_model(shared_names())
    }

    /// The plugin, keeping what it learns in `names`.
    pub fn with_model(names: Arc<Names>) -> RoleColorEverywhere {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "RoleColorEverywhere",
            env!("CARGO_PKG_VERSION"),
            "Role colours on mentions",
        );
        m.authors = vec![
            "KingFish".into(),
            "lewisakura".into(),
            "AutumnVN".into(),
            "Kyuuhachi".into(),
            "jamesbt365".into(),
        ];
        m.vencord = Some("RoleColorEverywhere".into());
        RoleColorEverywhere { manifest: m, names }
    }
}

impl Default for RoleColorEverywhere {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for RoleColorEverywhere {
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
            self.names.set_role_color_everywhere(Options::read(host));
            self.names.observe(name, payload);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    const G: u64 = 100_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;

    fn names() -> Names {
        let names = Names::default();
        names.observe(
            "GUILD_CREATE",
            &j(&format!(
                r#"{{"id":"{G}","owner_id":"{BOB}","roles":[{{"id":"301","color":16711680,"position":1}}],
                   "members":[{{"user":{{"id":"{BOB}","username":"bob"}},"roles":["301"]}}]}}"#
            )),
        );
        names
    }

    #[test]
    fn a_mention_gets_the_role_colour_when_the_setting_says() {
        let names = names();
        let on = Options::default();
        assert_eq!(
            color(&names, on, Place::Mention, Some(G), BOB),
            Some(0xff0000)
        );
        assert_eq!(color(&names, on, Place::MemberList, Some(G), BOB), None);
        assert_eq!(color(&names, on, Place::Chat, Some(G), BOB), None);
        assert_eq!(color(&names, on, Place::Mention, None, BOB), None);
        let off = Options {
            chat_mentions: false,
        };
        assert_eq!(color(&names, off, Place::Mention, Some(G), BOB), None);
    }
}

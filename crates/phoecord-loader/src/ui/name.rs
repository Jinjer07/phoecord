//! How a user's name is drawn (task 2.3.13), as plain data: what the name plugins change about
//! one name in one place. The hooks on the renders that draw names (`RowView`, `MemberRowView`,
//! the DM header, mentions) ask [`style`] and draw what it says.
//!
//! The plugins and the model they fill are in `phoecord_plugins`: [`Names`] (what users are
//! called, role colours, owners, from the gateway), and per plugin what it does with them:
//!
//! * ShowMeYourName ([`show_me_your_name::text`]): the text, at a message's author only, as
//!   Vencord does;
//! * RoleColorEverywhere ([`role_color_everywhere::color`]): the colour, in mentions;
//! * ForceOwnerCrown ([`force_owner_crown::crown`]): a crown after the name, in the member list.
//!
//! In chat the author's name is rewritten in place ([`chat_name`], drawn by
//! `hooks::chat_name`), as one line of text ([`plain`]).
//!
//! A plugin counts when it was on at start ([`On`]), like the loader's other surfaces; its
//! settings are the ones it last read, so a change applies at the next draw.

use phoecord_plugins::names::{Names, Place};
use phoecord_plugins::show_me_your_name::{self, NameText};
use phoecord_plugins::{force_owner_crown, role_color_everywhere};

/// Which name plugins were on at start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct On {
    pub show_me_your_name: bool,
    pub role_color_everywhere: bool,
    pub force_owner_crown: bool,
}

impl On {
    /// Whether any of them is on: without one, no name surface is hooked.
    pub fn any(self) -> bool {
        self.show_me_your_name || self.role_color_everywhere || self.force_owner_crown
    }
}

/// A mark drawn after a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// The server owner's crown (ForceOwnerCrown).
    Crown,
}

impl Icon {
    /// The glyph drawn for the icon: text, not the client's own image.
    pub fn glyph(self) -> &'static str {
        match self {
            Icon::Crown => "👑",
        }
    }
}

/// What the plugins change about one name; everything `None` or empty leaves the client's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameStyle {
    /// The text in place of the name: `first`, then `second` quieter.
    pub text: Option<NameText>,
    /// The colour (`0xRRGGBB`) in place of the name's own.
    pub color: Option<u32>,
    /// Marks after the name, in order.
    pub icons: Vec<Icon>,
}

impl NameStyle {
    /// Whether nothing changes.
    pub fn is_plain(&self) -> bool {
        self.text.is_none() && self.color.is_none() && self.icons.is_empty()
    }
}

/// What the plugins that were on at start change about `user`'s name at `place`, on server
/// `guild` (`None` outside one). A user `names` never saw keeps their text.
pub fn style(names: &Names, on: On, place: Place, guild: Option<u64>, user: u64) -> NameStyle {
    let mut style = NameStyle::default();
    if on.show_me_your_name
        && place == Place::Chat
        && let Some(who) = names.who(guild, user)
    {
        let options = names.show_me_your_name().unwrap_or_default();
        style.text = Some(show_me_your_name::text(&who, options));
    }
    if on.role_color_everywhere {
        let options = names.role_color_everywhere().unwrap_or_default();
        style.color = role_color_everywhere::color(names, options, place, guild, user);
    }
    if on.force_owner_crown && force_owner_crown::crown(names, place, guild, user) {
        style.icons.push(Icon::Crown);
    }
    style
}

/// A name as one line of plain text: `first`, then `second` in brackets. The client's name
/// element has one style, so Vencord's quieter second name is drawn as `first (second)`.
pub fn plain(text: &NameText) -> String {
    match &text.second {
        Some(second) => format!("{} ({second})", text.first),
        None => text.first.clone(),
    }
}

/// What ShowMeYourName draws in place of a message author's name the client shows as `shown`,
/// when it was on at start; `None` to leave the name as it is (the plugin was off, `shown` is
/// none of the author's names, or nothing changes). The row gives the author, not the server,
/// so which nickname it is comes from `shown` ([`Names::who_named`]).
pub fn chat_name(names: &Names, on: On, author: u64, shown: &str) -> Option<String> {
    if !on.show_me_your_name {
        return None;
    }
    let who = names.who_named(author, shown)?;
    let options = names.show_me_your_name().unwrap_or_default();
    let line = plain(&show_me_your_name::text(&who, options));
    (line != shown).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::Val;

    const G: u64 = 100_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;
    const STRANGER: u64 = 200_000_000_000_000_009;

    fn names() -> Names {
        let names = Names::default();
        let json = format!(
            r#"{{"id":"{G}","owner_id":"{BOB}",
               "roles":[{{"id":"301","color":16711680,"position":1}}],
               "members":[{{"user":{{"id":"{BOB}","username":"bob"}},"nick":"Bobby","roles":["301"]}}]}}"#
        );
        let payload = Val::from_json(serde_json::from_str(&json).unwrap());
        names.observe("GUILD_CREATE", &payload);
        names
    }

    const ALL: On = On {
        show_me_your_name: true,
        role_color_everywhere: true,
        force_owner_crown: true,
    };

    #[test]
    fn each_place_gets_what_its_plugins_change() {
        let names = names();
        let chat = style(&names, ALL, Place::Chat, Some(G), BOB);
        let text = chat.text.unwrap();
        assert_eq!(
            (text.first.as_str(), text.second.as_deref()),
            ("bob", Some("Bobby"))
        );
        assert_eq!(chat.color, None, "the client colours an author itself");
        assert!(chat.icons.is_empty());

        let mention = style(&names, ALL, Place::Mention, Some(G), BOB);
        assert_eq!(mention.color, Some(0xff0000));
        assert!(mention.text.is_none());

        let list = style(&names, ALL, Place::MemberList, Some(G), BOB);
        assert_eq!(list.icons, [Icon::Crown]);
        assert!(list.text.is_none() && list.color.is_none());

        assert!(style(&names, ALL, Place::DmHeader, None, BOB).is_plain());
    }

    #[test]
    fn plugins_that_were_off_and_users_never_seen_change_nothing() {
        let names = names();
        for place in [Place::Chat, Place::Mention, Place::MemberList] {
            assert!(style(&names, On::default(), place, Some(G), BOB).is_plain());
            assert!(style(&names, ALL, place, Some(G), STRANGER).is_plain());
        }
        assert!(!On::default().any());
        assert!(ALL.any());
    }

    #[test]
    fn the_author_in_chat_gets_both_names_in_one_line() {
        let names = names();
        let on = On {
            show_me_your_name: true,
            ..On::default()
        };
        assert_eq!(
            chat_name(&names, on, BOB, "Bobby").as_deref(),
            Some("bob (Bobby)")
        );
        assert_eq!(chat_name(&names, On::default(), BOB, "Bobby"), None);
        assert_eq!(chat_name(&names, on, BOB, "someone else"), None);
        assert_eq!(chat_name(&names, on, STRANGER, "Bobby"), None);
        // Username only, no nickname: the same name, nothing to change.
        assert_eq!(chat_name(&names, on, BOB, "bob"), None);
    }
}

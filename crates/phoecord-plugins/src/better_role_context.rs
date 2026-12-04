//! BetterRoleContext: more entries in a role's context menu (Vencord: BetterRoleContext).
//!
//! Ported from Vencord `src/plugins/betterRoleContext/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; authors Ven, goodbee, nightmaresan). Vencord adds to the role
//! menu (a role in the user profile or the member list): "Copy Role Color" (the role's colour as `#rrggbb`, when
//! it has one), "View Role Icon" (the role's icon in the image viewer, in the format of the
//! `roleIconFileFormat` setting: png, webp or jpg, png by default), "Copy Role ID", and, with
//! the right permissions, "Edit Role" and "View Role Members".
//!
//! Here (task 2.4.14) the actions are the functions below ([`entries`], [`run`]), run on a role
//! as Discord sends it (`id`, `color` or `colors.primary_color`, `icon`). Phoenix has no role
//! menu: task 2.3.11's menus are the message, user, channel and server ones, so no entry is shown
//! yet and the plugin reacts to nothing; the setting is kept for when one exists. Not ported:
//! "Edit Role" and "View Role Members", which open Discord's own server settings and member
//! list, which a plugin cannot open on Phoenix.

use crate::outside;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "better_role_context";

/// The formats `roleIconFileFormat` offers, the first being the default.
pub const ICON_FORMATS: [&str; 3] = ["png", "webp", "jpg"];

/// An entry of a role's menu (Vencord's item ids are `vc-copy-role-color`, `vc-view-role-icon` and
/// `vc-better-role-context-copy-role-id`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    CopyColor,
    ViewIcon,
    CopyId,
}

impl Entry {
    /// The label's key in the plugin's strings.
    pub fn label(self) -> &'static str {
        match self {
            Entry::CopyColor => "menu-copy-role-color",
            Entry::ViewIcon => "menu-view-role-icon",
            Entry::CopyId => "menu-copy-role-id",
        }
    }
}

/// `role`'s colour as `#rrggbb`; `None` when it has none (0, as Discord sends "no colour").
pub fn color_string(role: &Val) -> Option<String> {
    let colour = role
        .at(&["colors", "primary_color"])
        .and_then(Val::as_i64)
        .or_else(|| role.get("color").and_then(Val::as_i64))
        .filter(|&c| c > 0)?;
    Some(format!("#{:06x}", colour & 0xff_ffff))
}

/// The format `roleIconFileFormat` names; anything else is png.
fn icon_format(host: &dyn Host) -> &'static str {
    host.setting("roleIconFileFormat")
        .and_then(|v| ICON_FORMATS.into_iter().find(|f| v.as_str() == Some(*f)))
        .unwrap_or(ICON_FORMATS[0])
}

/// The link of `role`'s icon in `format`; `None` when it has no icon.
pub fn icon_url(role: &Val, format: &str) -> Option<String> {
    let id = role.id_at(&["id"])?;
    let icon = role.str_at(&["icon"]).filter(|i| !i.is_empty())?;
    Some(format!(
        "https://cdn.discordapp.com/role-icons/{id}/{icon}.{format}"
    ))
}

/// The entries `role`'s menu gets, in Vencord's order.
pub fn entries(role: &Val) -> Vec<Entry> {
    let mut out = Vec::new();
    if color_string(role).is_some() {
        out.push(Entry::CopyColor);
    }
    if icon_url(role, ICON_FORMATS[0]).is_some() {
        out.push(Entry::ViewIcon);
    }
    if role.id_at(&["id"]).is_some() {
        out.push(Entry::CopyId);
    }
    out
}

/// What `entry` does for `role`: the colour goes to the clipboard, the icon to the browser; each
/// is shown as a notification where that cannot be done.
pub fn run(host: &mut dyn Host, entry: Entry, role: &Val) {
    let title = host.t(entry.label(), &[]);
    match entry {
        Entry::CopyColor => {
            if let Some(colour) = color_string(role) {
                outside::copy_or_tell(host, &title, &colour);
            }
        }
        Entry::ViewIcon => {
            if let Some(url) = icon_url(role, icon_format(host)) {
                outside::open_or_tell(host, &title, &url);
            }
        }
        Entry::CopyId => {
            if let Some(id) = role.id_at(&["id"]) {
                outside::copy_or_tell(host, &title, &id.to_string());
            }
        }
    }
}

pub struct BetterRoleContext {
    manifest: Manifest,
}

impl BetterRoleContext {
    pub fn new() -> BetterRoleContext {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterRoleContext",
            env!("CARGO_PKG_VERSION"),
            "Adds options to copy role color / edit role / view role icon when right clicking roles in the user profile or in the member list",
        );
        m.authors = vec!["Ven".into(), "goodbee".into(), "nightmaresan".into()];
        m.vencord = Some("BetterRoleContext".into());
        BetterRoleContext { manifest: m }
    }
}

impl Default for BetterRoleContext {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterRoleContext {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// No role menu on Phoenix yet: nothing to react to.
    fn wants(&self, _: &EventKind) -> bool {
        false
    }

    fn on_event(&self, _: &mut dyn Host, _: Event<'_>) -> Verdict {
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    #[test]
    fn a_roles_colour_and_icon() {
        let role = j(r#"{"id":"300","color":15158332,"icon":"abc123"}"#);
        assert_eq!(color_string(&role).as_deref(), Some("#e74c3c"));
        let gradient =
            j(r#"{"id":"301","color":1,"colors":{"primary_color":255,"secondary_color":0}}"#);
        assert_eq!(color_string(&gradient).as_deref(), Some("#0000ff"));
        assert_eq!(color_string(&j(r#"{"id":"302","color":0}"#)), None);
        assert_eq!(
            icon_url(&role, "webp").as_deref(),
            Some("https://cdn.discordapp.com/role-icons/300/abc123.webp")
        );
        assert_eq!(icon_url(&j(r#"{"id":"300","icon":null}"#), "png"), None);
        assert_eq!(
            entries(&role),
            [Entry::CopyColor, Entry::ViewIcon, Entry::CopyId]
        );
        assert_eq!(entries(&j(r#"{"id":"1","color":0}"#)), [Entry::CopyId]);
    }

    #[test]
    fn the_entries_copy_the_colour_and_open_the_icon_in_the_chosen_format() {
        let role = j(r#"{"id":"300","color":15158332,"icon":"abc123"}"#);
        let mut host = Rec::default();
        // No clipboard or browser in tests: each is shown instead.
        run(&mut host, Entry::CopyColor, &role);
        run(&mut host, Entry::ViewIcon, &role);
        run(&mut host, Entry::CopyId, &role);
        host.settings
            .insert("roleIconFileFormat".into(), Val::Str("jpg".into()));
        run(&mut host, Entry::ViewIcon, &role);
        host.settings
            .insert("roleIconFileFormat".into(), Val::Str("gif".into()));
        run(&mut host, Entry::ViewIcon, &role);
        let shown: Vec<&str> = host.notes.iter().map(|(_, b)| b.as_str()).collect();
        assert_eq!(
            shown,
            [
                "#e74c3c",
                "https://cdn.discordapp.com/role-icons/300/abc123.png",
                "300",
                "https://cdn.discordapp.com/role-icons/300/abc123.jpg",
                "https://cdn.discordapp.com/role-icons/300/abc123.png",
            ]
        );
        assert_eq!(host.notes[0].0, "Copy Role Color");
        assert!(!BetterRoleContext::new().wants(&EventKind::Ui {
            name: "menu_action"
        }));
    }
}

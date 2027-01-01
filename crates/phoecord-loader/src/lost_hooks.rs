//! The card after a Discord update: which of the user's plugins are off, or work only in part,
//! because hooks were not found on this build.
//!
//! Every hook that stays out already says so in `loader.log`. [`heard`] sees each of those lines
//! and keeps what stands before the colon: a plugin's id, or a surface of [`SURFACES`] that
//! several plugins draw on (or a part of PhoeCord the user switches on). A test reads the loader's sources, so a new
//! "off" line needs an entry here. A line about a choice (a skip, a setting, a part another OS does not
//! have) is left out.
//!
//! [`start`]'s thread shows one card per start, only when the running build is one this PhoeCord
//! does not know ([`new_build`]: on a known build a missing hook is not Discord's update) and at
//! least one plugin that is on lost something. The card is a plugin card of [`crate::ui::modal`];
//! where no card can be drawn, the system's notification says it.
//!
//! For a live look: `PHOECORD_LOST_TEST=1` shows the card on any build and counts the parts
//! `PHOECORD_SKIP` leaves out.

use crate::log::Logger;
use crate::supported::Manifest;
use crate::ui::modal::{Outgoing, SharedSink};
use crate::ui::system::{Desktop, System as _};
use phoecord_core::modal::ButtonTone;
use phoecord_core::{Modal, ModalButton, ModalItem};
use phoecord_i18n::{Args, Localizer};
use phoecord_transport::config::{Config, Paths};
use phoecord_transport::modal::ModalSink as _;
use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The environment variable of a live look.
pub const TEST: &str = "PHOECORD_LOST_TEST";

/// Who the card belongs to: not a plugin, so what the user does with it comes to [`own`].
const OWNER: &str = "phoecord.lost_hooks";
const CARD: &str = "lost-hooks";
/// The most plugins the card names; the rest are counted.
const NAMED: usize = 12;
/// How often the lines heard are looked at.
const POLL: Duration = Duration::from_secs(1);
/// How long no new line has to come before the card is made.
const QUIET: Duration = Duration::from_secs(8);
/// How long the card has to be possible. Then the system's notification says it.
const NO_WINDOW: Duration = Duration::from_secs(60);
/// After this long nothing more is waited for: hooks go in at the start.
const GIVE_UP: Duration = Duration::from_secs(10 * 60);

/// The builds the site lists as supported: the file a release changes when it adds one.
const BUILDS: &str = include_str!("../../../site/src/lib/builds.ts");

/// Plugins with an entry in a right-click menu.
const MENU: &[&str] = &[
    "copy_emoji_markdown",
    "copy_file_contents",
    "copy_user_urls",
    "direct_file_download",
    "expression_manager",
    "message_logger",
    "permissions_viewer",
    "pin_dms",
    "quick_mention",
    "quick_reply",
    "reverse_image_search",
    "review_db",
    "silent_delete",
    "translate",
    "view_icons",
    "view_raw",
    "voice_download",
    "voice_messages",
];
/// Plugins that open a window of their own.
const MODAL: &[&str] = &[
    "anti_rickroll",
    "better_role_context",
    "better_sessions",
    "bigger_stream_preview",
    "copy_file_contents",
    "decor",
    "edit_users",
    "experiments",
    "export_messages",
    "expression_manager",
    "file_upload",
    "font_loader",
    "full_search_context",
    "global_badges",
    "hide_channels",
    "hide_messages",
    "image_filename",
    "image_zoom",
    "implicit_relationships",
    "message_logger",
    "pause_invites_forever",
    "pdf_preview",
    "permission_free_will",
    "permissions_viewer",
    "pin_dms",
    "grammar_check",
    "preview_message",
    "quest_master",
    "replace_google_search",
    "reverse_image_search",
    "review_db",
    "rmcord",
    "sort_friend_requests",
    "status_presets",
    "translate",
    "view_icons",
    "voice_channel_log",
    "voice_chat_utilities",
    "voice_messages",
    "voice_time_machine",
    "volume_booster",
    "wait_for_slot",
];
const CHAT_BAR: &[&str] = &[
    "fake_deafen",
    "quick_reply",
    "silent_message_toggle",
    "silent_typing",
    "spoiler_mode",
    "translate",
    "voice_messages",
];
const MESSAGE_ROWS: &[&str] = &[
    "anti_rickroll",
    "edit_users",
    "fake_nitro",
    "irc_colors",
    "message_latency",
    "message_logger",
    "reply_timestamp",
    "shiki_codeblocks",
    "show_timeout_duration",
    "staff_tags",
    "timezone_db",
    "translate",
    "user_messages_pronouns",
    "who_reacted",
];
const NAMES: &[&str] = &[
    "better_activities",
    "force_owner_crown",
    "show_hidden_things",
    "show_me_your_name",
];
const TYPING: &[&str] = &["no_typing_animation", "typing_tweaks"];

/// What the card names besides plugins: PhoeCord's own parts the user switches on.
const ICON_PACK: &str = "icon_pack";
const QUICK_TOGGLES: &str = crate::ui::account::ID;
const TOOLBOX: &str = crate::ui::toolbox::ID;
#[cfg(test)]
const FEATURES: &[&str] = &[ICON_PACK, QUICK_TOGGLES, TOOLBOX];

/// What a line's start stands for when it is not a plugin's id.
const SURFACES: &[(&str, &[&str])] = &[
    ("account panel profile", &["account_panel_server_profile"]),
    ("account panel surface", &[QUICK_TOGGLES]),
    ("attachment size", &["fix_images_quality"]),
    ("avatar clicks", &["view_icons"]),
    ("banner clicks", &["view_icons"]),
    ("call timer", &["call_timer"]),
    ("voice ping", &["voice_ping"]),
    ("character counter", &["character_counter"]),
    (
        "chat and menu hooks",
        &[
            "better_gif_picker",
            "better_role_context",
            "better_search",
            "sticker_server_icons",
        ],
    ),
    ("chat bar", CHAT_BAR),
    ("context menu", MENU),
    ("dm name", &["user_voice_show"]),
    ("edit box", &["add_attachments"]),
    ("emoji set", &["emoji_set"]),
    (
        "frame_scripts",
        &["better_youtube_embeds", "fix_spotify_embeds"],
    ),
    ("gateway observer", phoecord_plugins::OBSERVER_PLUGINS),
    ("gif provider selector", &["gif_provider_switcher"]),
    ("icon pack", &[ICON_PACK]),
    ("image zoom", &["image_zoom"]),
    ("lists", &["pin_dms"]),
    ("media buttons", &["picture_in_picture", "voice_download"]),
    ("member count", &["member_count"]),
    (
        "member nodes",
        &["platform_indicators", "staff_tags", "user_voice_show"],
    ),
    ("member rows", &["platform_indicators"]),
    (
        "message header",
        &[
            "edit_users",
            "irc_colors",
            "staff_tags",
            "user_messages_pronouns",
        ],
    ),
    ("message bodies", &["message_logger"]),
    ("message row clicks", &["message_click_actions"]),
    ("message rows", MESSAGE_ROWS),
    ("modal", MODAL),
    ("names", NAMES),
    (
        "open server",
        &[
            "account_panel_server_profile",
            "force_owner_crown",
            "show_hidden_things",
            "staff_tags",
        ],
    ),
    ("owner crown", &["force_owner_crown"]),
    (
        "panel buttons",
        &["game_activity_toggle", "voice_time_machine"],
    ),
    (
        "panel stack",
        &[
            "game_activity_toggle",
            "spotify_controls",
            "voice_time_machine",
        ],
    ),
    ("phones in every status", &["platform_indicators"]),
    (
        "picture_hook",
        &[
            "always_animate",
            "decor",
            "edit_users",
            "sticker_server_icons",
            "usrbg",
        ],
    ),
    ("message draft", &["preview_message", "grammar_check"]),
    ("profile backgrounds", &["usrbg"]),
    ("profile surface", crate::ui::profile::PLUGINS),
    ("quest card", &["hide_nitro_clutter"]),
    ("radial status", &["radial_status"]),
    ("reply_ping", &["no_reply_mention"]),
    ("role dots", &["better_role_dot"]),
    ("role pills button", &["permissions_viewer"]),
    ("role_color_header", &["role_color_everywhere"]),
    ("role_color_voice", &["role_color_everywhere"]),
    ("role_color_voice_list", &["role_color_everywhere"]),
    (
        "server list",
        &["read_all_notifications_button", "server_list_indicators"],
    ),
    ("server grid", &["better_folders"]),
    ("server row", &["horizontal_server_list"]),
    ("shortcuts", &["quick_reply", "voice_time_machine"]),
    ("sidebar widths", &["better_folders", "collapsible_ui"]),
    ("sounds", &["custom_sounds"]),
    ("spotify player", &["spotify_controls"]),
    ("stream codecs", &["stream_codec_selector"]),
    ("streamer mode", &["streamer_mode_on_stream"]),
    ("theme", &["client_theme"]),
    (
        "title bar buttons",
        &["channel_tabs", "collapsible_ui", "quest_master", "rmcord"],
    ),
    ("toolbox surface", &[TOOLBOX]),
    ("typing line", TYPING),
    ("typing rows", &["typing_indicator"]),
    ("voice icon", &["user_voice_show"]),
    ("volume booster", &["volume_booster"]),
];

/// The surfaces a view's wrap draws (`view wrap: <signature> off`), by the signature's start. A
/// further copy of a render (`_2`) that a build does not have is not a loss.
const VIEWS: &[(&str, &[&str])] = &[
    (
        "account_panel",
        &[
            "account panel profile",
            "account panel surface",
            "call timer",
            "panel buttons",
            "spotify player",
        ],
    ),
    (
        "app",
        &[
            "account panel profile",
            "modal",
            "streamer mode",
            "title bar buttons",
        ],
    ),
    ("avatar", &["avatar clicks", "radial status"]),
    ("banner", &["avatar clicks"]),
    ("channel_row", &["typing rows"]),
    (
        "composer",
        &[
            "character counter",
            "chat bar",
            "message draft",
            "message row clicks",
            "shortcuts",
        ],
    ),
    ("dm_row", &["lists", "dm name", "voice icon"]),
    ("edit_field", &["edit box"]),
    ("full_profile", &["profile backgrounds"]),
    ("gif_picker", &["gif provider selector"]),
    ("layer_host", &["modal"]),
    ("media_viewer", &["image zoom"]),
    ("member_row", &["member rows", "names", "voice icon"]),
    ("message_body", &["message bodies"]),
    ("message_row", &["message rows", "message row clicks"]),
    ("profile_roles", &["role pills button", "role dots"]),
    ("profile", &["profile surface"]),
    ("quest_bar", &["quest card"]),
    ("quest_bar_bounty", &["quest card"]),
    ("server_tooltip", &["member count"]),
    ("status_bubble", &["radial status"]),
    ("typing", &["typing line"]),
    ("video_player", &["media buttons"]),
    ("voice_message", &["media buttons"]),
    ("window_chrome", &["title bar buttons", "toolbox surface"]),
];

/// A line with one of these is about a choice or a platform, not about Discord's build.
const NOT_DISCORD: &[&str] = &[
    "PHOECORD_",
    "skipped",
    "not run on a Mac",
    "not readable",
    "not started by",
    "Windows only",
    "Windows x64 only",
    "Linux only",
    "until they are seen",
    "keeps every emoji",
    // Each surface that did not register has said so itself.
    "no surface on this build",
    // The panel's buttons keep their fixed place.
    "anchors off",
    "neither TypingTweaks",
    // Pictures that stay glyphs: the plugin works.
    "icons off",
    // Entries that stay, only not grouped.
    "submenus off",
    "glyphs only,",
];

/// A part of a surface that fewer plugins draw on than the whole of it.
const PARTS: &[(&str, &str)] = &[
    ("message rows: body", "message_logger"),
    ("names: activity pictures", "better_activities"),
];

static HEARD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The plugins `key` stands for; a built-in plugin's id stands for itself.
fn plugins_of<'a>(key: &'a str, builtin: &BTreeSet<String>) -> Vec<&'a str> {
    if let Some((_, plugins)) = SURFACES.iter().find(|(k, _)| *k == key) {
        plugins.to_vec()
    } else if builtin.contains(key) || key == crate::hooks::behaviour::ID {
        vec![key]
    } else {
        Vec::new()
    }
}

fn surface(name: &str) -> bool {
    SURFACES.iter().any(|(k, _)| *k == name)
}

/// The keys of one log line: what it says is off. `skips` counts the parts left out by
/// `PHOECORD_SKIP` too.
fn keys(line: &str, skips: bool) -> Vec<String> {
    let Some((head, rest)) = line.split_once(": ") else {
        return Vec::new();
    };
    // Only what stands before a bracket says what happened: `patched (taskbar badge off)` is a
    // success.
    let status = rest.split(" (").next().unwrap_or(rest);
    let off = status == "off"
        || status.starts_with("off ")
        || status.starts_with("off,")
        || status.ends_with(" off")
        || status.contains(" off, ")
        || status.contains(" off for this run");
    let skip = skips && (rest.contains("PHOECORD_SKIP") || rest.contains("skipped"));
    if !off || (!skip && NOT_DISCORD.iter().any(|w| line.contains(w))) {
        return Vec::new();
    }
    if let Some((_, plugin)) = PARTS.iter().find(|(start, _)| line.starts_with(start)) {
        return vec![plugin.to_string()];
    }
    if head == "view wrap" {
        // The wrap itself: no view's surface is drawn, and none says it.
        if rest.starts_with("off (") || rest.starts_with("PhoeCord's toasts") {
            return VIEWS
                .iter()
                .flat_map(|(_, surfaces)| surfaces.iter().map(|s| s.to_string()))
                .collect();
        }
        let view = rest.split_whitespace().next().unwrap_or_default();
        if view == "profile" {
            return vec!["profile surface".into()];
        }
        if rest.starts_with("member rows") {
            return vec!["member rows".into()];
        }
        return view
            .strip_suffix("_render")
            .and_then(|v| {
                let v = v.strip_suffix("_buttons").unwrap_or(v);
                VIEWS.iter().find(|(start, _)| *start == v)
            })
            .map(|(_, surfaces)| surfaces.iter().map(|s| s.to_string()).collect())
            .unwrap_or_default();
    }
    head.split(", ")
        .map(|one| {
            // `<plugin> <part>: off` names the plugin first.
            let first = one.split(' ').next().unwrap_or(one);
            if surface(one) { one } else { first }.to_string()
        })
        .collect()
}

/// Every line of the loader's log passes here.
pub fn heard(line: &str) {
    let found = keys(line, testing());
    if !found.is_empty() {
        HEARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(found);
    }
}

fn testing() -> bool {
    std::env::var_os(TEST).is_some_and(|v| v == "1")
}

/// Whether `build` is one this PhoeCord does not list as supported.
pub fn new_build(build: &str) -> bool {
    !BUILDS.contains(&format!("\"{build}\""))
        && !Manifest::builtin().desktop.values().any(|v| v == build)
}

/// The plugins that are on among those `keys` stand for, each once.
fn affected(keys: &BTreeSet<String>, enabled: impl Fn(&str) -> bool) -> Vec<String> {
    let builtin: BTreeSet<String> = phoecord_plugins::builtin()
        .iter()
        .map(|p| p.manifest().id.clone())
        .collect();
    let ids: BTreeSet<&str> = keys.iter().flat_map(|k| plugins_of(k, &builtin)).collect();
    ids.into_iter()
        .filter(|id| enabled(id))
        .map(str::to_string)
        .collect()
}

/// Whether the user has a plugin, or such a part, on.
fn is_on(config: &Config, id: &str) -> bool {
    match id {
        ICON_PACK => crate::theme::looks::Looks::read(config).icon_pack.is_some(),
        QUICK_TOGGLES => !crate::ui::account::wanted(config).is_empty(),
        TOOLBOX => crate::ui::toolbox::wanted(config).is_some(),
        _ => config.is_enabled(id),
    }
}

/// What the card calls a plugin or such a part.
fn name_of(tr: &Localizer, id: &str) -> String {
    match id {
        ICON_PACK => tr.t("phoenix-icon-packs-title"),
        QUICK_TOGGLES => tr.t("phoenix-lost-quick-toggles"),
        TOOLBOX => tr.t("phoenix-lost-toolbox"),
        _ => crate::ui::safe_mode::plugin_name(id),
    }
}

/// The card's words.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Words {
    title: String,
    body: String,
    plugins: String,
    later: String,
    more: String,
    close: String,
}

fn words(tr: &Localizer, names: &[String]) -> Words {
    let mut plugins = names[..names.len().min(NAMED)].join(", ");
    if names.len() > NAMED {
        let mut args = Args::new();
        args.set("count", (names.len() - NAMED) as u32);
        plugins = format!("{plugins} {}", tr.t_args("phoenix-lost-rest", &args));
    }
    Words {
        title: tr.t("phoenix-lost-title"),
        body: tr.t("phoenix-lost-body"),
        plugins,
        later: tr.t("phoenix-lost-later"),
        more: tr.t("phoenix-lost-more"),
        close: tr.t("overlay-dismiss"),
    }
}

fn card(words: &Words) -> Modal {
    let mut modal = Modal::new(CARD, &words.title)
        .text(words.body.clone())
        .text(words.plugins.clone());
    modal.body.push(ModalItem::Muted(words.later.clone()));
    modal
        .button(ModalButton::new("close", &words.close).tone(ButtonTone::Plain))
        .button(ModalButton::new("more", &words.more).tone(ButtonTone::Primary))
        .as_card(false)
}

/// The site's answer about this card, in the user's language where the site has it.
fn page(lang: &str) -> String {
    let dir = match lang.split(['-', '_']).next() {
        Some(l @ ("ru" | "tr")) => format!("{l}/"),
        _ => String::new(),
    };
    format!("https://phoecord.dev/{dir}faq#broke-after-update")
}

fn language() -> String {
    let config = Config::load(&Paths::resolve().config).unwrap_or_default();
    crate::ui::settings::language(&config)
}

/// Takes what the user did with the card out of `said`; the rest is for plugins.
pub fn own(said: Vec<Outgoing>) -> Vec<Outgoing> {
    let (mine, rest): (Vec<_>, Vec<_>) = said.into_iter().partition(|o| o.plugin() == OWNER);
    for one in mine {
        if let Outgoing::Action { action, .. } = one
            && action == "more"
        {
            // Off the client's UI thread.
            let _ = std::thread::Builder::new()
                .name("phoecord-lost-page".into())
                .spawn(|| {
                    if let Err(e) = Desktop.open(page(&language()).as_ref()) {
                        Logger::from_env().log(&format!("lost hooks: the page did not open ({e})"));
                    }
                });
        }
    }
    rest
}

/// Waits for the start's hooks and shows the card if it is due. Call once, early.
pub fn start(build: Option<&str>, log: &Logger) {
    if !testing() && !build.is_some_and(new_build) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("phoecord-lost-hooks".into())
        .spawn(wait_and_tell);
    if let Err(e) = spawned {
        log.log(&format!("lost hooks: the user is not told ({e})"));
    }
}

fn wait_and_tell() {
    let started = Instant::now();
    let mut seen = 0;
    let mut changed = started;
    let mut due: Option<Instant> = None;
    while started.elapsed() < GIVE_UP {
        std::thread::sleep(POLL);
        let heard = HEARD.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if heard.len() != seen {
            seen = heard.len();
            changed = Instant::now();
        }
        if seen == 0 || changed.elapsed() < QUIET {
            continue;
        }
        let paths = Paths::resolve();
        let config = Config::load(&paths.config).unwrap_or_default();
        let ids = affected(&heard, |id| is_on(&config, id));
        if ids.is_empty() {
            continue;
        }
        let tr = Localizer::new(&crate::ui::settings::language(&config));
        let names: Vec<String> = ids.iter().map(|id| name_of(&tr, id)).collect();
        let words = words(&tr, &names);
        let since = *due.get_or_insert_with(Instant::now);
        match SharedSink.open(OWNER, card(&words)) {
            Ok(()) => {
                Logger::from_env().log(&format!("lost hooks: card shown ({})", ids.join(", ")));
                return;
            }
            Err(why) if since.elapsed() >= NO_WINDOW => {
                Logger::from_env().log(&format!(
                    "lost hooks: no card can be shown ({why}); told by a notification ({})",
                    ids.join(", ")
                ));
                phoecord_transport::host::desktop_notify(
                    &words.title,
                    &format!("{} {} {}", words.body, words.plugins, words.later),
                );
                return;
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_lost_hook_is_heard_from_its_line() {
        for (line, want) in [
            ("chat bar: off (chat_bar: no match)", &["chat bar"][..]),
            ("typing rows: off, no frames (x)", &["typing rows"]),
            ("gif_paste: off (gif_paste: no match)", &["gif_paste"]),
            ("context menu: user menu off (x)", &["context menu"]),
            ("better_settings organizeMenu off (x)", &[]),
            (
                "hide_nitro_clutter questCard: off (x)",
                &["hide_nitro_clutter"],
            ),
            (
                "image zoom: viewer off (build not checked)",
                &["image zoom"],
            ),
            (
                "split_large_messages, formatting_bar: off (hook set poisoned)",
                &["split_large_messages", "formatting_bar"],
            ),
            (
                "view wrap: member_row_render off (x)",
                &["member rows", "names", "voice icon"],
            ),
            (
                "view wrap: composer_buttons_render off (x)",
                &[
                    "character counter",
                    "chat bar",
                    "message draft",
                    "message row clicks",
                    "shortcuts",
                ],
            ),
            ("emoji set: off on this build (x)", &["emoji set"]),
            ("icon pack: off on this build (x)", &["icon pack"]),
            (
                "better_friend_list: the order is off for this run (x)",
                &["better_friend_list"],
            ),
            ("view wrap: avatar_render_2 off (x)", &[]),
            ("view wrap: on (app_render)", &[]),
            ("message rows: body colour: off (x)", &["message_logger"]),
            (
                "names: activity pictures off, glyphs only (x)",
                &["better_activities"],
            ),
            (
                "context menu: entry icons off, PhoeCord's entries keep theirs (x)",
                &[],
            ),
        ] {
            assert_eq!(keys(line, false), want, "{line}");
        }
    }

    #[test]
    fn a_choice_or_another_platform_is_not_a_loss() {
        for line in [
            "dm name: off (PHOECORD_SKIP)",
            "panel buttons: anchors off (the container layout did not hook: x)",
            "view wrap: off (no surface on this build)",
            "server row: off (skipped)",
            "message rows: body colour: off (Windows only for now)",
            "no_server_emojis: off (shownEmojis = all keeps every emoji)",
            "restart: off (not started by phoecord launch)",
            "theme: installed: 273 colours painted",
            "no_system_badge: patched (taskbar badge off, tray picture state 1 drawn as 0)",
            "context menu: plugin submenus off, grouped entries stay flat (x)",
        ] {
            assert!(keys(line, false).is_empty(), "{line}");
        }
        assert_eq!(keys("dm name: off (PHOECORD_SKIP)", true), ["dm name"]);
    }

    #[test]
    fn only_plugins_that_are_on_are_named_once() {
        let heard = set(&["chat bar", "context menu", "gif_paste", "theme", "modal"]);
        assert!(affected(&heard, |_| false).is_empty());
        let on = affected(&heard, |id| ["translate", "gif_paste"].contains(&id));
        assert_eq!(on, ["gif_paste", "translate"]);
    }

    #[test]
    fn every_surface_names_built_in_plugins() {
        let builtin: Vec<String> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().id.clone())
            .collect();
        for (key, plugins) in SURFACES {
            for id in *plugins {
                assert!(
                    FEATURES.contains(id) || builtin.iter().any(|i| i == id),
                    "{key}: {id}"
                );
            }
        }
        for (view, surfaces) in VIEWS {
            for name in *surfaces {
                assert!(surface(name), "{view}: {name}");
            }
        }
    }

    /// The string literals of one source file, its tests left out: comments and characters are
    /// stepped over, and a line continuation inside a literal is joined.
    fn literals(source: &str) -> Vec<String> {
        let code = match source.find("mod tests {") {
            Some(at) => &source[..at],
            None => source,
        };
        let c: Vec<char> = code.chars().collect();
        let word = |i: usize| c.get(i).is_some_and(|c| c.is_alphanumeric() || *c == '_');
        let mut out = Vec::new();
        let mut i = 0;
        while i < c.len() {
            match c[i] {
                '/' if c.get(i + 1) == Some(&'/') => {
                    while i < c.len() && c[i] != '\n' {
                        i += 1;
                    }
                }
                '/' if c.get(i + 1) == Some(&'*') => {
                    i += 2;
                    while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                        i += 1;
                    }
                    i += 2;
                }
                // A character; a lifetime has no closing quote and is stepped over.
                '\'' if c.get(i + 1) == Some(&'\\') => {
                    i += 3;
                    while i < c.len() && c[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                }
                '\'' if c.get(i + 2) == Some(&'\'') => i += 3,
                'r' if (i == 0 || !word(i - 1) || c[i - 1] == 'b')
                    && matches!(c.get(i + 1), Some('"' | '#')) =>
                {
                    let hashes = c[i + 1..].iter().take_while(|c| **c == '#').count();
                    if c.get(i + 1 + hashes) != Some(&'"') {
                        i += 1;
                        continue;
                    }
                    let start = i + 2 + hashes;
                    let mut end = start;
                    while end < c.len()
                        && !(c[end] == '"'
                            && c[end + 1..]
                                .iter()
                                .take(hashes)
                                .filter(|c| **c == '#')
                                .count()
                                == hashes)
                    {
                        end += 1;
                    }
                    out.push(c[start..end.min(c.len())].iter().collect());
                    i = end + 1 + hashes;
                }
                '"' => {
                    let mut text = String::new();
                    i += 1;
                    while i < c.len() && c[i] != '"' {
                        if c[i] != '\\' {
                            text.push(c[i]);
                        } else if matches!(c.get(i + 1), Some('\n' | '\r')) {
                            while c.get(i + 1).is_some_and(|c| c.is_whitespace()) {
                                i += 1;
                            }
                        } else {
                            i += 1;
                            text.extend(c.get(i));
                        }
                        i += 1;
                    }
                    out.push(text);
                    i += 1;
                }
                _ => i += 1,
            }
        }
        out
    }

    /// Every literal of the loader's sources but this file's and the tests'.
    fn loader_literals() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && !path.ends_with("lost_hooks.rs")
                    && !path.ends_with("tests.rs")
                {
                    out.push(path);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        files.sort();
        let mut out = Vec::new();
        for file in files {
            let name = file.strip_prefix(&src).unwrap().display().to_string();
            let text = std::fs::read_to_string(&file).unwrap();
            out.extend(
                literals(&text)
                    .into_iter()
                    .map(|l| (name.replace('\\', "/"), l)),
            );
        }
        out
    }

    /// Whether a literal says that something is off: the word by itself, in a sentence.
    fn says_off(text: &str) -> bool {
        let inside = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || "_-{.".contains(c));
        text.contains(' ')
            && text.match_indices("off").any(|(at, _)| {
                let after = text[at + 3..].chars().next();
                !inside(text[..at].chars().next_back())
                    && !after
                        .is_some_and(|c| c.is_alphanumeric() || "_-}:=".contains(c) && c != ':')
            })
    }

    /// A surface whose line is worded anew would drop out of the card without a word.
    #[test]
    fn every_surface_is_a_line_the_loader_writes() {
        // Named by a view's wrap ([`VIEWS`]) or a constant only.
        const NOT_WRITTEN: &[&str] = &["message bodies", "quest card"];
        let lines = loader_literals();
        for (key, _) in SURFACES {
            // `role_color_*` and `picture_hook` are the values of an `{id}` in the line.
            if key.starts_with("role_color_") || *key == "picture_hook" || NOT_WRITTEN.contains(key)
            {
                continue;
            }
            let start = format!("{key}: ");
            assert!(lines.iter().any(|(_, l)| l.starts_with(&start)), "{key}");
        }
    }

    /// Starts of lines that say "off" and name no plugin of the card.
    const NOT_A_LOSS: &[&str] = &[
        // Summaries: each hook writes its own line.
        "unknown client build: ",
        "signature ",
        "hot-fix table ",
        "warning: Discord build ",
        "view wrap: off (no surface on this build)",
        // 2.0.x has no member row view by design; the member nodes report their own loss.
        "view wrap: member rows off (no member row view on this build",
        "UI hooks: off (hook set poisoned)",
        // The settings sidebar kept in place on a click (`settings_scroll`): a fix of PhoeCord's
        // own rows, no plugin's.
        "settings sidebar: scroll hold off",
        // SoftwareVideoDecode's note that it switched the engine's own DXVA HEVC decoder off: what
        // the plugin is for, not a lost hook.
        "the engine's direct DXVA HEVC decoder is off",
        // The animated background on macOS (`backdrop/mac.rs`): a theme part, not a plugin.
        "off: a panic",
        // The REST and Gateway hooks of a launch without the proxy: the next launch takes it.
        "http_poll: ",
        "in-process transport off for this launch",
        "in-process: timer clock",
        // PhoeCord's own parts and fixes, no plugin.
        "restart: off",
        "taskbar: off",
        "access_gate",
        "client_state hook off",
        "message_alerts: off",
        "no_expiry: ",
        "full_ready: ",
        "settings page: off",
        "settings title: off",
        "update notice: off",
        "early hooks off",
        "early writes off",
        "voice flow: off",
        "start_minimized: off",
        "plugin parts: off",
        "safe mode: ",
        "turned off by PHOECORD_LOADER=0",
        "UI layer off",
        "WASM plugins are off",
        // The theme and the wallpaper are not plugins.
        "background: ",
        "element rules: ",
        "font_loader is off",
        "off (the thread panicked)",
        "off: the graphics device was lost",
        "off: {why}",
        // Cosmetic, or what the plugin has stays.
        "element ids: ",
        "panel room: off",
        "context menu: entry icons off",
        "context menu: the grow trace is off",
        "context menu: plugin submenus off",
        "overlay: off",
        "tweaks: off (",
        "shown account: ",
        "modals are off in this client",
        "radial status: the status bubble's box",
        "panel buttons: anchors off",
        "view wrap: {} off",
        // A choice or a platform.
        "gateway observer: off (skipped)",
        "gateway observer: off (the code was not readable)",
        "gateway observer: config.toml cannot be read",
        "server row: off (skipped)",
        "soundboard_to_voice: off (Windows x64 only)",
        "character counter: not registered",
        "character counter: off (PHOECORD_DRAFT_READER=off)",
        "message draft: not read here",
        "typing line: off, neither",
        "open server: off (skipped)",
        "panel buttons: off (PHOECORD_SKIP)",
        "dm name: off (PHOECORD_SKIP)",
        "message rows: body colour: off (Windows only",
        "better_search: its rows in the search menu are off on Linux",
        "message header: node hooks off (Windows x64 only",
        "translate: toolbar off on Linux",
        "emoji set: not drawn",
        // A part of a line that does not start with it.
        "crown off",
        "timeouts off",
        "platforms off",
        "off ({e})",
        "streamAudio is off: ",
        "authors read off the row's message",
        "not drawn, {} typing",
        // Said through a function that puts the plugin's id first.
        "the order is off for this run",
        "the counts are off for this run",
        "off for this run (",
    ];

    /// A new line that says something is off either names a plugin of the card or stands in
    /// [`NOT_A_LOSS`].
    #[test]
    fn every_off_line_of_the_loader_is_mapped_or_excluded() {
        let builtin: BTreeSet<String> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().id.clone())
            .collect();
        let lines = loader_literals();
        let mut unmapped = Vec::new();
        for (file, line) in lines.iter().filter(|(_, l)| says_off(l)) {
            // A line that starts with a placeholder: `every_name_a_hook_puts_in_a_line_is_known`.
            if line.starts_with('{') || NOT_A_LOSS.iter().any(|start| line.starts_with(start)) {
                continue;
            }
            let found = keys(line, false);
            if found.is_empty() || found.iter().any(|k| plugins_of(k, &builtin).is_empty()) {
                unmapped.push(format!("{file}: {line} -> {found:?}"));
            }
        }
        assert!(unmapped.is_empty(), "{:#?}", unmapped);
    }

    /// A line that starts with a placeholder names whoever the code calls it: every name the
    /// hooks keep in a constant is a plugin, a surface, or listed here as not one.
    #[test]
    fn every_name_a_hook_puts_in_a_line_is_known() {
        // PhoeCord's own fixes, and names that stand in no line's start (a `PHOECORD_SKIP`
        // part, an element's).
        const NOT_A_PLUGIN: &[&str] = &[
            "account_profile",
            "code-block",
            "colour remap",
            "gif_picker_start",
            "member_header",
            "ptt_mouse",
            "role_menus",
            "spotify_player",
            "stream_codecs",
            "voice_colours",
        ];
        let builtin: BTreeSet<String> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().id.clone())
            .collect();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut checked = 0;
        for dir in [src.join("hooks"), src.join("macos")] {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
                for line in text.lines() {
                    let Some((head, value)) = line.split_once(": &str = \"") else {
                        continue;
                    };
                    let name = head.rsplit(' ').next().unwrap_or_default();
                    if ![
                        "ID",
                        "PART",
                        "PLUGIN",
                        "PLUGIN_ID",
                        "RING_ID",
                        "IRC",
                        "CROWN",
                    ]
                    .contains(&name)
                    {
                        continue;
                    }
                    let value = value.split('"').next().unwrap_or_default();
                    // A breaker's name.
                    if value.starts_with("phoecord-") || NOT_A_PLUGIN.contains(&value) {
                        continue;
                    }
                    checked += 1;
                    assert!(
                        !plugins_of(value, &builtin).is_empty(),
                        "{}: {value}",
                        entry.path().display()
                    );
                }
            }
        }
        assert!(checked > 20, "only {checked} names were found");
        for switch in crate::hooks::tweaks::Switch::SWITCHES {
            let id = switch.plugin();
            // A switch of `config.toml` alone: no plugin's card names it.
            if id != crate::hooks::tweaks::MESSAGE_BUTTONS_ID {
                assert!(builtin.contains(id), "{id}");
            }
        }
    }

    /// Every view a hook can stand on has its surfaces, or is one nothing registers on.
    #[test]
    fn every_view_is_mapped_or_not_hooked() {
        const NOT_HOOKED: &[&str] = &[
            "channel_list_render",
            "guild_header_render",
            "rail_action_render",
            "rail_dm_render",
            "rail_folder_render",
            "rail_tile_render",
            "rail_view_render",
            "video_view_render",
        ];
        for view in crate::found::View::ALL {
            let name = view.signature();
            // A further copy of a render.
            if name.ends_with(|c: char| c.is_ascii_digit()) || NOT_HOOKED.contains(&name) {
                continue;
            }
            let line = format!("view wrap: {name} off (x)");
            assert!(!keys(&line, false).is_empty(), "{name}");
        }
    }

    /// The windows' list follows the plugins' sources.
    #[test]
    fn the_plugins_with_a_window_are_listed() {
        fn opens(path: &std::path::Path) -> bool {
            if path.is_dir() {
                return std::fs::read_dir(path)
                    .unwrap()
                    .flatten()
                    .any(|e| opens(&e.path()));
            }
            !path.ends_with("tests.rs")
                && std::fs::read_to_string(path).is_ok_and(|text| {
                    let code = text.split("mod tests {").next().unwrap_or_default();
                    code.contains("Modal::new(")
                })
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../phoecord-plugins/src");
        for plugin in phoecord_plugins::builtin() {
            let id = plugin.manifest().id.as_str();
            let has = opens(&src.join(format!("{id}.rs"))) || opens(&src.join(id));
            assert_eq!(has, MODAL.contains(&id), "{id}");
        }
    }

    #[test]
    fn a_wrap_that_stays_out_takes_every_views_surface() {
        for line in [
            "view wrap: off (hook set poisoned)",
            "view wrap: PhoeCord's toasts, windows, message marks and list headers are off (no view layout for this build)",
        ] {
            let found = keys(line, false);
            assert!(found.iter().any(|k| k == "message rows"), "{line}");
            assert!(found.iter().any(|k| k == "chat bar"), "{line}");
        }
    }

    #[test]
    fn a_feature_is_named_when_the_user_has_it_on() {
        let mut config = Config::default();
        assert!(!is_on(&config, ICON_PACK));
        crate::theme::looks::apply(
            &mut config,
            &crate::theme::looks::Edit::IconPack(Some("outline".into())),
        );
        assert!(is_on(&config, ICON_PACK));
        let tr = Localizer::new("en");
        for id in FEATURES {
            let name = name_of(&tr, id);
            assert!(name != *id && !name.starts_with("phoenix-"), "{name}");
        }
        assert_eq!(name_of(&tr, "emoji_set"), "EmojiSet");
    }

    #[test]
    fn a_listed_build_is_not_new() {
        assert!(!new_build("2.0.102170"));
        assert!(!new_build("0.1.0.2498"));
        assert!(new_build("2.0.999999"));
    }

    #[test]
    fn the_card_is_translated_and_counts_the_rest() {
        let names: Vec<String> = (0..NAMED + 3).map(|i| format!("P{i}")).collect();
        for lang in ["en", "ru", "pl", "es", "tr", "id", "ar"] {
            let tr = Localizer::new(lang);
            let words = words(&tr, &names);
            assert!(words.plugins.contains('3'), "{lang}: {}", words.plugins);
            assert!(!words.plugins.contains(&format!("P{NAMED}")), "{lang}");
            assert!(!words.title.starts_with("phoenix-"), "{lang}");
            let card = card(&words);
            assert!(card.check().is_ok(), "{lang}");
            assert!(card.card);
        }
        assert_eq!(page("ru"), "https://phoecord.dev/ru/faq#broke-after-update");
        assert_eq!(page("es"), "https://phoecord.dev/faq#broke-after-update");
    }

    #[test]
    fn only_its_own_cards_events_are_taken() {
        let said = |plugin: &str| Outgoing::Action {
            plugin: plugin.into(),
            modal: CARD.into(),
            action: "close".into(),
        };
        assert_eq!(own(vec![said(OWNER), said("raw")]), [said("raw")]);
    }
}

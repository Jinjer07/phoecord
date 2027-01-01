//! `PHOECORD_SKIP`: parts of the loader left out of one launch, to find which one breaks something
//! in the client. A comma-separated list of view render names (`app_render`,
//! `member_row_render`, ..., `server_list`) and `server_row`
//! (HorizontalServerList's row), `better_folders` (an open folder's column), `observer`, `context_menu`, `patches` (every
//! other hook and byte patch), `voice_card`, `voice_mark` (FakeDeafen's marks on your own voice
//! row), `call_timer_stack`, `panel_buttons` (the account
//! panel's plugin buttons), `owner_crown`, `open_server`, `element_ids` (the element ID
//! recorder), `header_nodes` (the message header's name hooks on 2.0.x), `panel_room` (the lists' room
//! under SpotifyControls' card), `hover_bar` (Translate's button in the client's message toolbar),
//! `member_header` and `voice_colours` (RoleColorEverywhere's role headers and voice users),
//! `dm_name` (UserVoiceShow's badge in the DM list), `send_limit` (SplitLargeMessages' way past the
//! length check), `format_bar` (FormattingBar's buttons), `search_menu` (BetterSearch's filters in
//! the search box's menu), `phones` (PlatformIndicators' phone in
//! every status), `voice_marks` (the hint and the click of UserVoiceShow's badge), `ptt_mouse`
//! (mouse button keybinds with the window in front, Windows), `picture_urls` (on macOS, the
//! picture URL hook) and `backdrop` (on macOS, the video or GIF behind the client).

/// The environment variable.
pub const VAR: &str = "PHOECORD_SKIP";

/// Whether `list` names `part`.
pub fn names(list: &str, part: &str) -> bool {
    list.split(',').any(|one| one.trim() == part)
}

/// Whether this launch leaves `part` out.
pub fn skipped(part: &str) -> bool {
    std::env::var(VAR).is_ok_and(|list| names(&list, part))
}

/// Parts `phoecord sigs` finds on macOS that have not run on a Mac yet, by their [`names`]. They
/// stay out there until a live test, which names them in [`TRY`]; one that passed it leaves this
/// list.
#[cfg(any(target_os = "macos", test))]
const NOT_RUN_ON_MAC: [&str; 87] = [
    "account_profile",
    "account_toggles",
    "always_trust",
    "animate_hover",
    "avatar_viewer",
    "backdrop",
    "badge_play",
    "better_folders",
    "better_upload_button",
    "call_timer_card",
    "call_timer_stack",
    "channel_tabs",
    "character_counter",
    "collapsible_ui",
    "ctrl_enter_send",
    "dm_name",
    "edit_last",
    "emoji_set",
    "expand_roles",
    "fix_images_quality",
    "force_owner_crown",
    "format_bar",
    "friends_page",
    "full_profile_background",
    "gif_paste",
    "gif_picker_start",
    "hover_bar",
    "icon_pack",
    "image_zoom",
    "irc_colors",
    "loading_tip",
    "member_header",
    "member_marks",
    "mention_avatars",
    "menus",
    "message_alerts",
    "message_body",
    "message_buttons",
    "message_clicks",
    "message_whole",
    "more_accounts",
    "muted_badge",
    "no_masked_url_paste",
    "no_mosaic",
    "no_server_emojis",
    "no_unblock_to_jump",
    "onboarding_delay",
    "panel_buttons",
    "pending_delete",
    "permission_editor",
    "picture_in_picture",
    "picture_urls",
    "pictures",
    "pin_dms",
    "plain_folder_icon",
    "preview_message",
    "quest_card",
    "quick_switcher",
    "radial_status",
    "reaction_nodes",
    "reply_ping",
    "role_button",
    "role_menus",
    "search_menu",
    "send_limit",
    "server_row",
    "settings_menu",
    "shown_account",
    "sidebar_widths",
    "soundboard_to_voice",
    "spotify_player",
    "stream_codecs",
    "streamer_mode",
    "super_reaction",
    "text_fields",
    "toolbox",
    "typing_tweaks",
    "user_voice_show",
    "video_speed",
    "voice_colours",
    "voice_download",
    "voice_marks",
    "voice_ping",
    "voice_ping_others",
    "voice_speed",
    "voice_switch",
    "volume_booster",
];

/// The environment variable that lets parts of [`NOT_RUN_ON_MAC`] in for one launch, a list as
/// [`VAR`]'s.
#[cfg(any(target_os = "macos", test))]
pub const TRY: &str = "PHOECORD_MAC_TRY";

/// Why macOS leaves `part` out of this launch, if it does.
#[cfg(target_os = "macos")]
pub fn not_run_on_mac(part: &str) -> Option<String> {
    held_back(part, &std::env::var(TRY).unwrap_or_default())
}

/// [`not_run_on_mac`] with the list of [`TRY`].
#[cfg(any(target_os = "macos", test))]
fn held_back(part: &str, tried: &str) -> Option<String> {
    (NOT_RUN_ON_MAC.contains(&part) && !names(tried, part))
        .then(|| format!("not run on a Mac yet, {TRY}={part} tries it"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_skipped_only_by_its_whole_name() {
        assert!(names("app_render, observer", "observer"));
        assert!(!names("app_render", "render"));
        assert!(!names("", "observer"));
    }

    #[test]
    fn a_part_not_run_on_a_mac_waits_for_its_name() {
        assert!(held_back("expand_roles", "").is_some());
        assert!(held_back("expand_roles", "call_timer_stack").is_some());
        assert!(held_back("expand_roles", "call_timer_stack, expand_roles").is_none());
        assert!(held_back("radial_status", "expand_roles").is_some());
        assert!(held_back("radial_status", "radial_status").is_none());
        assert!(held_back("better_folders", "sidebar_widths").is_some());
        assert!(held_back("better_folders", "better_folders").is_none());
        assert!(held_back("plain_folder_icon", "better_folders").is_some());
        assert!(held_back("icon_pack", "emoji_set").is_some());
        assert!(held_back("quick_switcher", "friends_page").is_some());
        assert!(held_back("pending_delete", "edit_last").is_some());
        assert!(held_back("fix_images_quality", "pending_delete").is_some());
        assert!(held_back("server_row", "better_folders").is_some());
        assert!(held_back("message_whole", "message_body").is_some());
        assert!(held_back("reaction_nodes", "reactions").is_some());
        assert!(held_back("voice_ping", "voice_switch").is_some());
        assert!(held_back("voice_marks", "user_voice_show").is_some());
        assert!(held_back("voice_ping_others", "voice_ping").is_some());
        assert!(held_back("call_timer_card", "call_timer_stack").is_some());
        assert!(held_back("emoji_set", "icon_pack,emoji_set").is_none());
        assert!(held_back("plain_folder_icon", "plain_folder_icon").is_none());
        assert!(held_back("ctrl_enter_send", "").is_some());
        assert!(held_back("ctrl_enter_send", "ctrl_enter_send").is_none());
        assert!(held_back("force_owner_crown", "").is_some());
        assert!(held_back("force_owner_crown", "force_owner_crown").is_none());
        assert!(held_back("gif_picker_start", "").is_some());
        assert!(held_back("gif_picker_start", "gif_picker_start").is_none());
        assert!(held_back("loading_tip", "").is_some());
        assert!(held_back("loading_tip", "loading_tip").is_none());
        assert!(held_back("message_clicks", "").is_some());
        assert!(held_back("message_clicks", "message_clicks").is_none());
        assert!(held_back("search_menu", "").is_some());
        assert!(held_back("search_menu", "search_menu").is_none());
        assert!(held_back("member_header", "").is_some());
        assert!(held_back("member_header", "member_header").is_none());
        assert!(held_back("member_marks", "user_voice_show").is_some());
        assert!(held_back("member_marks", "member_marks").is_none());
        assert!(held_back("permission_editor", "").is_some());
        assert!(held_back("permission_editor", "permission_editor").is_none());
        assert!(held_back("voice_colours", "").is_some());
        assert!(held_back("voice_colours", "voice_colours").is_none());
        assert!(held_back("send_limit", "").is_some());
        assert!(held_back("send_limit", "send_limit").is_none());
        assert!(held_back("irc_colors", "").is_some());
        assert!(held_back("irc_colors", "irc_colors").is_none());
        assert!(held_back("picture_urls", "pictures").is_some());
        assert!(held_back("picture_urls", "picture_urls").is_none());
        assert!(held_back("pictures", "").is_some());
        assert!(held_back("pictures", "pictures").is_none());
        assert!(held_back("voice_download", "").is_some());
        assert!(held_back("voice_download", "voice_download").is_none());
        assert!(held_back("panel_buttons", "").is_some());
        assert!(held_back("panel_buttons", "panel_buttons").is_none());
        assert!(held_back("spotify_player", "").is_some());
        assert!(held_back("spotify_player", "spotify_player").is_none());
        assert!(held_back("quest_card", "").is_some());
        assert!(held_back("quest_card", "quest_card").is_none());
        assert!(held_back("account_profile", "").is_some());
        assert!(held_back("account_profile", "account_profile").is_none());
        assert!(held_back("account_toggles", "").is_some());
        assert!(held_back("account_toggles", "account_toggles").is_none());
        assert!(held_back("pin_dms", "").is_some());
        assert!(held_back("pin_dms", "pin_dms").is_none());
        assert!(held_back("streamer_mode", "").is_some());
        assert!(held_back("streamer_mode", "streamer_mode").is_none());
        assert!(held_back("role_button", "").is_some());
        assert!(held_back("role_button", "role_button").is_none());
        assert!(held_back("toolbox", "").is_some());
        assert!(held_back("toolbox", "toolbox").is_none());
        assert!(held_back("preview_message", "").is_some());
        assert!(held_back("preview_message", "preview_message").is_none());
        assert!(held_back("text_fields", "").is_some());
        assert!(held_back("text_fields", "text_fields").is_none());
        assert!(held_back("typing_tweaks", "").is_some());
        assert!(held_back("typing_tweaks", "typing_tweaks").is_none());
        assert!(held_back("user_voice_show", "").is_some());
        assert!(held_back("user_voice_show", "user_voice_show").is_none());
        assert!(held_back("volume_booster", "").is_some());
        assert!(held_back("volume_booster", "volume_booster").is_none());
        assert!(held_back("avatar_viewer", "").is_some());
        assert!(held_back("avatar_viewer", "avatar_viewer").is_none());
        assert!(held_back("format_bar", "").is_some());
        assert!(held_back("format_bar", "format_bar").is_none());
        assert!(held_back("settings_menu", "").is_some());
        assert!(held_back("settings_menu", "settings_menu").is_none());
        assert!(held_back("mention_avatars", "").is_some());
        assert!(held_back("mention_avatars", "mention_avatars").is_none());
        assert!(held_back("onboarding_delay", "").is_some());
        assert!(held_back("onboarding_delay", "onboarding_delay").is_none());
        assert!(held_back("message_body", "message_buttons").is_some());
        assert!(held_back("message_body", "message_body").is_none());
        assert!(held_back("message_buttons", "").is_some());
        assert!(held_back("message_buttons", "message_buttons").is_none());
        assert!(held_back("character_counter", "").is_some());
        assert!(held_back("character_counter", "character_counter").is_none());
        assert!(held_back("message_alerts", "").is_some());
        assert!(held_back("message_alerts", "message_alerts").is_none());
        assert!(held_back("muted_badge", "").is_some());
        assert!(held_back("muted_badge", "muted_badge").is_none());
        assert!(held_back("animate_hover", "").is_some());
        assert!(held_back("animate_hover", "animate_hover").is_none());
        assert!(held_back("video_speed", "voice_speed").is_some());
        assert!(held_back("video_speed", "video_speed").is_none());
        assert!(held_back("voice_speed", "video_speed").is_some());
        assert!(held_back("voice_speed", "voice_speed").is_none());
        assert!(held_back("always_trust", "").is_some());
        assert!(held_back("always_trust", "always_trust").is_none());
        assert!(held_back("gif_paste", "").is_some());
        assert!(held_back("gif_paste", "gif_paste").is_none());
        assert!(held_back("stream_codecs", "").is_some());
        assert!(held_back("stream_codecs", "stream_codecs").is_none());
        assert!(held_back("no_mosaic", "").is_some());
        assert!(held_back("no_mosaic", "no_mosaic").is_none());
        assert!(held_back("no_server_emojis", "").is_some());
        assert!(held_back("no_server_emojis", "no_server_emojis").is_none());
        assert!(held_back("no_unblock_to_jump", "").is_some());
        assert!(held_back("no_unblock_to_jump", "no_unblock_to_jump").is_none());
        assert!(held_back("badge_play", "").is_some());
        assert!(held_back("badge_play", "badge_play").is_none());
        assert!(held_back("dm_name", "").is_some());
        assert!(held_back("dm_name", "dm_name").is_none());
        assert!(held_back("edit_last", "").is_some());
        assert!(held_back("edit_last", "edit_last").is_none());
        assert!(held_back("hover_bar", "").is_some());
        assert!(held_back("hover_bar", "hover_bar").is_none());
        assert!(held_back("menus", "").is_some());
        assert!(held_back("menus", "menus").is_none());
        assert!(held_back("image_zoom", "").is_some());
        assert!(held_back("shown_account", "").is_some());
        assert!(held_back("shown_account", "shown_account").is_none());
        assert!(held_back("friends_page", "").is_some());
        assert!(held_back("friends_page", "friends_page").is_none());
        assert!(held_back("role_menus", "").is_some());
        assert!(held_back("role_menus", "role_menus").is_none());
        assert!(held_back("sidebar_widths", "").is_some());
        assert!(held_back("sidebar_widths", "sidebar_widths").is_none());
        assert!(held_back("collapsible_ui", "").is_some());
        assert!(held_back("collapsible_ui", "collapsible_ui").is_none());
        assert!(held_back("channel_tabs", "").is_some());
        assert!(held_back("channel_tabs", "channel_tabs").is_none());
        assert!(held_back("super_reaction", "").is_some());
        assert!(held_back("super_reaction", "super_reaction").is_none());
        assert!(held_back("app_render", "").is_none());
    }
}

//! `Host::open_link_in_client` in the client's own process: a channel or message link is handed to
//! the client the way Windows hands it one, by starting the client's exe with `--url -- <link>`.
//! A second start gives its arguments to the running client (`app.port` in its data folder names
//! the listener), lets it take the foreground and ends; the running client opens the link on its
//! own UI thread, in the window used last, as a click on such a link does. Nothing of the client
//! is hooked, located or called. How it was read: `docs/re/notes/re-navigation-2026-12-22.md`.
//!
//! From inside the client the exe, the environment and with them the data folder are the running
//! client's own (Stable or Canary, portable or not), so the link reaches this client and no other.
//! A client that would not take it ([`blocked`]) is never started a second time: that start would
//! come up as a Discord of its own, without PhoeCord.
//!
//! A profile (`discord://-/users/<id>`, from a click on a plugin's notification) goes the same way.
//!
//! Windows; Linux hands links over in another way, which was not read. On macOS (#1657) the
//! running client is handed the link by LaunchServices, as a click on a `discord://` link in
//! another app does: `open -a <this client's .app> <link>` ([`mac_arguments`]), which both builds
//! take through their `application:openURLs:` (Stable 2.0.102170, Canary 2.0.102275). Only
//! ChannelTabs' bookmarks and the click on UserVoiceShow's badge go that way, behind
//! `PHOECORD_MAC_TRY=channel_tabs` and `voice_marks`, until they have run on a Mac. Seen live on Windows Stable 2.0.102170 (UserVoiceShow's badge, 2026-12-29).

use phoecord_core::client_link::{ClientLink, ClientPlace};
use phoecord_transport::client_link::{Asked, ClientLinkSink, on_screen};
use std::ffi::OsString;
use std::path::Path;

/// The client's own switches that keep a start by itself: a client started with one holds no
/// hand-off for later starts.
const ALONE: [&str; 6] = [
    "--multi-instance",
    "--logout",
    "--bench",
    "--account",
    "--parity",
    "--parity-specs",
];

/// The variable that does the same as `--multi-instance`; a second start inherits it.
const ALONE_VAR: &str = "DISCORD_DESKTOP_MULTI_INSTANCE";

/// The file in the client's data folder that says where it listens for later starts.
const HAND_OFF: &str = "app.port";

/// Why the client with these arguments and this data folder takes no link from a second start.
pub fn blocked<S: AsRef<str>>(
    args: impl IntoIterator<Item = S>,
    alone_var: bool,
    files: Option<&Path>,
) -> Option<&'static str> {
    if let Some(why) = alone(args, alone_var) {
        return Some(why);
    }
    if !files.is_some_and(|dir| dir.join(HAND_OFF).is_file()) {
        return Some("this Discord does not say where it takes links");
    }
    None
}

/// Why a client with these arguments takes no link: it was started to run beside others, and a
/// hand-off could reach another one.
fn alone<S: AsRef<str>>(
    args: impl IntoIterator<Item = S>,
    alone_var: bool,
) -> Option<&'static str> {
    (alone_var || args.into_iter().any(|a| ALONE.contains(&a.as_ref())))
        .then_some("this Discord was started to run beside others and takes no links")
}

/// The `.app` bundle the client's exe at `exe` is in (`….app/Contents/MacOS/Discord`).
pub fn app_bundle(exe: &Path) -> Option<&Path> {
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.extension().is_some_and(|ext| ext == "app"))
}

/// The arguments of `open` that hand `link` to the client of `bundle`, the one running: the link
/// goes to the running app of that bundle, as Discord registers its scheme.
pub fn mac_arguments(bundle: &Path, link: &ClientPlace) -> [OsString; 3] {
    ["-a".into(), bundle.into(), link.app_url().into()]
}

/// The arguments of the start that hands `link` over: what Discord registers for `discord://`.
pub fn arguments(link: &ClientPlace) -> [String; 3] {
    ["--url".into(), "--".into(), link.app_url()]
}

/// Opens links in the client this runs in.
pub struct Here;

impl ClientLinkSink for Here {
    fn go(&self, plugin: &str, asked: Asked) -> Result<(), String> {
        if cfg!(target_os = "macos") {
            return mac_go(plugin, &asked);
        }
        if !cfg!(windows) {
            return Err("opening a link in the client works on Windows only".into());
        }
        let files = phoecord_transport::phoenix_store::data_dir_here();
        let args = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
        let alone = std::env::var_os(ALONE_VAR).is_some();
        if let Some(why) = blocked(args.skip(1), alone, files.as_deref()) {
            return Err(why.into());
        }
        on_screen(files.as_deref(), &asked)?;
        start(plugin, &asked.link)
    }
}

/// The name in `skip::NOT_RUN_ON_MAC` of what opens `plugin`'s links on macOS: ChannelTabs'
/// bookmarks and the click on UserVoiceShow's badge.
fn mac_part(plugin: &str) -> Option<&'static str> {
    match plugin {
        phoecord_plugins::channel_tabs::PLUGIN_ID => Some("channel_tabs"),
        "user_voice_show" => Some("voice_marks"),
        _ => None,
    }
}

/// macOS: hands a link of [`mac_part`]'s plugins to the running client by `open`
/// ([`mac_arguments`]), once `PHOECORD_MAC_TRY` names the part. Any other plugin's is refused.
fn mac_go(plugin: &str, asked: &Asked) -> Result<(), String> {
    let part = mac_part(plugin).ok_or("opening a link in the client works on Windows only")?;
    #[cfg(target_os = "macos")]
    if let Some(why) = crate::hooks::skip::not_run_on_mac(part) {
        return Err(why);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = part;
    let args = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
    if let Some(why) = alone(args.skip(1), std::env::var_os(ALONE_VAR).is_some()) {
        return Err(why.into());
    }
    let files = phoecord_transport::phoenix_store::data_dir_here();
    on_screen(files.as_deref(), asked)?;
    let exe = std::env::current_exe().map_err(|e| format!("the client's exe: {e}"))?;
    let bundle = app_bundle(&exe).ok_or("the client runs from no .app bundle")?;
    let mut command = std::process::Command::new("/usr/bin/open");
    command.args(mac_arguments(bundle, &asked.link));
    run(plugin, command)
}

/// Opens `link`, which the user clicked on in the client's own window: it is for the account on
/// screen, whichever that is.
pub fn open(plugin: &str, link: ClientLink) -> Result<(), String> {
    let asked = Asked {
        link: link.into(),
        account: 0,
        several: false,
    };
    Here.go(plugin, asked)
}

/// How long the second start may take to hand the link over before the log says it did not.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

/// Starts the client's exe with `link` on a thread of its own and says in the log how it ended.
/// The link itself is not logged.
fn start(plugin: &str, link: &ClientPlace) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("the client's exe: {e}"))?;
    let mut command = std::process::Command::new(&exe);
    command.args(arguments(link));
    if let Some(folder) = exe.parent() {
        command.current_dir(folder);
    }
    run(plugin, command)
}

/// Runs `command`, which hands a link over, on a thread of its own and says in the log how it
/// ended. The link itself is not logged.
fn run(plugin: &str, mut command: std::process::Command) -> Result<(), String> {
    let plugin = plugin.to_string();
    std::thread::Builder::new()
        .name("phoecord-client-link".into())
        .spawn(move || {
            let how = match command.spawn() {
                Ok(child) => ended(child),
                Err(e) => format!("not started ({e})"),
            };
            crate::log::Logger::from_env().log(&format!("client link: {plugin}: {how}"));
        })
        .map(drop)
        .map_err(|e| format!("no thread to open the link: {e}"))
}

/// How `child` ended, for the log.
fn ended(mut child: std::process::Child) -> String {
    let since = std::time::Instant::now();
    while since.elapsed() < PATIENCE {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return format!("handed over in {} ms", since.elapsed().as_millis());
            }
            Ok(Some(status)) => return format!("not handed over ({status})"),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(e) => return format!("not known how it ended ({e})"),
        }
    }
    format!(
        "the second start (process {}) did not end: a Discord without PhoeCord may be open",
        child.id()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [&str; 0] = [];

    #[test]
    fn a_link_is_handed_over_as_windows_does_it() {
        let link = ClientLink::parse("https://discord.com/channels/@me/2/3").unwrap();
        assert_eq!(
            arguments(&link.into()),
            ["--url", "--", "discord://-/channels/@me/2/3"]
        );
        let profile = ClientPlace::Profile(42);
        assert_eq!(arguments(&profile), ["--url", "--", "discord://-/users/42"]);
    }

    #[test]
    fn a_mac_link_goes_to_the_running_app_of_this_bundle() {
        let exe = Path::new("/Applications/Discord Canary.app/Contents/MacOS/Discord");
        let bundle = app_bundle(exe).unwrap();
        assert_eq!(bundle, Path::new("/Applications/Discord Canary.app"));
        let link = ClientLink::parse("https://discord.com/channels/1/2").unwrap();
        assert_eq!(
            mac_arguments(bundle, &link.into()),
            [
                "-a",
                "/Applications/Discord Canary.app",
                "discord://-/channels/1/2"
            ]
            .map(OsString::from)
        );
        // An exe outside a bundle has no app to hand the link to.
        assert_eq!(app_bundle(Path::new("/opt/discord/Discord")), None);
        assert_eq!(
            app_bundle(Path::new("/x/Discord.app")),
            None,
            "the exe is no bundle itself"
        );
    }

    #[test]
    fn only_bookmarks_and_voice_badges_go_through_open_on_a_mac() {
        let asked = Asked {
            link: ClientPlace::Profile(42),
            account: 0,
            several: false,
        };
        assert_eq!(mac_part("user_voice_show"), Some("voice_marks"));
        assert_eq!(mac_part("channel_tabs"), Some("channel_tabs"));
        let refused = mac_go("timezones", &asked).unwrap_err();
        assert!(refused.contains("Windows only"), "{refused}");
    }

    #[test]
    fn a_client_that_would_not_take_it_is_not_started_again() {
        let files = std::env::temp_dir().join(format!("phoecord-handoff-{}", std::process::id()));
        std::fs::create_dir_all(&files).unwrap();
        assert!(blocked(NONE, false, Some(&files)).is_some(), "no app.port");
        std::fs::write(files.join(HAND_OFF), "1").unwrap();
        assert_eq!(blocked(NONE, false, Some(&files)), None);
        let plain = ["--start-minimized", "--url", "--", "discord://-/"];
        assert_eq!(blocked(plain, false, Some(&files)), None);
        assert!(blocked(NONE, false, None).is_some());
        assert!(blocked(NONE, true, Some(&files)).is_some());
        for alone in ALONE {
            assert!(blocked([alone], false, Some(&files)).is_some(), "{alone}");
        }
        let _ = std::fs::remove_dir_all(&files);
    }
}

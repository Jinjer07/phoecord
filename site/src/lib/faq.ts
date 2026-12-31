// FAQ copy in English, Russian and Turkish: a change goes into all three (content.test.ts checks). Facts come from README.md, docs/TERMS.md, SECURITY.md and docs/RUNBOOK.md;
// when those change, update the answers here. Shown on /guides; what a guide or the wiki explains in full
// gets a line or two and a link. Inline formatting: `code`, **bold**, [text](url).
import type { Lang } from "../i18n";
import { CANARY, CANARY_FILES_ONLY, MACOS, STABLE, STABLE_OLDER, list } from "./builds.ts";

/** `id` is the question's own address, `/guides/#<id>`: links to it are out there, so it never changes. */
export interface QA { id: string; q: string; a: string }
export interface Category { id: string; title: string; items: QA[] }

const REPO = "https://github.com/Nanda070/phoecord";
const DC = "https://discord.gg/dV3pVd2aDY";

export const FAQ: Record<Lang, Category[]> = {
  en: [
    {
      id: "basics",
      title: "The basics",
      items: [
        {
          id: "what-is-phoecord",
          q: "What is PhoeCord?",
          a: "PhoeCord is a free, open-source mod for Discord's native desktop client (Project Phoenix, built with Rust and GPUI). It also works with today's Discord. It adds plugins and themes, the way Vencord does for the Electron client. License: GPL-3.0-or-later.",
        },
        {
          id: "what-is-phoenix",
          q: "What is Discord Phoenix?",
          a: "Phoenix is Discord's new native desktop client: a compiled Rust program instead of a JavaScript app. That is why Vencord cannot patch it, and why PhoeCord works differently from it.",
        },
        {
          id: "vs-vencord",
          q: "How is PhoeCord different from Vencord?",
          a: "Vencord patches JavaScript inside Electron. Phoenix has no JavaScript to patch, so PhoeCord works in two layers: a local **network** layer that rewrites Discord's REST and Gateway traffic, and a small in-process **UI** layer (the loader) for themes, settings pages and on-screen plugins. Plugin names match Vencord's, so your settings import one to one.",
        },
        {
          id: "ordinary-discord",
          q: "Does it work with the Discord I use now (Electron)?",
          a: "Partly. In the ordinary Discord (Stable, PTB, Canary) the plugins that work on Discord's traffic run, fully or in part. Everything PhoeCord draws on screen (its settings pages, themes, menu entries, buttons, windows) needs Discord Phoenix on Windows, Linux or a Mac with Apple Silicon. Each plugin's [page](/plugins) says what it needs.",
        },
        {
          id: "free",
          q: "Is it free?",
          a: "Yes, completely. No ads, no accounts, no subscriptions. The code is GPL-3.0-or-later; the plugin SDK and the plugin contract (`wit/`) are MIT.",
        },
        {
          id: "who",
          q: "Who makes it?",
          a: "PhoeCord is made by Cheterin Group, led by Nanda, with contributors on GitHub. See the [Credits](/credits) page.",
        },
        {
          id: "official",
          q: "Is it official or affiliated with Discord or Vencord?",
          a: "No. PhoeCord is unofficial and not affiliated with, endorsed by or supported by Discord Inc., Vencord or Zed Industries.",
        },
      ],
    },
    {
      id: "safety",
      title: "Safety and rules",
      items: [
        {
          id: "ban",
          q: "Can I get banned for using it?",
          a: "Modifying the Discord client is against Discord's Terms of Service, as with Vencord and every other client mod. Discord may limit, suspend or ban an account that uses one. You accept that risk when you install PhoeCord; the team cannot restore a banned account. Plugins that do many actions at once (mass delete, mass send, mass join) raise the risk.",
        },
        {
          id: "data",
          q: "Does PhoeCord collect my data? Is there telemetry?",
          a: "No telemetry, no analytics, no accounts, and nothing is sent to the developers. PhoeCord itself connects to the internet for these things: its update check on GitHub, or on phoecord.dev where GitHub doesn't open (at most once an hour, you can turn it off), a newer Discord Phoenix build on Discord's servers when you start a Phoenix that PhoeCord installed (Windows), and the community plugin catalog on GitHub (and lists you added yourself, from their sites) when you open it. While automatic plugin updates are on, it also asks GitHub every few hours for signed plugin data and updates of catalog plugins (switch off **Update plugins automatically** on the Plugins page). It also reads the list of PhoeCord's badges from GitHub once an hour and that of its banners every 5 minutes while GlobalBadges and USRBG are on (they are on by default), fetches a theme or an icon pack (and a theme's picture that is a link) from its site, and, only with the bypass on and when your network gives false addresses for Discord, asks Cloudflare, Google or AdGuard DNS. Some plugins use a service of their own while they are on (for example Translate or USRBG); the plugin's page names it. TimezoneDB, while on with `lookUp` (the default), sends the Discord user ids of message authors, and of people whose local time you ask for, to `timezonedb.catvibers.me`; turn `lookUp` off to keep to your own list. The whole list: [what goes over the network](/wiki/privacy#network).",
        },
        {
          id: "certificate",
          q: "Why does it install a certificate?",
          a: "To read Discord's API and Gateway traffic on your computer, PhoeCord runs a local proxy and shows the client a certificate from its own local certificate authority (CA). That CA is created on your machine on first run, never leaves it, is unique to your install, and is limited by an X.509 name constraint to `discord.com`, `discordapp.com`, `discord.gg` and their subdomains. It cannot impersonate your bank or any other site. Remove it any time with `phoecord untrust`.",
        },
        {
          id: "token",
          q: "Can PhoeCord read my password or my token?",
          a: "It never asks for your password. To let plugins call Discord's API the way the client does, PhoeCord keeps the `Authorization` header of your own client's latest request (one per signed-in account) in memory only: never on disk, never in logs, never given to a plugin (plugins get only the answer). It is dropped after 30 minutes without client traffic or when Discord answers 401.",
        },
        {
          id: "decrypted",
          q: "Is my traffic decrypted?",
          a: "Only Discord's API and Gateway traffic, on your computer, by the local proxy. Everything else (CDN, media, voice, other sites) goes through a plain tunnel that PhoeCord does not decrypt. The proxy accepts connections from `127.0.0.1` only; the one exception is `phoecord dev phone`, which you start yourself to let an iPhone in your Wi-Fi in.",
        },
        {
          id: "genuine",
          q: "How do I know a download is genuine?",
          a: "Every release has a `SHA256SUMS` file, and `SHA256SUMS` is signed with one of PhoeCord's minisign release keys (since 1.0.0 the second one). Check the hash of your file against it, and check the signature with `minisign -Vm SHA256SUMS -p update-key-2.pub` (`update-key.pub` for 0.10.4 and older; both are in `crates/phoecord-installer/` in the repository). Only download from [phoecord.dev](/download) or the [GitHub releases](" + REPO + "/releases).",
        },
        {
          id: "vulnerability",
          q: "I found a vulnerability or a leak. What do I do?",
          a: "Report it privately, never in a public issue: DM `nandak070` on Discord, as described in [SECURITY.md](" + REPO + "/blob/main/SECURITY.md).",
        },
      ],
    },
    {
      id: "install",
      title: "Installing and updating",
      items: [
        {
          id: "systems",
          q: "Which systems are supported?",
          a: "Windows 10 and 11 (x64), macOS 13 Ventura or later (Apple Silicon only; Intel Macs build from source since 0.10.1) and Linux x86_64 (`.deb` for Debian, Ubuntu, Mint; `.rpm` for Fedora, openSUSE; `.AppImage` or `.flatpak` for other distributions). There is a command-line archive too. Linux ARM64 has a `.deb`, an `.rpm` and an archive, but Discord ships no Phoenix for it yet. PhoeCord's on-screen part in Discord Phoenix runs on Windows, on Linux (since 1.0.0, Phoenix Stable) and on macOS with Apple Silicon (since 1.2.0, with fewer on-screen plugins). Android phones have [a PhoeCord of their own](/guides/phoecord-android), installed [on the phone itself](/android) or from a computer. Android support is in beta.",
        },
        {
          id: "which-file",
          q: "Which file do I download?",
          a: "The [Download](/download) page offers the right file for your system. All files and what to do with them: [installing PhoeCord](/guides/install-phoecord). On an Intel Mac you [build from source](/wiki/development#build).",
        },
        {
          id: "smartscreen",
          q: "Windows says \"Windows protected your PC\". Is that normal?",
          a: "Yes. The file has no paid publisher certificate, so Windows warns. Press **More info**, then **Run anyway**. How to check the file first: [installing PhoeCord](/guides/install-phoecord).",
        },
        {
          id: "mac-blocked",
          q: "macOS says the app is blocked or \"damaged\".",
          a: "PhoeCord has no Apple developer certificate, so macOS blocks it the first time. You allow it once in **System Settings → Privacy & Security**. Step by step: [Discord Phoenix on a Mac](/guides/discord-phoenix-mac).",
        },
        {
          id: "antivirus",
          q: "My antivirus flags `version.dll` (Windows Defender: `Trojan:Win32/Posilod`).",
          a: "`version.dll` (in PhoeCord's `loader` folder) is PhoeCord's loader, the part that runs inside Discord Phoenix. Discord loads it instead of Windows' own `version.dll` and it then works inside Discord's process; real malware uses the same trick, so Microsoft's cloud heuristic (the `!cl` in the name) flags any unsigned file that does it. If you got PhoeCord from phoecord.dev or the GitHub releases and the hash of the file you downloaded matches `SHA256SUMS`, it is a false positive. Until the vendor clears it: Windows Security → Virus & threat protection → **Protection history**, restore the file, then add `%LOCALAPPDATA%\\PhoeCord` under **Exclusions**. Tell us the release and the detection name in [Discord](" + DC + ") so it can be submitted to the vendor. If the hash does not match, do not run it and report it privately.",
        },
        {
          id: "self-update",
          q: "Does it update itself?",
          a: "Yes. It looks for a new version at most once an hour, checks its signature and installs it while Discord is closed, never while you use it. A note in Discord says when one is ready. Some things update without a new PhoeCord: plugins from the official catalog (when the new version asks for nothing new) and signed data for built-in plugins. More: [updates](/wiki/updates#auto-updates).",
        },
        {
          id: "stop-updates",
          q: "How do I stop automatic updates?",
          a: "Turn off \"Install updates automatically\" in the window's Settings, or put `[update] auto = false` in `config.toml`. `phoecord upgrade` still checks when you ask.",
        },
        {
          id: "update-by-hand",
          q: "How do I update by hand?",
          a: "Install the new file over the old one; your settings, plugins and themes stay. Step by step: [updating PhoeCord](/guides/update-phoecord). If GitHub doesn't open for you, the [download page](/download#mirror) has the same files from this site.",
        },
        {
          id: "uninstall",
          q: "How do I uninstall it?",
          a: "On Windows through Installed apps. On Linux and Mac press Uninstall in the PhoeCord window first and delete the program after that. What goes and what stays: [uninstalling PhoeCord](/guides/uninstall-phoecord).",
        },
      ],
    },
    {
      id: "using",
      title: "Using it",
      items: [
        {
          id: "get-phoenix",
          q: "How do I get Discord Phoenix?",
          a: "If Discord's settings have a **Phoenix** page, press **Switch to Phoenix** there. If not, PhoeCord installs Discord Phoenix for you on Windows and Linux. Step by step: [getting Discord Phoenix](/guides/get-discord-phoenix). From then on open it with the **Discord Phoenix (PhoeCord)** shortcut.",
        },
        {
          id: "builds",
          q: "Which Discord Phoenix builds are supported?",
          a: "On Windows: **Stable " + STABLE + "** (the default; it is also Discord's early-access Phoenix, opened with the **Discord Phoenix (PhoeCord)** shortcut); the older " + list(STABLE_OLDER, "en") + " still work; and **Canary** " + list(CANARY, "en") + " (" + list(CANARY_FILES_ONLY, "en") + " were checked in Discord's files only, not in a running client). On Linux: the same Stable builds. On macOS (Apple Silicon): Stable " + list(MACOS, "en") + ". A newer build usually works at once, because PhoeCord finds its hooks in Discord's own code; if it cannot find them, Discord opens without plugins (gate-only) until a PhoeCord update. Development builds are not supported.",
        },
        {
          id: "start-discord",
          q: "How do I start Discord with PhoeCord?",
          a: "With the **Discord Phoenix (PhoeCord)** shortcut (PhoeCord makes it again if it is gone; to keep the desktop one gone, turn off **Keep a shortcut on the desktop** in the PhoeCord window's Settings, which updates and Phoenix installs honour since 1.4.0), or with **Open Discord** in the PhoeCord window. From a terminal: `phoecord launch --channel phoenix` (`--release stable|canary`, Stable is the default; `--build latest` downloads the newest build first). The ordinary Discord starts with `phoecord launch --channel stable` (also `ptb`, `canary`). With several clients installed and no `--channel`, `launch` lists them and stops instead of guessing.",
        },
        {
          id: "two-accounts",
          q: "Can I use two accounts at once?",
          a: "Yes. A **profile** is a second Discord with its own account, plugins and data, open beside the first: add it in the PhoeCord window under **Settings** > **Profiles** (or `phoecord profiles add <name>`), open its shortcut **Discord (PhoeCord, <name>)** and sign in there yourself (not in PhoeCord Portable). To only switch between more accounts in one Discord, turn on **MoreAccounts**: the account switcher then keeps up to 10 instead of five (it can be set from 5 to 20; turn it on, then restart Discord). Both since 1.6.25. More: [profiles](/wiki/launch#profiles).",
        },
        {
          id: "what-works",
          q: "What works on Phoenix?",
          a: "PhoeCord's own section in Discord's settings (**Plugins** with filters, **Themes**, **Backup & Restore** and pages of plugins such as Experiments, BetterSessions, ImplicitRelationships and QuestMaster), themes, PhoeCord's entries with their own icons in the message, user and channel menus, buttons in the chat bar, toasts, plugin windows, and many on-screen plugins such as MessageLogger, PinDMs, PermissionsViewer, CallTimer, ShowConnections and ViewIcons, besides every network plugin. The [plugin list](/plugins) shows each plugin's status.",
        },
        {
          id: "not-yet",
          q: "What does not work yet?",
          a: "Some plugins work only on Windows so far, and some have parts that are not ported: the plugin's page says so, and the plugin's card marks a part that is off on your Discord build. In a server's menu PhoeCord's entries sit in one \"PhoeCord\" submenu. A click on a member-list row opens no profile and no menu: that is Phoenix's own issue (it happens without PhoeCord's plugins too), so click the author of a message or open the DM instead. A newer Canary may start gate-only until it is supported.",
        },
        {
          id: "linux",
          q: "Does PhoeCord run in Discord Phoenix on Linux?",
          a: "Yes, since 1.0.0, on Discord Phoenix **Stable** (x86_64): " + list([STABLE, ...STABLE_OLDER], "en") + ". Install the `.deb` or `.rpm` (for the `.rpm`, signed since 1.6.12, import the key first: `sudo rpm --import https://phoecord.dev/phoecord-rpm.asc`), or on another distribution the `.AppImage` or the `.flatpak` (the Flatpak copies PhoeCord to your user folder and runs it outside its sandbox), open **PhoeCord** from the app menu, press **Install PhoeCord**, and start Discord with the **Discord Phoenix (PhoeCord)** entry. PhoeCord's settings pages, plugin entries in the right-click menus, profile sections, plugin windows, themes and most of the plugins' parts in the chat work there (thanks to mKonic and VitzS7 for the port work); it runs through the proxy, so the certificate must be trusted (NSS `certutil`). Not on Linux: the in-process transport, the owner crown, streamer mode's automatic switch, CharacterCounter and what a plugin's page calls Windows only. Phoenix itself needs `libxkbcommon-x11`.",
        },
        {
          id: "switch-plugins",
          q: "How do I turn plugins on and off?",
          a: "On the **Plugins** page: in Discord's own settings (PhoeCord's section at the end of the sidebar) or on the **Plugins** tab of the PhoeCord window. It is one list of built-in plugins, installed packages and community plugins, with filters for what to show, the source and tags (PhoeCord 1.6.25 still shows it as two pages, **Catalog** and **Installed**). From a terminal: `phoecord enable <id>`, `phoecord disable <id>`, `phoecord toggle <id>`, and `phoecord plugins` lists them. On by default are `no_track`, `global_badges`, since 1.6.19 `usrbg` and, since 1.6.13, three that repair mistakes of Discord's own: `sticker_server_icons`, `fix_codeblock_gap` and `valid_reply`; everything else is off until you turn it on.",
        },
        {
          id: "slash-commands",
          q: "What do the `/phoecord` commands do?",
          a: "Many plugins with a data side answer in chat through a `/phoecord ...` command (for example `/phoecord members`, `/phoecord tags`, `/phoecord sessions`). The answer is a local message that only you see.",
        },
        {
          id: "settings-place",
          q: "Where are my settings?",
          a: "In `config.toml`, in PhoeCord's settings folder: `%APPDATA%\\phoecord` on Windows, `~/.config/phoecord` on Linux, `~/Library/Application Support/phoecord` on a Mac. You change them in the PhoeCord window or in PhoeCord's section of Discord's settings. All files: [files and logs](/wiki/files).",
        },
        {
          id: "from-vencord",
          q: "Can I move my Vencord settings over?",
          a: "Yes. PhoeCord reads Vencord's settings, switches on the plugins of the same name and copies their settings. From a CSS theme the colours come over, with its rules on Discord's main parts. Step by step: [Vencord for Discord Phoenix](/guides/vencord-for-discord-phoenix).",
        },
        {
          id: "sign-in",
          q: "Discord opens without PhoeCord after Windows starts.",
          a: "Since 1.0 PhoeCord replaces Discord's own autostart with \"Open Discord with PhoeCord at startup\" (on by default; a switch in the PhoeCord app's Settings, or `phoecord autostart discord on|off`). If Discord's own \"Open Discord\" setting puts its entry back, PhoeCord removes it again the next time it starts. Keep \"Open Discord\" turned off in Discord's own settings, so the two do not race.",
        },
        {
          id: "which-plugins",
          q: "Which plugins are available?",
          a: "Every Vencord plugin that makes sense on a native client, plus extra ones, mapped one by one with its status. See the [plugin list](/plugins) (searchable, always built from the repository). Plugins made by others are in the community catalog, on the **Plugins** page inside PhoeCord.",
        },
        {
          id: "planned",
          q: "Why is a plugin marked Planned or Partial?",
          a: "Nearly every plugin is built. \"Ready\" works today, \"Partial\" works in part (the plugin's page says what is missing), \"Planned\" is not built yet. A card also names the release the plugin came with.",
        },
        {
          id: "vpn",
          q: "Can I use it with a VPN, zapret or behind a proxy?",
          a: "Yes, with one setting. PhoeCord's proxy connects to Discord itself, outside your VPN app's per-app rules. Set `upstream = \"socks5://127.0.0.1:1080\"` (or `http://host:port`) in `config.toml` to send its connections through the same tunnel, then check with `phoecord selftest`. Credentials in the upstream address are not supported. The update check does not use `upstream`.",
        },
        {
          id: "other-mods",
          q: "Does it work together with other mods?",
          a: "On Phoenix it can load another mod's DLL next to its own loader: `phoecord launch --channel phoenix --also-inject <DLL>` (repeatable) or `[phoenix] also_inject` in `config.toml`.",
        },
        {
          id: "discord-updated",
          q: "Discord updated Phoenix and PhoeCord is gone. What now?",
          a: "Close Discord fully (also from the tray) and start it with the **Discord Phoenix (PhoeCord)** shortcut: it always starts the newest Phoenix with PhoeCord. If that build is not supported yet, Discord opens gate-only, without plugins, until the next PhoeCord update.",
        },
        {
          id: "newest-phoenix",
          q: "How do I get the newest Phoenix?",
          a: "The early-access Phoenix is updated by Discord itself, and the shortcut starts the new one. A Phoenix PhoeCord installed follows its release by itself: each start looks for a newer build, downloads it in the background (checked against Discord's SHA-256) and uses it next time, once it passes PhoeCord's check; until then you stay on the previous one. In the app, tab **Install**, card **Discord build**, choose **Stable** or **Canary** and press **Update to …**; from a terminal, `phoecord launch --channel phoenix --release canary --build latest`.",
        },
        {
          id: "gate-only",
          q: "What is gate-only?",
          a: "Phoenix started without plugins, without the proxy and without PhoeCord's hooks (on a Phoenix PhoeCord installed, only its access-screen bypass stays). PhoeCord does it by itself on a Discord build it cannot find its hooks on (for example a newer Canary), so a new build still opens. The app's Settings has **Gate-only start** (Automatic, Always, Never); `phoecord launch` takes `--gate-only` and `--full`.",
        },
        {
          id: "plugin-gone",
          q: "Why is a plugin or a section gone?",
          a: "Since 1.6.25, after a Discord update a card names the plugins that lost their place in the new build: they come back with a PhoeCord update. Some plugins were also removed for good between 0.10.3 and 1.0.3, because Phoenix does the job itself or the owner chose not to keep them (NotificationVolume, BetterRoleContext and BetterFolders came back later). CustomRPC is archived and cannot be switched on. Settings left for removed plugins in `config.toml` are ignored.",
        },
        {
          id: "experiments",
          q: "Where are Experiments and Sessions?",
          a: "They are pages in PhoeCord's section of Discord's own settings, listed while the Experiments or BetterSessions plugin is on.",
        },
        {
          id: "hide-button",
          q: "How do I hide a plugin's chat bar button?",
          a: "In Discord's settings open PhoeCord's **Plugins** page and press **Manage plugin UI elements**: each button a plugin puts over the chat box has a switch there. Since 1.4.4 FakeDeafen and GameActivityToggle (its button is in the account panel) also have **Show a button** in their own settings (`showButton`).",
        },
        {
          id: "message-logger",
          q: "MessageLogger: how do I get red text, and where is the edit history?",
          a: "Open PhoeCord's **Plugins** page, MessageLogger's settings. **Deleted messages** is **Red background** by default (the message stays in place under a dim red tint, as in Vencord); choose **Red text** for red text, or **Off** to keep none. **Edit history** is **Behind a \"History\" link** by default; **Below the message** shows the earlier versions without a click, and **Off** keeps none. **Edit History** in an edited message's menu (or a click on its earlier versions) opens a window with every version, its time and copy lines; Discord's own \"(edited)\" mark does not open it. (Vencord's look, above the text, is only in `config.toml`: `editHistory = \"above\"` under `[plugins.message_logger]`; on current Discord builds many messages still show it below.) **Collapse deleted messages** folds deleted ones. These are read when the client starts, so restart Discord after changing them. Your own deleted messages stay too, and a kept message never pings you.",
        },
        {
          id: "pin-dms",
          q: "How do PinDMs categories work?",
          a: "Right-click a DM: all of PinDMs' lines are in one **Pin DMs ›** submenu (up to 15 categories, plus New category and Edit categories). Click a category's header to collapse or open it: a collapsed category leaves no gap, and opening it shows its DMs at once.",
        },
        {
          id: "theme-updates",
          q: "Do themes update themselves?",
          a: "The shipped themes (Default, High Contrast, Light, Midnight, since 1.3.9 ClearVision, system24 and the four Catppuccin flavours, since 1.4.1 Cyberpunk, since 1.4.4 Modern Glass and Modern Glass Light, and since 1.6.0 Dark Matter, Discord+ and NotAnotherAnimeTheme) do, since 1.0.5: when PhoeCord ships a newer version and you have not edited the file, it is replaced on the next start. A theme you edited is left as it is; delete `high-contrast.toml` or `light.toml` in your themes folder to get the new one. A shipped theme that is new (for example Cyberpunk) appears on the Themes page by itself, unless you deleted it before. Since 1.2.0 Midnight brings Midnight's layout too (rounded islands, the small user panel, window control dots): pick it in PhoeCord's Themes with Discord's **Settings → Appearance** on **Dark**.",
        },
        {
          id: "mac",
          q: "Does PhoeCord work in Discord Phoenix on macOS?",
          a: "Yes, on Apple Silicon. The on-screen part runs there since 1.2.0 (Discord Phoenix Stable " + list(MACOS, "en") + "): `phoecord launch --channel phoenix`, or the `Discord <channel> (PhoeCord)` app in `~/Applications` that the setup makes, starts a re-signed copy of Phoenix with PhoeCord's settings page, themes (with a background picture), plugin entries in the right-click menus since 1.3.0 and the plugins that were found on arm64; plugins not ported to Apple Silicon yet stay off there. If Discord says \"Build expired\", turn on **Keep using a Discord build that has expired** on PhoeCord's page in Discord's settings (off by default).",
        },
        {
          id: "mac-screen-recording",
          q: "On a Mac, screen sharing shows nothing although Screen Recording is on.",
          a: "macOS ties Screen Recording and Input Monitoring to the signature of the app that asked. PhoeCord starts a copy of Discord Phoenix, and until 1.6.25 the copy got a new signature with every Discord update, so the switch in **System Settings → Privacy & Security** stayed on but belonged to the old copy. Now the copy is signed with a key made on your Mac and has its own name for macOS (`dev.phoecord.phoenix.` and twelve characters), so a permission given once stays across updates. After the update macOS asks for it once more, and Discord may ask you to sign in again. If the switch is on and sharing still shows nothing: quit Discord, run `tccutil reset ScreenCapture com.hnc.Discord` in Terminal (with a PhoeCord that already signs the copy, put in the name that `defaults read \"$HOME/Library/Application Support/phoecord/phoenix-macos/Discord.app/Contents/Info\" CFBundleIdentifier` prints), start Discord with PhoeCord, share your screen and allow it again.",
        },
        {
          id: "mac-left-speaker",
          q: "On a MacBook, calls play at full volume in the left speaker and the others hear echo.",
          a: "Discord's own app plays the left speaker of a MacBook quieter during a call, because the microphone sits next to it. In the copy of Discord Phoenix that PhoeCord starts, this may not happen. The copy is signed on your Mac and is not Discord's signed app; which part of that makes the difference is not known yet. Until then use headphones or an external microphone, or start Discord without PhoeCord for the call. Keep **Echo Cancellation** on in **User Settings → Voice & Video**.",
        },
        {
          id: "menu-entries",
          q: "Why does a plugin's entry show only on some messages?",
          a: "Since 1.0.3 PhoeCord draws a plugin's entry in a message's menu only where it fits: Silent Delete on your own messages, Image File Names, Search Image and Zoom image on messages with an image, Copy File Contents on messages with a text file, Picture in Picture on messages with a video, Download Attachments on messages with attachments, Hide or Show Media on messages with attachments, embeds, stickers or components, and Copy Emoji Markdown and Emoji... on messages with a custom emoji. Silent Delete does not show on another person's message even if you may manage messages.",
        },
        {
          id: "nitro-grey",
          q: "My Nitro colour theme turned grey.",
          a: "That is ClientTheme. With its default colour it repaints Discord's own Nitro colour theme grey. Turn ClientTheme off on the **Plugins** page (restart Discord if the grey stays) and your theme comes back.",
        },
        {
          id: "theme-no-change",
          q: "I picked a PhoeCord theme and nothing changed.",
          a: "Check Discord's own colour theme in **Settings → Appearance**. A Nitro colour theme (for example Midnight Blurple) paints its own backgrounds over PhoeCord's palette, so the theme loads but hardly shows. Switch Discord to **Dark** or **Light**. PhoeCord says so on its Themes page when it sees this.",
        },
        {
          id: "own-css",
          q: "Can I write my own CSS or install a theme from a link?",
          a: "Yes, both since 1.6.0, on PhoeCord's Themes page. Quick CSS holds your own rules for Phoenix; it is not the CSS of Vencord. Step by step: [themes and your own CSS](/guides/themes-and-quick-css).",
        },
        {
          id: "video-background",
          q: "Can I have a video as the background?",
          a: "Yes, on Windows since 1.6.25. On PhoeCord's **Themes** page pick an MP4, WebM or MOV file of your own, up to 500 MB: it loops without sound behind Discord. On Linux the background stays still. More: [themes](/wiki/themes).",
        },
        {
          id: "game-mode",
          q: "Emojis and GIFs say they are off while Game Mode is active.",
          a: "Turn on AlwaysAnimate and restart Discord. Animated emojis, GIFs, stickers, server icons and banners then move whatever your settings say, also when Discord is not the focused window, and PhoeCord switches Game Mode off inside the client. Your account's own settings are not changed: turn the plugin off and restart to get them back.",
        },
        {
          id: "character-counter",
          q: "Is there a character counter?",
          a: "Yes: CharacterCounter (off by default) shows a muted \"152/2000\" in the chat bar's button row (4000 with Nitro), turning yellow, orange and red as you near the limit. It works on Windows in Discord Phoenix Stable; it is not on Linux or macOS. If it ever misbehaves, start Discord with the environment variable `PHOECORD_DRAFT_READER=off`.",
        },
        {
          id: "own-banner",
          q: "How do I get a profile banner without Nitro?",
          a: "Since 1.6.19 PhoeCord has its own. The easiest way is the page **PhoeCord banner** in PhoeCord's section of Discord's settings (USRBG must be on): **Set my banner** or **Set my profile background** send the picture you pick from your account in a direct message to our bot; be on our Discord server and allow its direct messages. Or on our Discord server open **#banners**, press **Set my banner** and send a PNG, JPG or GIF up to 10 MB, or press **Take it from USRBG** if you have one there. Somebody of the team looks at it and the bot writes you the answer; after a yes it shows within a few minutes. People with PhoeCord 1.6.19 or newer on Discord Phoenix see it, others see your usual profile. You can also take one from **#banner-gallery**: press **Use this banner** under it, or write its number in **Set my banner**. **Remove it** takes yours off. Seen working on Windows, not tried on Linux and macOS yet. The bot takes a picture for the background of your whole profile card the same way: PhoeCord draws it behind the card's content, darkened so the text stays readable (Windows for now). In 1.6.25 it is missing on the full profile window (**View Full Profile**); that is fixed for the next release.",
        },
        {
          id: "usrbg",
          q: "USRBG banners are missing, or a banner does not move.",
          a: "Update PhoeCord, check that USRBG is on and, since 1.6.19, that the USRBG banners are on in its settings, and restart Discord after switching it. Animated (GIF) banners play too.",
        },
        {
          id: "portable",
          q: "Is there a portable version?",
          a: "Yes, on Windows. PhoeCord Portable (Discord Phoenix with PhoeCord in one folder, no installer, no admin rights) has its own [repository](https://github.com/phoecord/phoecord-portable). Unzip it anywhere and run `PhoeCord Portable.exe`: it downloads PhoeCord and Discord Phoenix on first start, updates itself and keeps your data in its `data` folder. Only the local certificate is outside it: Windows asks you to allow it once per PC. It writes `data\\phoecord\\portable.log` if something stalls. The [Download](/download) page links the zip.",
        },
        {
          id: "languages",
          q: "What languages does it speak?",
          a: "The installer, the window, PhoeCord's pages in Discord and the plugins come in English, Russian, Polish (since 1.0.8), Spanish (since 1.4.1), Turkish (since 1.5.6) and Indonesian (since 1.6.3): the system's language is picked, and you can change it in the settings. Some plugins' `/phoecord` answers are in English only. This site, the [guides](/guides) included, is in English, Russian and Turkish.",
        },
        {
          id: "move",
          q: "How do I move everything to another computer?",
          a: "With one backup file from PhoeCord's section in Discord's settings. Step by step: [moving PhoeCord](/guides/move-settings).",
        },
      ],
    },
    {
      id: "problems",
      title: "Something is broken",
      items: [
        {
          id: "connecting",
          q: "Discord says \"connecting\" forever.",
          a: "Is the proxy running (`phoecord run`)? Is the port free (`listen` in `config.toml`)? If the message is \"address used by another program\", something else holds the port: change `listen`. Start Discord with `phoecord launch` rather than directly. The same goes for a Discord that works in the browser but not in the app: it was started without the proxy, so quit it completely first.",
        },
        {
          id: "tls",
          q: "Certificate or TLS errors in the client.",
          a: "The local CA is not trusted. Run `phoecord trust` and restart Discord. On Linux the NSS `certutil` tool must be installed; Flatpak and Snap have their own NSS databases. If Discord restarts in a loop or never finishes \"Starting\", this is the usual cause.",
        },
        {
          id: "plugin-nothing",
          q: "A plugin does nothing.",
          a: "Gateway plugins start when Discord reconnects: restart Discord with **Restart Discord** on PhoeCord's page in Discord's settings (on Windows Ctrl+R does the same). Look for `config not reloaded` in the log: it means the TOML has an error. Check that the plugin is on in `phoecord plugins`.",
        },
        {
          id: "broke-after-update",
          q: "Plugins broke after a Discord update.",
          a: "Start Discord with the **Discord Phoenix (PhoeCord)** shortcut first. If Discord opens without plugins, the new build is not supported yet and started gate-only: it is expected, and a PhoeCord update brings support. If Discord opens and a card says that some plugins are off, only those lost their place in the new build: the rest work, your settings are kept, and a PhoeCord update brings them back. Network plugins rarely break; `phoecord selftest` checks REST and Gateway against the real Discord with no login.",
        },
        {
          id: "no-access",
          q: "Discord opens on a \"No Access\" screen.",
          a: "Update PhoeCord (it updates itself, or install the new file over the old one) and start Discord with the **Discord Phoenix (PhoeCord)** shortcut. If you still see it, send `%LOCALAPPDATA%\\PhoeCord\\loader.log`.",
        },
        {
          id: "no-notifications",
          q: "New messages give no notification and no sound.",
          a: "On Windows, on accounts Discord itself has not let into Phoenix, Discord held these notifications back. PhoeCord 1.4.4 lets them through: update it and restart Discord. If they are still missing, check Discord's notification settings, mutes and Do Not Disturb, then send the line of `%LOCALAPPDATA%\\PhoeCord\\loader.log` that starts with `message_alerts:`.",
        },
        {
          id: "not-available",
          q: "Phoenix shows \"This app isn't available for your account\".",
          a: "Phoenix was started without PhoeCord. Close it and start it from the PhoeCord window or the **Discord Phoenix (PhoeCord)** shortcut (Discord's own shortcut starts Phoenix without PhoeCord).",
        },
        {
          id: "crash",
          q: "The client crashes on start with the loader installed.",
          a: "Start it once without plugins: `phoecord launch --channel phoenix --gate-only`. Since 1.6.0 PhoeCord does a start without plugins by itself after two crashes in a row. Then go through [Discord does not start](/guides/discord-does-not-start).",
        },
        {
          id: "safe-mode",
          q: "Discord opened with every plugin off. What is that?",
          a: "Safe mode, since 1.6.0: Discord crashed or froze twice in a row right after it started, so PhoeCord started it once without plugins. Your settings are kept. How to go on: [safe mode](/wiki/launch#safe-mode).",
        },
        {
          id: "update-refused",
          q: "An update was refused.",
          a: "Nothing was installed, and that is by design: the download did not match `SHA256SUMS`, or `SHA256SUMS` was not signed with one of PhoeCord's release keys. **PhoeCord 0.10.3 and older** know only the first key and cannot verify releases since 1.0.0 (\"SHA256SUMS.minisig does not verify with PhoeCord's key\"): install the latest version once by hand from [phoecord.dev](/download), after that updates install by themselves. Otherwise run `phoecord upgrade` again; if it keeps failing, report it privately, with the release and file name.",
        },
        {
          id: "green-stream",
          q: "Streams I watch are green or striped.",
          a: "**Linux:** with new Intel graphics (Xe2 and later) the driver keeps the frames of a stream compressed, and Discord reads them as plain ones: the picture turns green. It is Discord's own bug and happens without PhoeCord too. Quit Discord fully and start it with compression off for it: `INTEL_DEBUG=noccs phoecord launch`. **Windows:** people with AMD and Intel cards have reported it too. Update the graphics driver from the maker's site and restart Discord. If it stays, turn on **SoftwareVideoDecode** in PhoeCord's plugins and restart Discord: streams and cameras are then decoded by the processor, not by the card's video decoder, which loads the processor more. If the picture is still green, quit Discord fully, start it with Discord's own shortcut (that is without PhoeCord) and watch a stream again, then tell me what you saw, your card, its driver version and the stream's video codec (in the stream's info).",
        },
        {
          id: "blank-emoji",
          q: "Emoji are blank spaces on Windows.",
          a: "Phoenix on Windows draws only colour emoji made of layered glyphs, as in Windows' own emoji font. If that font was replaced with another one, for example with Apple-style emoji, its emoji come out empty. A `seguiemj_0.ttf` beside `seguiemj.ttf` in `C:\\Windows\\Fonts` can be a sign of it. It is the client's own limit, and PhoeCord changes no fonts: remove the replacement font and restart Discord.",
        },
        {
          id: "unknown-dock-icon",
          q: "GNOME on Wayland shows an \"Unknown\" icon in the dock.",
          a: "That is Discord's own window: on Wayland Discord hides it without closing it, and GNOME lists it without a name. It happens without PhoeCord too, so the fix has to come from Discord. Until then, quit Discord fully and start it without Wayland: `env -u WAYLAND_DISPLAY phoecord launch`.",
        },
        {
          id: "rtl-names",
          q: "An Arabic or Hebrew name runs over the server tag and the time.",
          a: "That is Discord's own bug in how Phoenix draws right-to-left names in a message's header, and it happens without PhoeCord too, so the fix has to come from Discord. Until then, in servers you can give that person a name in Latin letters that only you see: turn on the EditUsers plugin, right-click them and choose **Edit User**. In direct messages, use Discord's own friend nickname.",
        },
        {
          id: "ime-stream-preview",
          q: "Korean or other IME typing breaks while a stream preview plays in a DM.",
          a: "PhoeCord does not handle input method composition, so this looks like Discord's own. To check, quit Discord and start it once without plugins: `phoecord launch --channel phoenix --gate-only`. If typing still breaks there, write the text in another program and paste it, or type after the preview has stopped. If it breaks only with your plugins on, please report it with your logs.",
        },
        {
          id: "amd-stream-flash",
          q: "A stream I watch flashes on an AMD RX 560 or RX 580.",
          a: "Drawing a stream is the work of Discord and the graphics driver, so this looks like a problem between those two. Install the latest driver for your card from amd.com and restart the PC. To check that your plugins and animated background are not involved, start Discord once without plugins: `phoecord launch --channel phoenix --gate-only`. If it flashes there too, report it to Discord, with your card and driver version.",
        },
        {
          id: "second-account-online",
          q: "My other account shows as online while I use this one.",
          a: "That is how Discord Phoenix works: it keeps every account added to one Discord connected in the background, online and away. That is also why a call goes on when you switch accounts. To keep accounts apart, log the second one out here and give it a profile of its own (see \"Can I use two accounts at once?\"). To only hide the account, set its status to Invisible while you are on it.",
        },
        {
          id: "logs",
          q: "Where do I find the logs?",
          a: "Press **Collect logs** on the first tab of the PhoeCord window (Windows and Mac): a zip appears in Downloads, with tokens, cookies, e-mails and IDs hidden. On Linux you take the files by hand. Step by step: [collecting logs](/guides/collect-logs). What each log is: [files and logs](/wiki/files#logs). The two main ones: `loader.log` (the part inside Discord) in `%LOCALAPPDATA%\\PhoeCord` on Windows, and `phoecord.log` (the proxy) in `%APPDATA%\\phoecord`. On Linux both are in `~/.local/share/phoecord`, on a Mac in `~/Library/Application Support/phoecord`. `phoecord paths` prints the folders of your computer.",
        },
        {
          id: "report-bug",
          q: "How do I report a bug?",
          a: "Open an [issue](" + REPO + "/issues) or ask in [Discord](" + DC + "). Say when it started (UTC), your Discord client and version, your PhoeCord version, what you see and what the log says.",
        },
      ],
    },
    {
      id: "plugins",
      title: "Writing plugins",
      items: [
        {
          id: "own-plugin",
          q: "Can I write my own plugin?",
          a: "Yes. Since 1.6.4 a plugin can be [one plain `.js` file](" + REPO + "/blob/main/docs/plugins/javascript.md) with no build step. For more, write a WASM component in Rust or TypeScript (any language that can produce a component works). You do not rebuild PhoeCord: drop the package in `plugins/<id>/` or run `phoecord install`. See the [wiki](/wiki/plugin-dev) and the [plugin guide](" + REPO + "/tree/main/docs/plugins).",
        },
        {
          id: "api-stable",
          q: "Is the Plugin API stable?",
          a: "Plugin API v1 is frozen: a plugin built today keeps loading in every later 1.x PhoeCord. Additions are made without breaking existing plugins.",
        },
        {
          id: "third-party-safe",
          q: "Are third-party plugins safe?",
          a: "WASM plugins run in a sandbox with no files and no process access, only through the host API and only with the `rights` their `plugin.toml` lists (none by default). They reach other sites only with the `fetch` right, and only the ones it names. You see what a plugin asks for and approve it before installing. Each event has a time limit and a 32 MiB memory limit. Native plugins have full rights: install them only from sources you trust.",
        },
        {
          id: "port-vencord",
          q: "How do I port a Vencord plugin?",
          a: "Port it as a built-in Rust plugin, adapting the code with attribution (both projects are GPL-3.0-or-later). The step-by-step guide is [PORTING_PLUGINS.md](" + REPO + "/blob/main/docs/PORTING_PLUGINS.md).",
        },
        {
          id: "contribute",
          q: "How do I contribute?",
          a: "Fork, branch, open a pull request: see [CONTRIBUTING.md](" + REPO + "/blob/main/CONTRIBUTING.md). Plugins, tests, fixtures, docs and research are open to everyone. Every pull request is reviewed and merged by Nanda.",
        },
        {
          id: "catalog",
          q: "How do I get my plugin into the catalog?",
          a: "Press **Add a plugin** in #plugins on Discord, or follow the steps in [phoecord/phoecord-plugins](https://github.com/phoecord/phoecord-plugins), where the catalog is. Ask for as few rights as you can.",
        },
      ],
    },
    {
      id: "android",
      title: "PhoeCord on Android (beta)",
      items: [
        {
          id: "phone-beta",
          q: "Is PhoeCord for Android finished?",
          a: "Android support is in beta. It needs Phoenix, and so Nitro for now. Installed beside the normal Discord nothing is removed; the other ways remove Discord from the phone first. Much of PhoeCord on a computer is not there yet. Where it was checked is in [the guide](/guides/phoecord-android).",
        },
        {
          id: "phone-no-pc",
          q: "Can I install it without a computer?",
          a: "Yes, and it is the first way to try. Open [phoecord.dev/android](/android) on the phone, keep **Beside the normal Discord** and press **Make the APK**. [All steps](/guides/phoecord-android).",
        },
        {
          id: "phone-phoenix",
          q: "Does PhoeCord need Discord Phoenix on the phone too?",
          a: "Yes, it works only inside Phoenix, and for now Phoenix on a phone needs an account with Nitro. Look for a **Phoenix** page in the settings of Discord on the phone and press **Switch to Phoenix**. If there is no such page, Phoenix does not start or your account has no Nitro, do not [install it](/guides/phoecord-android) yet: you would have to sign in again, and nothing of PhoeCord would show.",
        },
        {
          id: "phone-nitro",
          q: "I installed it and see nothing of PhoeCord. Do I need Nitro?",
          a: "For now, yes. PhoeCord works only in Phoenix, Discord's new client. I have seen Phoenix start on an account with Nitro, and it did not start on an account without it. You are then in the old Discord, where PhoeCord does not show. With Nitro, open **Settings → Phoenix** and press **Switch to Phoenix**. I am working on Phoenix without Nitro, there is no date yet. To go back, see [Discord without PhoeCord](/guides/phoecord-android).",
        },
        {
          id: "phone-gone",
          q: "PhoeCord is gone after a crash.",
          a: "After two crashes Discord goes back to its old client by itself, and PhoeCord is not there. Open **Settings → Phoenix** and press **Switch to Phoenix**. That brings PhoeCord back.",
        },
        {
          id: "phone-plugins-off",
          q: "All plugins on my phone went off by themselves.",
          a: "Discord crashed or hung at two starts in a row, so PhoeCord switched every plugin off. Switch them on again one by one: [after crashes](/wiki/android#android-crashes).",
        },
        {
          id: "phone-plugins",
          q: "Which plugins are there on Android, and why not all?",
          a: "The list is in [the wiki](/wiki/android#android-plugins). Most plugins that draw on screen have to be written anew for the phone, and some others need things PhoeCord on Android cannot do yet.",
        },
        {
          id: "phone-root",
          q: "Does the phone need root?",
          a: "No. The phone alone is enough, or a computer and a USB cable. For a rooted phone there is also, since 1.6.25, a module (Magisk, KernelSU) that leaves Discord as the store installed it; it has not been tried on a phone yet.",
        },
        {
          id: "iphone",
          q: "Is there PhoeCord for iPhone?",
          a: "Only as an experiment, since 1.6.7. The app on the iPhone is not changed: its traffic goes through PhoeCord on your computer in the same Wi-Fi. You start it with `phoecord dev phone` in a terminal and follow its steps, which include installing PhoeCord's certificate on the phone. The computer has to stay on. Only plugins that work over the network run, 37 were seen working in Discord's old client. Phoenix on an iPhone was not tried.",
        },
        {
          id: "phone-apk",
          q: "Is there a ready APK to download?",
          a: "No. PhoeCord is added to Discord's own files on your side: in your phone's browser, or by your computer. [How to do it](/guides/phoecord-android).",
        },
      ],
    },
  ],
  ru: [
    {
      id: "basics",
      title: "Основы",
      items: [
        {
          id: "what-is-phoecord",
          q: "Что такое PhoeCord?",
          a: "PhoeCord: бесплатный мод с открытым кодом для нативного клиента Discord (Project Phoenix, написан на Rust и GPUI). Он работает и с нынешним Discord. Добавляет плагины и темы, так же как Vencord для Electron-клиента. Лицензия: GPL-3.0-or-later.",
        },
        {
          id: "what-is-phoenix",
          q: "Что такое Discord Phoenix?",
          a: "Phoenix: новый нативный клиент Discord для компьютера: скомпилированная программа на Rust вместо приложения на JavaScript. Поэтому Vencord не может его патчить, и поэтому PhoeCord работает иначе.",
        },
        {
          id: "vs-vencord",
          q: "Чем PhoeCord отличается от Vencord?",
          a: "Vencord патчит JavaScript внутри Electron. В Phoenix JavaScript нет, поэтому PhoeCord работает в два слоя: локальный **сетевой** слой, который переписывает REST- и Gateway-трафик Discord, и небольшой **UI-слой** внутри процесса (загрузчик) для тем, страниц настроек и экранных плагинов. Названия плагинов совпадают с Vencord, поэтому настройки переносятся один в один.",
        },
        {
          id: "ordinary-discord",
          q: "Работает ли он с моим нынешним Discord (Electron)?",
          a: "Частично. В обычном Discord (Stable, PTB, Canary) работают плагины, которые меняют трафик Discord, целиком или в этой части. Всему, что PhoeCord рисует на экране (страницы настроек, темы, пункты меню, кнопки, окна), нужен Discord Phoenix на Windows, Linux или Mac с Apple Silicon. Что нужно плагину, написано на [его странице](/ru/plugins).",
        },
        {
          id: "free",
          q: "Это бесплатно?",
          a: "Да, полностью. Без рекламы, аккаунтов и подписок. Код под GPL-3.0-or-later; SDK плагинов и контракт плагинов (`wit/`) под MIT.",
        },
        {
          id: "who",
          q: "Кто это делает?",
          a: "PhoeCord делает Cheterin Group во главе с Nanda, а также участники на GitHub. См. страницу [Авторы](/ru/credits).",
        },
        {
          id: "official",
          q: "Это официальный проект? Связан ли он с Discord или Vencord?",
          a: "Нет. PhoeCord неофициальный и не связан с Discord Inc., Vencord и Zed Industries, не одобрен и не поддерживается ими.",
        },
      ],
    },
    {
      id: "safety",
      title: "Безопасность и правила",
      items: [
        {
          id: "ban",
          q: "Могут ли меня забанить?",
          a: "Модификация клиента Discord нарушает Условия использования Discord, как Vencord и любой другой мод. Discord может ограничить, заблокировать или забанить аккаунт, который использует мод. Ставя PhoeCord, вы принимаете этот риск; команда не может вернуть забаненный аккаунт. Плагины, которые делают много действий сразу (массовое удаление, рассылка, вступление), повышают риск.",
        },
        {
          id: "data",
          q: "PhoeCord собирает мои данные? Есть ли телеметрия?",
          a: "Нет телеметрии, нет аналитики, нет аккаунтов, разработчикам ничего не отправляется. Сам PhoeCord выходит в сеть в таких случаях: проверяет свои обновления на GitHub, а если он не открывается, на phoecord.dev (не чаще раза в час, можно отключить), ищет более новую сборку Discord Phoenix на серверах Discord, когда вы запускаете Phoenix, который поставил PhoeCord (Windows), и загружает каталог плагинов сообщества с GitHub (и списки, которые вы добавили сами, с их сайтов), когда вы его открываете. Пока включено автообновление плагинов, он также раз в несколько часов спрашивает у GitHub подписанные данные плагинов и обновления плагинов из каталога (выключается переключателем **Обновлять плагины автоматически** на странице плагинов). Ещё он читает с GitHub список значков PhoeCord раз в час, а список баннеров раз в 5 минут, пока включены GlobalBadges и USRBG (по умолчанию они включены), скачивает тему или набор иконок (и картинку темы, если она задана ссылкой) с их сайта, а при включённом обходе, когда ваша сеть выдаёт для Discord ложные адреса, спрашивает DNS от Cloudflare, Google или AdGuard. Некоторые плагины, пока включены, обращаются к своему сервису (например, Translate или USRBG); он назван на странице плагина. TimezoneDB, пока включён с `lookUp` (по умолчанию), отправляет на `timezonedb.catvibers.me` Discord ID авторов сообщений и людей, чьё местное время вы спрашиваете; выключите `lookUp`, чтобы пользоваться только своим списком. Полный список: [что уходит в сеть](/ru/wiki/privacy#network).",
        },
        {
          id: "certificate",
          q: "Зачем он ставит сертификат?",
          a: "Чтобы читать API- и Gateway-трафик Discord на вашем компьютере, PhoeCord запускает локальный прокси и показывает клиенту сертификат от собственного локального центра сертификации (CA). Этот CA создаётся на вашей машине при первом запуске, никуда не уходит, уникален для вашей установки и ограничен ограничением имён X.509 доменами `discord.com`, `discordapp.com`, `discord.gg` и их поддоменами. Он не может подменить ваш банк или любой другой сайт. Убрать его можно в любой момент: `phoecord untrust`.",
        },
        {
          id: "token",
          q: "Может ли PhoeCord прочитать мой пароль или токен?",
          a: "Пароль он не спрашивает никогда. Чтобы плагины могли вызывать API Discord так же, как клиент, PhoeCord хранит заголовок `Authorization` последнего запроса вашего клиента (по одному на каждый вошедший аккаунт) только в памяти: не на диске, не в логах и не отдаёт плагинам (плагины получают лишь ответ). Он сбрасывается через 30 минут без трафика клиента или когда Discord отвечает 401.",
        },
        {
          id: "decrypted",
          q: "Мой трафик расшифровывается?",
          a: "Только API- и Gateway-трафик Discord, на вашем компьютере, локальным прокси. Всё остальное (CDN, медиа, голос, другие сайты) идёт через обычный туннель, который PhoeCord не расшифровывает. Прокси принимает соединения только с `127.0.0.1`; единственное исключение: `phoecord dev phone`, который вы запускаете сами, чтобы пустить к нему iPhone из вашей сети Wi-Fi.",
        },
        {
          id: "genuine",
          q: "Как убедиться, что файл настоящий?",
          a: "У каждого релиза есть файл `SHA256SUMS`, и он подписан одним из ключей релизов PhoeCord (minisign; начиная с 1.0.0 вторым). Сверьте хэш файла с ним и проверьте подпись командой `minisign -Vm SHA256SUMS -p update-key-2.pub` (`update-key.pub` для 0.10.4 и старше; оба лежат в `crates/phoecord-installer/` в репозитории). Скачивайте только с [phoecord.dev](/ru/download) или из [релизов GitHub](" + REPO + "/releases).",
        },
        {
          id: "vulnerability",
          q: "Нашёл уязвимость или утечку. Что делать?",
          a: "Сообщите приватно, никогда не в публичном issue: напишите в личку `nandak070` в Discord, как описано в [SECURITY.md](" + REPO + "/blob/main/SECURITY.md).",
        },
      ],
    },
    {
      id: "install",
      title: "Установка и обновление",
      items: [
        {
          id: "systems",
          q: "Какие системы поддерживаются?",
          a: "Windows 10 и 11 (x64), macOS 13 Ventura и новее (только Apple Silicon; на Intel Mac с 0.10.1 сборка из исходников) и Linux x86_64 (`.deb` для Debian, Ubuntu, Mint; `.rpm` для Fedora, openSUSE; `.AppImage` или `.flatpak` для других дистрибутивов). Есть и архив с консольной утилитой. Для Linux ARM64 есть `.deb`, `.rpm` и архив, но Phoenix для него Discord пока не выпускает. Экранная часть PhoeCord в Discord Phoenix работает на Windows, на Linux (с 1.0.0, Phoenix Stable) и на macOS с Apple Silicon (с 1.2.0, экранных плагинов там меньше). Для Android-телефонов есть [свой PhoeCord](/ru/guides/phoecord-android), он ставится [прямо на телефоне](/ru/android) или с компьютера. Поддержка Android в бете.",
        },
        {
          id: "which-file",
          q: "Какой файл скачать?",
          a: "Страница [Скачать](/ru/download) предложит файл для вашей системы. Все файлы и что с ними делать: [установка PhoeCord](/ru/guides/install-phoecord). Для Mac на Intel нужна [сборка из исходников](/ru/wiki/development#build).",
        },
        {
          id: "smartscreen",
          q: "Windows пишет «Система Windows защитила ваш компьютер». Это нормально?",
          a: "Да. У файла нет платного сертификата издателя, поэтому Windows предупреждает. Нажмите **Подробнее**, затем **Выполнить в любом случае**. Как сначала проверить файл: [установка PhoeCord](/ru/guides/install-phoecord).",
        },
        {
          id: "mac-blocked",
          q: "macOS блокирует приложение или пишет «повреждено».",
          a: "У PhoeCord нет сертификата разработчика Apple, поэтому в первый раз macOS его блокирует. Разрешить нужно один раз, в **Системные настройки → Конфиденциальность и безопасность**. По шагам: [Discord Phoenix на Mac](/ru/guides/discord-phoenix-mac).",
        },
        {
          id: "antivirus",
          q: "Антивирус ругается на `version.dll` (Защитник Windows: `Trojan:Win32/Posilod`).",
          a: "`version.dll` (в папке `loader` PhoeCord) это загрузчик PhoeCord, часть, которая работает внутри Discord Phoenix. Discord подгружает его вместо системного `version.dll`, и дальше он работает внутри процесса Discord; так же делают настоящие вирусы, поэтому облачная эвристика Microsoft (`!cl` в названии) помечает любой неподписанный файл с таким поведением. Если вы взяли PhoeCord с phoecord.dev или из релизов на GitHub и хэш скачанного файла совпадает с `SHA256SUMS`, это ложное срабатывание. Пока вендор его не снял: Безопасность Windows → Защита от вирусов и угроз → **Журнал защиты**, восстановите файл и добавьте `%LOCALAPPDATA%\\PhoeCord` в **Исключения**. Сообщите нам релиз и название детекта в [Discord](" + DC + "), чтобы файл отправили вендору. Если хэш не совпадает, не запускайте файл и сообщите приватно.",
        },
        {
          id: "self-update",
          q: "Он обновляется сам?",
          a: "Да. Не чаще раза в час он ищет новую версию, проверяет подпись и ставит её, пока Discord закрыт, и никогда во время работы. Когда обновление готово, в Discord появляется уведомление. Кое-что обновляется и без новой версии PhoeCord: плагины из официального каталога (если новая версия не просит новых прав) и подписанные данные встроенных плагинов. Подробнее: [обновления](/ru/wiki/updates#auto-updates).",
        },
        {
          id: "stop-updates",
          q: "Как отключить автообновление?",
          a: "Выключите «Устанавливать обновления автоматически» в настройках окна или добавьте `[update] auto = false` в `config.toml`. `phoecord upgrade` по-прежнему проверяет по вашей просьбе.",
        },
        {
          id: "update-by-hand",
          q: "Как обновить вручную?",
          a: "Установите новый файл поверх старого; настройки, плагины и темы останутся. По шагам: [обновление PhoeCord](/ru/guides/update-phoecord). Если GitHub у вас не открывается, те же файлы есть на [странице загрузки](/ru/download#mirror) с этого сайта.",
        },
        {
          id: "uninstall",
          q: "Как удалить?",
          a: "На Windows через «Установленные приложения». На Linux и Mac сначала нажмите кнопку удаления в окне PhoeCord и только потом удаляйте программу. Что уйдёт и что останется: [удаление PhoeCord](/ru/guides/uninstall-phoecord).",
        },
      ],
    },
    {
      id: "using",
      title: "Использование",
      items: [
        {
          id: "get-phoenix",
          q: "Как получить Discord Phoenix?",
          a: "Если в настройках Discord есть страница **Phoenix**, нажмите там **Switch to Phoenix**. Если её нет, на Windows и Linux PhoeCord сам установит Discord Phoenix. По шагам: [как получить Discord Phoenix](/ru/guides/get-discord-phoenix). Потом открывайте его ярлыком **Discord Phoenix (PhoeCord)**.",
        },
        {
          id: "builds",
          q: "Какие сборки Discord Phoenix поддерживаются?",
          a: "На Windows: **Stable " + STABLE + "** (по умолчанию; это и Phoenix раннего доступа от Discord, его открывают ярлыком **Discord Phoenix (PhoeCord)**); более старые " + list(STABLE_OLDER, "ru") + " тоже работают; и **Canary** " + list(CANARY, "ru") + " (" + list(CANARY_FILES_ONLY, "ru") + " проверены только по файлам Discord, в запущенном клиенте не смотрели). На Linux: те же сборки Stable. На macOS (Apple Silicon): Stable " + list(MACOS, "ru") + ". Более новая сборка обычно работает сразу: PhoeCord сам находит свои хуки в коде Discord. Если не находит, Discord открывается без плагинов (gate-only) до обновления PhoeCord. Сборки Development не поддерживаются.",
        },
        {
          id: "start-discord",
          q: "Как запустить Discord с PhoeCord?",
          a: "Ярлыком **Discord Phoenix (PhoeCord)** (PhoeCord создаст его заново, если он пропал; чтобы ярлык на рабочем столе не возвращался, выключите **Держать ярлык на рабочем столе** в настройках окна PhoeCord: с 1.4.0 это учитывают обновления и установка Phoenix) или кнопкой **Открыть Discord** в окне PhoeCord. Из терминала: `phoecord launch --channel phoenix` (`--release stable|canary`, по умолчанию Stable; `--build latest` сначала скачает новейшую сборку). Обычный Discord запускается командой `phoecord launch --channel stable` (также `ptb`, `canary`). Если установлено несколько клиентов и `--channel` не указан, `launch` покажет список и остановится, а не будет угадывать.",
        },
        {
          id: "two-accounts",
          q: "Можно ли сидеть с двух аккаунтов сразу?",
          a: "Да. **Профиль** это второй Discord со своим аккаунтом, плагинами и данными, открытый рядом с первым: добавьте его в окне PhoeCord: **Настройки** > **Профили** (или `phoecord profiles add <name>`), откройте ярлык **Discord (PhoeCord, <имя>)** и войдите там сами (в PhoeCord Portable профилей нет). Если нужно только переключаться между большим числом аккаунтов в одном Discord, включите **MoreAccounts**: переключатель аккаунтов будет держать до 10 вместо пяти (можно от 5 до 20; включите и перезапустите Discord). И то и другое с 1.6.25. Подробнее: [профили](/ru/wiki/launch#profiles).",
        },
        {
          id: "what-works",
          q: "Что работает в Phoenix?",
          a: "Свой раздел PhoeCord в настройках Discord (**Плагины** с фильтрами, **Темы**, **Резервное копирование** и страницы плагинов, например Experiments, BetterSessions, ImplicitRelationships и QuestMaster), темы, пункты PhoeCord со своими иконками в меню сообщения, пользователя и канала, кнопки в поле ввода, уведомления, окна плагинов и много экранных плагинов: MessageLogger, PinDMs, PermissionsViewer, CallTimer, ShowConnections, ViewIcons и другие. Плюс все сетевые плагины. Статус каждого плагина есть в [списке плагинов](/ru/plugins).",
        },
        {
          id: "not-yet",
          q: "Что пока не работает?",
          a: "Некоторые плагины пока работают только на Windows, а у некоторых перенесены не все части: это сказано на странице плагина, а карточка плагина помечает часть, которая не работает на вашей сборке Discord. В меню сервера пункты PhoeCord собраны в одно подменю «PhoeCord». Клик по участнику в списке участников не открывает ни профиль, ни меню: это ошибка самого Phoenix (бывает и без плагинов PhoeCord), так что кликайте по автору сообщения или откройте ЛС. Более новый Canary может запускаться только с обходом, пока его не поддержат.",
        },
        {
          id: "linux",
          q: "Работает ли PhoeCord в Discord Phoenix на Linux?",
          a: "Да, с 1.0.0, в Discord Phoenix **Stable** (x86_64): " + list([STABLE, ...STABLE_OLDER], "ru") + ". Поставьте `.deb` или `.rpm` (`.rpm` с 1.6.12 подписан, сначала добавьте ключ: `sudo rpm --import https://phoecord.dev/phoecord-rpm.asc`), а в другом дистрибутиве `.AppImage` или `.flatpak` (Flatpak копирует PhoeCord в вашу папку и запускает его вне песочницы), откройте **PhoeCord** из меню приложений, нажмите **Установить PhoeCord** и запускайте Discord через пункт **Discord Phoenix (PhoeCord)**. Страницы настроек PhoeCord, пункты плагинов в контекстных меню, разделы профиля, окна плагинов, темы и большая часть плагинов в чате там работают (спасибо mKonic и VitzS7 за порт); всё идёт через прокси, так что сертификат должен быть доверенным (NSS `certutil`). В Linux нет работы внутри процесса, короны владельца, автоматического переключения режима стримера, CharacterCounter и того, что на странице плагина названо «только Windows». Самому Phoenix нужна `libxkbcommon-x11`.",
        },
        {
          id: "switch-plugins",
          q: "Как включать и выключать плагины?",
          a: "На странице **Плагины**: в настройках самого Discord (раздел PhoeCord в конце боковой панели) или на вкладке **Плагины** окна PhoeCord. Это один список: встроенные плагины, установленные пакеты и плагины сообщества, с фильтрами по тому, что показывать, по источнику и тегам (в PhoeCord 1.6.25 это ещё две страницы, **Каталог** и **Установленные**). Из терминала: `phoecord enable <id>`, `phoecord disable <id>`, `phoecord toggle <id>`, а `phoecord plugins` выводит список. По умолчанию включены `no_track`, `global_badges`, с версии 1.6.19 `usrbg` и, с версии 1.6.13, три плагина, которые исправляют ошибки самого Discord: `sticker_server_icons`, `fix_codeblock_gap` и `valid_reply`, остальное выключено, пока вы не включите.",
        },
        {
          id: "slash-commands",
          q: "Что делают команды `/phoecord`?",
          a: "Многие плагины с «данными» отвечают в чате командой `/phoecord ...` (например, `/phoecord members`, `/phoecord tags`, `/phoecord sessions`). Ответ приходит локальным сообщением, которое видите только вы.",
        },
        {
          id: "settings-place",
          q: "Где мои настройки?",
          a: "В файле `config.toml` в папке настроек PhoeCord: `%APPDATA%\\phoecord` на Windows, `~/.config/phoecord` на Linux, `~/Library/Application Support/phoecord` на Mac. Менять их можно в окне PhoeCord или в разделе PhoeCord в настройках Discord. Все файлы: [файлы и логи](/ru/wiki/files).",
        },
        {
          id: "from-vencord",
          q: "Можно перенести настройки Vencord?",
          a: "Да. PhoeCord читает настройки Vencord, включает плагины с теми же именами и копирует их настройки. От темы CSS переносятся цвета. По шагам: [Vencord для Discord Phoenix](/ru/guides/vencord-for-discord-phoenix).",
        },
        {
          id: "sign-in",
          q: "После запуска Windows Discord открывается без PhoeCord.",
          a: "С версии 1.0 PhoeCord заменяет автозапуск Discord своим «Открывать Discord с PhoeCord при запуске Windows» (включено по умолчанию; переключатель в настройках приложения PhoeCord или `phoecord autostart discord on|off`). Если собственная настройка Discord «Open Discord» вернёт его запись, PhoeCord уберёт её при следующем запуске. Держите «Open Discord» в настройках самого Discord выключенной, чтобы они не запускались наперегонки.",
        },
        {
          id: "which-plugins",
          q: "Какие плагины есть?",
          a: "Каждый плагин Vencord, который имеет смысл в нативном клиенте, и дополнительные: сопоставлены по одному, со статусом. Смотрите [список плагинов](/ru/plugins) (с поиском, всегда собирается из репозитория). Плагины других авторов лежат в каталоге сообщества, на странице **Плагины** внутри PhoeCord.",
        },
        {
          id: "planned",
          q: "Почему плагин помечен «В планах» или «Частично»?",
          a: "Почти все плагины готовы. «Готов» работает уже сегодня, «Частично» работает не целиком (на странице плагина сказано, чего не хватает), «В планах» ещё не сделан. На карточке указан и релиз, с которым плагин вышел.",
        },
        {
          id: "vpn",
          q: "Работает ли с VPN, zapret или за прокси?",
          a: "Да, с одной настройкой. Прокси PhoeCord сам подключается к Discord, мимо правил вашего VPN-приложения для отдельных программ. Укажите `upstream = \"socks5://127.0.0.1:1080\"` (или `http://host:port`) в `config.toml`, чтобы его соединения шли через тот же туннель, и проверьте `phoecord selftest`. Логин и пароль в адресе upstream не поддерживаются. Проверка обновлений `upstream` не использует.",
        },
        {
          id: "other-mods",
          q: "Работает ли вместе с другими модами?",
          a: "В Phoenix он может загрузить DLL другого мода рядом со своим загрузчиком: `phoecord launch --channel phoenix --also-inject <DLL>` (можно повторять) или `[phoenix] also_inject` в `config.toml`.",
        },
        {
          id: "discord-updated",
          q: "Discord обновил Phoenix, и PhoeCord пропал. Что делать?",
          a: "Полностью закройте Discord (и в трее тоже) и запустите его ярлыком **Discord Phoenix (PhoeCord)**: он всегда запускает новейший Phoenix с PhoeCord. Если эта сборка ещё не поддерживается, Discord откроется только с обходом, без плагинов, до следующего обновления PhoeCord.",
        },
        {
          id: "newest-phoenix",
          q: "Как получить новейший Phoenix?",
          a: "Phoenix раннего доступа обновляет сам Discord, а ярлык запускает уже новый. Phoenix, который поставил PhoeCord, сам следит за своим релизом: при каждом запуске ищет сборку новее, скачивает её в фоне (сверяя с SHA-256 от Discord) и берёт в следующий раз, когда она пройдёт проверку PhoeCord; до этого остаётся предыдущая. В приложении на вкладке **Установка**, в карточке **Сборка Discord**, выберите **Stable** или **Canary** и нажмите **Обновить до …**; из терминала: `phoecord launch --channel phoenix --release canary --build latest`.",
        },
        {
          id: "gate-only",
          q: "Что такое запуск только с обходом (gate-only)?",
          a: "Phoenix запускается без плагинов, без прокси и без хуков PhoeCord (в Phoenix, который поставил PhoeCord, остаётся только обход экрана доступа). PhoeCord делает это сам на сборке Discord, где не находит свои хуки (например, на более новом Canary), поэтому новая сборка всё равно открывается. В настройках приложения есть **Запуск только с обходом** (Автоматически, Всегда, Никогда); у `phoecord launch` есть `--gate-only` и `--full`.",
        },
        {
          id: "plugin-gone",
          q: "Куда пропал плагин или раздел?",
          a: "С 1.6.25 после обновления Discord карточка называет плагины, которые потеряли своё место в новой сборке: они вернутся с обновлением PhoeCord. Ещё часть плагинов убрана насовсем между 0.10.3 и 1.0.3: Phoenix делает это сам или владелец решил их не держать (NotificationVolume, BetterRoleContext и BetterFolders потом вернулись). CustomRPC в архиве, включить его нельзя. Настройки убранных плагинов в `config.toml` игнорируются.",
        },
        {
          id: "experiments",
          q: "Где Эксперименты и Сеансы?",
          a: "Это страницы в разделе PhoeCord в настройках самого Discord; они есть, пока включён плагин Experiments или BetterSessions.",
        },
        {
          id: "hide-button",
          q: "Как скрыть кнопку плагина над полем ввода?",
          a: "В настройках Discord откройте страницу **Плагины** раздела PhoeCord и нажмите **Элементы интерфейса плагинов**: у каждой кнопки, которую плагины добавляют над полем ввода, там есть переключатель. С 1.4.4 у FakeDeafen и GameActivityToggle (его кнопка на панели аккаунта) кнопку можно скрыть и в их собственных настройках (`showButton`).",
        },
        {
          id: "message-logger",
          q: "MessageLogger: как получить красный текст и где история правок?",
          a: "Откройте страницу **Плагины** в настройках PhoeCord, настройки MessageLogger. **Удалённые сообщения** по умолчанию **Красный фон** (сообщение остаётся на месте под тусклой красной заливкой, как у Vencord); выберите **Красный текст**, чтобы красным был текст, или **Выкл.**, чтобы ничего не сохранять. **История правок** по умолчанию **За ссылкой «History»**; **Под сообщением** показывает прежние версии без клика, **Выкл.** их не хранит. **История правок** в меню изменённого сообщения (или щелчок по прежним версиям) открывает окно со всеми версиями, их временем и копированием; собственная пометка Discord «(edited)» его не открывает. (Вид как в Vencord, над текстом, есть только в `config.toml`: `editHistory = \"above\"` в `[plugins.message_logger]`; на нынешних сборках Discord у многих сообщений история всё равно будет снизу.) **Сворачивать удалённые** сворачивает удалённые. Эти настройки читаются при старте клиента, так что после изменения перезапустите Discord. Ваши удалённые сообщения тоже остаются, а сохранённое сообщение никогда не пингует.",
        },
        {
          id: "pin-dms",
          q: "Как работают категории PinDMs?",
          a: "Нажмите правой кнопкой на ЛС: все пункты PinDMs собраны в одно подменю **Закрепить ЛС ›** (до 15 категорий, плюс «Новая категория» и «Изменить категории»). Клик по заголовку категории сворачивает или раскрывает её: свёрнутая категория не оставляет пустоты, а при раскрытии её ЛС видны сразу.",
        },
        {
          id: "theme-updates",
          q: "Обновляются ли темы сами?",
          a: "Встроенные темы (Default, High Contrast, Light, Midnight, с 1.3.9 ClearVision, system24 и четыре вкуса Catppuccin, с 1.4.1 Cyberpunk, с 1.4.4 Modern Glass и Modern Glass Light, а с 1.6.0 Dark Matter, Discord+ и NotAnotherAnimeTheme) с 1.0.5 да: если вышла новая версия и вы не правили файл, он заменяется при следующем запуске. Отредактированная вами тема остаётся как есть; чтобы получить новую, удалите `high-contrast.toml` или `light.toml` в папке тем. Новая встроенная тема (например, Cyberpunk) появляется на странице тем сама, если вы не удаляли её раньше. С 1.2.0 Midnight переносит и раскладку Midnight (скруглённые острова, маленькая панель пользователя, точки кнопок окна): выберите её в темах PhoeCord, а в Discord поставьте **Настройки → Внешний вид** на **Тёмную**.",
        },
        {
          id: "mac",
          q: "Работает ли PhoeCord в Discord Phoenix на macOS?",
          a: "Да, на Apple Silicon. Экранная часть работает там с 1.2.0 (Discord Phoenix Stable " + list(MACOS, "ru") + "): `phoecord launch --channel phoenix` или приложение `Discord <канал> (PhoeCord)` в `~/Applications`, которое создаёт установщик, запускает переподписанную копию Phoenix со страницей настроек PhoeCord, темами (с фоновой картинкой), пунктами плагинов в контекстных меню (с 1.3.0) и плагинами, найденными на arm64; плагины, ещё не перенесённые на Apple Silicon, там остаются выключены. Если Discord пишет «Build expired», включите **Не обращать внимания на срок годности сборки Discord** на странице PhoeCord в настройках Discord (по умолчанию выключено).",
        },
        {
          id: "mac-screen-recording",
          q: "На Mac демонстрация экрана пустая, хотя «Запись экрана» включена.",
          a: "macOS привязывает «Запись экрана» и «Мониторинг ввода» к подписи приложения, которое попросило доступ. PhoeCord запускает копию Discord Phoenix, и до 1.6.25 копия получала новую подпись с каждым обновлением Discord, поэтому переключатель в **Системных настройках → Конфиденциальность и безопасность** оставался включённым, но относился к старой копии. Теперь копия подписана ключом, созданным на вашем Mac, и у неё своё имя для macOS (`dev.phoecord.phoenix.` и двенадцать символов), так что разрешение, выданное один раз, переживает обновления. После обновления macOS спросит его ещё раз, а Discord может попросить войти заново. Если переключатель включён, а демонстрация всё равно пустая: закройте Discord, выполните в Терминале `tccutil reset ScreenCapture com.hnc.Discord` (если PhoeCord уже подписывает копию, подставьте имя, которое выводит `defaults read \"$HOME/Library/Application Support/phoecord/phoenix-macos/Discord.app/Contents/Info\" CFBundleIdentifier`), запустите Discord через PhoeCord, начните демонстрацию и разрешите доступ снова.",
        },
        {
          id: "mac-left-speaker",
          q: "На MacBook в звонке левый динамик играет в полную громкость, и собеседники слышат эхо.",
          a: "Приложение самого Discord во время звонка играет левый динамик MacBook тише, потому что рядом с ним микрофон. В копии Discord Phoenix, которую запускает PhoeCord, этого может не происходить. Копия подписана на вашем Mac, это не подписанное приложение Discord; какое именно отличие на это влияет, пока неизвестно. Пока используйте наушники или внешний микрофон либо запускайте Discord для звонка без PhoeCord. Оставьте **Эхоподавление** включённым в **Настройки пользователя → Голос и видео**.",
        },
        {
          id: "menu-entries",
          q: "Почему пункт плагина есть не у каждого сообщения?",
          a: "С 1.0.3 PhoeCord рисует пункт плагина в меню сообщения только там, где он подходит: «Тихо удалить» у ваших сообщений; «Имена файлов изображений», «Найти изображение» и «Увеличить изображение» у сообщений с картинкой; «Копировать содержимое файла» у сообщений с текстовым файлом; «Картинка в картинке» у сообщений с видео; «Скачать вложения» у сообщений с вложениями; «Скрыть или показать медиа» у сообщений с вложениями, эмбедами, стикерами или компонентами; «Копировать разметку эмодзи» и «Эмодзи…» у сообщений с кастомным эмодзи. «Тихо удалить» не показывается на чужом сообщении, даже если у вас есть право управлять сообщениями.",
        },
        {
          id: "nitro-grey",
          q: "Моя Nitro-тема цветов стала серой.",
          a: "Это ClientTheme. С цветом по умолчанию он перекрашивает Nitro-тему Discord в серый. Выключите ClientTheme на странице **Плагины** (если серый остался, перезапустите Discord), и тема вернётся.",
        },
        {
          id: "theme-no-change",
          q: "Я выбрал тему PhoeCord, и ничего не изменилось.",
          a: "Проверьте цветовую тему самого Discord в **Настройки → Внешний вид**. Цветовая тема Nitro (например, Midnight Blurple) рисует свои фоны поверх палитры PhoeCord, поэтому тема загружается, но почти не видна. Переключите Discord на **Тёмную** или **Светлую**. Когда PhoeCord это видит, он пишет об этом на своей странице «Темы».",
        },
        {
          id: "own-css",
          q: "Можно ли писать свой CSS или поставить тему по ссылке?",
          a: "Да, и то и другое с 1.6.0, на странице тем PhoeCord. В быстром CSS пишут свои правила для Phoenix, это не CSS из Vencord. По шагам: [темы и свой CSS](/ru/guides/themes-and-quick-css).",
        },
        {
          id: "video-background",
          q: "Можно ли поставить видео на фон?",
          a: "Да, на Windows с 1.6.25. На странице **Темы** PhoeCord выберите свой файл MP4, WebM или MOV до 500 МБ: он идёт за Discord по кругу без звука. В Linux фон остаётся неподвижным. Подробнее: [темы](/ru/wiki/themes).",
        },
        {
          id: "game-mode",
          q: "Эмодзи и GIF пишут, что выключены, пока включён Game Mode.",
          a: "Включите AlwaysAnimate и перезапустите Discord. Анимированные эмодзи, GIF, стикеры, иконки и баннеры серверов тогда двигаются независимо от ваших настроек, в том числе когда окно Discord не в фокусе, а Game Mode PhoeCord выключает внутри клиента. Настройки самого аккаунта не меняются: выключите плагин и перезапустите, и всё вернётся.",
        },
        {
          id: "character-counter",
          q: "Есть ли счётчик символов?",
          a: "Да: CharacterCounter (по умолчанию выключен) показывает тусклое «152/2000» в ряду кнопок над полем ввода (4000 с Nitro), жёлтое, оранжевое и красное по мере приближения к лимиту. Работает на Windows в Discord Phoenix Stable, в Linux и macOS его нет. Если он когда-нибудь глючит, запустите Discord с переменной окружения `PHOECORD_DRAFT_READER=off`.",
        },
        {
          id: "own-banner",
          q: "Как получить баннер в профиль без Nitro?",
          a: "С версии 1.6.19 у PhoeCord есть свои баннеры. Проще всего через страницу **Баннер PhoeCord** в разделе PhoeCord настроек Discord (USRBG должен быть включён): кнопки **Поставить баннер** и **Поставить фон профиля** отправляют выбранную картинку с вашего аккаунта личным сообщением нашему боту; нужно быть на нашем сервере Discord и разрешить личные сообщения от него. Или на сервере откройте **#banners**, нажмите **Set my banner** и отправьте PNG, JPG или GIF до 10 МБ, или **Take it from USRBG**, если у вас уже есть баннер там. Кто-то из команды посмотрит картинку, и бот напишет вам ответ; после одобрения баннер появится через несколько минут. Его видят те, у кого PhoeCord 1.6.19 или новее в Discord Phoenix, остальные видят обычный профиль. Можно взять и готовый из **#banner-gallery**: нажмите под ним **Use this banner** или впишите его номер в **Set my banner**. Кнопка **Remove it** убирает баннер. На Windows проверено, на Linux и macOS ещё не пробовали. Так же бот принимает картинку на фон всей карточки профиля: PhoeCord рисует её под содержимым карточки и затемняет, чтобы текст читался (пока Windows). В 1.6.25 его нет в полном окне профиля (**View Full Profile**); это исправлено для следующего релиза.",
        },
        {
          id: "usrbg",
          q: "Баннеры USRBG не видны, или баннер не двигается.",
          a: "Обновите PhoeCord, проверьте, что USRBG включён, а с версии 1.6.19 ещё и баннеры USRBG в его настройках, и после переключения перезапустите Discord. Анимированные (GIF) баннеры тоже двигаются.",
        },
        {
          id: "portable",
          q: "Есть ли портативная версия?",
          a: "Да, на Windows. У PhoeCord Portable (Discord Phoenix с PhoeCord в одной папке, без установщика и прав администратора) свой [репозиторий](https://github.com/phoecord/phoecord-portable). Распакуйте архив куда угодно и запустите `PhoeCord Portable.exe`: при первом запуске он скачает PhoeCord и Discord Phoenix, сам обновляется и хранит ваши данные в своей папке `data`. Вне её только локальный сертификат: Windows один раз на компьютер попросит его разрешить. Если что-то зависло, он пишет `data\\phoecord\\portable.log`. Ссылка на архив есть на странице [Скачать](/ru/download).",
        },
        {
          id: "languages",
          q: "На каких языках он работает?",
          a: "Установщик, окно, страницы PhoeCord в Discord и плагины есть на английском, русском, польском (с 1.0.8), испанском (с 1.4.1), турецком (с 1.5.6) и индонезийском (с 1.6.3): берётся язык системы, поменять его можно в настройках. Ответы `/phoecord` у некоторых плагинов есть только на английском. Этот сайт, вместе с [инструкциями](/ru/guides), есть на английском, русском и турецком.",
        },
        {
          id: "move",
          q: "Как перенести всё на другой компьютер?",
          a: "Одним файлом резервной копии из раздела PhoeCord в настройках Discord. По шагам: [перенос PhoeCord](/ru/guides/move-settings).",
        },
      ],
    },
    {
      id: "problems",
      title: "Что-то сломалось",
      items: [
        {
          id: "connecting",
          q: "Discord вечно «подключается».",
          a: "Запущен ли прокси (`phoecord run`)? Свободен ли порт (`listen` в `config.toml`)? Если сообщение «address used by another program», порт занят другой программой: поменяйте `listen`. Запускайте Discord через `phoecord launch`, а не напрямую. То же, если в браузере Discord работает, а в приложении нет: оно запущено без прокси, сначала закройте его полностью.",
        },
        {
          id: "tls",
          q: "Ошибки сертификата или TLS в клиенте.",
          a: "Локальному CA не доверяют. Выполните `phoecord trust` и перезапустите Discord. В Linux должна быть установлена утилита NSS `certutil`; у Flatpak и Snap свои базы NSS. Если Discord перезапускается по кругу или не заканчивает «Starting», обычно причина в этом.",
        },
        {
          id: "plugin-nothing",
          q: "Плагин ничего не делает.",
          a: "Плагины Gateway стартуют при переподключении Discord: перезапустите Discord кнопкой **Перезапустить Discord** на странице PhoeCord в настройках Discord (в Windows то же делает Ctrl+R). Поищите в логе `config not reloaded`: значит, в TOML ошибка. Убедитесь, что плагин включён в `phoecord plugins`.",
        },
        {
          id: "broke-after-update",
          q: "Плагины сломались после обновления Discord.",
          a: "Сначала запустите Discord ярлыком **Discord Phoenix (PhoeCord)**. Если Discord открылся без плагинов, новая сборка пока не поддерживается и запущена только с обходом: так и задумано, поддержку принесёт обновление PhoeCord. Если Discord открылся и карточка говорит, что часть плагинов выключена, не нашлись только их места в новой сборке: остальные работают, настройки сохранены, а обновление PhoeCord вернёт и эти. Сетевые плагины ломаются редко; `phoecord selftest` проверит REST и Gateway на настоящем Discord без входа в аккаунт.",
        },
        {
          id: "no-access",
          q: "Discord открывается с экраном «No Access».",
          a: "Обновите PhoeCord (он обновляется сам, либо поставьте новый файл поверх старого) и запускайте Discord ярлыком **Discord Phoenix (PhoeCord)**. Если экран остался, пришлите `%LOCALAPPDATA%\\PhoeCord\\loader.log`.",
        },
        {
          id: "no-notifications",
          q: "На новые сообщения нет ни уведомления, ни звука.",
          a: "В Windows на аккаунтах, которым сам Discord не открыл Phoenix, Discord придерживал эти уведомления. PhoeCord 1.4.4 их пропускает: обновите его и перезапустите Discord. Если их всё ещё нет, проверьте настройки уведомлений Discord, заглушённые каналы и режим «Не беспокоить», затем пришлите строку из `%LOCALAPPDATA%\\PhoeCord\\loader.log`, которая начинается с `message_alerts:`.",
        },
        {
          id: "not-available",
          q: "Phoenix показывает «This app isn't available for your account».",
          a: "Phoenix запущен без PhoeCord. Закройте его и запустите из окна PhoeCord или ярлыком **Discord Phoenix (PhoeCord)** (собственный ярлык Discord запускает Phoenix без PhoeCord).",
        },
        {
          id: "crash",
          q: "Клиент падает при запуске с загрузчиком.",
          a: "Запустите его один раз без плагинов: `phoecord launch --channel phoenix --gate-only`. С 1.6.0 после двух сбоев подряд PhoeCord сам делает запуск без плагинов. Дальше по шагам: [Discord не запускается](/ru/guides/discord-does-not-start).",
        },
        {
          id: "safe-mode",
          q: "Discord открылся со всеми выключенными плагинами. Что это?",
          a: "Это безопасный режим, он есть с 1.6.0: Discord два раза подряд упал или завис сразу после запуска, и PhoeCord один раз запустил его без плагинов. Настройки целы. Что делать дальше: [безопасный режим](/ru/wiki/launch#safe-mode).",
        },
        {
          id: "update-refused",
          q: "Обновление отклонено.",
          a: "Ничего не установлено, и так задумано: загрузка не совпала с `SHA256SUMS`, либо `SHA256SUMS` не подписан ни одним из ключей релизов PhoeCord. **PhoeCord 0.10.3 и старше** знают только первый ключ и не могут проверить релизы начиная с 1.0.0 (\"SHA256SUMS.minisig does not verify with PhoeCord's key\"): один раз поставьте последнюю версию вручную с [phoecord.dev](/ru/download), дальше обновления снова ставятся сами. Иначе выполните `phoecord upgrade` ещё раз; если снова отказ, сообщите приватно, указав релиз и имя файла.",
        },
        {
          id: "green-stream",
          q: "Чужие трансляции зелёные или в полосах.",
          a: "**Linux:** с новой графикой Intel (Xe2 и новее) драйвер хранит кадры трансляции сжатыми, а Discord читает их как обычные: картинка становится зелёной. Это ошибка самого Discord, без PhoeCord она тоже есть. Полностью закройте Discord и запустите его с выключенным для него сжатием: `INTEL_DEBUG=noccs phoecord launch`. **Windows:** такое писали и про карты AMD и Intel. Обновите драйвер видеокарты с сайта производителя и перезапустите Discord. Если не помогло, включите **SoftwareVideoDecode** в плагинах PhoeCord и перезапустите Discord: трансляции и камеры тогда декодирует процессор, а не видеодекодер карты, и процессор нагружается сильнее. Если картинка всё равно зелёная, полностью закройте Discord, запустите его родным ярлыком Discord (то есть без PhoeCord), откройте трансляцию снова и напишите мне, что увидели, какая у вас карта, версия драйвера и видеокодек трансляции (есть в сведениях о трансляции).",
        },
        {
          id: "blank-emoji",
          q: "На Windows вместо эмодзи пустые места.",
          a: "Phoenix на Windows рисует только цветные эмодзи из наложенных слоёв, как в родном шрифте эмодзи Windows. Если этот шрифт заменили другим, например эмодзи в стиле Apple, его эмодзи выходят пустыми. Признаком может быть `seguiemj_0.ttf` рядом с `seguiemj.ttf` в `C:\\Windows\\Fonts`. Это ограничение самого клиента, а PhoeCord шрифты не меняет: удалите шрифт-замену и перезапустите Discord.",
        },
        {
          id: "unknown-dock-icon",
          q: "GNOME на Wayland показывает в доке значок «Unknown».",
          a: "Это собственное окно Discord: на Wayland Discord прячет его, не закрывая, и GNOME показывает его без имени. Без PhoeCord это тоже бывает, так что исправлять должен Discord. А пока полностью закройте Discord и запустите его без Wayland: `env -u WAYLAND_DISPLAY phoecord launch`.",
        },
        {
          id: "rtl-names",
          q: "Имя на арабском или иврите наезжает на тег сервера и время.",
          a: "Это собственный баг Discord в том, как Phoenix рисует имена справа налево в заголовке сообщения. Без PhoeCord он тоже есть, так что исправлять должен Discord. А пока на серверах можно дать этому человеку имя латиницей, которое видите только вы: включите плагин EditUsers, нажмите на человека правой кнопкой и выберите **Изменить пользователя**. В личных сообщениях используйте ник для друга из самого Discord.",
        },
        {
          id: "ime-stream-preview",
          q: "Корейский или другой IME-ввод ломается, пока в ЛС играет превью стрима.",
          a: "PhoeCord не трогает набор через метод ввода (IME), так что похоже на баг самого Discord. Проверить: закройте Discord и запустите его один раз без плагинов: `phoecord launch --channel phoenix --gate-only`. Если ввод ломается и так, напишите текст в другой программе и вставьте его или печатайте после того, как превью остановится. Если ломается только с вашими плагинами, сообщите нам и приложите логи.",
        },
        {
          id: "amd-stream-flash",
          q: "Чужой стрим мигает на AMD RX 560 или RX 580.",
          a: "Рисуют стрим Discord и драйвер видеокарты, так что похоже на проблему между ними. Поставьте свежий драйвер для своей карты с amd.com и перезагрузите ПК. Чтобы проверить, что дело не в плагинах и анимированном фоне, запустите Discord один раз без плагинов: `phoecord launch --channel phoenix --gate-only`. Если мигает и так, сообщите в Discord и укажите карту и версию драйвера.",
        },
        {
          id: "second-account-online",
          q: "Второй аккаунт виден в сети, пока я сижу в этом.",
          a: "Так устроен сам Discord Phoenix: он держит все аккаунты, добавленные в один Discord, подключёнными в фоне, в сети и «отошёл». Поэтому и звонок не прерывается, когда вы переключаете аккаунт. Чтобы развести аккаунты, выйдите из второго здесь и заведите ему свой профиль (см. «Можно ли сидеть с двух аккаунтов сразу?»). Чтобы только скрыть аккаунт, поставьте ему статус «Невидимка», пока вы в нём.",
        },
        {
          id: "logs",
          q: "Где логи?",
          a: "Нажмите **Собрать логи** на первой вкладке окна PhoeCord (Windows и Mac): в загрузках появится zip, где скрыты токены, cookie, почта и ID. На Linux файлы берут вручную. По шагам: [как собрать логи](/ru/guides/collect-logs). Какой лог за что отвечает: [файлы и логи](/ru/wiki/files#logs). Два главных: `loader.log` (часть внутри Discord) в `%LOCALAPPDATA%\\PhoeCord` на Windows и `phoecord.log` (прокси) в `%APPDATA%\\phoecord`. На Linux оба лежат в `~/.local/share/phoecord`, на Mac в `~/Library/Application Support/phoecord`. `phoecord paths` печатает папки вашего компьютера.",
        },
        {
          id: "report-bug",
          q: "Как сообщить об ошибке?",
          a: "Откройте [issue](" + REPO + "/issues) или спросите в [Discord](" + DC + "). Укажите, когда началось (UTC), ваш клиент Discord и его версию, версию PhoeCord, что видите и что пишет лог.",
        },
      ],
    },
    {
      id: "plugins",
      title: "Свои плагины",
      items: [
        {
          id: "own-plugin",
          q: "Можно написать свой плагин?",
          a: "Да. С версии 1.6.4 плагин может быть [одним файлом `.js`](" + REPO + "/blob/main/docs/plugins/javascript.md), собирать ничего не нужно. Если этого мало, напишите WASM-компонент на Rust или TypeScript (подойдёт любой язык, который собирает компонент). Пересобирать PhoeCord не нужно: положите пакет в `plugins/<id>/` или выполните `phoecord install`. См. [вики](/ru/wiki/plugin-dev) и [руководство](" + REPO + "/tree/main/docs/plugins).",
        },
        {
          id: "api-stable",
          q: "Стабилен ли Plugin API?",
          a: "Plugin API v1 заморожен: плагин, собранный сегодня, продолжит загружаться во всех следующих 1.x. Дополнения делаются без поломки существующих плагинов.",
        },
        {
          id: "third-party-safe",
          q: "Безопасны ли сторонние плагины?",
          a: "WASM-плагины работают в песочнице без доступа к файлам и процессу, только через API хоста и только с теми правами (`rights`), что перечислены в `plugin.toml` (по умолчанию никаких). К другим сайтам они обращаются только с правом `fetch`, и только к тем, что в нём названы. Перед установкой вы видите, что просит плагин, и подтверждаете. У каждого события есть лимит времени и лимит памяти 32 МиБ. Нативные плагины имеют полные права: ставьте их только из источников, которым доверяете.",
        },
        {
          id: "port-vencord",
          q: "Как портировать плагин Vencord?",
          a: "Портируйте его как встроенный плагин на Rust, адаптируя код с указанием авторства (оба проекта под GPL-3.0-or-later). Пошаговое руководство: [PORTING_PLUGINS.md](" + REPO + "/blob/main/docs/PORTING_PLUGINS.md).",
        },
        {
          id: "contribute",
          q: "Как принять участие в разработке?",
          a: "Форк, ветка, pull request: см. [CONTRIBUTING.md](" + REPO + "/blob/main/CONTRIBUTING.md). Плагины, тесты, фикстуры, документация и исследования открыты для всех. Каждый pull request проверяет и вливает Nanda.",
        },
        {
          id: "catalog",
          q: "Как добавить плагин в каталог?",
          a: "Нажмите **Add a plugin** в канале #plugins в Discord или сделайте по шагам из [phoecord/phoecord-plugins](https://github.com/phoecord/phoecord-plugins): там находится каталог. Просите как можно меньше прав.",
        },
      ],
    },
    {
      id: "android",
      title: "PhoeCord на Android (бета)",
      items: [
        {
          id: "phone-beta",
          q: "PhoeCord для Android уже готов?",
          a: "Поддержка Android в бете. Нужен Phoenix, а значит пока и Nitro. При установке рядом с обычным Discord ничего не удаляется, остальные способы сначала удаляют Discord с телефона. Многого из того, что есть на компьютере, пока нет. Где это проверено, написано в [инструкции](/ru/guides/phoecord-android).",
        },
        {
          id: "phone-no-pc",
          q: "Можно установить без компьютера?",
          a: "Да, начинать стоит с этого. Откройте на телефоне [phoecord.dev/android](/ru/android), оставьте **Рядом с обычным Discord** и нажмите **Собрать APK**. [Все шаги](/ru/guides/phoecord-android).",
        },
        {
          id: "phone-phoenix",
          q: "На телефоне тоже нужен Discord Phoenix?",
          a: "Да, PhoeCord работает только в Phoenix, а Phoenix на телефоне пока требует аккаунт с Nitro. Найдите в настройках Discord на телефоне страницу **Phoenix** и нажмите **Switch to Phoenix**. Если такой страницы нет, Phoenix не запускается или у аккаунта нет Nitro, пока не [устанавливайте](/ru/guides/phoecord-android): пришлось бы входить заново, а PhoeCord всё равно не будет виден.",
        },
        {
          id: "phone-nitro",
          q: "Я установил PhoeCord, но его нигде не видно. Нужен ли Nitro?",
          a: "Пока что да. PhoeCord работает только в Phoenix, новом клиенте Discord. На аккаунте с Nitro Phoenix запускался, а на аккаунте без Nitro не запустился. Тогда открывается старый Discord, и PhoeCord в нём не виден. Если Nitro есть, откройте **Настройки → Phoenix** и нажмите **Switch to Phoenix**. Я работаю над тем, чтобы Phoenix работал без Nitro, срока пока нет. Как вернуть всё назад: [Discord без PhoeCord](/ru/guides/phoecord-android).",
        },
        {
          id: "phone-gone",
          q: "После падения PhoeCord пропал.",
          a: "После двух падений Discord сам возвращается на старый клиент, а в нём PhoeCord нет. Откройте **Настройки → Phoenix** и нажмите **Switch to Phoenix**: PhoeCord вернётся.",
        },
        {
          id: "phone-plugins-off",
          q: "На телефоне сами выключились все плагины.",
          a: "Два запуска Discord подряд упали или зависли, и PhoeCord выключил все плагины. Включайте их по одному: [после падений](/ru/wiki/android#android-crashes).",
        },
        {
          id: "phone-plugins",
          q: "Какие плагины есть на Android и почему не все?",
          a: "Список есть в [вики](/ru/wiki/android#android-plugins). Большинство плагинов, которые что-то рисуют на экране, для телефона нужно писать заново, а некоторым другим нужно то, чего PhoeCord на Android пока не умеет.",
        },
        {
          id: "phone-root",
          q: "Нужен ли root?",
          a: "Нет. Достаточно самого телефона или компьютера и USB-кабеля. Для телефона с root с 1.6.25 есть ещё модуль (Magisk, KernelSU): Discord остаётся таким, каким его поставил магазин; на телефоне он пока не проверялся.",
        },
        {
          id: "iphone",
          q: "Есть ли PhoeCord для iPhone?",
          a: "Только как эксперимент, с версии 1.6.7. Приложение на iPhone не меняется: его трафик идёт через PhoeCord на вашем компьютере в той же сети Wi-Fi. Запустите в терминале `phoecord dev phone` и пройдите шаги, которые он покажет, среди них установка сертификата PhoeCord на телефон. Компьютер должен быть включён. Работают только сетевые плагины, 37 проверены в старом клиенте Discord. Phoenix на iPhone не пробовали.",
        },
        {
          id: "phone-apk",
          q: "Есть ли готовый APK?",
          a: "Нет. PhoeCord добавляется в файлы самого Discord на вашей стороне: в браузере телефона или на вашем компьютере. [Как это сделать](/ru/guides/phoecord-android).",
        },
      ],
    },
  ],
  tr: [
    {
      id: "basics",
      title: "Temel bilgiler",
      items: [
        {
          id: "what-is-phoecord",
          q: "PhoeCord nedir?",
          a: "PhoeCord, Discord'un yerel masaüstü istemcisi (Project Phoenix, Rust ve GPUI ile yazılmış) için ücretsiz ve açık kaynaklı bir mod. Bugünkü Discord ile de çalışır. Vencord'un Electron istemcisinde yaptığı gibi eklenti ve tema ekler. Lisans: GPL-3.0-or-later.",
        },
        {
          id: "what-is-phoenix",
          q: "Discord Phoenix nedir?",
          a: "Phoenix, Discord'un yeni yerel masaüstü istemcisi: JavaScript uygulaması değil, Rust ile yazılıp derlenmiş bir program. Vencord bu yüzden onu değiştiremiyor, PhoeCord da bu yüzden Vencord'dan farklı çalışıyor.",
        },
        {
          id: "vs-vencord",
          q: "PhoeCord'un Vencord'dan farkı ne?",
          a: "Vencord, Electron'un içindeki JavaScript'i değiştirir. Phoenix'te değiştirilecek JavaScript yok, bu yüzden PhoeCord iki katmanda çalışır: Discord'un REST ve Gateway trafiğini değiştiren yerel bir **ağ** katmanı ve temalar, ayar sayfaları ve ekranda görünen eklentiler için istemcinin içinde çalışan küçük bir **arayüz** katmanı (yükleyici). Eklenti adları Vencord'dakilerle aynı, yani ayarların birebir içe aktarılır.",
        },
        {
          id: "ordinary-discord",
          q: "Şu an kullandığım Discord (Electron) ile çalışır mı?",
          a: "Kısmen. Normal Discord'da (Stable, PTB, Canary), Discord trafiğiyle çalışan eklentiler tamamen veya bu bölümleriyle çalışır. PhoeCord'un ekrana çizdiği her şey (ayar sayfaları, temalar, menü girdileri, düğmeler, pencereler) için Windows, Linux veya Apple Silicon'lu bir Mac'te Discord Phoenix gerekir. Bir eklentinin neye ihtiyaç duyduğu [kendi sayfasında](/tr/plugins) yazar.",
        },
        {
          id: "free",
          q: "Ücretsiz mi?",
          a: "Evet, tamamen. Reklam, hesap, abonelik yok. Kod GPL-3.0-or-later lisanslı; eklenti SDK'sı ve eklenti sözleşmesi (`wit/`) MIT lisanslı.",
        },
        {
          id: "who",
          q: "Kim yapıyor?",
          a: "PhoeCord'u, başında Nanda'nın olduğu Cheterin Group yapıyor, GitHub'dan katkıda bulunanlar da var. [Ekip](/tr/credits) sayfasına bak.",
        },
        {
          id: "official",
          q: "Resmî mi? Discord veya Vencord ile bağlantısı var mı?",
          a: "Hayır. PhoeCord resmî değil. Discord Inc., Vencord ve Zed Industries ile bağlantısı yok; bu şirketler ve projeler onu onaylamıyor, desteklemiyor.",
        },
      ],
    },
    {
      id: "safety",
      title: "Güvenlik ve kurallar",
      items: [
        {
          id: "ban",
          q: "Kullandığım için banlanabilir miyim?",
          a: "Discord istemcisini değiştirmek, Vencord ve diğer tüm istemci modlarında olduğu gibi, Discord'un Hizmet Koşulları'na aykırıdır. Discord, mod kullanan bir hesabı kısıtlayabilir, askıya alabilir veya banlayabilir. PhoeCord'u kurarken bu riski kabul edersin; ekip, banlanan bir hesabı geri getiremez. Aynı anda çok sayıda işlem yapan eklentiler (toplu silme, toplu gönderme, toplu katılma) riski artırır.",
        },
        {
          id: "data",
          q: "PhoeCord verilerimi topluyor mu? Telemetri var mı?",
          a: "Telemetri, analiz, hesap yok ve geliştiricilere hiçbir şey gönderilmez. PhoeCord'un kendisi internete şunlar için bağlanır: GitHub'daki, GitHub açılmıyorsa phoecord.dev'deki güncelleme kontrolü (en fazla saatte bir, kapatabilirsin), PhoeCord'un kurduğu bir Phoenix'i başlattığında Discord sunucularındaki daha yeni bir Discord Phoenix sürümü (Windows) ve açtığında GitHub'daki topluluk eklentileri kataloğu (ve kendin eklediğin listeler, kendi sitelerinden). Eklentilerin otomatik güncellenmesi açıkken birkaç saatte bir GitHub'dan imzalı eklenti verilerini ve katalog eklentilerinin güncellemelerini de ister (Eklentiler sayfasındaki **Eklentileri otomatik güncelle** anahtarıyla kapatılır). Ayrıca GlobalBadges ve USRBG açıkken (varsayılan olarak açıklar) PhoeCord rozetlerinin listesini saatte bir, afişlerinin listesini 5 dakikada bir GitHub'dan okur, bir temayı veya simge paketini (ve temanın bağlantıyla verilen resmini) kendi sitesinden indirir; yalnızca engel aşma açıkken ve ağın Discord için yanlış adres verdiğinde de Cloudflare, Google veya AdGuard DNS'e sorar. Bazı eklentiler açıkken kendi hizmetlerini kullanır (örneğin Translate veya USRBG); hangisi olduğu eklentinin sayfasında yazar. TimezoneDB, `lookUp` ayarı açıkken (varsayılan böyle), mesaj yazanların ve yerel saatini sorduğun kişilerin Discord kullanıcı ID'lerini `timezonedb.catvibers.me` adresine gönderir. Yalnızca kendi listeni kullanmak için `lookUp` ayarını kapat. Tam liste: [ağa ne çıkar](/tr/wiki/privacy#network).",
        },
        {
          id: "certificate",
          q: "Neden sertifika kuruyor?",
          a: "PhoeCord, Discord'un API ve Gateway trafiğini bilgisayarında okuyabilmek için yerel bir proxy çalıştırır ve istemciye kendi yerel sertifika yetkilisinden (CA) bir sertifika gösterir. Bu CA ilk çalıştırmada senin bilgisayarında oluşturulur, oradan hiç çıkmaz ve her kurulumda farklıdır. X.509 ad kısıtlaması sayesinde yalnızca `discord.com`, `discordapp.com`, `discord.gg` ve bunların alt alan adlarında geçerlidir. Bankanın veya başka bir sitenin yerine geçemez. İstediğin zaman `phoecord untrust` ile kaldırabilirsin.",
        },
        {
          id: "token",
          q: "PhoeCord parolamı veya token'ımı okuyabilir mi?",
          a: "Parolanı hiçbir zaman sormaz. Eklentiler Discord API'sini istemcinin yaptığı gibi çağırabilsin diye PhoeCord, senin istemcinin son isteğindeki `Authorization` başlığını (giriş yapılmış her hesap için bir tane) yalnızca bellekte tutar: diske yazılmaz, günlüklere girmez, eklentilere verilmez (eklentiler yalnızca yanıtı alır). İstemciden 30 dakika trafik gelmezse veya Discord 401 yanıtı verirse silinir.",
        },
        {
          id: "decrypted",
          q: "Trafiğimin şifresi çözülüyor mu?",
          a: "Yalnızca Discord'un API ve Gateway trafiğinin, o da senin bilgisayarında, yerel proxy tarafından. Geri kalan her şey (CDN, medya, ses, diğer siteler) PhoeCord'un şifresini çözmediği düz bir tünelden geçer. Proxy yalnızca `127.0.0.1` adresinden gelen bağlantıları kabul eder; tek istisna, Wi-Fi ağındaki bir iPhone'u bağlamak için kendin çalıştırdığın `phoecord dev phone` komutu.",
        },
        {
          id: "genuine",
          q: "İndirdiğim dosyanın gerçek olduğunu nasıl anlarım?",
          a: "Her sürümün bir `SHA256SUMS` dosyası var ve bu dosya PhoeCord'un minisign sürüm anahtarlarından biriyle imzalanır (1.0.0'dan beri ikincisiyle). Dosyanın özetini (hash) `SHA256SUMS` ile karşılaştır, imzayı da `minisign -Vm SHA256SUMS -p update-key-2.pub` ile kontrol et (0.10.4 ve öncesi için `update-key.pub`; ikisi de depodaki `crates/phoecord-installer/` klasöründe). Yalnızca [phoecord.dev](/tr/download) veya [GitHub sürümleri](" + REPO + "/releases) üzerinden indir.",
        },
        {
          id: "vulnerability",
          q: "Bir güvenlik açığı veya sızıntı buldum. Ne yapmalıyım?",
          a: "Herkese açık bir issue açma, özel olarak bildir: [SECURITY.md](" + REPO + "/blob/main/SECURITY.md) dosyasında anlatıldığı gibi Discord'da `nandak070` hesabına DM at.",
        },
      ],
    },
    {
      id: "install",
      title: "Kurulum ve güncelleme",
      items: [
        {
          id: "systems",
          q: "Hangi sistemler destekleniyor?",
          a: "Windows 10 ve 11 (x64), macOS 13 Ventura veya daha yenisi (yalnızca Apple Silicon; Intel işlemcili Mac'lerde 0.10.1'den beri kaynak koddan derlemek gerekiyor) ve Linux x86_64 (Debian, Ubuntu, Mint için `.deb`; Fedora, openSUSE için `.rpm`; diğer dağıtımlar için `.AppImage` ya da `.flatpak`). Komut satırı arşivi de var. Linux ARM64 için de `.deb`, `.rpm` ve arşiv var, ama Discord bunun için henüz Phoenix yayımlamıyor. PhoeCord'un Discord Phoenix'te ekranda görünen kısmı Windows'ta, Linux'ta (1.0.0'dan beri, Phoenix Stable) ve Apple Silicon işlemcili macOS'ta (1.2.0'dan beri, ekranda görünen daha az eklentiyle) çalışır. Android telefonlar için [ayrı bir PhoeCord](/tr/guides/phoecord-android) var, [telefonun kendisinde](/tr/android) ya da bilgisayardan kurulur. Android desteği beta aşamasında.",
        },
        {
          id: "which-file",
          q: "Hangi dosyayı indirmeliyim?",
          a: "[İndir](/tr/download) sayfası sistemine uygun dosyayı sunar. Bütün dosyalar ve ne yapılacağı: [PhoeCord'u kurmak](/tr/guides/install-phoecord). Intel işlemcili Mac'te [kaynak koddan derlenir](/tr/wiki/development#build).",
        },
        {
          id: "smartscreen",
          q: "Windows \"Windows kişisel bilgisayarınızı korudu\" (\"Windows protected your PC\") diyor. Bu normal mi?",
          a: "Evet. Dosyanın ücretli bir yayıncı sertifikası yok, bu yüzden Windows uyarır. **Ek bilgi**, sonra **Yine de çalıştır** düğmesine bas. Dosyayı önce denetlemek için: [PhoeCord'u kurmak](/tr/guides/install-phoecord).",
        },
        {
          id: "mac-blocked",
          q: "macOS uygulamanın engellendiğini veya \"hasarlı\" olduğunu söylüyor.",
          a: "PhoeCord'un Apple geliştirici sertifikası yok, bu yüzden macOS ilk seferde engeller. **Sistem Ayarları → Gizlilik ve Güvenlik** bölümünde bir kez izin verirsin. Adım adım: [Mac'te Discord Phoenix](/tr/guides/discord-phoenix-mac).",
        },
        {
          id: "antivirus",
          q: "Antivirüsüm `version.dll` dosyasını zararlı sayıyor (Windows Defender: `Trojan:Win32/Posilod`).",
          a: "`version.dll` (PhoeCord'un `loader` klasöründe) PhoeCord'un yükleyicisi, yani Discord Phoenix'in içinde çalışan parçası. Discord, Windows'un kendi `version.dll` dosyası yerine onu yükler, o da Discord'un süreci içinde çalışır. Gerçek zararlı yazılımlar da aynı yöntemi kullandığı için Microsoft'un bulut tabanlı tahmini (addaki `!cl`) bunu yapan her imzasız dosyayı işaretler. PhoeCord'u phoecord.dev'den veya GitHub sürümlerinden aldıysan ve indirdiğin dosyanın özeti (hash) `SHA256SUMS` ile aynıysa bu yanlış bir alarmdır. Üretici düzeltene kadar: Windows Güvenliği → Virüs ve tehdit koruması → **Koruma geçmişi** (Protection history) bölümünden dosyayı geri yükle, sonra `%LOCALAPPDATA%\\PhoeCord` klasörünü **Dışlamalar** (Exclusions) listesine ekle. Üreticiye bildirebilmemiz için sürümü ve algılanan adı [Discord](" + DC + ") üzerinden bize yaz. Özet aynı değilse dosyayı çalıştırma ve bunu özel olarak bildir.",
        },
        {
          id: "self-update",
          q: "Kendini günceller mi?",
          a: "Evet. En çok saatte bir yeni sürüm arar, imzasını denetler ve Discord kapalıyken kurar, sen kullanırken asla. Biri hazır olunca Discord'da bir not çıkar. Bazı şeyler yeni bir PhoeCord olmadan da güncellenir: resmi katalogdaki eklentiler (yeni sürüm yeni bir izin istemiyorsa) ve yerleşik eklentilerin imzalı verileri. Daha fazlası: [güncellemeler](/tr/wiki/updates#auto-updates).",
        },
        {
          id: "stop-updates",
          q: "Otomatik güncellemeleri nasıl durdururum?",
          a: "Penceredeki Ayarlar'da \"Güncellemeleri otomatik kur\" seçeneğini kapat veya `config.toml` dosyasına `[update] auto = false` yaz. `phoecord upgrade`, sen istediğinde yine kontrol eder.",
        },
        {
          id: "update-by-hand",
          q: "Elle nasıl güncellerim?",
          a: "Yeni dosyayı eskisinin üstüne kur; ayarların, eklentilerin ve temaların kalır. Adım adım: [PhoeCord'u güncellemek](/tr/guides/update-phoecord). GitHub sende açılmıyorsa aynı dosyalar bu siteden [indirme sayfasında](/tr/download#mirror) var.",
        },
        {
          id: "uninstall",
          q: "Nasıl kaldırırım?",
          a: "Windows'ta Yüklü uygulamalar üzerinden. Linux ve Mac'te önce PhoeCord penceresindeki kaldırma düğmesine bas, programı ondan sonra sil. Ne gider, ne kalır: [PhoeCord'u kaldırmak](/tr/guides/uninstall-phoecord).",
        },
      ],
    },
    {
      id: "using",
      title: "Kullanım",
      items: [
        {
          id: "get-phoenix",
          q: "Discord Phoenix'i nasıl edinirim?",
          a: "Discord ayarlarında **Phoenix** sayfası varsa orada **Switch to Phoenix** düğmesine bas. Yoksa Windows ve Linux'ta PhoeCord, Discord Phoenix'i senin için kurar. Adım adım: [Discord Phoenix'i kurmak](/tr/guides/get-discord-phoenix). Sonra onu hep **Discord Phoenix (PhoeCord)** kısayoluyla aç.",
        },
        {
          id: "builds",
          q: "Hangi Discord Phoenix sürümleri destekleniyor?",
          a: "Windows'ta: **Stable " + STABLE + "** (varsayılan; Discord'un erken erişim Phoenix'i de bu, **Discord Phoenix (PhoeCord)** kısayoluyla açılır); daha eski " + list(STABLE_OLDER, "tr") + " da hâlâ çalışır; ayrıca **Canary** " + list(CANARY, "tr") + " (" + list(CANARY_FILES_ONLY, "tr") + " yalnızca Discord'un dosyalarında kontrol edildi, çalışan istemcide denenmedi). Linux'ta: aynı Stable sürümleri. macOS'ta (Apple Silicon): Stable " + list(MACOS, "tr") + ". Daha yeni bir sürüm genellikle hemen çalışır, çünkü PhoeCord hook'larını Discord'un kendi kodunda bulur. Bulamazsa Discord, PhoeCord güncellenene kadar eklentisiz açılır (gate-only). Development sürümleri desteklenmiyor.",
        },
        {
          id: "start-discord",
          q: "Discord'u PhoeCord ile nasıl başlatırım?",
          a: "**Discord Phoenix (PhoeCord)** kısayoluyla ya da PhoeCord penceresindeki **Discord uygulamasını aç** düğmesiyle. Kısayol silinirse PhoeCord onu yeniden oluşturur. Masaüstündeki geri gelmesin istiyorsan PhoeCord penceresindeki Ayarlar'da **Masaüstünde kısayol tut** seçeneğini kapat; 1.4.0'dan beri güncellemeler ve Phoenix kurulumları da buna uyar. Terminalde: `phoecord launch --channel phoenix` (`--release stable|canary`, varsayılan Stable; `--build latest` önce en yeni sürümü indirir). Normal Discord `phoecord launch --channel stable` ile başlar (`ptb` ve `canary` da olur). Birden fazla istemci kuruluysa ve `--channel` verilmemişse `launch` tahmin yürütmez, onları listeler ve durur.",
        },
        {
          id: "two-accounts",
          q: "İki hesabı aynı anda kullanabilir miyim?",
          a: "Evet. **Profil**, kendi hesabı, eklentileri ve verisi olan, ilkinin yanında açık duran ikinci bir Discord'dur: PhoeCord penceresinde **Ayarlar** > **Profiller** altından (veya `phoecord profiles add <name>` ile) ekle, **Discord (PhoeCord, <ad>)** kısayolunu aç ve orada oturumu kendin aç (PhoeCord Portable'da profil yok). Yalnızca tek Discord'da daha fazla hesap arasında geçiş yapmak istiyorsan **MoreAccounts** eklentisini aç: hesap değiştirici beş yerine 10 hesaba kadar tutar (5 ile 20 arasında ayarlanabilir; açtıktan sonra Discord'u yeniden başlat). İkisi de 1.6.25'ten beri. Ayrıntı: [profiller](/tr/wiki/launch#profiles).",
        },
        {
          id: "what-works",
          q: "Phoenix'te neler çalışıyor?",
          a: "Bütün ağ eklentilerinin yanında: Discord ayarlarındaki PhoeCord bölümü (filtreli **Eklentiler**, **Temalar**, **Yedekle ve geri yükle** ve Experiments, BetterSessions, ImplicitRelationships, QuestMaster gibi eklentilerin sayfaları), temalar, mesaj, kullanıcı ve kanal menülerinde PhoeCord'un kendi simgeli girdileri, mesaj kutusundaki düğmeler, bildirim balonları, eklenti pencereleri ve MessageLogger, PinDMs, PermissionsViewer, CallTimer, ShowConnections ve ViewIcons gibi ekranda görünen birçok eklenti. Her eklentinin durumu [eklenti listesinde](/tr/plugins).",
        },
        {
          id: "not-yet",
          q: "Henüz ne çalışmıyor?",
          a: "Bazı eklentiler şimdilik yalnızca Windows'ta çalışıyor, bazılarının da henüz taşınmamış kısımları var. Bu, eklentinin sayfasında yazar; eklentinin kartı da senin Discord sürümünde kapalı olan kısmı işaretler. Sunucu menüsünde PhoeCord'un girdileri tek bir \"PhoeCord\" alt menüsünde durur. Üye listesindeki bir satıra tıklamak ne profil ne de menü açar: bu Phoenix'in kendi sorunu (PhoeCord eklentileri olmadan da oluyor), onun yerine bir mesajın yazarına tıkla veya DM'yi aç. Daha yeni bir Canary, desteklenene kadar gate-only başlayabilir.",
        },
        {
          id: "linux",
          q: "PhoeCord, Linux'taki Discord Phoenix'te çalışır mı?",
          a: "Evet, 1.0.0'dan beri, Discord Phoenix **Stable** sürümünde (x86_64): " + list([STABLE, ...STABLE_OLDER], "tr") + ". `.deb` veya `.rpm` paketini kur (`.rpm` 1.6.12'den beri imzalı, önce anahtarı ekle: `sudo rpm --import https://phoecord.dev/phoecord-rpm.asc`), başka bir dağıtımda `.AppImage` ya da `.flatpak` kullan (Flatpak, PhoeCord'u kullanıcı klasörüne kopyalar ve korumalı alanın dışında çalıştırır), uygulama menüsünden **PhoeCord**'u aç, **PhoeCord'u kur** düğmesine bas ve Discord'u **Discord Phoenix (PhoeCord)** girdisiyle başlat. PhoeCord'un ayar sayfaları, sağ tık menülerindeki eklenti girdileri, profil bölümleri, eklenti pencereleri, temalar ve eklentilerin sohbetteki kısımlarının çoğu orada çalışır (taşıma işi için mKonic ve VitzS7'ye teşekkürler). Proxy üzerinden çalıştığı için sertifikaya güvenilmesi gerekir (NSS `certutil`). Linux'ta olmayanlar: süreç içi taşıma, sunucu sahibi tacı, yayıncı modunun kendiliğinden açılması, CharacterCounter ve eklentinin sayfasında yalnızca Windows (\"Windows only\") denenler. Phoenix'in kendisi için `libxkbcommon-x11` gerekir.",
        },
        {
          id: "switch-plugins",
          q: "Eklentileri nasıl açıp kapatırım?",
          a: "**Eklentiler** sayfasından: Discord'un kendi ayarlarında (kenar çubuğunun sonundaki PhoeCord bölümü) ya da PhoeCord penceresinin **Eklentiler** sekmesinde. Yerleşik eklentiler, kurulu paketler ve topluluk eklentileri tek bir listededir; neyin gösterileceğine, kaynağa ve etiketlere göre filtrelenir (PhoeCord 1.6.25'te bu henüz iki sayfadır: **Katalog** ve **Yüklü**). Terminalden: `phoecord enable <id>`, `phoecord disable <id>`, `phoecord toggle <id>`; `phoecord plugins` hepsini listeler. Varsayılan olarak `no_track`, `global_badges`, 1.6.19'dan beri `usrbg` ve 1.6.13'ten beri Discord'un kendi hatalarını düzelten üç eklenti açıktır: `sticker_server_icons`, `fix_codeblock_gap` ve `valid_reply`; geri kalan her şey sen açana kadar kapalıdır.",
        },
        {
          id: "slash-commands",
          q: "`/phoecord` komutları ne işe yarar?",
          a: "Veriyle çalışan birçok eklenti sohbette bir `/phoecord ...` komutuna yanıt verir (örneğin `/phoecord members`, `/phoecord tags`, `/phoecord sessions`). Yanıt, yalnızca senin gördüğün yerel bir mesajdır.",
        },
        {
          id: "settings-place",
          q: "Ayarlarım nerede?",
          a: "PhoeCord'un ayar klasöründeki `config.toml` dosyasında: Windows'ta `%APPDATA%\\phoecord`, Linux'ta `~/.config/phoecord`, Mac'te `~/Library/Application Support/phoecord`. Bunları PhoeCord penceresinde veya Discord ayarlarındaki PhoeCord bölümünde değiştirirsin. Bütün dosyalar: [dosyalar ve günlükler](/tr/wiki/files).",
        },
        {
          id: "from-vencord",
          q: "Vencord ayarlarımı taşıyabilir miyim?",
          a: "Evet. PhoeCord, Vencord'un ayarlarını okur, aynı adlı eklentileri açar ve ayarlarını kopyalar. Bir CSS temasından renkler ve Discord'un ana bölümlerine ait kurallar gelir. Adım adım: [Discord Phoenix için Vencord](/tr/guides/vencord-for-discord-phoenix).",
        },
        {
          id: "sign-in",
          q: "Windows açılışında Discord PhoeCord olmadan açılıyor.",
          a: "PhoeCord, 1.0'dan beri Discord'un kendi otomatik başlatmasının yerine \"Windows açılışında Discord'u PhoeCord ile aç\" seçeneğini koyar (varsayılan olarak açık; PhoeCord uygulamasının Ayarlar'ında bir anahtar veya `phoecord autostart discord on|off`). Discord'un kendi \"Open Discord\" ayarı girdisini geri koyarsa PhoeCord bir sonraki başlayışında onu yine kaldırır. İkisi yarışmasın diye Discord'un kendi ayarlarında \"Open Discord\" kapalı kalsın.",
        },
        {
          id: "which-plugins",
          q: "Hangi eklentiler var?",
          a: "Yerel bir istemcide anlamı olan bütün Vencord eklentileri ve birkaç fazlası, tek tek, durumlarıyla birlikte. [Eklenti listesine](/tr/plugins) bak (arama yapılabilir, her zaman depodan oluşturulur). Başkalarının yazdığı eklentiler topluluk kataloğunda, PhoeCord içindeki **Eklentiler** sayfasındadır.",
        },
        {
          id: "planned",
          q: "Bir eklentide neden Planlandı veya Kısmen yazıyor?",
          a: "Eklentilerin neredeyse hepsi yapıldı. \"Hazır\" bugün çalışıyor demek, \"Kısmen\" bir kısmı çalışıyor demek (neyin eksik olduğu eklentinin sayfasında), \"Planlandı\" ise henüz yapılmadı demek. Kartta eklentinin hangi sürümle geldiği de yazar.",
        },
        {
          id: "vpn",
          q: "VPN, zapret veya proxy ile kullanabilir miyim?",
          a: "Evet, tek bir ayarla. PhoeCord'un proxy'si Discord'a kendisi bağlanır, VPN uygulamandaki uygulama kurallarının dışında kalır. Bağlantılarını aynı tünelden göndermek için `config.toml` dosyasına `upstream = \"socks5://127.0.0.1:1080\"` (veya `http://host:port`) yaz, sonra `phoecord selftest` ile kontrol et. Bu adreste kullanıcı adı ve parola desteklenmiyor. Güncelleme kontrolü `upstream` ayarını kullanmaz.",
        },
        {
          id: "other-mods",
          q: "Diğer modlarla birlikte çalışır mı?",
          a: "Phoenix'te, kendi yükleyicisinin yanında başka bir modun DLL'ini de yükleyebilir: `phoecord launch --channel phoenix --also-inject <DLL>` (birden fazla kez yazılabilir) veya `config.toml` dosyasındaki `[phoenix] also_inject`.",
        },
        {
          id: "discord-updated",
          q: "Discord, Phoenix'i güncelledi ve PhoeCord kayboldu. Ne yapmalıyım?",
          a: "Discord'u tamamen kapat (sistem tepsisinden de) ve **Discord Phoenix (PhoeCord)** kısayoluyla başlat: bu kısayol her zaman en yeni Phoenix'i PhoeCord ile başlatır. O sürüm henüz desteklenmiyorsa Discord, bir sonraki PhoeCord güncellemesine kadar gate-only, yani eklentisiz açılır.",
        },
        {
          id: "newest-phoenix",
          q: "En yeni Phoenix'i nasıl alırım?",
          a: "Erken erişim Phoenix'ini Discord kendisi günceller, kısayol da yenisini başlatır. PhoeCord'un kurduğu Phoenix ise kendi sürüm kanalını kendiliğinden izler: her başlatmada daha yeni bir sürüm arar, onu arka planda indirir (Discord'un SHA-256 değeriyle kontrol ederek) ve PhoeCord'un kontrolünden geçince bir dahaki sefere kullanır; o zamana kadar öncekinde kalırsın. Uygulamada **Kur** sekmesindeki **Discord sürümü** kartında **Stable** veya **Canary** seç ve **… sürümüne güncelle** düğmesine bas; terminalde `phoecord launch --channel phoenix --release canary --build latest`.",
        },
        {
          id: "gate-only",
          q: "Gate-only ne demek?",
          a: "Phoenix'in eklentisiz, proxy'siz ve PhoeCord'un hook'ları olmadan başlaması demek (PhoeCord'un kurduğu bir Phoenix'te yalnızca erişim ekranını atlatma özelliği kalır). PhoeCord bunu, hook'larını bulamadığı bir Discord sürümünde (örneğin daha yeni bir Canary'de) kendisi yapar, böylece yeni sürüm yine de açılır. Uygulamanın Ayarlar'ında **Gate-only başlatma** var (Otomatik, Her zaman, Asla); `phoecord launch` da `--gate-only` ve `--full` seçeneklerini kabul eder.",
        },
        {
          id: "plugin-gone",
          q: "Bir eklenti veya bölüm neden kayboldu?",
          a: "1.6.25'ten beri, Discord güncellemesinden sonra bir kart yeni sürümde yerini kaybeden eklentileri adlarıyla söyler: bir PhoeCord güncellemesiyle geri gelirler. Bazı eklentiler ise 0.10.3 ile 1.0.3 arasında tamamen kaldırıldı: Phoenix o işi kendisi yapıyor veya proje sahibi tutmak istemedi (NotificationVolume, BetterRoleContext ve BetterFolders sonradan geri geldi). CustomRPC arşivde, açılamaz. Kaldırılan eklentilerden `config.toml` dosyasında kalan ayarlar yok sayılır.",
        },
        {
          id: "experiments",
          q: "Experiments ve Sessions nerede?",
          a: "İkisi de Discord ayarlarının PhoeCord bölümünde birer sayfa: **Deneyler** ve **Oturumlar**. Experiments veya BetterSessions eklentisi açıkken listelenirler.",
        },
        {
          id: "hide-button",
          q: "Bir eklentinin mesaj kutusundaki düğmesini nasıl gizlerim?",
          a: "Discord ayarlarında PhoeCord'un **Eklentiler** sayfasını aç ve **Eklentilerin arayüz ögelerini yönet** düğmesine bas: eklentilerin mesaj kutusunun üzerine koyduğu her düğmenin orada bir anahtarı var. 1.4.4'ten beri FakeDeafen ve GameActivityToggle eklentilerinin (ikincisinin düğmesi hesap panelinde) kendi ayarlarında da düğmeyi gösterme seçeneği var (`showButton`).",
        },
        {
          id: "message-logger",
          q: "MessageLogger: kırmızı metni nasıl açarım, düzenleme geçmişi nerede?",
          a: "PhoeCord'un **Eklentiler** sayfasında MessageLogger'ın ayarlarını aç. **Silinen mesajlar** varsayılan olarak **Kırmızı arka plan** değerindedir (mesaj, Vencord'daki gibi soluk kırmızı bir zeminle yerinde kalır); kırmızı yazı için **Kırmızı metin**, hiç saklamamak için **Kapalı** seç. **Düzenleme geçmişi** varsayılan olarak **\"Geçmiş\" bağlantısının arkasında** durur; **Mesajın altında** önceki hâllerini tıklamadan gösterir, **Kapalı** ise hiç saklamaz. Düzenlenmiş bir mesajın menüsündeki **Düzenleme geçmişi** (veya eski hâllerine tıklamak) her sürümü, saatini ve kopyalamayı gösteren bir pencere açar; Discord'un kendi \"(edited)\" işareti bunu açmaz. (Vencord'un metnin üstündeki görünümü yalnızca `config.toml` ile seçilir: `[plugins.message_logger]` altında `editHistory = \"above\"`; güncel Discord sürümlerinde birçok mesaj geçmişi yine altta gösterir.) **Silinen mesajları daralt** silinenleri katlar. Bunlar istemci başlarken okunur, yani değiştirdikten sonra Discord'u yeniden başlat. Kendi sildiğin mesajlar da kalır ve saklanan bir mesaj sana asla bildirim göndermez.",
        },
        {
          id: "pin-dms",
          q: "PinDMs kategorileri nasıl çalışıyor?",
          a: "Bir DM'ye sağ tıkla: PinDMs'in bütün satırları tek bir **DM'leri sabitle ›** alt menüsünde (en fazla 15 kategori, bir de Yeni kategori ve Kategorileri düzenle). Bir kategoriyi daraltmak veya genişletmek için başlığına tıkla: daraltılan kategori boşluk bırakmaz, genişletince DM'leri hemen görünür.",
        },
        {
          id: "theme-updates",
          q: "Temalar kendiliğinden güncellenir mi?",
          a: "PhoeCord ile gelen temalar 1.0.5'ten beri güncellenir (Default, High Contrast, Light, Midnight; 1.3.9'dan beri ClearVision, system24 ve dört Catppuccin çeşidi; 1.4.1'den beri Cyberpunk; 1.4.4'ten beri Modern Glass ve Modern Glass Light; 1.6.0'dan beri Dark Matter, Discord+ ve NotAnotherAnimeTheme): PhoeCord daha yeni bir hâliyle geldiyse ve dosyayı düzenlemediysen, tema bir sonraki başlatmada değiştirilir. Düzenlediğin tema olduğu gibi kalır; yenisini almak için temalar klasöründeki `high-contrast.toml` veya `light.toml` dosyasını sil. Yeni eklenen bir tema (örneğin Cyberpunk), daha önce silmediysen Temalar sayfasında kendiliğinden çıkar. 1.2.0'dan beri Midnight, Midnight'ın düzenini de getirir (yuvarlak köşeli adalar, küçük kullanıcı paneli, nokta biçiminde pencere düğmeleri): Discord'un **Ayarlar → Görünüm** sayfası **Koyu** iken onu PhoeCord'un Temalar sayfasından seç.",
        },
        {
          id: "mac",
          q: "PhoeCord, macOS'taki Discord Phoenix'te çalışır mı?",
          a: "Evet, Apple Silicon'da. Ekranda görünen kısım 1.2.0'dan beri orada çalışıyor (Discord Phoenix Stable " + list(MACOS, "tr") + "): `phoecord launch --channel phoenix` komutu veya kurulumun `~/Applications` klasörüne koyduğu `Discord <channel> (PhoeCord)` uygulaması, Phoenix'in yeniden imzalanmış bir kopyasını başlatır. İçinde PhoeCord'un ayar sayfası, temalar (arka plan resmiyle), 1.3.0'dan beri sağ tık menülerindeki eklenti girdileri ve arm64'te bulunan eklentiler var; Apple Silicon'a henüz taşınmayan eklentiler orada kapalı kalır. Discord \"Build expired\" diyorsa Discord ayarlarındaki PhoeCord sayfasında **Süresi dolmuş Discord sürümünü kullanmaya devam et** seçeneğini aç (varsayılan olarak kapalı).",
        },
        {
          id: "mac-screen-recording",
          q: "Mac'te Ekran Kaydı açık olduğu hâlde ekran paylaşımı boş görünüyor.",
          a: "macOS, Ekran Kaydı ve Girdi İzleme iznini izni isteyen uygulamanın imzasına bağlar. PhoeCord, Discord Phoenix'in bir kopyasını başlatır ve 1.6.25 sürümüne kadar kopya her Discord güncellemesinde yeni bir imza alıyordu; bu yüzden **Sistem Ayarları → Gizlilik ve Güvenlik** içindeki anahtar açık kalsa da eski kopyaya aitti. Artık kopya Mac'inizde oluşturulan bir anahtarla imzalanır ve macOS için kendi adı vardır (`dev.phoecord.phoenix.` ve on iki karakter), böylece bir kez verilen izin güncellemelerden sonra da kalır. Güncellemeden sonra macOS izni bir kez daha ister ve Discord yeniden giriş yapmanızı isteyebilir. Anahtar açıkken paylaşım hâlâ boşsa: Discord'u kapatın, Terminal'de `tccutil reset ScreenCapture com.hnc.Discord` komutunu çalıştırın (kopyayı zaten imzalayan bir PhoeCord'da `defaults read \"$HOME/Library/Application Support/phoecord/phoenix-macos/Discord.app/Contents/Info\" CFBundleIdentifier` komutunun yazdığı adı kullanın), Discord'u PhoeCord ile başlatın, ekranınızı paylaşın ve izni yeniden verin.",
        },
        {
          id: "mac-left-speaker",
          q: "MacBook'ta aramada sol hoparlör tam seste çalıyor ve karşıdakiler yankı duyuyor.",
          a: "Discord'un kendi uygulaması arama sırasında MacBook'un sol hoparlörünü daha kısık çalar, çünkü mikrofon onun yanındadır. PhoeCord'un başlattığı Discord Phoenix kopyasında bu olmayabilir. Kopya senin Mac'inde imzalanır, Discord'un imzalı uygulaması değildir; farkı bunun hangi kısmının yarattığı henüz bilinmiyor. O zamana kadar kulaklık ya da harici mikrofon kullan veya arama için Discord'u PhoeCord olmadan başlat. **Kullanıcı Ayarları → Ses ve Görüntü** içindeki **Yankı Engelleme** açık kalsın.",
        },
        {
          id: "menu-entries",
          q: "Bir eklentinin girdisi neden yalnızca bazı mesajlarda çıkıyor?",
          a: "PhoeCord 1.0.3'ten beri bir eklentinin girdisini mesaj menüsünde yalnızca işe yaradığı yerde gösterir: Sessizce sil kendi mesajlarında; Resim dosyası adları, Görseli ara ve Görseli yakınlaştır görsel içeren mesajlarda; Dosya içeriğini kopyala metin dosyası olan mesajlarda; Resim içinde resim video içeren mesajlarda; Ekleri indir ekli mesajlarda; Medyayı gizle veya göster ek, gömülü içerik, çıkartma veya bileşen içeren mesajlarda; Emoji markdown'ını kopyala ve Emoji... özel emoji içeren mesajlarda. Mesajları yönetme iznin olsa bile Sessizce sil başkasının mesajında çıkmaz.",
        },
        {
          id: "nitro-grey",
          q: "Nitro renk temam griye döndü.",
          a: "Bunu ClientTheme yapıyor. Varsayılan rengiyle Discord'un kendi Nitro renk temasını griye boyar. **Eklentiler** sayfasında ClientTheme'i kapat (gri kalırsa Discord'u yeniden başlat), teman geri gelir.",
        },
        {
          id: "theme-no-change",
          q: "Bir PhoeCord teması seçtim ama hiçbir şey değişmedi.",
          a: "**Ayarlar → Görünüm** sayfasında Discord'un kendi renk temasına bak. Bir Nitro renk teması (örneğin Midnight Blurple) PhoeCord'un renklerinin üzerine kendi arka planlarını çizer, yani tema yüklenir ama neredeyse hiç görünmez. Discord'u **Koyu** veya **Açık** temaya geçir. PhoeCord bunu fark ederse Temalar sayfasında söyler.",
        },
        {
          id: "own-css",
          q: "Kendi CSS'imi yazabilir veya bağlantıdan tema kurabilir miyim?",
          a: "Evet, ikisi de 1.6.0'dan beri PhoeCord'un tema sayfasında. Hızlı CSS'e Phoenix için kendi kurallarını yazarsın, Vencord'un CSS'i değildir. Adım adım: [temalar ve kendi CSS'in](/tr/guides/themes-and-quick-css).",
        },
        {
          id: "video-background",
          q: "Arka plana video koyabilir miyim?",
          a: "Evet, Windows'ta 1.6.25'ten beri. PhoeCord'un **Temalar** sayfasında en fazla 500 MB'lık kendi MP4, WebM veya MOV dosyanı seç: Discord'un arkasında sessizce döngüde oynar. Linux'ta arka plan hareketsiz kalır. Ayrıntı: [temalar](/tr/wiki/themes).",
        },
        {
          id: "game-mode",
          q: "Emojilerde ve GIF'lerde, Game Mode açıkken kapalı oldukları yazıyor.",
          a: "AlwaysAnimate eklentisini aç ve Discord'u yeniden başlat. O zaman hareketli emojiler, GIF'ler, çıkartmalar, sunucu simgeleri ve bannerlar, ayarların ne derse desin, Discord öndeki pencere değilken bile hareket eder ve PhoeCord istemcinin içinde Game Mode'u kapatır. Hesabının kendi ayarları değişmez: geri dönmek için eklentiyi kapat ve Discord'u yeniden başlat.",
        },
        {
          id: "character-counter",
          q: "Karakter sayacı var mı?",
          a: "Evet: CharacterCounter (varsayılan olarak kapalı) mesaj kutusunun düğme sırasında soluk bir \"152/2000\" gösterir (Nitro ile 4000); sınıra yaklaştıkça sarı, turuncu ve kırmızı olur. Windows'ta Discord Phoenix Stable'da çalışır, Linux ve macOS'ta yok. Bir sorun çıkarırsa Discord'u `PHOECORD_DRAFT_READER=off` ortam değişkeniyle başlat.",
        },
        {
          id: "own-banner",
          q: "Nitro olmadan profil afişini nasıl alırım?",
          a: "1.6.19'dan beri PhoeCord'un kendi afişleri var. En kolayı Discord ayarlarındaki PhoeCord bölümünde **PhoeCord afişi** sayfası (USRBG açık olmalı): **Afişimi koy** ve **Profil arka planımı koy**, seçtiğin resmi hesabından botumuza direkt mesajla gönderir; sunucumuzda olman ve oradan gelen direkt mesajlara izin vermen gerekir. Ya da sunucumuzda **#banners** kanalını aç, **Set my banner** düğmesine bas ve en fazla 10 MB'lık bir PNG, JPG veya GIF gönder; USRBG'de zaten varsa **Take it from USRBG** düğmesine bas. Ekipten biri resme bakar ve bot sana yanıtı yazar; onaydan sonra birkaç dakika içinde görünür. Onu Discord Phoenix'te PhoeCord 1.6.19 veya daha yenisi olanlar görür, diğerleri normal profilini görür. **#banner-gallery** kanalından hazır bir afiş de alabilirsin: altındaki **Use this banner** düğmesine bas ya da numarasını **Set my banner** formuna yaz. **Remove it** afişi kaldırır. Windows'ta çalıştığı görüldü, Linux ve macOS'ta henüz denenmedi. Bot, tüm profil kartının arka planı için bir resmi de aynı şekilde alır: PhoeCord onu kartın içeriğinin arkasına çizer ve yazılar okunsun diye karartır (şimdilik Windows). 1.6.25'te tam profil penceresinde (**View Full Profile**) görünmüyor; bu, sonraki sürüm için düzeltildi.",
        },
        {
          id: "usrbg",
          q: "USRBG bannerları yok veya bir banner hareket etmiyor.",
          a: "PhoeCord'u güncelle, USRBG eklentisinin, 1.6.19'dan beri ayarlarındaki USRBG afişlerinin de açık olduğuna bak ve açtıktan sonra Discord'u yeniden başlat. Hareketli (GIF) bannerlar da oynar.",
        },
        {
          id: "portable",
          q: "Taşınabilir bir sürümü var mı?",
          a: "Evet, Windows'ta. PhoeCord Portable (Discord Phoenix ve PhoeCord tek klasörde, kurulum ve yönetici izni gerekmez) kendi [deposunda](https://github.com/phoecord/phoecord-portable). İstediğin yere çıkar ve `PhoeCord Portable.exe` dosyasını çalıştır: ilk başlatmada PhoeCord'u ve Discord Phoenix'i indirir, kendini günceller ve verilerini `data` klasöründe tutar. Bunun dışında yalnızca yerel sertifika kalır: Windows her bilgisayarda bir kez izin ister. Bir şey takılırsa `data\\phoecord\\portable.log` dosyasına yazar. Zip dosyasının bağlantısı [İndir](/tr/download) sayfasında.",
        },
        {
          id: "languages",
          q: "Hangi dillerde kullanabilirim?",
          a: "Kurulum programı, pencere, PhoeCord'un Discord'daki sayfaları ve eklentiler İngilizce, Rusça, Lehçe (1.0.8'den beri), İspanyolca (1.4.1'den beri), Türkçe (1.5.6'dan beri) ve Endonezce (1.6.3'ten beri). Sistemin dili seçilir, ayarlardan değiştirebilirsin. Bazı eklentilerin `/phoecord` yanıtları yalnızca İngilizce. Bu site, [rehberler](/tr/guides) dâhil İngilizce, Rusça ve Türkçe.",
        },
        {
          id: "move",
          q: "Her şeyi başka bir bilgisayara nasıl taşırım?",
          a: "Discord ayarlarındaki PhoeCord bölümünden alınan tek bir yedek dosyasıyla. Adım adım: [PhoeCord'u taşımak](/tr/guides/move-settings).",
        },
      ],
    },
    {
      id: "problems",
      title: "Bir şey bozuldu",
      items: [
        {
          id: "connecting",
          q: "Discord durmadan \"bağlanıyor\" diyor.",
          a: "Proxy çalışıyor mu (`phoecord run`)? Port boş mu (`config.toml` içindeki `listen`)? Mesaj adresi başka bir programın kullandığını söylüyorsa portu başka bir şey tutuyor: `listen` değerini değiştir. Discord'u doğrudan değil, `phoecord launch` ile başlat. Discord tarayıcıda çalışıp uygulamada çalışmıyorsa da aynısı geçerli: uygulama proxy olmadan başlatılmıştır, önce tamamen kapat.",
        },
        {
          id: "tls",
          q: "İstemcide sertifika veya TLS hataları var.",
          a: "Yerel CA'ya güvenilmiyor. `phoecord trust` komutunu çalıştır ve Discord'u yeniden başlat. Linux'ta NSS `certutil` aracı kurulu olmalı; Flatpak ve Snap'in kendi NSS veritabanları var. Discord sürekli yeniden başlıyorsa veya \"Starting\" ekranından çıkamıyorsa neden genellikle budur.",
        },
        {
          id: "plugin-nothing",
          q: "Bir eklenti hiçbir şey yapmıyor.",
          a: "Gateway eklentileri Discord yeniden bağlanınca çalışmaya başlar: Discord ayarlarındaki PhoeCord sayfasında **Discord'u yeniden başlat** düğmesine bas (Windows'ta Ctrl+R de aynı işi yapar). Günlükte `config not reloaded` satırını ara: TOML dosyasında hata var demektir. `phoecord plugins` ile eklentinin açık olduğunu kontrol et.",
        },
        {
          id: "broke-after-update",
          q: "Discord güncellemesinden sonra eklentiler bozuldu.",
          a: "Önce Discord'u **Discord Phoenix (PhoeCord)** kısayoluyla başlat. Discord eklentisiz açılıyorsa yeni sürüm henüz desteklenmiyor ve gate-only başlamış demektir: bu beklenen bir durum, desteği bir PhoeCord güncellemesi getirir. Discord açılıyor ve bir kart bazı eklentilerin kapalı olduğunu söylüyorsa, yeni sürümde yalnızca onların yeri bulunamamıştır: kalanlar çalışır, ayarların korunur, bir PhoeCord güncellemesi onları da geri getirir. Ağ eklentileri nadiren bozulur; `phoecord selftest`, REST ve Gateway'i giriş yapmadan gerçek Discord'a karşı dener.",
        },
        {
          id: "no-access",
          q: "Discord \"No Access\" ekranıyla açılıyor.",
          a: "PhoeCord'u güncelle (kendini günceller, istersen yeni dosyayı eskisinin üzerine kur) ve Discord'u **Discord Phoenix (PhoeCord)** kısayoluyla başlat. Ekran yine çıkıyorsa `%LOCALAPPDATA%\\PhoeCord\\loader.log` dosyasını gönder.",
        },
        {
          id: "no-notifications",
          q: "Yeni mesajlarda bildirim de ses de gelmiyor.",
          a: "Windows'ta, Discord'un kendisinin henüz Phoenix'e almadığı hesaplarda Discord bu bildirimleri tutuyordu. PhoeCord 1.4.4 onları geçiriyor: güncelle ve Discord'u yeniden başlat. Hâlâ gelmiyorsa Discord'un bildirim ayarlarına, susturduklarına ve Rahatsız Etmeyin durumuna bak, sonra `%LOCALAPPDATA%\\PhoeCord\\loader.log` dosyasının `message_alerts:` ile başlayan satırını gönder.",
        },
        {
          id: "not-available",
          q: "Phoenix \"This app isn't available for your account\" diyor.",
          a: "Phoenix, PhoeCord olmadan başlatılmış. Kapat ve PhoeCord penceresinden veya **Discord Phoenix (PhoeCord)** kısayoluyla başlat (Discord'un kendi kısayolu Phoenix'i PhoeCord olmadan açar).",
        },
        {
          id: "crash",
          q: "Yükleyici kuruluyken istemci açılışta çöküyor.",
          a: "Bir kez eklentisiz başlat: `phoecord launch --channel phoenix --gate-only`. 1.6.0'dan beri PhoeCord, art arda iki çökmeden sonra bunu kendisi yapar. Sonra adımları izle: [Discord açılmıyor](/tr/guides/discord-does-not-start).",
        },
        {
          id: "safe-mode",
          q: "Discord bütün eklentiler kapalı açıldı. Bu nedir?",
          a: "Güvenli mod, 1.6.0'dan beri var: Discord açıldıktan hemen sonra art arda iki kez çöktü veya dondu, PhoeCord da onu bir kez eklentisiz başlattı. Ayarların duruyor. Nasıl devam edilir: [güvenli mod](/tr/wiki/launch#safe-mode).",
        },
        {
          id: "update-refused",
          q: "Bir güncelleme reddedildi.",
          a: "Hiçbir şey kurulmadı ve böyle olması gerekiyor: indirilen dosya `SHA256SUMS` ile eşleşmedi ya da `SHA256SUMS` PhoeCord'un sürüm anahtarlarından biriyle imzalanmamıştı. **PhoeCord 0.10.3 ve öncesi** yalnızca ilk anahtarı tanır ve 1.0.0'dan sonraki sürümleri doğrulayamaz (\"SHA256SUMS.minisig does not verify with PhoeCord's key\"): en son sürümü bir kez [phoecord.dev](/tr/download) üzerinden elle kur, ondan sonra güncellemeler kendiliğinden kurulur. Başka durumlarda `phoecord upgrade` komutunu yeniden çalıştır; yine olmazsa sürümü ve dosya adını yazarak özel olarak bildir.",
        },
        {
          id: "green-stream",
          q: "İzlediğim yayınlar yeşil veya çizgili.",
          a: "**Linux:** yeni Intel grafiklerde (Xe2 ve sonrası) sürücü yayının karelerini sıkıştırılmış tutar, Discord ise onları düz kare gibi okur: görüntü yeşile döner. Bu Discord'un kendi hatasıdır, PhoeCord olmadan da olur. Discord'u tamamen kapat ve onun için sıkıştırmayı kapatarak başlat: `INTEL_DEBUG=noccs phoecord launch`. **Windows:** AMD ve Intel kartlarda da bildirildi. Üreticinin sitesinden ekran kartı sürücünü güncelle ve Discord'u yeniden başlat. Düzelmezse PhoeCord eklentilerinden **SoftwareVideoDecode**'u aç ve Discord'u yeniden başlat: yayınları ve kameraları o zaman kartın video çözücüsü değil işlemci çözer, işlemci daha çok yorulur. Görüntü yine yeşilse Discord'u tamamen kapat, Discord'un kendi kısayoluyla (yani PhoeCord olmadan) başlat, yayını tekrar izle ve ne gördüğünü, kartını, sürücü sürümünü ve yayının video codec'ini (yayın bilgisinde yazar) bana yaz.",
        },
        {
          id: "blank-emoji",
          q: "Windows'ta emojilerin yerinde boşluk var.",
          a: "Windows'ta Phoenix yalnızca katmanlı şekillerden oluşan renkli emojileri çizer, Windows'un kendi emoji yazı tipindeki gibi. O yazı tipi başka biriyle değiştirildiyse, örneğin Apple tarzı emojilerle, onun emojileri boş çıkar. `C:\\Windows\\Fonts` içinde `seguiemj.ttf` yanında bir `seguiemj_0.ttf` bunun işareti olabilir. Bu istemcinin kendi sınırıdır ve PhoeCord yazı tiplerini değiştirmez: yerine konan yazı tipini kaldır ve Discord'u yeniden başlat.",
        },
        {
          id: "unknown-dock-icon",
          q: "Wayland'daki GNOME, dock'ta \"Unknown\" bir simge gösteriyor.",
          a: "O, Discord'un kendi penceresidir: Wayland'da Discord onu kapatmadan gizler ve GNOME onu adsız gösterir. PhoeCord olmadan da olur, yani düzeltme Discord'dan gelmeli. O zamana kadar Discord'u tamamen kapat ve Wayland olmadan başlat: `env -u WAYLAND_DISPLAY phoecord launch`.",
        },
        {
          id: "rtl-names",
          q: "Arapça veya İbranice bir ad, sunucu etiketinin ve saatin üstüne biniyor.",
          a: "Bu, Phoenix'in mesaj başlığındaki sağdan sola adları çizme biçiminde Discord'un kendi hatasıdır ve PhoeCord olmadan da olur, yani düzeltme Discord'dan gelmeli. O zamana kadar sunucularda o kişiye yalnızca senin gördüğün Latin harfli bir ad verebilirsin: EditUsers eklentisini aç, kişiye sağ tıkla ve **Kullanıcıyı düzenle**'yi seç. Direkt mesajlarda Discord'un kendi arkadaş takma adını kullan.",
        },
        {
          id: "ime-stream-preview",
          q: "Bir DM'de yayın önizlemesi oynarken Korece veya başka bir IME yazımı bozuluyor.",
          a: "PhoeCord giriş yöntemi (IME) yazımına dokunmaz, bu yüzden Discord'un kendi sorunu gibi görünüyor. Denemek için Discord'u kapat ve bir kez eklentisiz başlat: `phoecord launch --channel phoenix --gate-only`. Yazım orada da bozuluyorsa metni başka bir programda yazıp yapıştır ya da önizleme durduktan sonra yaz. Yalnızca eklentilerin açıkken bozuluyorsa lütfen günlüklerinle birlikte bildir.",
        },
        {
          id: "amd-stream-flash",
          q: "İzlediğim yayın AMD RX 560 veya RX 580'de yanıp sönüyor.",
          a: "Yayını çizmek Discord'un ve ekran kartı sürücüsünün işidir, yani sorun ikisinin arasında gibi görünüyor. Kartın için en yeni sürücüyü amd.com'dan kur ve bilgisayarı yeniden başlat. Eklentilerin ve hareketli arka planın karışmadığını görmek için Discord'u bir kez eklentisiz başlat: `phoecord launch --channel phoenix --gate-only`. Orada da yanıp sönüyorsa kartını ve sürücü sürümünü yazarak Discord'a bildir.",
        },
        {
          id: "second-account-online",
          q: "Bu hesaptayken diğer hesabım çevrimiçi görünüyor.",
          a: "Discord Phoenix böyle çalışır: tek bir Discord'a eklenmiş her hesabı arka planda bağlı, çevrimiçi ve uzakta tutar. Hesap değiştirince aramanın sürmesi de bundandır. Hesapları ayırmak için ikinci hesaptan burada çıkış yap ve ona kendi profilini ver (bkz. \"İki hesabı aynı anda kullanabilir miyim?\"). Hesabı yalnızca gizlemek istiyorsan, o hesaptayken durumunu Görünmez yap.",
        },
        {
          id: "logs",
          q: "Günlükleri nerede bulurum?",
          a: "PhoeCord penceresinin ilk sekmesinde **Günlükleri topla** düğmesine bas (Windows ve Mac): İndirilenler'de token'ların, çerezlerin, e-postaların ve kimliklerin gizlendiği bir zip oluşur. Linux'ta dosyaları elle alırsın. Adım adım: [günlükleri toplamak](/tr/guides/collect-logs). Hangi günlük ne: [dosyalar ve günlükler](/tr/wiki/files#logs). İki ana günlük: Windows'ta `%LOCALAPPDATA%\\PhoeCord` içindeki `loader.log` (Discord'un içindeki bölüm) ve `%APPDATA%\\phoecord` içindeki `phoecord.log` (proxy). Linux'ta ikisi de `~/.local/share/phoecord`, Mac'te `~/Library/Application Support/phoecord` klasöründedir. `phoecord paths` bilgisayarındaki klasörleri yazar.",
        },
        {
          id: "report-bug",
          q: "Hatayı nasıl bildiririm?",
          a: "Bir [issue](" + REPO + "/issues) aç veya [Discord](" + DC + ") sunucumuzda sor. Ne zaman başladığını (UTC), Discord istemcini ve sürümünü, PhoeCord sürümünü, ne gördüğünü ve günlükte ne yazdığını belirt.",
        },
      ],
    },
    {
      id: "plugins",
      title: "Eklenti yazmak",
      items: [
        {
          id: "own-plugin",
          q: "Kendi eklentimi yazabilir miyim?",
          a: "Evet. 1.6.4'ten beri bir eklenti, derleme gerektirmeyen [tek bir `.js` dosyası](" + REPO + "/blob/main/docs/plugins/javascript.md) olabilir. Daha fazlası için Rust veya TypeScript ile bir WASM bileşeni yaz (bileşen üretebilen her dil olur). PhoeCord'u yeniden derlemen gerekmez: paketi `plugins/<id>/` klasörüne koy veya `phoecord install` çalıştır. [Wiki'ye](/tr/wiki/plugin-dev) ve [eklenti rehberine](" + REPO + "/tree/main/docs/plugins) bak.",
        },
        {
          id: "api-stable",
          q: "Plugin API kararlı mı?",
          a: "Plugin API v1 donduruldu: bugün derlenen bir eklenti sonraki bütün 1.x PhoeCord sürümlerinde yüklenir. Eklemeler, var olan eklentileri bozmadan yapılır.",
        },
        {
          id: "third-party-safe",
          q: "Üçüncü taraf eklentiler güvenli mi?",
          a: "WASM eklentileri korumalı bir alanda çalışır: dosyalara ve süreçlere erişemezler, yalnızca PhoeCord'un sunduğu API'yi ve `plugin.toml` dosyalarındaki `rights` listesinde yazan izinleri kullanırlar (varsayılan olarak hiçbiri). Başka sitelere yalnızca `fetch` izniyle ve yalnızca orada adı geçenlere bağlanabilirler. Eklentinin ne istediğini görür ve kurmadan önce onaylarsın. Her olay için bir süre sınırı ve 32 MiB bellek sınırı var. Yerel (native) eklentiler ise tam yetkiyle çalışır: onları yalnızca güvendiğin kaynaklardan kur.",
        },
        {
          id: "port-vencord",
          q: "Bir Vencord eklentisini nasıl taşırım?",
          a: "Onu yerleşik bir Rust eklentisi olarak taşı, kodu kaynağını belirterek uyarla (iki proje de GPL-3.0-or-later). Adım adım rehber: [PORTING_PLUGINS.md](" + REPO + "/blob/main/docs/PORTING_PLUGINS.md).",
        },
        {
          id: "contribute",
          q: "Nasıl katkıda bulunurum?",
          a: "Depoyu fork'la, bir dal aç, pull request gönder: [CONTRIBUTING.md](" + REPO + "/blob/main/CONTRIBUTING.md) dosyasına bak. Eklentiler, testler, test verileri, belgeler ve araştırma herkese açık. Her pull request'i Nanda inceler ve birleştirir.",
        },
        {
          id: "catalog",
          q: "Eklentimi kataloğa nasıl ekletirim?",
          a: "Discord'da #plugins kanalında **Add a plugin** düğmesine bas ya da kataloğun bulunduğu [phoecord/phoecord-plugins](https://github.com/phoecord/phoecord-plugins) deposundaki adımları izle. Olabildiğince az izin iste.",
        },
      ],
    },
    {
      id: "android",
      title: "Android'de PhoeCord (beta)",
      items: [
        {
          id: "phone-beta",
          q: "Android için PhoeCord hazır mı?",
          a: "Android desteği beta aşamasında. Phoenix gerekiyor, yani şimdilik Nitro da. Normal Discord'un yanına kurulunca hiçbir şey silinmez, diğer yollar önce Discord'u telefondan kaldırır. Bilgisayardaki PhoeCord'un çoğu henüz yok. Nerede denendiği [rehberde](/tr/guides/phoecord-android) yazıyor.",
        },
        {
          id: "phone-no-pc",
          q: "Bilgisayar olmadan kurabilir miyim?",
          a: "Evet, önce bunu dene. Telefonda [phoecord.dev/android](/tr/android) adresini aç, **Normal Discord'un yanına** seçili kalsın ve **APK'yı hazırla** düğmesine bas. [Tüm adımlar](/tr/guides/phoecord-android).",
        },
        {
          id: "phone-phoenix",
          q: "Telefonda da Discord Phoenix gerekli mi?",
          a: "Evet, PhoeCord yalnızca Phoenix içinde çalışır ve telefonda Phoenix için şimdilik Nitro'lu bir hesap gerekiyor. Telefondaki Discord'un ayarlarında **Phoenix** sayfasını bul ve **Switch to Phoenix** düğmesine bas. Böyle bir sayfa yoksa, Phoenix açılmıyorsa ya da hesabında Nitro yoksa henüz [kurma](/tr/guides/phoecord-android): yeniden giriş yapman gerekir ve PhoeCord yine de görünmez.",
        },
        {
          id: "phone-nitro",
          q: "Kurdum ama PhoeCord'dan hiçbir şey görmüyorum. Nitro gerekli mi?",
          a: "Şimdilik evet. PhoeCord yalnızca Discord'un yeni istemcisi Phoenix içinde çalışır. Phoenix'in Nitro'lu bir hesapta açıldığını gördüm, Nitro'su olmayan bir hesapta ise açılmadı. O zaman eski Discord açılır ve PhoeCord orada görünmez. Nitro'n varsa **Ayarlar → Phoenix** sayfasını aç ve **Switch to Phoenix** düğmesine bas. Phoenix'in Nitro olmadan çalışması üzerinde çalışıyorum, henüz bir tarih yok. Geri dönmek için: [PhoeCord'suz Discord](/tr/guides/phoecord-android).",
        },
        {
          id: "phone-gone",
          q: "Çökmeden sonra PhoeCord kayboldu.",
          a: "Discord iki çökmeden sonra kendiliğinden eski istemcisine döner ve orada PhoeCord yoktur. **Ayarlar → Phoenix** sayfasını aç ve **Switch to Phoenix** düğmesine bas: PhoeCord geri gelir.",
        },
        {
          id: "phone-plugins-off",
          q: "Telefonumda tüm eklentiler kendiliğinden kapandı.",
          a: "Discord art arda iki açılışta çöktü veya dondu, bu yüzden PhoeCord bütün eklentileri kapattı. Onları tek tek yeniden aç: [çökmelerden sonra](/tr/wiki/android#android-crashes).",
        },
        {
          id: "phone-plugins",
          q: "Android'de hangi eklentiler var, neden hepsi değil?",
          a: "Liste [wiki'de](/tr/wiki/android#android-plugins). Ekrana bir şey çizen eklentilerin çoğunun telefon için yeniden yazılması gerekiyor, bazıları da Android'deki PhoeCord'un henüz yapamadığı şeyler istiyor.",
        },
        {
          id: "phone-root",
          q: "Telefonda root gerekli mi?",
          a: "Hayır. Telefonun kendisi ya da bir bilgisayar ile USB kablosu yeter. Root'lu telefon için 1.6.25'ten beri bir de modül var (Magisk, KernelSU): Discord mağazanın kurduğu gibi kalır; henüz bir telefonda denenmedi.",
        },
        {
          id: "iphone",
          q: "iPhone için PhoeCord var mı?",
          a: "Yalnızca deney olarak, 1.6.7'den beri. iPhone'daki uygulama değiştirilmez: trafiği aynı Wi-Fi ağındaki bilgisayarında çalışan PhoeCord'dan geçer. Terminalde `phoecord dev phone` komutunu çalıştır ve gösterdiği adımları izle; bunlardan biri PhoeCord sertifikasını telefona kurmaktır. Bilgisayar açık kalmalıdır. Yalnızca ağ üzerinden çalışan eklentiler çalışır, 37 tanesi Discord'un eski istemcisinde denendi. iPhone'da Phoenix denenmedi.",
        },
        {
          id: "phone-apk",
          q: "İndirilecek hazır bir APK var mı?",
          a: "Hayır. PhoeCord Discord'un kendi dosyalarına senin tarafında eklenir: telefonunun tarayıcısında ya da bilgisayarında. [Nasıl yapılır](/tr/guides/phoecord-android).",
        },
      ],
    },
  ],
};

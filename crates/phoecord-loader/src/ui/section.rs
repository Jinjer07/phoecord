//! What the pages of PhoeCord's settings section show, and what a click on them does (task
//! 2.3.24), as plain data. The models are [`super::phoecord_page`], [`super::plugins_page`],
//! [`super::themes_page`] and [`super::backup`]; this module lays each out as a tree of [`Node`]s
//! after Vencord's pages, which `hooks::section_draw` turns into the client's elements, and keeps
//! what a page remembers between draws ([`State`]). A click is a [`Press`]; [`State::press`]
//! either changes the state or gives the [`Effect`] the host runs.
//!
//! **The look (0.9.3, the tester's screenshots against Vencord's):** the Plugins page is
//! Vencord's: a header card (what the cog and the info icon do, the package install), the
//! filters, then every plugin in one list of equal cards two to a row ([`Node::Plugin`]: name and
//! switch, the cog or the info icon, the description cut to two lines), with no pages: the
//! settings pane scrolls. A card's icon opens the plugin in a modal ([`Node::Modal`]: its
//! description, author, settings), as do the confirm steps (restart, remove, restore); the
//! modal is the last node of a page and is drawn over it, closed by its X, a click outside or
//! Escape ([`State::escape`]). A plugin the loader reads only at start
//! ([`super::restart::needs_restart`]) asks to restart Discord when switched, as Vencord does.
//! Layouts adapted from Vencord's `src/components/settings/tabs/plugins` and `PluginModal`
//! (GPL-3.0-or-later, <https://github.com/Vendicated/Vencord>); only the arrangement is taken.
//!
//! **One page (1.6.26):** Plugins lists the installed packages, the community's plugins
//! ([`catalog`], 4.5.10) and the built-in ones, filtered by what to show, the source, the tags
//! and the search.
//!
//! **Text fields:** where the client's text input is located a [`Node::Field`] is one; elsewhere
//! it is drawn as its value, and the search not at all. What is typed goes to [`State::typed`].

pub mod catalog;
mod languages;
pub(super) mod text_replace;

pub use text_replace::{
    Edit as TextReplaceEdit, Field as TextReplaceField, Press as TextReplacePress,
    RuleField as TextReplaceRuleField, RuleKind as TextReplaceRuleKind,
    apply_edit as apply_text_replace,
};

use super::backup::{self, Plan};
use super::chat_buttons::ChatButton;
use super::packages::Ui;
use super::phoecord_page::{self, QuickAction};
use super::plugins_page::{self, Card, Dialog, Filter};
use super::restart;
use super::safe_mode;
use super::settings::{self, Control, Source, Stored};
use super::theme_schedule::{self, Mode, Slot};
use super::themes_page;
use crate::safe_mode::Choice;
use crate::theme::Hsla;
use crate::theme::link::Preview;
use crate::theme::looks;
use phoecord_core::{Modal as Modal_, ModalItem, SettingKind, Val};
use phoecord_transport::config::Config;

pub mod sources;
use sources::{Seen, Sources};

/// The most characters of a description a plugin card shows: about two lines at the card's
/// width, as Vencord's cards clamp it. The modal shows all of it.
pub const CARD_DESCRIPTION: usize = 96;
/// The most lines of changes, or of skipped things, a restore's report writes.
const REPORT_LINES: usize = 30;
/// What a stored key or token is shown as.
const MASK: &str = "••••••";

/// The keys of the strings only the drawing uses, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-section-ok",
    "phoenix-section-read-only",
    "phoenix-section-empty",
    "phoenix-section-loading",
    "phoenix-section-loading-page",
    "phoenix-section-no-answer",
    "phoenix-section-more",
    "phoenix-section-restart-title",
    "phoenix-section-restart-body",
    "phoenix-section-restart-required",
    "phoenix-section-restart-apply",
    "phoenix-section-restart-note",
    "phoenix-sound-choose",
    "phoenix-sound-play",
    "phoenix-sound-own",
    "phoenix-sound-pick",
    "phoenix-sound-bad",
    "phoenix-sound-windows-only",
    "phoenix-accounts-none",
    "phoenix-section-removed",
    "gui-turn-on",
    "gui-turn-off",
    "gui-plugins-none",
    "gui-plugins-builtin",
    "phoenix-section-theme-imported",
    "phoenix-section-theme-skipped",
    "phoenix-section-themes-added",
    "phoenix-section-themes-complete",
    "phoenix-section-warning",
    "phoenix-section-local-themes",
    "phoenix-plugins-manage",
    "phoenix-plugins-manage-icons",
    "phoenix-plugins-manage-cog",
    "phoenix-plugins-filters",
    "phoenix-plugins-all-off",
    "phoenix-plugins-all-off-title",
    "phoenix-plugins-all-off-body",
    "phoenix-plugins-all-off-restart",
    "phoenix-plugins-all-off-yes",
    "phoenix-plugins-back-on",
    "phoenix-plugins-back-on-about",
    "phoenix-plugins-ui-elements",
    "phoenix-plugins-ui-elements-about",
    "phoenix-plugins-ui-elements-none",
    "phoenix-plugins-settings-none",
    "phoenix-plugins-authors",
    "phoenix-plugins-tag-network",
    "phoenix-plugins-tag-ui",
    "phoenix-plugins-tag-theme",
    "phoenix-plugins-tag-fixes-discord",
    "phoenix-plugins-link-page",
    "phoenix-site-base",
    "phoenix-plugins-link-source",
    "phoenix-backup-contents",
    "phoenix-backup-contents-plugins",
    "phoenix-backup-contents-theme",
    "phoenix-backup-contents-own",
    "phoenix-backup-contents-never",
    "phoenix-text-replace-test-title",
    "phoenix-text-replace-test-hint",
    "phoenix-text-replace-test-input",
    "phoenix-text-replace-test-output",
    "phoenix-text-replace-string-title",
    "phoenix-text-replace-regex-title",
    "phoenix-text-replace-search",
    "phoenix-text-replace-no-match",
    "phoenix-text-replace-unnamed",
    "phoenix-text-replace-name",
    "phoenix-text-replace-find",
    "phoenix-text-replace-find-regex",
    "phoenix-text-replace-replace",
    "phoenix-text-replace-only-if",
    "phoenix-text-replace-add",
    "phoenix-text-replace-delete",
    "phoenix-text-replace-bad-regex",
];

/// One of the section's pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionPage {
    PhoeCord,
    Plugins,
    Themes,
    Backup,
    /// The Experiments plugin's window as a page.
    Experiments,
    /// BetterSessions' window as a page.
    Sessions,
    /// ImplicitRelationships' window as a page.
    Implicit,
    /// QuestMaster's window as a page.
    Quests,
    /// FontLoader's window as a page.
    FontLoader,
    /// USRBG's page to send your own banner.
    Banner,
    /// A package's page, by its slot ([`crate::ui::plugin_pages::slot`]).
    Package(u8),
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonTone {
    Primary,
    Plain,
    Danger,
    /// The picked one of a group (a filter, a choice).
    Selected,
}

/// How a card looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardTone {
    Plain,
    Warning,
    /// The theme in use.
    Active,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub tone: ButtonTone,
    pub press: Press,
}

/// Which text a [`Node::Field`] holds.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FieldId {
    LanguageSearch(String),
    Search,
    Upstream,
    /// A text, number or list setting; a list is one item per line.
    Setting {
        plugin: String,
        key: String,
    },
    /// A field of a plugin's window shown as a page.
    Window {
        plugin: String,
        field: String,
    },
    TextReplace(text_replace::Field),
    /// The link a theme is installed from.
    ThemeLink,
    /// The user's own CSS.
    QuickCss,
    /// The link an icon pack is installed from.
    IconPackLink,
    /// The links of the plugin sources to add.
    SourceLinks,
    /// The sources window's search.
    SourceSearch,
    /// The search over a source's plugins.
    SourceFind,
}

impl FieldId {
    /// How many lines the field shows, for one that holds more than one.
    pub fn lines(&self) -> Option<u8> {
        match self {
            FieldId::QuickCss => Some(12),
            FieldId::SourceLinks => Some(5),
            _ => None,
        }
    }
}

/// The icon beside a plugin card's switch: both open the plugin's modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardIcon {
    /// The plugin has settings (Vencord's cog).
    Settings,
    /// It has none: the modal tells about it (Vencord's info icon).
    Info,
}

impl CardIcon {
    pub fn glyph(self) -> &'static str {
        match self {
            CardIcon::Settings => "⚙",
            CardIcon::Info => "ⓘ",
        }
    }
}

/// What a plugin's card is of: the small icon at its foot says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    BuiltIn,
    /// An installed package, or a community plugin of a list.
    Community,
}

impl CardKind {
    /// The client's bundled icon for it.
    pub fn icon(self) -> &'static str {
        match self {
            CardKind::BuiltIn => "icons/PuzzlePiece.svg",
            CardKind::Community => "icons/GlobeEarth.svg",
        }
    }
}

/// One plugin's card in the list: all of them have the same size.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginTile {
    pub name: String,
    /// The green tick: built in, or read by PhoeCord's team.
    pub verified: bool,
    pub on: bool,
    /// The switch.
    pub enable: Press,
    pub kind: CardKind,
    /// A built-in plugin's: the words of a button that does what the switch does, drawn instead
    /// of it ("Turn on", "Turn off").
    pub turn: Option<String>,
    /// A package's: its "Remove" button, under the text.
    pub remove: Option<Box<Button>>,
    pub favorite: bool,
    /// The star beside the name.
    pub star: Press,
    pub icon: CardIcon,
    /// The icon: opens the modal.
    pub open: Press,
    /// At most [`CARD_DESCRIPTION`] characters.
    pub description: String,
    /// Where it is from: built in, or its source.
    pub from: String,
    /// The plugin stopped after an error.
    pub alert: Option<String>,
}

/// A modal over the page: a title with an X ([`Modal::close`], also a click outside and Escape),
/// then its nodes.
#[derive(Clone, Debug, PartialEq)]
pub struct Modal {
    pub title: String,
    pub close: Press,
    /// Small buttons beside the title, before the X (Vencord's website and source icons).
    pub links: Vec<Button>,
    pub children: Vec<Node>,
}

/// A slim row of a [`Node::List`]: a round badge, a title with a line under it, then a note and
/// buttons at the end.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListRow {
    /// Its first letter is on the badge, and gives the badge its colour.
    pub badge: String,
    pub title: String,
    /// The green tick after the title.
    pub verified: bool,
    pub subtitle: String,
    pub note: String,
    /// A click on the row, beside its buttons; the row then has a "›".
    pub press: Option<Press>,
    pub buttons: Vec<Button>,
    /// A click on the bin at the end; `None` draws none.
    pub delete: Option<Press>,
}

/// One thing on a page, in drawing order.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// The page's title.
    Title(String),
    /// The title of a part of the page.
    Heading(String),
    /// The top of a catalog plugin's card: the green tick, its name, and the icon that opens its
    /// window.
    Listed {
        name: String,
        verified: bool,
        open: Press,
    },
    /// Rows under each other with a line between them.
    List(Vec<ListRow>),
    Text(String),
    /// Secondary text.
    Muted(String),
    /// Text that warns.
    Alert(String),
    /// A picture of PhoeCord's own loopback server, in a box of this many pixels.
    Picture {
        url: String,
        width: u16,
        height: u16,
    },
    /// A theme's colours, as squares.
    Swatches(Vec<Hsla>),
    /// The client's own switch row.
    Switch {
        label: String,
        on: bool,
        press: Press,
    },
    /// A setting's label, and right after its text a compact "↺" that puts the setting back to its
    /// default. `reset` is `Some` only while the value differs from the default.
    Label {
        text: String,
        reset: Option<Press>,
    },
    /// A flag setting that is off its default: the label with the "↺" right after the text, and
    /// the client's switch, drawn without a label of its own, at the far end of the row.
    ResetSwitch {
        label: String,
        on: bool,
        press: Press,
        reset: Press,
    },
    /// Buttons side by side, wrapping.
    Buttons(Vec<Button>),
    /// Vencord's quick action tiles: buttons of one width, wrapping.
    Tiles(Vec<Button>),
    /// A note for a page whose text fields cannot be typed in (the client's field was not
    /// located): drawn as muted text then, and not at all beside a field.
    NoInput(String),
    /// Where a text field goes; `shown` is what it holds now, which a new field does not show.
    Field {
        id: FieldId,
        /// What the field would hold.
        value: String,
        /// The value as text for now; empty draws nothing.
        shown: String,
    },
    Card {
        tone: CardTone,
        /// A click anywhere on the card.
        press: Option<Press>,
        children: Vec<Node>,
    },
    /// Up to two cards side by side; one alone takes half the width.
    Columns(Vec<Node>),
    /// A plugin's card of the list.
    Plugin(PluginTile),
    /// Vencord's "Restart required!" card: drawn over the top of the page, so that it comes and
    /// goes without moving what the user is looking at.
    Restart {
        title: String,
        body: String,
        button: Button,
    },
    /// Drawn over the page; only as a page's last node.
    Modal(Modal),
    /// Vencord's "Support the Project" card: a coloured banner with its mascot.
    Banner {
        title: String,
        body: String,
        buttons: Vec<Button>,
    },
    /// Small labels side by side (a plugin's kinds, as Vencord's tags).
    Chips(Vec<String>),
    /// Vencord's filter dropdown: the picked option on a bar that opens the list under it.
    Dropdown {
        label: String,
        open: bool,
        toggle: Press,
        /// The options; the picked one is [`ButtonTone::Selected`].
        options: Vec<Button>,
    },
    /// People, each with a round badge of their initial (a plugin's authors).
    People(Vec<String>),
}

/// What the user clicked. A switch also says the state it now shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Press {
    LanguageMenu(String),
    LanguagePage(String, usize),
    LanguagePick(String, String),
    Quick(QuickAction),
    AskRestart,
    /// The restart card's button: restarts at once, as Vencord's does.
    RestartNow,
    /// The filter's bar: opens or closes its list.
    FilterMenu,
    /// The source filter's bar: opens or closes its list.
    SourceMenu,
    /// A source of that list.
    Origin(plugins_page::Origin),
    /// The tags filter's bar: opens or closes its list.
    TagMenu,
    /// "All Tags" of that list: no tag is picked.
    AllTags,
    /// A tag of that list: picks it or puts it back.
    Tag(plugins_page::Tag),
    Language(Option<String>),
    FullReady,
    NoExpiry,
    /// Discord's own tray icon on or off.
    DiscordTray,
    /// Safe mode on or off.
    SafeMode,
    /// A button of a safe start's card.
    Safe(Choice),
    Filter(Filter),
    /// A plugin card's star.
    Favorite(String),
    /// "Manage plugin UI elements": opens its modal.
    ManageButtons,
    /// A switch of that modal: shows or hides the chat bar button of this id.
    ShowButton(String),
    /// A plugin card's cog or info icon: opens the plugin's modal.
    Cog(String),
    /// The modal's X, a click outside it.
    Close,
    Enable(String),
    /// A built-in card's "Turn on" / "Turn off": `on` is what it does.
    Turn {
        plugin: String,
        on: bool,
    },
    /// "Turn all plugins off": asks first.
    AskAllOff,
    /// "Turn them back on".
    BackOn,
    Flag {
        plugin: String,
        key: String,
    },
    Choose {
        plugin: String,
        key: String,
        index: usize,
    },
    Reset {
        plugin: String,
        key: String,
    },
    Install,
    /// Read the lists again.
    CatalogRefresh,
    CatalogUpdateAll,
    /// The switch of automatic plugin updates.
    CatalogAuto,
    /// Install or update the entry `id` of the list `source` (`None`: the official one).
    CatalogInstall {
        id: String,
        source: Option<String>,
    },
    /// "Manage sources": opens the window, or goes back to its list.
    Sources,
    /// Opens the form for new sources.
    SourceNew,
    /// Adds those of the typed links that can be.
    SourceAdd,
    /// Puts the links of a file into the form.
    SourceImport,
    /// Shows the links to give to somebody.
    SourceExport,
    SourceCopy,
    SourceSave,
    /// The plugins of every source.
    SourceAll,
    /// Those of the source with this link; `None` is the official catalog.
    SourceOpen(Option<String>),
    /// Opens what a list says of its plugin.
    SourcePlugin {
        id: String,
        source: Option<String>,
    },
    /// A source's bin: asks on its row.
    SourceDelete(String),
    SourceKeep,
    /// Removes the source with this link.
    SourceRemove(String),
    AskRemove {
        id: String,
        name: String,
    },
    Theme(String),
    ThemeAction(themes_page::Action),
    /// Shows what the link typed in [`FieldId::ThemeLink`] holds.
    ThemeLook,
    /// "Check for updates" of the theme of this id, which came from a link.
    ThemeUpdate(String),
    /// Whether that theme updates by itself.
    ThemeAuto(String),
    /// Quick CSS on or off.
    QuickCss,
    /// Quick CSS's file in an editor.
    QuickCssOpen,
    /// An icon pack from the typed link, and from a file.
    IconPackInstall,
    IconPackFile,
    /// An icon pack in use or not.
    IconPack(String),
    IconPackRemove(String),
    /// The theme by the time of day: a mode, a half's theme, or its start moved.
    Schedule(theme_schedule::Edit),
    /// The list of themes for a half: opens or closes it.
    ScheduleMenu(Slot),
    /// The animated background.
    Backdrop(crate::backdrop::settings::Edit),
    /// A video file for the background, picked in Windows' dialog.
    BackdropPick,
    /// The list of Wallpaper Engine's video wallpapers: opens or closes it.
    Wallpapers,
    /// Another page of that list.
    WallpapersPage(usize),
    Export,
    Import,
    /// Of a confirm step.
    Yes,
    No,
    /// Closes the notice.
    Dismiss,
    /// NoTrack on or off, from PhoeCord's page.
    Analytics,
    /// Automatic updates on or off.
    AutoUpdate,
    /// `[phoenix] transport`, by its name.
    Transport(String),
    /// Opens a link in the browser.
    Link(String),
    /// A button of a plugin's window shown as a page.
    Window {
        plugin: String,
        action: String,
    },
    /// CustomSounds: pick the file of the sound with this setting.
    SoundPick(String),
    /// CustomSounds: hear the file at this path as the sound with this setting.
    SoundPlay {
        key: String,
        path: String,
    },
    /// Writes `text` into a setting, as if it was typed.
    Put {
        plugin: String,
        key: String,
        text: String,
    },
    TextReplace(text_replace::Press),
}

/// What the host has to do for a click.
#[derive(Clone, Debug)]
pub enum Effect {
    Quick(QuickAction),
    /// Open this `https://` link.
    Link(String),
    Own(phoecord_page::Edit),
    /// What to do about the safe start this is.
    Safe(Choice),
    Plugin(settings::Edit),
    /// An option picked: the host knows the options ([`choose`]).
    Choose {
        plugin: String,
        key: String,
        index: usize,
    },
    /// Text typed into a setting: the host knows its kind ([`typed_setting`]).
    Typed {
        plugin: String,
        key: String,
        text: String,
    },
    /// [`Press::SoundPick`].
    SoundPick(String),
    /// [`Press::SoundPlay`].
    SoundPlay {
        key: String,
        path: String,
    },
    Install,
    /// Read the lists again.
    CatalogLoad,
    CatalogUpdateAll,
    CatalogAuto,
    CatalogInstall {
        id: String,
        source: Option<String>,
    },
    SourceAdd(Vec<String>),
    SourceImport,
    /// Copy this text.
    SourceCopy(String),
    /// Save this text as a file.
    SourceSave(String),
    SourceRemove(String),
    /// A favourite added or taken away: the host keeps them.
    Favorite(String),
    /// A chat bar button switched on or off: the host keeps which are off.
    ShowButton {
        id: String,
        shown: bool,
    },
    Remove {
        id: String,
        name: String,
    },
    SelectTheme(String),
    ThemeAction(themes_page::Action),
    /// Fetch this link and show what it holds ([`Pending::ThemeInstall`]).
    ThemeLook(String),
    ThemeInstall(Box<Preview>),
    ThemeUpdate(String),
    ThemeAuto {
        id: String,
        on: bool,
    },
    /// The user's own CSS was typed.
    QuickCss(String),
    QuickCssOpen,
    IconPackInstall(String),
    IconPackFile,
    IconPackRemove(String),
    /// Ask for a video file and make it the background.
    BackdropPick,
    /// Look for Wallpaper Engine's video wallpapers, for [`State::wallpapers`].
    Wallpapers,
    Export,
    PickBackup,
    Restore(Box<Plan>),
    /// A button of a plugin's window: tell the plugin what its fields hold and the button.
    Window {
        plugin: String,
        action: String,
        fields: Vec<(String, String)>,
    },
    TextReplace(text_replace::Edit),
}

/// A confirm step waiting for the user.
#[derive(Clone, Debug)]
pub enum Pending {
    /// Restart Discord; `plugin` is the id of the plugin whose switch asks for it.
    Restart,
    /// Turn all plugins off.
    AllOff,
    Remove {
        id: String,
        name: String,
    },
    Restore(Box<Plan>),
    /// Install the theme a link holds.
    ThemeInstall(Box<Preview>),
}

/// How something went, shown at the top of the page until closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub failed: bool,
    pub lines: Vec<String>,
}

/// What the pages remember between draws.
#[derive(Default)]
pub struct State {
    languages: languages::Picker,
    text_replace: text_replace::Editor,
    page: Option<SectionPage>,
    pub view: plugins_page::View,
    pub catalog: catalog::Catalog,
    /// The filter's list is open.
    pub filter_open: bool,
    /// The source filter's list is open.
    pub source_open: bool,
    /// The tags filter's list is open.
    pub tags_open: bool,
    /// The list of Wallpaper Engine's wallpapers, while it is open.
    pub wallpapers: Option<Wallpapers>,
    /// The half of the theme schedule whose list of themes is open.
    schedule_menu: Option<Slot>,
    /// The plugins switched since Discord started whose switch takes effect at the next start.
    pub restart: std::collections::BTreeSet<String>,
    /// The plugin whose modal is open.
    pub open: Option<String>,
    /// The "Manage plugin UI elements" modal is open.
    pub buttons_open: bool,
    /// The chat bar buttons that modal lists, each with whether it is shown.
    pub buttons: Vec<(ChatButton, bool)>,
    pub sources: Sources,
    pub pending: Option<Pending>,
    pub notice: Option<Notice>,
    /// This is a safe start and the user picked nothing yet.
    pub safe: Option<safe_mode::Notice>,
    /// What is typed in the fields of plugins' windows, by plugin and field.
    window_typed: std::collections::BTreeMap<(String, String), String>,
    /// The link typed on the Themes page.
    theme_link: String,
    /// What is typed as the link of an icon pack.
    icon_link: String,
    /// Counts the plugin modals opened and the settings reset: a hidden field drawn for an
    /// earlier count starts empty ([`State::opening`]).
    opening: u64,
}

impl State {
    /// Called by each draw: another page than the last drops what was waiting on the other.
    pub fn enter(&mut self, page: SectionPage) {
        if self.page.replace(page).is_some_and(|last| last != page) {
            self.pending = None;
            self.notice = None;
            self.languages = Default::default();
            self.text_replace = Default::default();
            self.open = None;
            self.buttons_open = false;
            self.sources.close();
            self.filter_open = false;
            self.source_open = false;
            self.tags_open = false;
            self.schedule_menu = None;
            self.wallpapers = None;
        }
    }

    /// The opening the settings' fields are drawn for now
    /// ([`crate::hooks::input::Fields::opened`]).
    pub fn opening(&self) -> u64 {
        self.opening
    }

    /// The page last drawn.
    pub fn page(&self) -> Option<SectionPage> {
        self.page
    }

    /// Whether a modal is open: a plugin's, or a confirm step.
    pub fn modal_open(&self) -> bool {
        self.open.is_some()
            || self.buttons_open
            || self.sources.at.is_some()
            || self.pending.is_some()
    }

    /// Whether a dropdown's list is open on the page.
    pub fn dropdown_open(&self) -> bool {
        self.filter_open || self.source_open || self.tags_open || self.schedule_menu.is_some()
    }

    /// Escape, or the page left while a modal was open: closes an open dropdown's list alone,
    /// else the modal. Whether anything was open.
    pub fn escape(&mut self) -> bool {
        if self.dropdown_open() {
            self.filter_open = false;
            self.source_open = false;
            self.tags_open = false;
            self.schedule_menu = None;
            return true;
        }
        let was = self.modal_open();
        self.languages = Default::default();
        self.text_replace = Default::default();
        self.open = None;
        self.buttons_open = false;
        self.sources.close();
        self.pending = None;
        was
    }

    /// `plugin` was switched on or off: one read only at start asks for a restart, and no more
    /// when it is back to what Discord started with.
    pub fn switched(&mut self, plugin: &str) {
        if restart::needs_restart(plugin) && !self.restart.remove(plugin) {
            self.restart.insert(plugin.to_string());
        }
    }

    /// A setting of `plugin`, which is on, was changed: one read only at start asks for a restart.
    pub fn set(&mut self, plugin: &str) {
        if restart::SETTINGS_AT_START.contains(&plugin) {
            // Beside the switch's own entry, which goes when the plugin is switched back.
            self.restart.insert(format!("{plugin}/settings"));
        }
    }

    /// The sources window's state beside `local` and the lists.
    fn seen<'a>(&'a self, local: &'a catalog::Local) -> Seen<'a> {
        Seen {
            state: &self.sources,
            catalog: &self.catalog,
            local,
        }
    }

    /// A source was added: the fields it was typed in start empty again.
    pub fn source_added(&mut self) {
        self.sources.added();
        self.opening += 1;
    }

    pub fn tell(&mut self, failed: bool, lines: Vec<String>) {
        self.notice = Some(Notice { failed, lines });
    }

    /// The theme of the typed link is installed: its field is empty again. Until then the link
    /// stays, so that one that failed can be tried again.
    pub fn theme_installed(&mut self) {
        self.theme_link.clear();
    }

    /// As [`State::theme_installed`], for the icon pack of `link`; another link typed meanwhile
    /// stays.
    pub fn icons_installed(&mut self, link: &str) {
        if self.icon_link.trim() == link {
            self.icon_link.clear();
        }
    }

    /// A click on `press`; `on` is what a switch shows after it.
    pub fn press(&mut self, press: &Press, on: bool) -> Option<Effect> {
        let setting = |plugin: &String, key: &String, value| {
            Effect::Plugin(settings::Edit::Set {
                plugin: plugin.clone(),
                key: key.clone(),
                value,
            })
        };
        // A click on anything else leaves the confirm step and the last notice behind.
        if !matches!(press, Press::Yes) {
            self.pending = None;
        }
        self.notice = None;
        if !matches!(press, Press::FilterMenu) {
            self.filter_open = false;
        }
        if !matches!(press, Press::SourceMenu) {
            self.source_open = false;
        }
        // The tags list stays open while tags are picked in it.
        if !matches!(press, Press::TagMenu | Press::Tag(_) | Press::AllTags) {
            self.tags_open = false;
        }
        let menu = self.schedule_menu.take();
        if !matches!(
            press,
            Press::LanguageMenu(_) | Press::LanguagePage(..) | Press::LanguagePick(..)
        ) {
            self.languages = Default::default();
        }
        Some(match press {
            Press::LanguageMenu(_) | Press::LanguagePage(..) | Press::LanguagePick(..) => {
                if self.open.as_deref() != Some("translate") {
                    return None;
                }
                return self.languages.press(press);
            }
            Press::TextReplace(p) => {
                if self.open.as_deref() != Some(phoecord_plugins::text_replace::PLUGIN_ID) {
                    return None;
                }
                return self.text_replace.press(p, &mut self.opening);
            }
            Press::FilterMenu => {
                self.filter_open = !self.filter_open;
                return None;
            }
            Press::SourceMenu => {
                self.source_open = !self.source_open;
                return None;
            }
            Press::Origin(origin) => {
                self.view.origin = *origin;
                return None;
            }
            Press::TagMenu => {
                self.tags_open = !self.tags_open;
                return None;
            }
            Press::AllTags => {
                self.view.tags.clear();
                return None;
            }
            Press::Tag(tag) => {
                let tags = &mut self.view.tags;
                match tags.iter().position(|t| t == tag) {
                    Some(at) => {
                        tags.remove(at);
                    }
                    None => tags.push(*tag),
                }
                return None;
            }
            Press::Favorite(id) => Effect::Favorite(id.clone()),
            Press::ManageButtons => {
                self.open = None;
                self.text_replace = Default::default();
                self.buttons_open = true;
                return None;
            }
            Press::Sources => {
                self.open = None;
                self.text_replace = Default::default();
                if self.sources.at.is_none() {
                    self.opening += 1;
                }
                self.sources.show(sources::At::List);
                return None;
            }
            Press::SourceNew => {
                self.opening += 1;
                self.sources.links.clear();
                self.sources.show(sources::At::Add);
                return None;
            }
            Press::SourceAll => {
                self.opening += 1;
                self.sources.show(sources::At::All);
                return None;
            }
            Press::SourceOpen(link) => {
                self.opening += 1;
                self.open = None;
                self.text_replace = Default::default();
                self.sources.show(sources::At::One(link.clone()));
                return None;
            }
            Press::SourcePlugin { id, source } => {
                self.opening += 1;
                self.open = None;
                self.text_replace = Default::default();
                self.sources.show_plugin(id, source.as_deref());
                return None;
            }
            Press::SourceDelete(link) => {
                self.sources.deleting = Some(link.clone());
                return None;
            }
            Press::SourceKeep => {
                self.sources.deleting = None;
                return None;
            }
            Press::SourceAdd => {
                let links = self.sources.ready();
                if links.is_empty() {
                    return None;
                }
                Effect::SourceAdd(links)
            }
            Press::SourceImport => Effect::SourceImport,
            Press::SourceExport => {
                self.sources.show(sources::At::Export);
                return None;
            }
            Press::SourceCopy => Effect::SourceCopy(self.sources.shared()),
            Press::SourceSave => Effect::SourceSave(self.sources.shared()),
            Press::SourceRemove(link) => Effect::SourceRemove(link.clone()),
            Press::ShowButton(id) => Effect::ShowButton {
                id: id.clone(),
                shown: on,
            },
            Press::RestartNow => Effect::Quick(QuickAction::RestartDiscord),
            Press::Quick(action) => Effect::Quick(*action),
            Press::AskRestart => {
                self.pending = Some(Pending::Restart);
                return None;
            }
            Press::Language(language) => {
                Effect::Own(phoecord_page::Edit::Language(language.clone()))
            }
            Press::FullReady => Effect::Own(phoecord_page::Edit::FullReady(on)),
            Press::NoExpiry => Effect::Own(phoecord_page::Edit::NoExpiry(on)),
            Press::DiscordTray => Effect::Own(phoecord_page::Edit::DiscordTray(on)),
            Press::SafeMode => Effect::Own(phoecord_page::Edit::SafeMode(on)),
            Press::Safe(choice) => {
                self.safe = None;
                Effect::Safe(*choice)
            }
            Press::Analytics => Effect::Own(phoecord_page::Edit::Analytics(on)),
            Press::AutoUpdate => Effect::Own(phoecord_page::Edit::AutoUpdate(on)),
            Press::Transport(name) => Effect::Own(phoecord_page::Edit::Transport(
                phoecord_page::TRANSPORTS
                    .iter()
                    .map(|(t, _)| *t)
                    .find(|t| t.name() == name)?,
            )),
            Press::Link(url) => Effect::Link(url.clone()),
            Press::Filter(filter) => {
                self.view.filter = *filter;
                self.open = None;
                self.text_replace = Default::default();
                return None;
            }
            // Always opens: a second click on the same icon must not close what the first
            // opened (0.9.2 opened only every other click).
            Press::Cog(id) => {
                if self.open.as_ref() != Some(id) {
                    self.opening += 1;
                    self.text_replace = Default::default();
                }
                self.open = Some(id.clone());
                return None;
            }
            Press::Close => {
                self.open = None;
                self.text_replace = Default::default();
                self.buttons_open = false;
                self.sources.close();
                return None;
            }
            Press::Enable(plugin) => {
                self.switched(plugin);
                Effect::Plugin(settings::Edit::Enable {
                    plugin: plugin.clone(),
                    on,
                })
            }
            Press::AskAllOff => {
                self.pending = Some(Pending::AllOff);
                return None;
            }
            Press::BackOn => Effect::Plugin(settings::Edit::BackOn),
            Press::Flag { plugin, key } => setting(plugin, key, Val::Bool(on)),
            Press::Choose { plugin, key, index } => Effect::Choose {
                plugin: plugin.clone(),
                key: key.clone(),
                index: *index,
            },
            Press::Reset { plugin, key } => {
                self.opening += 1;
                Effect::Plugin(settings::Edit::Reset {
                    plugin: plugin.clone(),
                    key: key.clone(),
                })
            }
            Press::SoundPick(key) => Effect::SoundPick(key.clone()),
            Press::SoundPlay { key, path } => Effect::SoundPlay {
                key: key.clone(),
                path: path.clone(),
            },
            Press::Put { plugin, key, text } => Effect::Typed {
                plugin: plugin.clone(),
                key: key.clone(),
                text: text.clone(),
            },
            Press::Install => Effect::Install,
            Press::Turn { plugin, on } => {
                self.switched(plugin);
                Effect::Plugin(settings::Edit::Enable {
                    plugin: plugin.clone(),
                    on: *on,
                })
            }
            Press::CatalogRefresh => Effect::CatalogLoad,
            Press::CatalogUpdateAll => Effect::CatalogUpdateAll,
            Press::CatalogAuto => Effect::CatalogAuto,
            Press::CatalogInstall { id, source } => Effect::CatalogInstall {
                id: id.clone(),
                source: source.clone(),
            },
            Press::AskRemove { id, name } => {
                self.pending = Some(Pending::Remove {
                    id: id.clone(),
                    name: name.clone(),
                });
                return None;
            }
            Press::Theme(id) => Effect::SelectTheme(id.clone()),
            Press::ThemeAction(action) => Effect::ThemeAction(*action),
            Press::ThemeLook => {
                let link = self.theme_link.trim();
                if link.is_empty() {
                    return None;
                }
                Effect::ThemeLook(link.to_string())
            }
            Press::ThemeUpdate(id) => Effect::ThemeUpdate(id.clone()),
            Press::ThemeAuto(id) => Effect::ThemeAuto { id: id.clone(), on },
            Press::QuickCss => Effect::Own(phoecord_page::Edit::Looks(looks::Edit::QuickCss(on))),
            Press::QuickCssOpen => Effect::QuickCssOpen,
            Press::IconPackInstall => {
                let link = self.icon_link.trim().to_string();
                if link.is_empty() {
                    return None;
                }
                Effect::IconPackInstall(link)
            }
            Press::IconPackFile => Effect::IconPackFile,
            Press::IconPack(id) => Effect::Own(phoecord_page::Edit::Looks(looks::Edit::IconPack(
                on.then(|| id.clone()),
            ))),
            Press::IconPackRemove(id) => Effect::IconPackRemove(id.clone()),
            Press::Schedule(edit) => Effect::Own(phoecord_page::Edit::ThemeSchedule(edit.clone())),
            Press::Backdrop(edit) => Effect::Own(phoecord_page::Edit::Backdrop(edit.clone())),
            Press::BackdropPick => Effect::BackdropPick,
            Press::Wallpapers => {
                if self.wallpapers.take().is_some() {
                    return None;
                }
                self.wallpapers = Some(Wallpapers::default());
                Effect::Wallpapers
            }
            Press::WallpapersPage(page) => {
                if let Some(list) = &mut self.wallpapers {
                    list.page = *page;
                }
                return None;
            }
            Press::ScheduleMenu(slot) => {
                self.schedule_menu = (menu != Some(*slot)).then_some(*slot);
                return None;
            }
            Press::Export => Effect::Export,
            Press::Import => Effect::PickBackup,
            Press::Yes => match self.pending.take()? {
                Pending::Restart => Effect::Quick(QuickAction::RestartDiscord),
                Pending::AllOff => Effect::Plugin(settings::Edit::AllOff),
                Pending::Remove { id, name } => {
                    self.open = None;
                    Effect::Remove { id, name }
                }
                Pending::Restore(plan) => Effect::Restore(plan),
                Pending::ThemeInstall(preview) => Effect::ThemeInstall(preview),
            },
            Press::No | Press::Dismiss => return None,
            Press::Window { plugin, action } => {
                // Taken: the press hands them over, and the window shown next starts
                // empty, so a name typed for one session is never saved to the next.
                // (FontLoader's window is a modal, not a page window, and keeps its
                // field through `Modal::keep_typed_on_redraw` instead.)
                let (own, others) = std::mem::take(&mut self.window_typed)
                    .into_iter()
                    .partition(|((p, _), _)| p == plugin);
                self.window_typed = others;
                let own: std::collections::BTreeMap<(String, String), String> = own;
                Effect::Window {
                    plugin: plugin.clone(),
                    action: action.clone(),
                    fields: own
                        .into_iter()
                        .filter(|(_, v)| !v.is_empty())
                        .map(|((_, f), v)| (f, v))
                        .collect(),
                }
            }
        })
    }

    /// Text typed into the field `id`: where a text input, once there is one, reports.
    pub fn typed(&mut self, id: &FieldId, text: &str) -> Option<Effect> {
        Some(match id {
            FieldId::LanguageSearch(key) => {
                self.languages.search(key, text);
                return None;
            }
            FieldId::TextReplace(f) => {
                if self.open.as_deref() != Some(phoecord_plugins::text_replace::PLUGIN_ID) {
                    return None;
                }
                return self.text_replace.typed(f, text);
            }
            FieldId::Search => {
                self.view.query = text.to_string();
                self.open = None;
                return None;
            }
            FieldId::Window { plugin, field } => {
                self.window_typed
                    .insert((plugin.clone(), field.clone()), text.to_string());
                return None;
            }
            FieldId::ThemeLink => {
                self.theme_link = text.to_string();
                return None;
            }
            FieldId::IconPackLink => {
                self.icon_link = text.to_string();
                return None;
            }
            FieldId::SourceFind => {
                self.sources.find = text.to_string();
                return None;
            }
            FieldId::SourceLinks => {
                self.sources.links = text.to_string();
                return None;
            }
            FieldId::SourceSearch => {
                self.sources.query = text.to_string();
                return None;
            }
            FieldId::QuickCss => Effect::QuickCss(text.to_string()),
            FieldId::Upstream => Effect::Own(phoecord_page::Edit::Upstream(text.to_string())),
            FieldId::Setting { plugin, key } => Effect::Typed {
                plugin: plugin.clone(),
                key: key.clone(),
                text: text.to_string(),
            },
        })
    }
}

/// `plugin`'s window as a page: its title, texts, fields and buttons. A window's Close button
/// has no place on a page. Without a window yet, that it is loading, or after `gave_up` that no
/// answer came.
pub fn plugin_window(
    state: &State,
    plugin: &str,
    title: String,
    window: Option<&Modal_>,
    gave_up: bool,
    ui: Ui<'_>,
) -> Vec<Node> {
    let Some(window) = window else {
        let said = if gave_up {
            Node::Alert(ui("phoenix-section-no-answer", &[]))
        } else {
            Node::Muted(ui("phoenix-section-loading-page", &[]))
        };
        return vec![Node::Title(title), said];
    };
    let mut out = vec![Node::Title(window.title.clone())];
    for item in &window.body {
        window_item(state, plugin, item, &mut out);
    }
    let buttons: Vec<Button> = window
        .buttons
        .iter()
        .filter(|b| b.id != "close")
        .map(|b| Button {
            label: b.label.clone(),
            tone: match b.tone {
                phoecord_core::ButtonTone::Primary => ButtonTone::Primary,
                phoecord_core::ButtonTone::Danger => ButtonTone::Danger,
                _ => ButtonTone::Plain,
            },
            press: Press::Window {
                plugin: plugin.to_string(),
                action: b.id.clone(),
            },
        })
        .collect();
    if !buttons.is_empty() {
        out.push(Node::Buttons(buttons));
    }
    // The side pane under the buttons: QuestMaster's filter, options and log.
    for item in &window.side {
        window_item(state, plugin, item, &mut out);
    }
    out
}

/// One item of a plugin's window as page nodes, into `out`.
fn window_item(state: &State, plugin: &str, item: &ModalItem, out: &mut Vec<Node>) {
    match item {
        ModalItem::Text(text) => out.push(Node::Text(text.clone())),
        ModalItem::Muted(text) => out.push(Node::Muted(text.clone())),
        ModalItem::Alert(text) => out.push(Node::Alert(text.clone())),
        ModalItem::Field { id, label } => {
            let value = state
                .window_typed
                .get(&(plugin.to_string(), id.clone()))
                .cloned()
                .unwrap_or_default();
            out.push(Node::Heading(label.clone()));
            out.push(Node::Field {
                id: FieldId::Window {
                    plugin: plugin.to_string(),
                    field: id.clone(),
                },
                shown: value.clone(),
                value,
            });
        }
        ModalItem::Row {
            action,
            title,
            detail,
            tag,
        } => {
            let mut children = vec![Node::Text(if tag.is_empty() {
                title.clone()
            } else {
                format!("{title}  \u{b7}  {tag}")
            })];
            if !detail.is_empty() {
                children.push(Node::Muted(detail.clone()));
            }
            out.push(Node::Card {
                tone: CardTone::Plain,
                press: Some(Press::Window {
                    plugin: plugin.to_string(),
                    action: action.clone(),
                }),
                children,
            });
        }
        ModalItem::Choice {
            action,
            label,
            open,
            options,
            picked,
        } => out.push(Node::Dropdown {
            label: label.clone(),
            open: *open,
            toggle: Press::Window {
                plugin: plugin.to_string(),
                action: action.clone(),
            },
            options: options
                .iter()
                .enumerate()
                .map(|(i, option)| Button {
                    label: option.clone(),
                    tone: if *picked == Some(i) {
                        ButtonTone::Selected
                    } else {
                        ButtonTone::Plain
                    },
                    press: Press::Window {
                        plugin: plugin.to_string(),
                        action: format!("{action}:{i}"),
                    },
                })
                .collect(),
        }),
        // A line of a list (QuestMaster's quests, its filter and options): a card that presses
        // its action, marked while selected.
        ModalItem::Entry {
            action,
            label,
            selected,
            ..
        } => out.push(Node::Card {
            tone: if *selected {
                CardTone::Active
            } else {
                CardTone::Plain
            },
            press: Some(Press::Window {
                plugin: plugin.to_string(),
                action: action.clone(),
            }),
            children: vec![Node::Text(label.clone())],
        }),
        ModalItem::Flag {
            label, state, note, ..
        } => {
            let mark = match state {
                Some(true) => "\u{2713} ",
                Some(false) => "\u{2715} ",
                None => "",
            };
            out.push(Node::Text(format!("{mark}{label}")));
            if let Some(note) = note {
                out.push(Node::Muted(note.clone()));
            }
        }
        // No page's window has pictures.
        _ => {}
    }
}

fn draft(src: &Source<'_>, plugin: &str, key: &str) -> Option<plugins_page::Draft> {
    plugins_page::dialog(src, plugin)?
        .fields
        .into_iter()
        .find(|f| f.control.key == key)
        .map(|f| f.draft)
}

/// The edit that picking option `index` stands for; `None` when nothing changes or the setting
/// is gone.
pub fn choose(
    src: &Source<'_>,
    plugin: &str,
    key: &str,
    index: usize,
) -> Result<Option<settings::Edit>, settings::EditError> {
    let mut draft = draft(src, plugin, key).ok_or(settings::EditError::Unknown)?;
    let plugins_page::Input::Choice { selected, .. } = &mut draft.input else {
        return Err(settings::EditError::WrongKind);
    };
    *selected = Some(index);
    draft.edit()
}

/// The edit that `text` typed into a text, number or list setting stands for.
pub fn typed_setting(
    src: &Source<'_>,
    plugin: &str,
    key: &str,
    text: &str,
) -> Result<Option<settings::Edit>, settings::EditError> {
    use plugins_page::Input;
    let mut draft = draft(src, plugin, key).ok_or(settings::EditError::Unknown)?;
    match &mut draft.input {
        Input::Text(s) | Input::Number(s) => *s = text.to_string(),
        Input::List(items) => *items = text.lines().map(str::to_string).collect(),
        Input::Switch(_) | Input::Choice { .. } => return Err(settings::EditError::WrongKind),
    }
    draft.edit()
}

/// `text` cut to at most `max` characters, at a space when there is one near the end, with an
/// ellipsis when anything was cut.
pub fn clamp(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let cut = match cut.rfind(' ') {
        Some(at) if at * 4 >= cut.len() * 3 => &cut[..at],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

fn button(label: String, tone: ButtonTone, press: Press) -> Button {
    Button { label, tone, press }
}

fn card(children: Vec<Node>) -> Node {
    toned(CardTone::Plain, children)
}

fn toned(tone: CardTone, children: Vec<Node>) -> Node {
    Node::Card {
        tone,
        press: None,
        children,
    }
}

/// `nodes` two to a row, as [`Node::Columns`].
fn pairs(nodes: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::new();
    let mut pair = Vec::with_capacity(2);
    for node in nodes {
        pair.push(node);
        if pair.len() == 2 {
            out.push(Node::Columns(std::mem::take(&mut pair)));
        }
    }
    if !pair.is_empty() {
        out.push(Node::Columns(pair));
    }
    out
}

/// A confirm step as a modal: what is asked, then yes and no.
fn confirm_modal(
    title: String,
    lines: Vec<String>,
    yes: String,
    no: String,
    tone: ButtonTone,
) -> Node {
    let mut children: Vec<Node> = lines.into_iter().map(Node::Text).collect();
    children.push(Node::Buttons(vec![
        button(yes, tone, Press::Yes),
        button(no, ButtonTone::Plain, Press::No),
    ]));
    Node::Modal(Modal {
        title,
        close: Press::Close,
        links: Vec::new(),
        children,
    })
}

/// Vencord's "Manage plugin UI elements": a switch for each chat bar button.
fn buttons_modal(buttons: &[(ChatButton, bool)], ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(key, &[]);
    let mut children = vec![Node::Muted(plain("phoenix-plugins-ui-elements-about"))];
    if buttons.is_empty() {
        children.push(Node::Text(plain("phoenix-plugins-ui-elements-none")));
    }
    children.extend(buttons.iter().map(|(b, shown)| Node::Switch {
        label: b.label.clone(),
        on: *shown,
        press: Press::ShowButton(b.id.clone()),
    }));
    Node::Modal(Modal {
        title: plain("phoenix-plugins-ui-elements"),
        close: Press::Close,
        links: Vec::new(),
        children,
    })
}

/// The restart step of the restart action.
fn restart_modal(ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(key, &[]);
    confirm_modal(
        plain("phoenix-section-restart-title"),
        vec![plain("phoenix-section-restart-body")],
        plain("phoenix-pc-restart"),
        plain("gui-cancel"),
        ButtonTone::Danger,
    )
}

/// A safe start, with its choices.
fn safe_card(notice: &safe_mode::Notice) -> Node {
    let mut children = vec![Node::Heading(notice.title.clone())];
    children.extend(notice.lines.iter().cloned().map(Node::Text));
    let buttons = notice.buttons.iter().map(|(choice, label, tone)| {
        let tone = match tone {
            phoecord_core::modal::ButtonTone::Primary => ButtonTone::Primary,
            _ => ButtonTone::Plain,
        };
        button(label.clone(), tone, Press::Safe(*choice))
    });
    children.push(Node::Buttons(buttons.collect()));
    toned(CardTone::Warning, children)
}

/// Title, subtitle, a safe start's card and the notice, which every page starts with.
fn top(state: &State, title: String, subtitle: String, ui: Ui<'_>) -> Vec<Node> {
    let mut out = vec![Node::Title(title), Node::Muted(subtitle)];
    out.extend(state.safe.as_ref().map(safe_card));
    if let Some(notice) = &state.notice {
        let (tone, line): (_, fn(String) -> Node) = if notice.failed {
            (CardTone::Warning, Node::Alert)
        } else {
            (CardTone::Plain, Node::Text)
        };
        let mut children: Vec<Node> = notice.lines.iter().cloned().map(line).collect();
        children.push(Node::Buttons(vec![button(
            ui("phoenix-section-ok", &[]),
            ButtonTone::Plain,
            Press::Dismiss,
        )]));
        out.push(toned(tone, children));
    }
    out
}

/// The PhoeCord page, after Vencord's: the support banner, the quick actions as tiles in a card,
/// then the settings as plain rows (a switch, or a label and its choices), each with its note under it.
pub fn phoecord(state: &State, config: &Config, ui: Ui<'_>) -> Vec<Node> {
    let plain = |key: &str| ui(key, &[]);
    let page = phoecord_page::page(config, &plain);
    let mut out = top(state, page.title, page.subtitle, ui);

    // Vencord's "Support the Project" card: what PhoeCord is and where to help.
    out.push(Node::Banner {
        title: plain("phoenix-pc-banner-title"),
        body: plain("phoenix-pc-banner-body"),
        buttons: vec![
            button(
                plain("phoenix-pc-star"),
                ButtonTone::Primary,
                Press::Quick(QuickAction::Star),
            ),
            button(
                plain("phoenix-pc-community"),
                ButtonTone::Plain,
                Press::Quick(QuickAction::Community),
            ),
        ],
    });

    let actions = page
        .actions
        .into_iter()
        .map(|(action, label)| match action {
            // Restarting ends the client at once, so it asks first.
            QuickAction::RestartDiscord => button(label, ButtonTone::Plain, Press::AskRestart),
            other => button(label, ButtonTone::Plain, Press::Quick(other)),
        })
        .collect();
    out.push(Node::Heading(page.actions_title));
    out.push(card(vec![Node::Tiles(actions)]));

    out.push(Node::Heading(page.settings_title));
    for field in page.fields {
        match field.input {
            phoecord_page::Input::Switch { on } => out.push(Node::Switch {
                label: field.label,
                on,
                press: match field.setting {
                    phoecord_page::Setting::NoExpiry => Press::NoExpiry,
                    phoecord_page::Setting::DiscordTray => Press::DiscordTray,
                    phoecord_page::Setting::SafeMode => Press::SafeMode,
                    phoecord_page::Setting::Analytics => Press::Analytics,
                    phoecord_page::Setting::AutoUpdate => Press::AutoUpdate,
                    _ => Press::FullReady,
                },
            }),
            phoecord_page::Input::Choice { options, selected } => {
                out.push(Node::Text(field.label));
                let buttons = options.into_iter().enumerate().map(|(i, (value, label))| {
                    let tone = if i == selected {
                        ButtonTone::Selected
                    } else {
                        ButtonTone::Plain
                    };
                    let press = match field.setting {
                        phoecord_page::Setting::Transport => Press::Transport(value),
                        _ => Press::Language((!value.is_empty()).then_some(value)),
                    };
                    button(label, tone, press)
                });
                out.push(Node::Buttons(buttons.collect()));
            }
            phoecord_page::Input::Text { value } => {
                out.push(Node::Text(field.label));
                let shown = if value.is_empty() {
                    plain("phoenix-section-empty")
                } else {
                    value.clone()
                };
                // The one text setting of the page.
                out.push(Node::Field {
                    id: FieldId::Upstream,
                    value,
                    shown,
                });
                out.push(Node::NoInput(plain("phoenix-section-read-only")));
            }
        }
        out.extend(field.hint.map(Node::Muted));
        out.extend(field.restart_note.map(Node::Muted));
        out.extend(field.warning.map(Node::Alert));
    }
    if let Some(Pending::Restart) = state.pending {
        out.push(restart_modal(ui));
    }
    out
}

/// The Plugins page: the installed packages, the community's plugins and the built-in ones, as
/// the filter, the tags and the search have them. `loaded` is false while the proxy has not said
/// which plugins there are.
/// `local`: what is installed and what the catalog offers for it.
pub fn plugins(
    state: &State,
    src: &Source<'_>,
    loaded: bool,
    local: &catalog::Local,
    ui: Ui<'_>,
) -> Vec<Node> {
    use plugins_page::{Filter, Origin};
    let plain = |key: &str| ui(key, &[]);
    let view = &state.view;
    let page = plugins_page::page(src, view);
    let mut out = top(state, page.title, page.subtitle, ui);
    if !state.restart.is_empty() {
        out.push(restart_card(ui));
    }
    out.push(manage_card(
        state,
        src,
        loaded,
        local,
        page.install_label,
        ui,
    ));
    out.push(Node::Heading(plain("phoenix-plugins-filters")));
    // The search goes here, above the filter.
    out.push(Node::Field {
        id: FieldId::Search,
        value: view.query.clone(),
        shown: String::new(),
    });
    out.extend(filter_bars(state, page.filters, ui));

    let seen = state.seen(local);
    let (packages, builtin): (Vec<&Card>, Vec<&Card>) = page.cards.iter().partition(|c| c.package);
    if !packages.is_empty() {
        out.push(Node::Heading(plain("gui-plugins-yours")));
        let tile = |c: &&Card| {
            let remove = button(
                page.remove_label.clone(),
                ButtonTone::Plain,
                Press::AskRemove {
                    id: c.id.clone(),
                    name: c.name.clone(),
                },
            );
            let from = seen.from(&c.id, true, ui);
            plugin_tile(c, seen.verified(&c.id, true), from, None, Some(remove))
        };
        out.extend(pairs(packages.iter().map(tile).collect()));
    }
    // A list's entries have no tags, favorites or switch.
    let show = match view.filter {
        _ if !view.tags.is_empty() || view.origin == Origin::BuiltIn => None,
        Filter::All => Some(catalog::Show::All),
        Filter::User => Some(catalog::Show::Updates),
        _ => None,
    };
    let community = show.map_or_else(Vec::new, |show| {
        catalog::nodes(&state.catalog, local, &view.query, show, ui)
    });
    let listed = !community.is_empty();
    if listed {
        out.push(Node::Heading(plain("phoenix-plugins-source-community")));
        out.extend(community);
    }
    if !builtin.is_empty() {
        out.push(Node::Heading(plain("gui-plugins-builtin")));
        let tile = |c: &&Card| {
            let turn = plain(if c.enabled {
                "gui-turn-off"
            } else {
                "gui-turn-on"
            });
            let from = plain("phoenix-plugins-from-builtin");
            plugin_tile(c, true, from, Some(turn), None)
        };
        out.extend(pairs(builtin.iter().map(tile).collect()));
    }
    if !loaded {
        out.push(Node::Muted(plain("phoenix-section-loading")));
    } else if page.cards.is_empty() && !listed {
        let none_added =
            view.filter == Filter::User && view.tags.is_empty() && view.query.trim().is_empty();
        out.push(Node::Muted(plain(if none_added {
            "gui-plugins-none"
        } else {
            "phoenix-settings-no-match"
        })));
    }
    out.extend(plugin_modal(state, src, seen, &page.remove_label, ui));
    if state.pending.is_some() {
        return out;
    }
    if state.buttons_open {
        out.push(buttons_modal(&state.buttons, ui));
    } else if let Some(at) = &state.sources.at {
        out.push(seen.modal(at, state.notice.as_ref(), ui));
    }
    out
}

/// What is above the list: the package install, the sources, the lists' refresh and updates, the
/// chat bar buttons and "Turn all plugins off".
fn manage_card(
    state: &State,
    src: &Source<'_>,
    loaded: bool,
    local: &catalog::Local,
    install: String,
    ui: Ui<'_>,
) -> Node {
    let plain = |key: &str| ui(key, &[]);
    let mut manage = vec![
        Node::Heading(plain("phoenix-plugins-manage")),
        Node::Muted(plain("phoenix-plugins-manage-icons")),
        Node::Muted(plain("phoenix-plugins-manage-cog")),
        Node::Muted(plain("phoenix-sources-about")),
    ];
    let mut buttons = vec![
        button(install, ButtonTone::Primary, Press::Install),
        button(
            plain("phoenix-sources-manage"),
            ButtonTone::Plain,
            Press::Sources,
        ),
    ];
    if matches!(state.catalog.load, catalog::Load::Ready(_)) {
        buttons.push(button(
            plain("gui-catalog-refresh"),
            ButtonTone::Plain,
            Press::CatalogRefresh,
        ));
    }
    if !local.updates.is_empty() {
        let count = local.updates.len().to_string();
        manage.push(Node::Text(ui("gui-catalog-updates", &[("count", &count)])));
        if state.catalog.job.is_none() {
            buttons.push(button(
                plain("gui-catalog-update-all"),
                ButtonTone::Primary,
                Press::CatalogUpdateAll,
            ));
        }
    }
    if state.catalog.job == Some(catalog::Job::UpdateAll) {
        manage.push(Node::Muted(plain("phoenix-catalog-updating")));
    }
    buttons.push(button(
        plain("phoenix-plugins-ui-elements"),
        ButtonTone::Plain,
        Press::ManageButtons,
    ));
    if loaded {
        // Both only when some were turned on by hand after all went off.
        if on(src).next().is_some() {
            buttons.push(button(
                plain("phoenix-plugins-all-off"),
                ButtonTone::Plain,
                Press::AskAllOff,
            ));
        }
        let off = src.config.turned_off().count();
        if off > 0 {
            manage.push(Node::Text(ui(
                "phoenix-plugins-back-on-about",
                &[("count", &off.to_string())],
            )));
            buttons.push(button(
                plain("phoenix-plugins-back-on"),
                ButtonTone::Primary,
                Press::BackOn,
            ));
        }
    }
    manage.push(Node::Buttons(buttons));
    manage.push(Node::Switch {
        label: plain("phoenix-catalog-auto"),
        on: local.auto_updates,
        press: Press::CatalogAuto,
    });
    manage.push(Node::Muted(plain("phoenix-catalog-auto-note")));
    for (name, link) in &local.orphans {
        manage.push(Node::Muted(ui(
            "gui-source-orphan",
            &[
                ("name", &phoecord_catalog::asks::plain(name)),
                ("source", &phoecord_catalog::asks::plain(link)),
            ],
        )));
    }
    card(manage)
}

/// What to show and the source beside each other, the tags under them. The row with an open list
/// comes last, so that the list is over the page and not under the other row
/// (`hooks::section_draw` paints what is above the last dropdown after it).
fn filter_bars(
    state: &State,
    filters: Vec<(plugins_page::Filter, String)>,
    ui: Ui<'_>,
) -> [Node; 2] {
    let plain = |key: &str| ui(key, &[]);
    let view = &state.view;
    let choice = |picked: bool, label: String, press: Press| {
        let tone = if picked {
            ButtonTone::Selected
        } else {
            ButtonTone::Plain
        };
        button(label, tone, press)
    };
    let mut shown = String::new();
    let options = filters
        .into_iter()
        .map(|(filter, label)| {
            if filter == view.filter {
                shown.clone_from(&label);
            }
            choice(filter == view.filter, label, Press::Filter(filter))
        })
        .collect();
    let show = Node::Dropdown {
        label: shown,
        open: state.filter_open,
        toggle: Press::FilterMenu,
        options,
    };
    let source = Node::Dropdown {
        label: plain(view.origin.key()),
        open: state.source_open,
        toggle: Press::SourceMenu,
        options: plugins_page::Origin::ALL
            .into_iter()
            .map(|o| choice(o == view.origin, plain(o.key()), Press::Origin(o)))
            .collect(),
    };
    let mut picked = Vec::new();
    let every = plain("phoenix-plugins-tag-all");
    let mut options = vec![choice(view.tags.is_empty(), every.clone(), Press::AllTags)];
    options.extend(plugins_page::TAGS.iter().map(|(tag, key)| {
        let label = plain(key);
        let on = view.tags.contains(tag);
        if on {
            picked.push(label.clone());
        }
        choice(on, label, Press::Tag(*tag))
    }));
    let tags = Node::Columns(vec![Node::Dropdown {
        label: if picked.is_empty() {
            every
        } else {
            picked.join(", ")
        },
        open: state.tags_open,
        toggle: Press::TagMenu,
        options,
    }]);
    [Node::Columns(vec![show, source]), tags]
}

/// "Restart required!" over the top of a page.
fn restart_card(ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(key, &[]);
    Node::Restart {
        title: plain("phoenix-section-restart-required"),
        body: plain("phoenix-section-restart-apply"),
        button: Button {
            label: plain("phoenix-pc-restart"),
            tone: ButtonTone::Primary,
            press: Press::RestartNow,
        },
    }
}

/// The ids of the plugins that are on, whatever the search and the filter show.
fn on<'a>(src: &'a Source<'_>) -> impl Iterator<Item = &'a str> {
    let ids = src.manifests.iter().map(|m| m.id.as_str());
    ids.filter(|id| src.config.switched_on(id))
}

/// The confirm step of "Turn all plugins off": how many go, that they can come back, and how many
/// of them stop only after a restart.
fn all_off_modal(src: &Source<'_>, ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(key, &[]);
    let count = on(src).count().to_string();
    let mut lines = vec![ui("phoenix-plugins-all-off-body", &[("count", &count)])];
    let late = on(src).filter(|id| restart::needs_restart(id)).count();
    if late > 0 {
        lines.push(ui(
            "phoenix-plugins-all-off-restart",
            &[("count", &late.to_string())],
        ));
    }
    confirm_modal(
        plain("phoenix-plugins-all-off-title"),
        lines,
        plain("phoenix-plugins-all-off-yes"),
        plain("gui-cancel"),
        ButtonTone::Danger,
    )
}

fn plugin_tile(
    c: &Card,
    verified: bool,
    from: String,
    turn: Option<String>,
    remove: Option<Button>,
) -> Node {
    Node::Plugin(PluginTile {
        name: c.name.clone(),
        verified,
        on: c.enabled,
        enable: match turn {
            Some(_) => Press::Turn {
                plugin: c.id.clone(),
                on: !c.enabled,
            },
            None => Press::Enable(c.id.clone()),
        },
        kind: if c.package {
            CardKind::Community
        } else {
            CardKind::BuiltIn
        },
        turn,
        remove: remove.map(Box::new),
        favorite: c.favorite,
        star: Press::Favorite(c.id.clone()),
        icon: if c.has_settings {
            CardIcon::Settings
        } else {
            CardIcon::Info
        },
        open: Press::Cog(c.id.clone()),
        description: clamp(&c.description, CARD_DESCRIPTION),
        from,
        alert: c.crashed.clone(),
    })
}

/// The modal of the Plugins page, if one is open: a confirm step first, else the open plugin's.
/// A plugin left out by the search or the filter keeps its modal.
fn plugin_modal(
    state: &State,
    src: &Source<'_>,
    seen: Seen<'_>,
    remove_label: &str,
    ui: Ui<'_>,
) -> Option<Node> {
    match &state.pending {
        Some(Pending::Restart) => return Some(restart_modal(ui)),
        Some(Pending::AllOff) => return Some(all_off_modal(src, ui)),
        Some(Pending::Remove { id, name }) => {
            let confirm = super::packages::remove_confirm(id, name, ui);
            return Some(confirm_modal(
                confirm.title,
                vec![confirm.body],
                confirm.yes,
                confirm.no,
                ButtonTone::Danger,
            ));
        }
        _ => {}
    }
    let id = state.open.as_deref()?;
    let dialog = plugins_page::dialog(src, id)?;
    Some(settings_modal(
        dialog,
        remove_label,
        ui,
        &state.languages,
        &state.text_replace,
        src.config,
        seen,
    ))
}

/// A plugin's name as the site's URL segment, as the site's `slugOf`: runs of anything but ASCII
/// letters and digits become one `-`, none at the ends (`WebRichPresence (arRPC)` →
/// `WebRichPresence-arRPC`).
pub fn site_slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// The file of a built-in plugin in `crates/phoecord-plugins/src`: named by its id but for these.
fn source_file(id: &str) -> String {
    match id {
        "quest_master" => "quest_master/mod.rs".into(),
        "read_all_notifications_button" => "read_all_notifications.rs".into(),
        id => format!("{id}.rs"),
    }
}

/// A plugin's modal, after Vencord's `PluginModal`: what it does and who made it, then its
/// settings, then removing a package.
fn settings_modal(
    dialog: Dialog,
    remove_label: &str,
    ui: Ui<'_>,
    languages: &languages::Picker,
    text_replace: &text_replace::Editor,
    config: &Config,
    seen: Seen<'_>,
) -> Node {
    let plain = |key: &str| ui(key, &[]);
    let mut children = vec![Node::Text(dialog.description.clone())];
    // Vencord's tags: what the plugin touches.
    let tags: Vec<String> = dialog
        .layers
        .iter()
        .filter_map(|l| {
            Some(plain(match l {
                phoecord_core::Layer::Network => "phoenix-plugins-tag-network",
                phoecord_core::Layer::Ui => "phoenix-plugins-tag-ui",
                phoecord_core::Layer::Theme => "phoenix-plugins-tag-theme",
                _ => return None,
            }))
        })
        .collect();
    if !tags.is_empty() {
        children.push(Node::Chips(tags));
    }
    children.push(Node::Muted(dialog.byline.clone()));
    children.extend(seen.of_plugin(&dialog.id, dialog.package, ui));
    if !dialog.authors.is_empty() {
        children.push(Node::Heading(plain("phoenix-plugins-authors")));
        children.push(Node::People(dialog.authors.clone()));
    }
    children.extend(dialog.crashed.clone().map(Node::Alert));
    if !dialog.rights.is_empty() {
        children.push(Node::Muted(format!(
            "{} {}",
            plain("phoenix-settings-rights"),
            dialog.rights.join("; ")
        )));
    }
    if restart::needs_restart(&dialog.id) {
        children.push(Node::Muted(plain("phoenix-section-restart-note")));
    }
    children.push(Node::Heading(plain("phoenix-plugins-settings")));
    if dialog.id == phoecord_plugins::text_replace::PLUGIN_ID {
        text_replace.draw(&mut children, &text_replace::Rules::from_config(config), ui);
    } else if dialog.fields.is_empty() {
        children.push(Node::Muted(plain("phoenix-plugins-settings-none")));
    }
    let mut read_only = false;
    for field in dialog.fields {
        let control = field.control;
        let plugin = dialog.id.clone();
        let key = control.key.clone();
        // The compact reset: only where the value is not the default (or the file holds a bad one).
        let reset = (control.stored == Stored::Invalid
            || (control.stored != Stored::Default && control.value != control.default))
            .then(|| Press::Reset {
                plugin: plugin.clone(),
                key: key.clone(),
            });
        if plugin == "translate" && control.kind == SettingKind::Text && languages::supported(&key)
        {
            children.push(Node::Label {
                text: control.label,
                reset,
            });
            languages.draw(&mut children, &key, &control.text, ui);
            continue;
        }
        if plugin == phoecord_plugins::custom_sounds::PLUGIN_ID {
            sound_row(&mut children, control, reset, ui);
            continue;
        }
        if plugin == phoecord_plugins::active_account_notifications::PLUGIN_ID
            && key == phoecord_plugins::active_account_notifications::ALWAYS
        {
            children.push(Node::Label {
                text: control.label,
                reset,
            });
            account_switches(
                &mut children,
                (&plugin, &key),
                &control.text,
                &super::accounts::named(),
                ui,
            );
            continue;
        }
        match control.kind {
            SettingKind::Bool => {
                let press = Press::Flag {
                    plugin: plugin.clone(),
                    key: key.clone(),
                };
                let on = control.value == Val::Bool(true);
                // The client's switch has its own label, so with a reset the label and the arrow
                // are drawn here, together, and the switch without one.
                children.push(match reset {
                    Some(reset) => Node::ResetSwitch {
                        label: control.label,
                        on,
                        press,
                        reset,
                    },
                    None => Node::Switch {
                        label: control.label,
                        on,
                        press,
                    },
                });
            }
            SettingKind::Choice => {
                children.push(Node::Label {
                    text: control.label,
                    reset,
                });
                let buttons = control.options.iter().enumerate().map(|(index, option)| {
                    let tone = if option.0 == control.value {
                        ButtonTone::Selected
                    } else {
                        ButtonTone::Plain
                    };
                    let press = Press::Choose {
                        plugin: plugin.clone(),
                        key: key.clone(),
                        index,
                    };
                    button(option.1.clone(), tone, press)
                });
                children.push(Node::Buttons(buttons.collect()));
            }
            _ => {
                read_only = true;
                children.push(Node::Label {
                    text: control.label,
                    reset,
                });
                let shown = if control.text.is_empty() {
                    plain("phoenix-section-empty")
                } else if field.secret {
                    MASK.to_string()
                } else {
                    control.text.replace('\n', ", ")
                };
                // A key or token is not even handed to the drawing.
                let value = if field.secret {
                    String::new()
                } else {
                    control.text
                };
                children.push(Node::Field {
                    id: FieldId::Setting {
                        plugin: plugin.clone(),
                        key: key.clone(),
                    },
                    value,
                    shown,
                });
            }
        }
        children.extend(field.warning.map(Node::Alert));
    }
    if read_only {
        children.push(Node::NoInput(plain("phoenix-section-read-only")));
    }
    if dialog.package {
        let mut buttons = Vec::new();
        if let Some(update) = seen
            .update(&dialog.id)
            .filter(|_| seen.catalog.job.is_none())
        {
            buttons.push(button(
                ui("gui-catalog-update", &[("version", &update.entry.version)]),
                ButtonTone::Primary,
                Press::CatalogInstall {
                    id: dialog.id.clone(),
                    source: update.origin.link().map(str::to_string),
                },
            ));
        }
        buttons.push(button(
            remove_label.to_string(),
            ButtonTone::Danger,
            Press::AskRemove {
                id: dialog.id.clone(),
                name: dialog.name.clone(),
            },
        ));
        children.push(Node::Buttons(buttons));
    }
    // Vencord's website and source icons, as labelled buttons: the plugin's page on PhoeCord's
    // own site (named as in `docs/PLUGINS.md`: Vencord's name for a port, else its own), and the
    // source of a built-in one in PhoeCord's repository.
    let mut links = Vec::new();
    if !dialog.package {
        // PhoeCord's own commands have no page there.
        if dialog.id != "commands" {
            let name = dialog.vencord.as_deref().unwrap_or(&dialog.name);
            links.push(button(
                plain("phoenix-plugins-link-page"),
                ButtonTone::Plain,
                Press::Link(format!(
                    "{}/plugins/{}/",
                    plain("phoenix-site-base"),
                    site_slug(name)
                )),
            ));
        }
        links.push(button(
            plain("phoenix-plugins-link-source"),
            ButtonTone::Plain,
            Press::Link(format!(
                "{}/blob/main/crates/phoecord-plugins/src/{}",
                phoecord_page::SOURCE_URL.trim_end_matches('/'),
                source_file(&dialog.id)
            )),
        ));
    }
    Node::Modal(Modal {
        title: dialog.name,
        close: Press::Close,
        links,
        children,
    })
}

/// A sound of CustomSounds: its file's name (Discord's own sound without one), why the file cannot
/// be used, and the buttons to pick one and to hear it.
fn sound_row(children: &mut Vec<Node>, control: Control, reset: Option<Press>, ui: Ui<'_>) {
    let plain = |key: &str| ui(key, &[]);
    let path = control.text.trim().trim_matches('"').to_owned();
    let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let shown = if file.is_empty() {
        plain("phoenix-sound-own")
    } else {
        file.to_owned()
    };
    children.push(Node::Label {
        text: format!("{}: {shown}", control.label),
        reset,
    });
    if !crate::hooks::sounds::PLAYS_FILES {
        children.push(Node::Muted(plain("phoenix-sound-windows-only")));
        return;
    }
    let why = phoecord_plugins::custom_sounds::index_of(&control.key)
        .filter(|_| !path.is_empty())
        .and_then(crate::hooks::sounds::file_problem);
    children.extend(why.map(|why| Node::Alert(ui("phoenix-sound-bad", &[("why", &why)]))));
    let mut buttons = vec![button(
        plain("phoenix-sound-choose"),
        ButtonTone::Plain,
        Press::SoundPick(control.key.clone()),
    )];
    if !path.is_empty() {
        let key = control.key;
        buttons.push(button(
            plain("phoenix-sound-play"),
            ButtonTone::Plain,
            Press::SoundPlay { key, path },
        ));
    }
    children.push(Node::Buttons(buttons));
}

/// A switch for each of `accounts` in a list setting of account ids, one id per line in `text`.
/// Ids of accounts not signed in now stay in the list.
fn account_switches(
    children: &mut Vec<Node>,
    (plugin, key): (&str, &str),
    text: &str,
    accounts: &[(u64, String)],
    ui: Ui<'_>,
) {
    if accounts.is_empty() {
        children.push(Node::Muted(ui("phoenix-accounts-none", &[])));
    }
    let listed: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    for (id, name) in accounts {
        let id = id.to_string();
        let on = listed.contains(&id.as_str());
        let mut after: Vec<&str> = listed.iter().copied().filter(|l| *l != id).collect();
        if !on {
            after.push(&id);
        }
        children.push(Node::Switch {
            label: name.clone(),
            on,
            press: Press::Put {
                plugin: plugin.to_owned(),
                key: key.to_owned(),
                text: after.join("\n"),
            },
        });
    }
}

/// The theme by the time of day: its mode, and while it is on each half's theme and start.
fn schedule_card(state: &State, page: &themes_page::Page, ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(&format!("phoenix-themes-schedule-{key}"), &[]);
    let schedule = &page.schedule.schedule;
    let tone = |picked: bool| match picked {
        true => ButtonTone::Selected,
        false => ButtonTone::Plain,
    };
    let press = Press::Schedule;
    let modes = Mode::offered().iter().map(|mode| {
        let key = mode.name();
        let edit = theme_schedule::Edit::Mode(*mode);
        button(plain(key), tone(*mode == schedule.mode), press(edit))
    });
    let mut out = vec![
        Node::Heading(plain("title")),
        Node::Muted(plain("hint")),
        Node::Buttons(modes.collect()),
    ];
    if schedule.mode == Mode::Off {
        return card(out);
    }
    for (slot, key, from) in [
        (Slot::Day, "day", schedule.day_from),
        (Slot::Night, "night", schedule.night_from),
    ] {
        let id = schedule.theme(slot);
        let name = page.entries.iter().find(|e| e.id == id);
        let mut label = plain(key);
        if page.schedule.now == Some(slot) {
            label = format!("{label} · {}", plain("now"));
        }
        out.push(Node::Label {
            text: label,
            reset: None,
        });
        out.push(Node::Dropdown {
            label: name.map_or_else(|| id.to_string(), |e| e.name.clone()),
            open: state.schedule_menu == Some(slot),
            toggle: Press::ScheduleMenu(slot),
            options: page
                .entries
                .iter()
                .map(|e| {
                    let edit = theme_schedule::Edit::Theme(slot, e.id.clone());
                    button(e.name.clone(), tone(e.id == id), press(edit))
                })
                .collect(),
        });
        if schedule.mode == Mode::Time {
            let step = |label: &str, by| {
                let edit = theme_schedule::Edit::Move(slot, by);
                button(label.to_string(), ButtonTone::Plain, press(edit))
            };
            let from = theme_schedule::time_text(from);
            let text = ui(
                &format!("phoenix-themes-schedule-{key}-from"),
                &[("time", &from)],
            );
            out.push(Node::Text(text));
            out.push(Node::Buttons(vec![
                step("−", -theme_schedule::STEP),
                step("+", theme_schedule::STEP),
            ]));
        }
    }
    card(out)
}

/// The wallpapers on one page of the list.
pub const WALLPAPERS_PER_PAGE: usize = 8;

/// The list of Wallpaper Engine's video wallpapers as the Themes page shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wallpapers {
    /// `None` while they are looked for.
    pub found: Option<crate::backdrop::wallpapers::Found>,
    /// From 0.
    pub page: usize,
}

/// The wallpapers: each with its preview and title, a click on a card takes it.
fn wallpapers_list(list: &Wallpapers, chosen: Option<&std::path::Path>, ui: Ui<'_>) -> Vec<Node> {
    use crate::backdrop::settings::Edit;
    let text = |key: &str, args: &[(&str, &str)]| {
        ui(&format!("phoenix-themes-backdrop-wallpapers-{key}"), args)
    };
    let Some(found) = &list.found else {
        return vec![Node::Muted(text("looking", &[]))];
    };
    if !found.steam {
        return vec![Node::Muted(text("nosteam", &[]))];
    }
    let mut out = vec![Node::Muted(text("only", &[]))];
    if found.items.is_empty() {
        out.push(Node::Muted(text("none", &[])));
        return out;
    }
    let pages = found.items.len().div_ceil(WALLPAPERS_PER_PAGE);
    let page = list.page.min(pages - 1);
    let cards = found
        .items
        .iter()
        .skip(page * WALLPAPERS_PER_PAGE)
        .take(WALLPAPERS_PER_PAGE)
        .map(|item| {
            let taken = chosen == Some(item.video.as_path());
            let mut children = Vec::new();
            if let Some(url) = &item.preview_url {
                children.push(Node::Picture {
                    url: url.clone(),
                    width: 160,
                    height: 90,
                });
            }
            children.push(Node::Text(item.title.clone()));
            Node::Card {
                tone: if taken {
                    CardTone::Active
                } else {
                    CardTone::Plain
                },
                press: (!taken).then(|| Press::Backdrop(Edit::Video(item.video.clone()))),
                children,
            }
        });
    out.extend(pairs(cards.collect()));
    if pages > 1 {
        let (number, all) = ((page + 1).to_string(), pages.to_string());
        out.push(Node::Muted(text(
            "page",
            &[("page", &number), ("pages", &all)],
        )));
        let step = |label: &str, to: usize| {
            button(
                label.to_string(),
                ButtonTone::Plain,
                Press::WallpapersPage(to),
            )
        };
        let back = (page > 0).then(|| step("\u{2039}", page - 1));
        let on = (page + 1 < pages).then(|| step("\u{203a}", page + 1));
        out.push(Node::Buttons(back.into_iter().chain(on).collect()));
    }
    out
}

/// What moves behind the client: the choice, and while something may, how fast, how much of it
/// shows and when it stops.
fn backdrop_card(
    view: &crate::backdrop::settings::View,
    wallpapers: Option<&Wallpapers>,
    ui: Ui<'_>,
) -> Node {
    use crate::backdrop::Status;
    use crate::backdrop::settings::{Choice, Edit, FPS_STEP, PANELS_STEP};
    let text =
        |key: &str, args: &[(&str, &str)]| ui(&format!("phoenix-themes-backdrop-{key}"), args);
    let settings = &view.settings;
    let choices = Choice::all().map(|choice| {
        let tone = if choice == settings.choice {
            ButtonTone::Selected
        } else {
            ButtonTone::Plain
        };
        button(
            text(choice.name(), &[]),
            tone,
            Press::Backdrop(Edit::Choice(choice)),
        )
    });
    let mut out = vec![
        Node::Heading(text("title", &[])),
        Node::Muted(text("hint", &[])),
        Node::Buttons(choices.collect()),
        Node::Muted(text("video-hint", &[])),
    ];
    let video = settings.choice == Choice::Video;
    let tone = |on: bool| match on {
        true => ButtonTone::Selected,
        false => ButtonTone::Plain,
    };
    out.push(Node::Buttons(vec![
        button(text("video", &[]), tone(video), Press::BackdropPick),
        button(
            text("wallpapers", &[]),
            tone(wallpapers.is_some()),
            Press::Wallpapers,
        ),
    ]));
    if let Some(file) = settings.video.as_deref().filter(|_| video) {
        let name = file.file_name().unwrap_or(file.as_os_str());
        out.push(Node::Text(text(
            "video-now",
            &[("name", &name.to_string_lossy())],
        )));
    }
    if let Some(list) = wallpapers {
        out.extend(wallpapers_list(list, settings.video.as_deref(), ui));
    }
    if settings.choice == Choice::Off {
        return card(out);
    }
    if view.status == Status::Failed {
        out.push(Node::Alert(text("failed", &[])));
    }
    let steps = |edit: fn(i32) -> Edit, by: i32| {
        let step = |label: &str, by| {
            button(
                label.to_string(),
                ButtonTone::Plain,
                Press::Backdrop(edit(by)),
            )
        };
        Node::Buttons(vec![step("−", -by), step("+", by)])
    };
    out.push(Node::Text(text(
        "fps",
        &[("fps", &settings.fps.to_string())],
    )));
    out.push(steps(Edit::Fps, FPS_STEP));
    if matches!(settings.choice, Choice::Effect(_) | Choice::Video) {
        let percent = settings.panels.to_string();
        out.push(Node::Text(text("panels", &[("percent", &percent)])));
        out.push(steps(Edit::Panels, PANELS_STEP));
    }
    out.push(Node::Switch {
        label: text("pause", &[]),
        on: settings.pause_unfocused,
        press: Press::Backdrop(Edit::PauseUnfocused(!settings.pause_unfocused)),
    });
    out.push(Node::Muted(text("stops", &[])));
    card(out)
}

/// Where a theme is installed from a link.
fn theme_link_card(state: &State, ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(&format!("phoenix-themes-link-{key}"), &[]);
    let value = state.theme_link.clone();
    card(vec![
        Node::Heading(plain("title")),
        Node::Muted(plain("hint")),
        Node::Field {
            id: FieldId::ThemeLink,
            shown: match value.is_empty() {
                true => plain("empty"),
                false => value.clone(),
            },
            value,
        },
        Node::Buttons(vec![button(
            plain("look"),
            ButtonTone::Primary,
            Press::ThemeLook,
        )]),
        Node::NoInput(ui("phoenix-section-read-only", &[])),
    ])
}

/// The user's own CSS: its switch, its text and what of it is left out.
fn quick_css_card(quick: &themes_page::Quick, ui: Ui<'_>) -> Node {
    /// How many mistakes are listed.
    const LISTED: usize = 8;
    let plain = |key: &str| ui(&format!("phoenix-quick-css-{key}"), &[]);
    let mut out = vec![
        Node::Heading(plain("title")),
        Node::Muted(plain("hint")),
        Node::Switch {
            label: plain("on"),
            on: quick.on,
            press: Press::QuickCss,
        },
    ];
    out.push(match &quick.css {
        Some(css) => Node::Field {
            id: FieldId::QuickCss,
            value: css.clone(),
            shown: match css.is_empty() {
                true => plain("empty"),
                false => css.clone(),
            },
        },
        None => Node::Muted(plain("long")),
    });
    let more = quick.problems.len().saturating_sub(LISTED);
    out.extend(quick.problems.iter().take(LISTED).map(|p| {
        Node::Alert(match p.line {
            0 => ui("phoenix-quick-css-whole", &[("why", &p.why)]),
            line => {
                let line = line.to_string();
                let args = [("line", line.as_str()), ("why", p.why.as_str())];
                ui("phoenix-quick-css-line", &args)
            }
        })
    }));
    if more > 0 {
        let count = more.to_string();
        out.push(Node::Muted(ui(
            "phoenix-section-more",
            &[("count", &count)],
        )));
    }
    out.push(Node::Buttons(vec![
        button(plain("open"), ButtonTone::Plain, Press::QuickCssOpen),
        button(
            plain("help"),
            ButtonTone::Plain,
            Press::Link(format!(
                "{}/blob/main/docs/element-rules.md",
                phoecord_page::SOURCE_URL.trim_end_matches('/')
            )),
        ),
    ]));
    out.push(Node::NoInput(ui("phoenix-section-read-only", &[])));
    card(out)
}

/// The icon packs: where one is installed from, then each with its switch.
fn icon_packs(state: &State, icons: &themes_page::IconPacks, ui: Ui<'_>) -> Vec<Node> {
    let plain = |key: &str| ui(&format!("phoenix-icon-packs-{key}"), &[]);
    let value = state.icon_link.clone();
    let mut top = vec![Node::Heading(plain("title")), Node::Muted(plain("hint"))];
    if let Some(why) = &icons.off {
        top.push(Node::Alert(ui("phoenix-icon-packs-off", &[("why", why)])));
    }
    top.extend([
        Node::Field {
            id: FieldId::IconPackLink,
            shown: match value.is_empty() {
                true => plain("empty"),
                false => value.clone(),
            },
            value,
        },
        Node::Buttons(vec![
            button(
                plain("install"),
                ButtonTone::Primary,
                Press::IconPackInstall,
            ),
            button(plain("file"), ButtonTone::Plain, Press::IconPackFile),
        ]),
        Node::NoInput(ui("phoenix-section-read-only", &[])),
    ]);
    let cards = icons.packs.iter().map(|pack| {
        let count = pack.icons.to_string();
        let mut children = vec![
            Node::Heading(pack.name.clone()),
            Node::Muted(ui("phoenix-icon-packs-about", &[("count", &count)])),
        ];
        if !pack.author.is_empty() {
            let args = [("author", pack.author.as_str())];
            children.push(Node::Muted(ui("phoenix-icon-packs-author", &args)));
        }
        children.push(Node::Switch {
            label: plain("use"),
            on: icons.active.as_ref() == Some(&pack.id),
            press: Press::IconPack(pack.id.clone()),
        });
        children.push(Node::Buttons(vec![button(
            plain("remove"),
            ButtonTone::Danger,
            Press::IconPackRemove(pack.id.clone()),
        )]));
        card(children)
    });
    let mut out = vec![card(top)];
    out.extend(pairs(cards.collect()));
    out
}

/// The themes that came from a link: each with its update button and the switch that lets it
/// update by itself.
fn linked_themes(linked: &[themes_page::Linked], ui: Ui<'_>) -> Vec<Node> {
    if linked.is_empty() {
        return Vec::new();
    }
    let mut out = vec![Node::Heading(ui("phoenix-themes-linked-title", &[]))];
    let cards = linked.iter().map(|theme| {
        card(vec![
            Node::Heading(theme.name.clone()),
            Node::Muted(ui("phoenix-themes-linked-from", &[("host", &theme.host)])),
            Node::Switch {
                label: ui("phoenix-themes-linked-auto", &[]),
                on: theme.auto,
                press: Press::ThemeAuto(theme.id.clone()),
            },
            Node::Buttons(vec![button(
                ui("phoenix-themes-linked-check", &[]),
                ButtonTone::Plain,
                Press::ThemeUpdate(theme.id.clone()),
            )]),
        ])
    });
    out.extend(pairs(cards.collect()));
    out
}

/// The Themes page, from its model, after Vencord's: the actions as tiles, then the themes as
/// cards two to a row; a click on one applies it.
pub fn themes(state: &State, page: themes_page::Page, ui: Ui<'_>) -> Vec<Node> {
    let schedule = schedule_card(state, &page, ui);
    let mut out = top(state, page.title, page.subtitle, ui);
    out.push(Node::Heading(ui("phoenix-section-local-themes", &[])));
    let actions = page
        .actions
        .into_iter()
        .map(|(action, label)| button(label, ButtonTone::Plain, Press::ThemeAction(action)));
    out.push(card(vec![Node::Tiles(actions.collect())]));
    out.push(theme_link_card(state, ui));
    out.push(schedule);
    out.extend(
        page.backdrop
            .as_ref()
            .map(|view| backdrop_card(view, state.wallpapers.as_ref(), ui)),
    );
    out.extend(page.empty.map(Node::Muted));
    out.extend(page.conflict.map(Node::Alert));
    let cards = page.entries.into_iter().map(|entry| {
        let mut children = vec![Node::Heading(entry.name)];
        if entry.active {
            children.push(Node::Text(page.active_label.clone()));
        }
        if !entry.preview.is_empty() {
            children.push(Node::Swatches(
                entry.preview.into_iter().map(|(_, c)| c).collect(),
            ));
        }
        Node::Card {
            tone: if entry.active {
                CardTone::Active
            } else {
                CardTone::Plain
            },
            press: (!entry.active).then_some(Press::Theme(entry.id)),
            children,
        }
    });
    out.extend(pairs(cards.collect()));
    out.extend(linked_themes(&page.linked, ui));
    out.push(quick_css_card(&page.quick, ui));
    out.extend(icon_packs(state, &page.icons, ui));
    out.push(Node::Muted(page.note));
    if let Some(Pending::ThemeInstall(preview)) = &state.pending {
        out.push(confirm_modal(
            ui("phoenix-themes-link-ask", &[("name", &preview.name)]),
            preview.lines(ui),
            ui("phoenix-themes-link-yes", &[]),
            ui("phoenix-themes-link-no", &[]),
            ButtonTone::Primary,
        ));
    }
    out
}

/// `lines`, at most [`REPORT_LINES`] of them.
fn report(lines: Vec<String>, ui: Ui<'_>) -> Vec<String> {
    let more = lines.len().saturating_sub(REPORT_LINES);
    let mut out: Vec<String> = lines.into_iter().take(REPORT_LINES).collect();
    if more > 0 {
        out.push(ui("phoenix-section-more", &[("count", &more.to_string())]));
    }
    out
}

/// The Backup & Restore page, after Vencord's: the warning card, what a backup holds, then
/// import and export.
pub fn backup(state: &State, ui: Ui<'_>) -> Vec<Node> {
    let plain = |key: &str| ui(key, &[]);
    let page = backup::page(&plain);
    let mut out = top(state, page.title, page.subtitle, ui);
    out.push(toned(
        CardTone::Warning,
        vec![
            Node::Heading(plain("phoenix-section-warning")),
            Node::Text(page.warning),
        ],
    ));
    out.push(Node::Heading(plain("phoenix-backup-contents")));
    for key in [
        "phoenix-backup-contents-plugins",
        "phoenix-backup-contents-theme",
        "phoenix-backup-contents-own",
    ] {
        out.push(Node::Text(format!("— {}", plain(key))));
    }
    out.push(Node::Muted(plain("phoenix-backup-contents-never")));
    out.push(Node::Buttons(vec![
        button(page.import_label, ButtonTone::Primary, Press::Import),
        button(page.export_label, ButtonTone::Primary, Press::Export),
    ]));
    if let Some(Pending::Restore(plan)) = &state.pending {
        let confirm = plan.confirm(ui);
        let mut lines = report(confirm.changes, ui);
        lines.extend(report(confirm.skipped, ui));
        lines.extend(confirm.restart_note);
        lines.push(confirm.warning);
        out.push(confirm_modal(
            confirm.title,
            lines,
            confirm.yes,
            confirm.no,
            ButtonTone::Danger,
        ));
    }
    out
}

/// Every [`Press`] of `nodes`, in drawing order; a modal's close comes before its children.
pub fn presses(nodes: &[Node]) -> Vec<&Press> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Switch { press, .. } => out.push(press),
            Node::ResetSwitch { press, reset, .. } => out.extend([reset, press]),
            Node::Label { reset, .. } => out.extend(reset.as_ref()),
            Node::Buttons(buttons) | Node::Tiles(buttons) => {
                out.extend(buttons.iter().map(|b| &b.press))
            }
            Node::Card {
                press, children, ..
            } => {
                out.extend(press);
                out.extend(presses(children));
            }
            Node::Columns(children) => out.extend(presses(children)),
            Node::List(rows) => {
                for row in rows {
                    out.extend(&row.press);
                    out.extend(row.buttons.iter().map(|b| &b.press));
                    out.extend(&row.delete);
                }
            }
            Node::Plugin(tile) => {
                out.extend([&tile.enable, &tile.star, &tile.open]);
                out.extend(tile.remove.iter().map(|b| &b.press));
            }
            Node::Listed { open, .. } => out.push(open),
            Node::Dropdown {
                toggle,
                options,
                open,
                ..
            } => {
                out.push(toggle);
                if *open {
                    out.extend(options.iter().map(|b| &b.press));
                }
            }
            Node::Modal(modal) => {
                out.push(&modal.close);
                out.extend(modal.links.iter().map(|b| &b.press));
                out.extend(presses(&modal.children));
            }
            Node::Banner { buttons, .. } => out.extend(buttons.iter().map(|b| &b.press)),
            Node::Restart { button, .. } => out.push(&button.press),
            _ => {}
        }
    }
    out
}

/// Whether `node` is, or holds, a dropdown; with `open`, one whose list is open.
pub fn has_dropdown(node: &Node, open: bool) -> bool {
    match node {
        Node::Dropdown { open: is, .. } => *is || !open,
        Node::Columns(children) | Node::Card { children, .. } => {
            children.iter().any(|n| has_dropdown(n, open))
        }
        _ => false,
    }
}

/// The page's modal, if its last node is one, and the nodes under it.
pub fn split_modal(nodes: &[Node]) -> (&[Node], Option<&Modal>) {
    match nodes.split_last() {
        Some((Node::Modal(modal), rest)) => (rest, Some(modal)),
        _ => (nodes, None),
    }
}

#[cfg(test)]
mod tests;

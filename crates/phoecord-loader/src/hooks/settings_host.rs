//! What stands behind PhoeCord's settings page on the running Phoenix (task 2.3.3): where its
//! rows come from, what a click does, and installing a package.
//!
//! * **In-process launch:** the loader's own engine ([`engine_page`], [`engine_commit`],
//!   [`packages::engine_install`]).
//! * **Proxy transport:** the plugins come over the loader IPC (`plugins.get`, asked on a thread
//!   of its own, never the client's), a click is written to `config.toml` ([`file_commit`]) and an
//!   install only commits to the store; the proxy picks both up live.
//! * **PhoeCord's pages (2.3.24):** [`Host::section`] lays out the page the sidebar opened
//!   ([`crate::ui::section`], rebuilt at most once in [`FRESH`]); [`Host::section_press`] runs
//!   what a click on it asks for. [`Host::items`] and [`Host::click`] are the switches of the
//!   account panel and the toolbox.
//! * **Windows' dialogs** (a package, a theme, a backup; [`crate::ui::file_dialog`]) and the
//!   slow work after them run on a thread of PhoeCord's, one at a time, never the client's UI
//!   thread. **Install** asks with everything the package wants ([`packages::confirm`]) before
//!   committing. `comdlg32` and `user32` are loaded only then: the loader sideloads as a system
//!   DLL and must not add imports.
//!
//! * **The catalog (4.5.10):** its lists are read on a thread when the user opens its page, and once
//!   when a package installed from one exists. An install or "Update all" runs on the same single
//!   thread as the dialogs above, so a second click does nothing while one is running.
//!
//! The pages are rebuilt after every click and every thread. **Not run on Phoenix** (2.5.1).
//!
//! [`engine_page`]: crate::ui::settings::engine_page
//! [`engine_commit`]: crate::ui::settings::engine_commit
//! [`file_commit`]: crate::ui::settings::file_commit

use super::settings_sidebar::PhoeCordPage;
use crate::hooks::guard::LogFn;
use crate::hooks::section_draw::{Presses, SWITCH_KEYS};
use crate::hooks::settings_sidebar::Labels;
use crate::ipc::{Msg, PluginInfo};
use crate::log::Logger;
use crate::theme::{fetch, icon_packs, link, looks};
use crate::ui::chat_buttons;
use crate::ui::plugin_marks::{self, Marks};
use crate::ui::plugin_pages;
use crate::ui::section::catalog::{self, Job, Load};
use crate::ui::section::{self, Effect, FieldId, Node, Pending, SectionPage, State};
use crate::ui::settings::{self, EditError, Page};
use crate::ui::settings_view::{self, Action, Actions, Item};
use crate::ui::system::Desktop;
use crate::ui::{backup, file_dialog, packages, phoecord_page, plugins_page, themes, themes_page};
use phoecord_catalog::catalog::stage_entry;
use phoecord_catalog::sources::{self, Applied, SourceError};
use phoecord_core::Manifest;
use phoecord_core::MenuKind;
use phoecord_i18n::Localizer;
use phoecord_transport::Engine;
use phoecord_transport::config::{Config, Paths};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a built page is drawn before it is built again.
pub const FRESH: Duration = Duration::from_secs(1);
/// How often the proxy is asked for its plugins while the page is open.
const ASK: Duration = Duration::from_secs(5);

/// Who runs the plugins.
pub enum Plugins {
    Engine(Arc<Engine>),
    /// The proxy, by the name of its loader pipe.
    Proxy(String),
}

/// The switches as last built.
struct Items {
    at: Instant,
    /// The [`Cache::items_version`] they were built for.
    version: u64,
    items: Arc<Vec<Item>>,
}

#[derive(Default)]
struct Cache {
    items: Option<Items>,
    /// Counts what makes [`Cache::items`] out of date before its time.
    items_version: u64,
    labels: Option<(Instant, Labels)>,
    /// The config as the draws last read it ([`Host::drawn_config`]).
    config: Option<(Instant, Arc<Config>)>,
    /// The page of PhoeCord's section last laid out.
    section: Option<(Instant, SectionPage, Arc<Vec<Node>>)>,
    /// The proxy's last answer.
    infos: Option<Arc<Vec<PluginInfo>>>,
    asked: Option<Instant>,
    /// When the packages' settings pages were last asked for.
    pages_asked: Option<Instant>,
}

/// The settings page's host. One for the process.
pub struct Host {
    plugins: Plugins,
    paths: Paths,
    log: LogFn,
    cache: Mutex<Cache>,
    actions: Mutex<Actions>,
    /// The plugins' favourites and what was seen, read from their file once; the second part
    /// is what this run found new.
    marks: Mutex<Option<(Marks, BTreeSet<String>)>>,
    /// What PhoeCord's pages remember between draws.
    state: Mutex<State>,
    presses: Mutex<Presses>,
    /// A thread with a dialog or slow work is running.
    busy: AtomicBool,
    /// A thread is building [`Cache::items`].
    building: AtomicBool,
    /// Threads whose answer the page waits for: the proxy's plugin list and background work.
    working: AtomicUsize,
    /// Whether the title bar's toolbox is open (2.3.23).
    toolbox: AtomicBool,
    /// Whether it was looked for packages from a list, to offer their updates.
    catalog_checked: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    pub fn new(plugins: Plugins, paths: Paths, log: LogFn) -> Arc<Host> {
        Arc::new(Host {
            plugins,
            paths,
            log,
            cache: Mutex::default(),
            actions: Mutex::default(),
            marks: Mutex::default(),
            state: Mutex::default(),
            presses: Mutex::default(),
            busy: AtomicBool::new(false),
            building: AtomicBool::new(false),
            working: AtomicUsize::new(0),
            toolbox: AtomicBool::new(false),
            catalog_checked: AtomicBool::new(false),
        })
    }

    /// The numbers the switches report.
    pub fn actions(&self) -> MutexGuard<'_, Actions> {
        lock(&self.actions)
    }

    /// Where the picker looks for themes (`*.toml`).
    fn themes_dir(&self) -> PathBuf {
        themes_page::folder(&self.paths)
    }

    /// The file the theme hook loads and `watch_theme` polls: `theme.toml` next to `config.toml`,
    /// through the same helper, so the picker and the hook cannot drift apart.
    fn theme_file(&self) -> PathBuf {
        themes_page::active_file(&self.paths)
    }

    /// The config as the plugins have it now.
    fn config(&self) -> Config {
        match &self.plugins {
            Plugins::Engine(engine) => (*engine.cfg()).clone(),
            Plugins::Proxy(_) => Config::load(&self.paths.config).unwrap_or_default(),
        }
    }

    /// [`Host::config`] for what the client asks at every frame: read again after [`FRESH`] or
    /// an edit, since on the proxy transport each read parses the file.
    fn drawn_config(&self) -> Arc<Config> {
        if let Some((at, config)) = &lock(&self.cache).config
            && at.elapsed() < FRESH
        {
            return config.clone();
        }
        let config = Arc::new(self.config());
        lock(&self.cache).config = Some((Instant::now(), config.clone()));
        config
    }

    /// [`Host::config`] for a backup: a file that does not read is an error, not the defaults.
    fn config_as_saved(&self) -> Result<Config, backup::BackupError> {
        match &self.plugins {
            Plugins::Engine(_) => Ok(self.config()),
            // Nothing was ever saved: the defaults are what the user has.
            Plugins::Proxy(_) if !self.paths.config.exists() => Ok(Config::default()),
            Plugins::Proxy(_) => Config::load(&self.paths.config)
                .map_err(|e| backup::BackupError::Config(format!("{e:#}"))),
        }
    }

    fn strings(&self) -> Localizer {
        Localizer::new(&settings::language(&self.config()))
    }

    /// The names of PhoeCord's section in the settings sidebar (2.3.24), in the language set
    /// now; `None` when a string cannot be kept. They are asked for on every draw, so they are
    /// built as seldom as the page.
    pub fn sidebar_labels(&self) -> Option<Labels> {
        if let Some((at, labels)) = lock(&self.cache).labels
            && at.elapsed() < FRESH
        {
            return Some(labels);
        }
        let tr = self.strings();
        let labels = Labels::new(&|key| tr.t(key))?;
        lock(&self.cache).labels = Some((Instant::now(), labels));
        Some(labels)
    }

    /// What the account panel's and the toolbox's switches are taken from, as last built; empty
    /// before the first time. Asked for in the client's draws, and building them reads the config
    /// and every theme from disk: that is done on a thread, and the next draw has the result.
    pub fn items(self: &Arc<Host>) -> Arc<Vec<Item>> {
        self.ask_the_proxy();
        let (items, due) = {
            let cache = lock(&self.cache);
            match &cache.items {
                Some(built) => (
                    built.items.clone(),
                    built.version != cache.items_version || built.at.elapsed() >= FRESH,
                ),
                None => (Arc::default(), true),
            }
        };
        if due && !self.building.swap(true, Ordering::AcqRel) {
            /// Also when the build panics.
            struct Done(Arc<Host>);
            impl Drop for Done {
                fn drop(&mut self) {
                    self.0.building.store(false, Ordering::Release);
                }
            }
            let done = Done(self.clone());
            // Without a thread the closure, and `done` in it, is dropped: tried at the next draw.
            let _ = std::thread::Builder::new()
                .name("phoecord-switches".into())
                .spawn(move || done.0.build_items());
        }
        items
    }

    /// Builds [`Cache::items`], again when something changed meanwhile. Reads files.
    fn build_items(&self) {
        loop {
            let (version, infos) = {
                let cache = lock(&self.cache);
                (cache.items_version, cache.infos.clone())
            };
            let items = Arc::new(self.read_items(infos));
            let mut cache = lock(&self.cache);
            if cache.items_version == version {
                // The draw that asked has gone by with the old list (none, the first time).
                if cache
                    .items
                    .as_ref()
                    .is_none_or(|built| built.items != items)
                {
                    crate::hooks::element_rules::refresh::want_frame();
                }
                cache.items = Some(Items {
                    at: Instant::now(),
                    version,
                    items,
                });
                return;
            }
        }
    }

    /// `plugin`'s switch among the built items shows `on` from the next draw, before they are
    /// built again.
    fn show_enabled(&self, plugin: &str, on: bool) {
        let mut cache = lock(&self.cache);
        cache.items_version += 1;
        let Some(built) = &mut cache.items else {
            return;
        };
        for item in Arc::make_mut(&mut built.items) {
            if let Item::Switch {
                on: shown,
                action: Action::Enable { plugin: p },
                ..
            } = item
                && p == plugin
            {
                *shown = on;
            }
        }
    }

    fn read_items(&self, infos: Option<Arc<Vec<PluginInfo>>>) -> Vec<Item> {
        let config = self.config();
        let lang = settings::language(&config);
        let page = match &self.plugins {
            Plugins::Engine(engine) => {
                settings::engine_page(engine, &self.paths.data.join("plugins"), "")
            }
            Plugins::Proxy(_) => {
                let answered = infos.is_some();
                let mut page: Page =
                    settings::ipc_page(infos.as_deref().map_or(&[], |i| i), &config, &lang, "");
                if !answered {
                    // Nothing to say yet: "no plugin matches" would be wrong.
                    page.empty = None;
                }
                page
            }
        };
        let tr = Localizer::new(&lang);
        let mut themes = themes::page(&self.themes_dir(), &self.theme_file());
        crate::ui::theme_schedule::View::read(&self.paths.config, &self.themes_dir())
            .mark(&mut themes.entries);
        settings_view::items(&page, &themes, &|key| tr.t(key))
    }

    /// On the proxy transport, asks for the plugins on a thread of its own when due.
    fn ask_the_proxy(self: &Arc<Host>) {
        let Plugins::Proxy(pipe) = &self.plugins else {
            return;
        };
        {
            let mut cache = lock(&self.cache);
            if cache.asked.is_some_and(|at| at.elapsed() < ASK) {
                return;
            }
            cache.asked = Some(Instant::now());
        }
        let (host, pipe) = (self.clone(), pipe.clone());
        self.working.fetch_add(1, Ordering::AcqRel);
        std::thread::spawn(move || {
            let last = |m: &Msg| !matches!(m, Msg::PluginsList { more: true, .. });
            match crate::pipe::request_until(&pipe, &Msg::PluginsGet { id: 1 }, last) {
                Ok(lines) => {
                    let infos = lines
                        .into_iter()
                        .filter_map(|m| match m {
                            Msg::PluginsList { plugins, .. } => Some(plugins),
                            _ => None,
                        })
                        .flatten()
                        .collect();
                    let mut cache = lock(&host.cache);
                    cache.infos = Some(Arc::new(infos));
                    cache.items_version += 1;
                    cache.section = None;
                }
                Err(e) => (host.log)(&format!(
                    "settings page: no plugin list from the proxy ({e})"
                )),
            }
            host.working.fetch_sub(1, Ordering::AcqRel);
        });
    }

    /// Whether the page drawn last may be out of date: an answer is still to come, or one came
    /// since. The client does not render the view again by itself, so the draw asks for the next
    /// frame while this holds.
    pub fn stale(&self) -> bool {
        // In this order: a thread drops the page before it counts itself out.
        self.working.load(Ordering::Acquire) != 0
            || plugin_pages::loading()
            || lock(&self.cache).section.is_none()
    }

    /// The next [`Host::items`] and [`Host::section`] build their pages again, and the proxy is
    /// asked again.
    fn forget(&self) {
        let mut cache = lock(&self.cache);
        cache.items_version += 1;
        cache.section = None;
        cache.asked = None;
    }

    /// The keys PhoeCord's pages report their clicks with.
    pub fn presses(&self) -> MutexGuard<'_, Presses> {
        lock(&self.presses)
    }

    /// The page `which` of PhoeCord's section as it is now.
    pub fn section(self: &Arc<Host>, which: SectionPage) -> Arc<Vec<Node>> {
        self.ask_the_proxy();
        if which == SectionPage::Plugins {
            self.check_for_updates();
            self.open_catalog();
        }
        // A plugin's window arrives from its own thread: its page is never taken from the cache.
        let window = matches!(
            which,
            SectionPage::Experiments
                | SectionPage::Sessions
                | SectionPage::Implicit
                | SectionPage::Quests
                | SectionPage::FontLoader
                | SectionPage::Banner
                | SectionPage::Package(_)
        );
        if !window
            && let Some((at, page, nodes)) = &lock(&self.cache).section
            && *page == which
            && at.elapsed() < FRESH
        {
            return nodes.clone();
        }
        let infos = lock(&self.cache).infos.clone();
        let nodes = Arc::new(self.lay_out(which));
        let mut cache = lock(&self.cache);
        // A list that arrived meanwhile is not in these nodes: they are not kept.
        if cache.infos.as_ref().map(Arc::as_ptr) == infos.as_ref().map(Arc::as_ptr) {
            cache.section = Some((Instant::now(), which, nodes.clone()));
        }
        drop(cache);
        nodes
    }

    /// The marks, with the visit counted the first time the plugins are known.
    fn marks(&self) -> (Marks, BTreeSet<String>) {
        let mut marks = lock(&self.marks);
        if let Some(marks) = marks.as_ref() {
            return marks.clone();
        }
        let ids: Vec<String> =
            self.with_source(|src| src.manifests.iter().map(|m| m.id.clone()).collect());
        let path = plugin_marks::path(&self.paths.data);
        let (mut read, unread) = match Marks::load(&path) {
            Ok(marks) => (marks, None),
            Err(e) => (Marks::default(), Some(e)),
        };
        if ids.is_empty() {
            // The proxy has not answered: counted when it has.
            return (read, BTreeSet::new());
        }
        let mut new = read.visit(ids.iter().map(String::as_str));
        // What came with a recent release stays new, whatever the visits have seen.
        new.extend(plugin_marks::shipped_recently(
            ids.iter().map(String::as_str),
            env!("CARGO_PKG_VERSION"),
        ));
        // Over a file that could not be read nothing is written: it has the favourites.
        if let Err(e) = unread.map_or_else(|| read.save(&path), Err) {
            (self.log)(&format!(
                "settings page: {} not written ({e})",
                path.display()
            ));
        }
        marks.insert((read, new)).clone()
    }

    fn lay_out(&self, which: SectionPage) -> Vec<Node> {
        let marks = (which == SectionPage::Plugins).then(|| self.marks());
        let config = self.config();
        let lang = settings::language(&config);
        let tr = Localizer::new(&lang);
        let ui = packages::localized(&tr);
        let infos = lock(&self.cache).infos.clone();
        let local = (which == SectionPage::Plugins).then(|| self.catalog_local());
        let mut state = lock(&self.state);
        if let Some(local) = &local {
            state.sources.have.clone_from(&local.sources);
        }
        state.enter(which);
        state.safe = crate::ui::safe_mode::notice(&tr);
        if let Some((marks, new)) = marks {
            state.view.favorites = marks.favorites;
            state.view.new = new;
            state.buttons = chat_buttons::offered()
                .into_iter()
                .map(|b| {
                    let shown = !marks.hidden_buttons.contains(&b.id);
                    (b, shown)
                })
                .collect();
        }
        match which {
            SectionPage::PhoeCord => section::phoecord(&state, &config, &ui),
            SectionPage::Plugins => {
                let local = local.unwrap_or_default();
                let page = |src: &settings::Source<'_>, loaded| {
                    section::plugins(&state, src, loaded, &local, &ui)
                };
                match &self.plugins {
                    Plugins::Engine(engine) => settings::with_engine_source(
                        engine,
                        &self.paths.data.join("plugins"),
                        |src| page(src, true),
                    ),
                    Plugins::Proxy(_) => settings::with_ipc_source(
                        infos.as_deref().map_or(&[], |i| i),
                        &config,
                        &lang,
                        |src| page(src, infos.is_some()),
                    ),
                }
            }
            SectionPage::Themes => {
                let model = themes_page::page(
                    &self.paths,
                    &|key| tr.t(key),
                    crate::ui::theme_hint::conflict(),
                );
                section::themes(&state, model, &ui)
            }
            SectionPage::Backup => section::backup(&state, &ui),
            SectionPage::Experiments => window_page(&state, PhoeCordPage::Experiments, &ui),
            SectionPage::Sessions => window_page(&state, PhoeCordPage::Sessions, &ui),
            SectionPage::Implicit => window_page(&state, PhoeCordPage::Implicit, &ui),
            SectionPage::Quests => window_page(&state, PhoeCordPage::Quests, &ui),
            SectionPage::FontLoader => window_page(&state, PhoeCordPage::FontLoader, &ui),
            SectionPage::Banner => window_page(&state, PhoeCordPage::Banner, &ui),
            SectionPage::Package(n) => {
                match PhoeCordPage::ALL.get(PhoeCordPage::Package1 as usize + usize::from(n)) {
                    Some(&page) => window_page(&state, page, &ui),
                    None => Vec::new(),
                }
            }
        }
    }

    /// The pages the sidebar lists: PhoeCord's own, and a plugin's while it is on.
    pub fn sidebar_pages(self: &Arc<Host>) -> Vec<PhoeCordPage> {
        self.ask_for_package_pages();
        let config = self.drawn_config();
        PhoeCordPage::ALL
            .into_iter()
            .filter(|page| match page.slot() {
                Some(n) => {
                    plugin_pages::slot(n).is_some_and(|p| p.listed && config.is_enabled(p.plugin))
                }
                None => page.plugin().is_none_or(|id| config.is_enabled(id)),
            })
            .collect()
    }

    /// Learns which packages have a settings page, off the client's thread and as seldom as the
    /// plugin list is asked for. The next draw of the sidebar has the answer.
    fn ask_for_package_pages(self: &Arc<Host>) {
        {
            let mut cache = lock(&self.cache);
            if cache.pages_asked.is_some_and(|at| at.elapsed() < ASK) {
                return;
            }
            cache.pages_asked = Some(Instant::now());
        }
        let host = self.clone();
        let _ = std::thread::Builder::new()
            .name("phoecord-package-pages".into())
            .spawn(move || {
                let page = MenuKind::SettingsPage.name();
                let pages: Vec<(String, String, String)> = match &host.plugins {
                    Plugins::Engine(engine) => engine
                        .menu_items()
                        .into_iter()
                        .filter(|i| i.package && i.menu == page)
                        .map(|i| (i.plugin, i.entry, i.label))
                        .collect(),
                    Plugins::Proxy(pipe) => {
                        match crate::pipe::request(pipe, &Msg::MenuGet { id: 1 }) {
                            Ok(Msg::MenuItems { items, .. }) => items
                                .into_iter()
                                .filter(|i| i.package && i.menu == page)
                                .map(|i| (i.plugin, i.entry, i.label))
                                .collect(),
                            // No answer: what is listed stays.
                            _ => return,
                        }
                    }
                };
                if plugin_pages::set_packages(&pages) {
                    lock(&host.cache).labels = None;
                    crate::hooks::element_rules::refresh::want_frame();
                }
            });
    }

    /// The element of a page with the key `key` was clicked; a switch now shows `on`. Called on
    /// the client's UI thread.
    pub fn section_press(self: &Arc<Host>, key: usize, on: bool) {
        let Some(press) = self.presses().clicked(key) else {
            return;
        };
        let effect = lock(&self.state).press(&press, on);
        if let Some(effect) = effect {
            self.run(effect);
        }
        lock(&self.cache).section = None;
        lock(&self.cache).items_version += 1;
    }

    /// [`State::opening`], for the page's fields.
    pub fn opening(&self) -> u64 {
        lock(&self.state).opening()
    }

    /// Whether a modal is open on the page: a plugin's or a confirm step.
    pub fn modal_open(&self) -> bool {
        lock(&self.state).modal_open()
    }

    /// Whether Escape has something of the page to close: a modal or a dropdown's list.
    pub fn escapable(&self) -> bool {
        let state = lock(&self.state);
        state.modal_open() || state.dropdown_open()
    }

    /// Closes the page's open dropdown, else its modal (Escape, or the page gone from the screen
    /// while a modal was open); whether anything was open.
    pub fn close_modal(&self) -> bool {
        let closed = lock(&self.state).escape();
        if closed {
            lock(&self.cache).section = None;
        }
        closed
    }

    /// Text was typed into the field `id` of a page. Called on the client's UI thread, after the
    /// page was drawn.
    pub fn section_typed(self: &Arc<Host>, id: &FieldId, text: &str) {
        let effect = lock(&self.state).typed(id, text);
        if let Some(effect) = effect {
            self.run(effect);
        }
        lock(&self.cache).section = None;
        lock(&self.cache).items_version += 1;
    }

    fn run(self: &Arc<Host>, effect: Effect) {
        match effect {
            Effect::Window {
                plugin,
                action,
                fields,
            } => {
                if plugin_pages::press(&plugin, &action, fields) {
                    // SAFETY: a click runs on the client's UI thread, outside a draw.
                    unsafe { crate::hooks::modal::watch_page(0) };
                }
            }
            Effect::Quick(action) => {
                if let Err(e) = phoecord_page::run(action, &self.paths, &Desktop) {
                    let tr = self.strings();
                    self.tell(true, vec![e.text(&|key| tr.t(key))]);
                }
            }
            Effect::Link(url) => {
                use crate::ui::system::System as _;
                if let Err(e) = Desktop.open(std::ffi::OsStr::new(&url)) {
                    let tr = self.strings();
                    self.tell(true, vec![format!("{} ({e})", tr.t("phoenix-pc-err-open"))]);
                }
            }
            Effect::Own(edit) => {
                if let Err(why) = self.commit_own(&edit) {
                    self.tell(true, vec![why]);
                }
            }
            Effect::Safe(choice) => crate::ui::safe_mode::pick(choice),
            Effect::Plugin(edit) => self.save(Ok(Some(edit))),
            Effect::Choose { plugin, key, index } => {
                let edit = self.with_source(|src| section::choose(src, &plugin, &key, index));
                self.save(edit);
            }
            Effect::Typed { plugin, key, text } => {
                let edit =
                    self.with_source(|src| section::typed_setting(src, &plugin, &key, &text));
                self.save(edit);
            }
            Effect::TextReplace(edit) => self.commit_text_replace(&edit),
            Effect::SoundPick(key) => self.background(move |host| host.pick_sound(&key)),
            Effect::SoundPlay { key, path } => {
                self.background(move |host| host.play_sound(&key, &path));
            }
            Effect::Install => self.background(|host| host.install()),
            Effect::SourceAdd(links) => {
                if let Some(count) = self.change_sources(|c| sources::add_all(c, &links)) {
                    let tr = self.strings();
                    let count = count.to_string();
                    let args = [("count", count.as_str())];
                    let line = packages::localized(&tr)("phoenix-sources-added", &args);
                    self.tell(false, vec![line]);
                }
            }
            Effect::SourceImport => self.background(|host| host.import_sources()),
            Effect::SourceCopy(text) => {
                if crate::ui::clipboard::copy_later(&text) {
                    self.tell(false, vec![self.strings().t("phoenix-sources-copied")]);
                }
            }
            Effect::SourceSave(text) => self.background(move |host| host.save_sources(&text)),
            Effect::SourceRemove(link) => {
                self.change_sources(|config| sources::remove(config, &link));
            }
            Effect::CatalogLoad => self.load_catalog(),
            Effect::CatalogAuto => self.toggle_auto_updates(),
            Effect::CatalogUpdateAll => {
                self.background_job(Some(Job::UpdateAll), |host| host.update_all());
            }
            Effect::CatalogInstall { id, source } => {
                let job = Job::Install {
                    id: id.clone(),
                    source: source.clone(),
                };
                self.background_job(Some(job), move |host| {
                    host.catalog_install(&id, source.as_deref());
                });
            }
            Effect::Favorite(id) => {
                self.marks();
                let path = plugin_marks::path(&self.paths.data);
                let mut marks = lock(&self.marks);
                let Some((marks, _)) = marks.as_mut() else {
                    return;
                };
                // What the click meant on this page, whatever another Discord saved meanwhile.
                let on = !marks.favorites.contains(&id);
                let saved = marks.change(&path, |m| {
                    if m.favorites.contains(&id) != on {
                        m.toggle(&id);
                    }
                });
                if let Err(e) = saved {
                    (self.log)(&format!("settings page: favourite not kept ({e})"));
                }
            }
            Effect::ShowButton { id, shown } => {
                self.marks();
                let path = plugin_marks::path(&self.paths.data);
                let mut marks = lock(&self.marks);
                let Some((marks, _)) = marks.as_mut() else {
                    return;
                };
                let saved = marks.change(&path, |m| {
                    if shown {
                        m.hidden_buttons.remove(&id);
                    } else {
                        m.hidden_buttons.insert(id);
                    }
                });
                chat_buttons::hide(marks.hidden_buttons.clone());
                if let Err(e) = saved {
                    (self.log)(&format!("settings page: hidden button not kept ({e})"));
                }
            }
            Effect::Remove { id, name } => self.background(move |host| host.remove(&id, &name)),
            Effect::SelectTheme(id) => {
                if let Err(why) = self.pick_theme(&id) {
                    self.tell(true, vec![why]);
                }
            }
            Effect::ThemeAction(action) => self.theme_action(action),
            Effect::ThemeLook(link) => self.background(move |host| host.look_at_theme(&link)),
            Effect::ThemeInstall(found) => {
                self.background(move |host| host.install_theme(&found));
            }
            Effect::ThemeUpdate(id) => self.background(move |host| host.update_theme(&id)),
            Effect::ThemeAuto { id, on } => {
                if let Err(e) = link::set_auto(&self.themes_dir(), &id, on) {
                    let tr = self.strings();
                    self.tell(true, vec![e.text(&packages::localized(&tr))]);
                }
            }
            Effect::IconPackInstall(link) => {
                self.background(move |host| host.install_icons(Some(&link)));
            }
            Effect::IconPackFile => self.background(|host| host.install_icons(None)),
            Effect::BackdropPick => self.background(|host| host.pick_video()),
            Effect::Wallpapers => self.background(|host| host.find_wallpapers()),
            Effect::IconPackRemove(id) => self.background(move |host| host.remove_icons(&id)),
            Effect::QuickCss(css) => {
                // The live reload applies it within two seconds: not at every key.
                if let Err(e) = themes_page::save_quick(&self.paths, &css) {
                    let tr = self.strings();
                    let title = tr.t("phoenix-settings-save-failed");
                    self.tell(true, vec![title, e.to_string()]);
                }
            }
            Effect::QuickCssOpen => {
                if let Err(why) = themes_page::open_quick(&self.paths, &Desktop) {
                    let tr = self.strings();
                    self.tell(true, vec![tr.t("phoenix-pc-err-open"), why]);
                }
            }
            Effect::Export => self.background(|host| host.export()),
            Effect::PickBackup => self.background(|host| host.pick_backup()),
            Effect::Restore(plan) => self.restore(&plan),
        }
    }

    /// Says on the page how something went.
    fn tell(&self, failed: bool, lines: Vec<String>) {
        if failed {
            (self.log)(&format!("settings page: {}", lines.join(" ")));
        }
        lock(&self.state).tell(failed, lines);
    }

    /// `f` of the plugins as the Plugins page has them.
    fn with_source<R>(&self, f: impl FnOnce(&settings::Source<'_>) -> R) -> R {
        match &self.plugins {
            Plugins::Engine(engine) => {
                settings::with_engine_source(engine, &self.paths.data.join("plugins"), f)
            }
            Plugins::Proxy(_) => {
                let config = self.config();
                let lang = settings::language(&config);
                let infos = lock(&self.cache).infos.clone().unwrap_or_default();
                settings::with_ipc_source(&infos, &config, &lang, f)
            }
        }
    }

    /// Writes a plugin's edit, if there is one.
    fn save(&self, edit: Result<Option<settings::Edit>, EditError>) {
        let saved = edit.and_then(|edit| {
            let Some(edit) = edit else {
                return Ok(());
            };
            self.commit(&edit)
        });
        if let Err(e) = saved {
            let tr = self.strings();
            let text = e.text(&|key| tr.t(key));
            let title = tr.t("phoenix-settings-save-failed");
            self.tell(true, vec![title, text]);
        }
    }

    fn commit(&self, edit: &settings::Edit) -> Result<(), EditError> {
        // Switching all at once: which plugins it changed is known only afterwards.
        let all = matches!(edit, settings::Edit::AllOff | settings::Edit::BackOn);
        let before = all.then(|| self.enabled_ids());
        let saved = match &self.plugins {
            Plugins::Engine(engine) => settings::engine_commit(engine, edit),
            Plugins::Proxy(_) => {
                let infos = lock(&self.cache).infos.clone().unwrap_or_default();
                settings::file_commit(&self.paths.config, &infos, edit).map(drop)
            }
        };
        if saved.is_ok() {
            if let settings::Edit::Enable { plugin, on } = edit {
                self.show_enabled(plugin, *on);
            }
            self.apply_now();
            if let settings::Edit::Set { plugin, .. } | settings::Edit::Reset { plugin, .. } = edit
                && self.config().is_enabled(plugin)
            {
                lock(&self.state).set(plugin);
            }
            if let Some(before) = before {
                let after = self.enabled_ids();
                let changed: Vec<&String> = before.symmetric_difference(&after).collect();
                (self.log)(&format!(
                    "settings page: {} plugins turned {} at once",
                    changed.len(),
                    if *edit == settings::Edit::AllOff {
                        "off"
                    } else {
                        "on"
                    }
                ));
                for id in changed {
                    self.show_enabled(id, after.contains(id));
                    lock(&self.state).switched(id);
                }
            }
        }
        saved
    }

    fn commit_text_replace(&self, edit: &section::TextReplaceEdit) {
        let saved = match &self.plugins {
            Plugins::Engine(engine) => engine
                .shared
                .persist(|cfg| section::apply_text_replace(cfg, edit))
                .map(|cfg| engine.apply(cfg)),
            Plugins::Proxy(_) => settings::persist_file(&self.paths.config, |cfg| {
                section::apply_text_replace(cfg, edit)
            })
            .map(drop),
        };
        match saved {
            Ok(()) => self.apply_now(),
            Err(why) => {
                let tr = self.strings();
                self.tell(true, vec![tr.t("phoenix-settings-save-failed"), why]);
            }
        }
    }

    /// The plugins that are on.
    fn enabled_ids(&self) -> BTreeSet<String> {
        self.with_source(|src| {
            let ids = src.manifests.iter().map(|m| &m.id);
            ids.filter(|id| src.config.switched_on(id))
                .cloned()
                .collect()
        })
    }

    /// What of the config the loader itself holds follows it at once: the plugins' own buttons
    /// (`showButton`), NotificationVolume's volumes, SecretRingToneEnabler's tone, LoadingQuotes'
    /// quotes, what QuickSwitcherFilter does with other people, BetterFriendList's order
    /// and counts, WebScreenShare's choices, how many
    /// messages SplitLargeMessages makes and FormattingBar's buttons.
    fn apply_now(&self) {
        lock(&self.cache).config = None;
        let config = self.config();
        crate::ui::show_button::apply(&config);
        // The sound tests set the player's files up themselves, and these would wipe them.
        #[cfg(not(test))]
        crate::hooks::sounds::apply(&config);
        crate::hooks::loading_tip::apply(&config);
        crate::hooks::quick_switcher::apply(&config);
        crate::hooks::send_limit::apply(&config);
        crate::hooks::format_bar::apply(&config);
        crate::hooks::friends_page::apply(&config);
        crate::hooks::web_screen_share::apply(&config);
    }

    /// Writes a setting of PhoeCord's own to `config.toml`; why it did not, for the user.
    fn commit_own(&self, edit: &phoecord_page::Edit) -> Result<(), String> {
        let saved = match &self.plugins {
            Plugins::Engine(engine) => phoecord_page::engine_commit(engine, edit),
            Plugins::Proxy(_) => phoecord_page::file_commit(&self.paths.config, edit).map(drop),
        };
        saved.map_err(|e| {
            let tr = self.strings();
            e.text(&|key| tr.t(key))
        })?;
        if matches!(
            edit,
            phoecord_page::Edit::ThemeSchedule(_)
                | phoecord_page::Edit::Backdrop(_)
                | phoecord_page::Edit::Looks(_)
        ) {
            // Before the frame this click draws, not at the watcher's next poll.
            crate::theme::RELOAD.now();
        }
        Ok(())
    }

    /// Theme `id` was picked: `theme.toml` gets it, or the half of the schedule that holds now.
    fn pick_theme(&self, id: &str) -> Result<(), String> {
        use crate::ui::theme_schedule::{Now, pick};
        let config = self.config();
        let dir = self.themes_dir();
        match pick(&config, &self.paths.config, &dir, id, Now::read()) {
            // Before the frame this click draws, not at the watcher's next poll.
            Ok(None) => {
                crate::theme::RELOAD.now();
                Ok(())
            }
            Ok(Some(edit)) => self.commit_own(&phoecord_page::Edit::ThemeSchedule(edit)),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Runs `work` on a thread of PhoeCord's, unless one is running; the pages are built again
    /// after it.
    fn background(self: &Arc<Host>, work: impl FnOnce(&Host) + Send + 'static) {
        self.background_job(None, work);
    }

    /// [`Host::background`], with `job` shown in the catalog while the work runs.
    fn background_job(
        self: &Arc<Host>,
        job: Option<Job>,
        work: impl FnOnce(&Host) + Send + 'static,
    ) {
        /// Also when the work panics: the page must not stay busy.
        struct Done(Arc<Host>);
        impl Drop for Done {
            fn drop(&mut self) {
                let host = &self.0;
                lock(&host.state).catalog.job = None;
                host.busy.store(false, Ordering::Release);
                host.forget();
                host.working.fetch_sub(1, Ordering::AcqRel);
            }
        }
        if self.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        lock(&self.state).catalog.job = job;
        self.working.fetch_add(1, Ordering::AcqRel);
        let done = Done(self.clone());
        // Without a thread the closure, and `done` in it, is dropped: the page is free again.
        let _ = std::thread::Builder::new()
            .name("phoecord-settings".into())
            .spawn(move || work(&done.0));
    }

    fn store(&self) -> phoecord_catalog::store::Store {
        packages::store(&self.paths.data, &self.paths.config)
    }

    /// The user's plugin sources; none when `config.toml` does not read.
    fn sources(&self) -> Vec<sources::CatalogSource> {
        sources::list(&self.paths.config).unwrap_or_else(|e| {
            (self.log)(&format!("settings page: plugin sources not read ({e:?})"));
            Vec::new()
        })
    }

    /// The user's sources and where each installed package is from, beside the catalog's lists.
    /// Reads the packages' folders.
    fn catalog_local(&self) -> catalog::Local {
        let load = lock(&self.state).catalog.load.clone();
        let mut local = catalog::local(self.sources(), &self.store().list(), &load);
        local.auto_updates = self.config().catalog.auto_updates();
        local
    }

    /// The switch of automatic plugin updates.
    fn toggle_auto_updates(&self) {
        let on = !self.config().catalog.auto_updates();
        let write = || sources::set_auto_updates(&self.paths.config, on);
        let changed = match &self.plugins {
            Plugins::Engine(engine) => packages::engine_change(engine, &self.store(), write)
                .unwrap_or_else(|e| Err(SourceError::Config(format!("{e:?}")))),
            Plugins::Proxy(_) => write(),
        };
        if let Err(e) = changed {
            (self.log)(&format!("settings page: the switch was not kept ({e:?})"));
        }
        let mut cache = lock(&self.cache);
        cache.section = None;
        cache.config = None;
    }

    /// Reads the lists when the Plugins page is come to and they are missing or old.
    fn open_catalog(self: &Arc<Host>) {
        {
            let state = lock(&self.state);
            if state.page() == Some(SectionPage::Plugins)
                && !matches!(state.catalog.load, Load::Idle)
            {
                return;
            }
        }
        let sources = self.sources();
        if lock(&self.state).catalog.load.stale(&sources) {
            self.load_catalog();
        }
    }

    /// Updates are looked for once even before the Plugins page reads the lists, when something
    /// from a list is installed.
    fn check_for_updates(self: &Arc<Host>) {
        if self.catalog_checked.swap(true, Ordering::AcqRel) {
            return;
        }
        let host = self.clone();
        let _ = std::thread::Builder::new()
            .name("phoecord-catalog".into())
            .spawn(move || {
                let listed = host.store().list();
                if listed
                    .iter()
                    .any(|p| phoecord_catalog::index::Mark::read(&p.dir).is_some())
                {
                    host.load_catalog();
                }
            });
    }

    /// Reads the official list and the user's on a thread of its own, unless one does already.
    fn load_catalog(self: &Arc<Host>) {
        /// Ends the loading, also when it panics.
        struct Done(Arc<Host>, Option<Vec<sources::Loaded>>);
        impl Drop for Done {
            fn drop(&mut self) {
                let lists = self.1.take().unwrap_or_else(|| {
                    vec![sources::Loaded {
                        origin: sources::Origin::Official,
                        index: Err(phoecord_catalog::store::Error::Download(
                            "stopped unexpectedly".into(),
                        )),
                    }]
                });
                lock(&self.0.state).catalog.load = Load::Ready(Arc::new(lists));
                lock(&self.0.cache).section = None;
                self.0.working.fetch_sub(1, Ordering::AcqRel);
            }
        }
        {
            let mut state = lock(&self.state);
            if matches!(state.catalog.load, Load::Loading) {
                return;
            }
            state.catalog.load = Load::Loading;
        }
        lock(&self.cache).section = None;
        self.working.fetch_add(1, Ordering::AcqRel);
        let done = Done(self.clone(), None);
        let _ = std::thread::Builder::new()
            .name("phoecord-catalog".into())
            .spawn(move || {
                // Whole, so that its drop ends the loading on this thread.
                let mut done = done;
                // Again when a source was added or removed meanwhile.
                loop {
                    let asked = done.0.sources();
                    done.1 = Some(sources::load_all(sources::origins(&asked)));
                    if done.0.sources() == asked {
                        break;
                    }
                }
            });
    }

    /// The links of a file the user picks go into the form, where each says what it is; nothing is
    /// added before the button there is pressed.
    fn import_sources(&self) {
        /// More than a list of links ever is.
        const LIMIT: u64 = 64 * 1024;
        let tr = self.strings();
        let title = tr.t("phoenix-sources-import-pick");
        let Some(path) = file_dialog::open(&title, ("Text", "*.txt")) else {
            return;
        };
        let read = || -> std::io::Result<String> {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::fs::File::open(&path)?
                .take(LIMIT)
                .read_to_end(&mut bytes)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        let links = read().map(|text| sources::links_in(text.trim_start_matches('\u{feff}')));
        let mut state = lock(&self.state);
        match links {
            Ok(links) if links.is_empty() => {
                state.sources.error = Some(tr.t("phoenix-sources-import-none"));
            }
            Ok(links) => state.sources.import(&links),
            Err(e) => state.sources.error = Some(e.to_string()),
        }
    }

    fn save_sources(&self, text: &str) {
        let tr = self.strings();
        let title = tr.t("phoenix-sources-export-title");
        let kind = ("Text", "*.txt");
        let Some(path) = file_dialog::save(&title, kind, "phoecord-sources.txt", "txt") else {
            return;
        };
        match std::fs::write(&path, text) {
            Ok(()) => self.tell(false, vec![tr.t("phoenix-sources-saved")]),
            Err(e) => self.tell(true, vec![e.to_string()]),
        }
    }

    /// Adds or removes sources; the window says why it could not.
    fn change_sources<T>(
        self: &Arc<Host>,
        change: impl FnOnce(&std::path::Path) -> Result<T, SourceError>,
    ) -> Option<T> {
        let changed = match &self.plugins {
            Plugins::Engine(engine) => {
                packages::engine_change(engine, &self.store(), || change(&self.paths.config))
                    .unwrap_or_else(|e| Err(SourceError::Config(format!("{e:?}"))))
            }
            Plugins::Proxy(_) => change(&self.paths.config),
        };
        match changed {
            Ok(done) => {
                lock(&self.state).source_added();
                self.load_catalog();
                Some(done)
            }
            Err(e) => {
                let tr = self.strings();
                let (key, why) = e.message();
                let why = packages::localized(&tr)(key, &[("why", why)]);
                lock(&self.state).sources.error = Some(why);
                None
            }
        }
    }

    fn remove(&self, id: &str, name: &str) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        let store = packages::store(&self.paths.data, &self.paths.config);
        let confirmed = packages::remove_confirm(id, name, &ui);
        let engine = match &self.plugins {
            Plugins::Engine(engine) => Some(engine.as_ref()),
            Plugins::Proxy(_) => None,
        };
        match plugins_page::remove(engine, &store, confirmed) {
            Ok(id) => {
                (self.log)(&format!("settings page: package {id} removed"));
                self.tell(
                    false,
                    vec![ui("phoenix-section-removed", &[("name", name)])],
                );
            }
            Err(e) => self.tell(true, vec![packages::error_text(&e, &ui)]),
        }
    }

    fn theme_action(self: &Arc<Host>, action: themes_page::Action) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        match action {
            themes_page::Action::OpenFolder => {
                if let Err(why) = themes_page::open_folder(&self.paths, &Desktop) {
                    self.tell(true, vec![tr.t("phoenix-pc-err-open"), why]);
                }
            }
            themes_page::Action::LoadMissing => match themes::load_missing(&self.themes_dir()) {
                Ok(added) if added.is_empty() => {
                    self.tell(false, vec![tr.t("phoenix-section-themes-complete")]);
                }
                Ok(added) => {
                    let names = added.join(", ");
                    let line = ui("phoenix-section-themes-added", &[("names", &names)]);
                    self.tell(false, vec![line]);
                }
                Err(e) => self.tell(true, vec![e.to_string()]),
            },
            themes_page::Action::ImportCss => self.background(|host| host.import_theme()),
        }
    }

    /// CustomSounds: the file for the sound `key`. One that cannot be used is kept too, and its
    /// row says why Discord's own sound plays.
    fn pick_sound(&self, key: &str) {
        use phoecord_plugins::custom_sounds::PLUGIN_ID;
        let title = self.strings().t("phoenix-sound-pick");
        let kind = ("MP3, WAV, Ogg", "*.mp3;*.wav;*.ogg;*.oga;*.opus");
        let Some(path) = file_dialog::open(&title, kind) else {
            return;
        };
        let path = path.display().to_string();
        #[cfg(all(windows, target_arch = "x86_64"))]
        if let Some(index) = phoecord_plugins::custom_sounds::index_of(key) {
            crate::custom_sounds::picked(index, &path);
        }
        let edit = self.with_source(|src| section::typed_setting(src, PLUGIN_ID, key, &path));
        self.save(edit);
    }

    /// CustomSounds: plays the file at `path` once, as loud as NotificationVolume leaves the
    /// sound `key`.
    fn play_sound(&self, key: &str, path: &str) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            use crate::hooks::sounds::{Kind, share};
            let sounds = phoecord_plugins::custom_sounds::SOUNDS.iter();
            let name = sounds
                .filter(|(k, _)| *k == key)
                .find_map(|(_, n)| n.first());
            let percent = name.map_or(100, |name| share(Kind::of(name)));
            if let Err(why) = crate::custom_sounds::preview(path, f32::from(percent) / 100.0) {
                let tr = self.strings();
                let ui = packages::localized(&tr);
                self.tell(true, vec![ui("phoenix-sound-bad", &[("why", &why)])]);
            }
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = (key, path);
    }

    /// A video file for the animated background, from Windows' dialog.
    fn pick_video(&self) {
        use crate::backdrop::{limits, settings::Edit};
        let title = self.strings().t("phoenix-themes-backdrop-video-title");
        let patterns = limits::EXTENSIONS.map(|e| format!("*.{e}")).join(";");
        let Some(path) = file_dialog::open(&title, ("Video", &patterns)) else {
            return;
        };
        if let Err(why) = self.commit_own(&phoecord_page::Edit::Backdrop(Edit::Video(path))) {
            self.tell(true, vec![why]);
        }
    }

    /// Fills the list of wallpapers, when the page still shows it.
    fn find_wallpapers(&self) {
        let found = crate::backdrop::wallpapers::find();
        if let Some(list) = &mut lock(&self.state).wallpapers {
            list.found = Some(found);
        }
    }

    fn import_theme(&self) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        let title = tr.t("phoenix-themes-import-pick");
        let Some(path) = file_dialog::open(&title, ("CSS", "*.css")) else {
            return;
        };
        match themes_page::import_file(&self.paths, &path) {
            Ok(done) => {
                let mut lines = vec![ui("phoenix-section-theme-imported", &[("id", &done.id)])];
                let skipped = done.unsupported.len() + done.bad.len();
                if skipped > 0 {
                    let count = skipped.to_string();
                    lines.push(ui("phoenix-section-theme-skipped", &[("count", &count)]));
                }
                self.tell(false, lines);
            }
            Err(e) => self.tell(true, vec![e.text(&|key| tr.t(key))]),
        }
    }

    /// Fetches what a link holds; the page then shows it and asks.
    fn look_at_theme(&self, link: &str) {
        let get = fetch::via(self.config().upstream.as_deref());
        match link::look(link, &get) {
            Ok(found) => {
                let mut state = lock(&self.state);
                // Only while the user still looks at the page that asked.
                if state.page() == Some(SectionPage::Themes) {
                    state.pending = Some(Pending::ThemeInstall(Box::new(found)));
                }
            }
            Err(e) => {
                let tr = self.strings();
                self.tell(true, vec![e.text(&packages::localized(&tr))]);
            }
        }
    }

    fn install_theme(&self, found: &link::Preview) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        match link::install(&self.themes_dir(), found) {
            Ok(id) => {
                (self.log)(&format!("settings page: theme {id} installed from a link"));
                lock(&self.state).theme_installed();
                let line = ui("phoenix-themes-link-installed", &[("name", &found.name)]);
                self.tell(false, vec![line]);
            }
            Err(e) => self.tell(true, vec![e.text(&ui)]),
        }
    }

    /// Installs an icon pack from `link`, or from a file the user picks. The one in use shows its
    /// new icons at once; another waits for its switch.
    fn install_icons(&self, link: Option<&str>) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        let read = match link {
            Some(link) => {
                let get = fetch::via(self.config().upstream.as_deref());
                icon_packs::from_link(link, &get)
            }
            None => {
                let title = tr.t("phoenix-icon-packs-pick");
                let kind = ("Zip, manifest.json", "*.zip;*.json");
                let Some(path) = file_dialog::open(&title, kind) else {
                    return;
                };
                icon_packs::from_path(&path)
            }
        };
        let dir = icon_packs::folder(&self.paths.data);
        match read.and_then(|pack| Ok((icon_packs::install(&dir, &pack)?, pack))) {
            Ok((id, pack)) => {
                let (icons, refused) = (pack.icons.len(), pack.refused.len());
                (self.log)(&format!(
                    "settings page: icon pack {id}: {icons} icons, {refused} refused"
                ));
                if let Some(link) = link {
                    lock(&self.state).icons_installed(link);
                }
                let count = icons.to_string();
                let args = [("name", pack.name.as_str()), ("count", count.as_str())];
                let mut lines = vec![ui("phoenix-icon-packs-installed", &args)];
                if refused > 0 {
                    let count = refused.to_string();
                    lines.push(ui("phoenix-icon-packs-refused", &[("count", &count)]));
                }
                if self.icon_pack().as_deref() == Some(id.as_str()) {
                    crate::worker::show_icons(Some(&id), &Logger::from_env());
                }
                self.tell(false, lines);
            }
            Err(e) => self.tell(true, vec![e.text(&ui)]),
        }
    }

    /// The icon pack in use.
    fn icon_pack(&self) -> Option<String> {
        let config = Config::load(&self.paths.config).ok()?;
        looks::Looks::read(&config).icon_pack
    }

    fn remove_icons(&self, id: &str) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        if self.icon_pack().as_deref() == Some(id) {
            let none = phoecord_page::Edit::Looks(looks::Edit::IconPack(None));
            if let Err(why) = self.commit_own(&none) {
                self.tell(true, vec![why]);
                return;
            }
        }
        match icon_packs::remove(&icon_packs::folder(&self.paths.data), id) {
            Ok(()) => self.tell(false, vec![ui("phoenix-icon-packs-removed", &[])]),
            Err(e) => self.tell(true, vec![e.text(&ui)]),
        }
    }

    fn update_theme(&self, id: &str) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        let get = fetch::via(self.config().upstream.as_deref());
        let (dir, active) = (self.themes_dir(), self.theme_file());
        match link::update(&dir, id, &active, false, &get) {
            Ok(done) => {
                (self.log)(&format!("settings page: theme {id}: {done:?}"));
                crate::theme::RELOAD.now();
                let page = themes::page(&dir, &active);
                let entry = page.entries.iter().find(|e| e.id == id);
                let name = entry.map_or(id, |e| e.name.as_str());
                self.tell(false, vec![done.text(name, &ui)]);
            }
            Err(e) => self.tell(true, vec![e.text(&ui)]),
        }
    }

    /// The plugins' manifests, for a backup; none while the proxy has not answered.
    fn manifests(&self) -> Vec<Manifest> {
        match &self.plugins {
            Plugins::Engine(engine) => engine.chain.manifests(),
            Plugins::Proxy(_) => {
                let infos = lock(&self.cache).infos.clone().unwrap_or_default();
                settings::from_ipc(&infos).manifests
            }
        }
    }

    fn export(&self) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        let title = tr.t("phoenix-backup-export-pick");
        let kind = ("PhoeCord backup", "*.toml");
        let Some(path) = file_dialog::save(&title, kind, backup::FILE_NAME, "toml") else {
            return;
        };
        let written = self.config_as_saved().and_then(|config| {
            backup::export_file(&path, &config, &self.manifests(), &self.theme_file())
        });
        match written {
            Ok(done) => {
                let mut lines = vec![tr.t("phoenix-backup-exported")];
                if done.theme_left_out {
                    lines.push(tr.t("phoenix-backup-theme-left-out"));
                }
                self.tell(false, lines);
            }
            Err(e) => self.tell(true, vec![e.text(&ui)]),
        }
    }

    /// Reads and checks a backup; the page then shows what it would overwrite.
    fn pick_backup(&self) {
        let tr = self.strings();
        let title = tr.t("phoenix-backup-import-pick");
        let Some(path) = file_dialog::open(&title, ("PhoeCord backup", "*.toml")) else {
            return;
        };
        let plan = self.config_as_saved().and_then(|config| {
            backup::plan_file(&path, &config, &self.manifests(), &self.theme_file())
        });
        match plan {
            Ok(plan) => {
                let mut state = lock(&self.state);
                // Only while the user still looks at the page that asked.
                if state.page() == Some(SectionPage::Backup) {
                    state.pending = Some(Pending::Restore(Box::new(plan)));
                }
            }
            Err(e) => self.tell(true, vec![e.text(&packages::localized(&tr))]),
        }
    }

    fn restore(&self, plan: &backup::Plan) {
        let restored = match &self.plugins {
            Plugins::Engine(engine) => backup::engine_restore(engine, &self.paths, plan),
            Plugins::Proxy(_) => backup::file_restore(&self.paths, plan),
        };
        // Also when only the theme failed: the settings are restored then.
        self.apply_now();
        // In the language the restore may just have set.
        let tr = self.strings();
        match restored {
            Ok(()) => {
                // A restored theme shows at once too; an unchanged file is left alone.
                crate::theme::RELOAD.now();
                let mut lines = vec![tr.t("phoenix-backup-restored")];
                if plan.needs_restart {
                    lines.push(tr.t("phoenix-backup-needs-restart"));
                }
                self.tell(false, lines);
            }
            Err(e) => self.tell(true, vec![e.text(&packages::localized(&tr))]),
        }
    }

    /// The switch with `key` was clicked and now shows `on`. Called on the client's UI thread.
    pub fn click(self: &Arc<Host>, key: usize, on: bool) {
        // A switch row of PhoeCord's pages shares the client's switch handler.
        if key >= SWITCH_KEYS {
            self.section_press(key - SWITCH_KEYS, on);
            return;
        }
        let Some(action) = self.actions().get(key).cloned() else {
            return;
        };
        if action == Action::Toolbox {
            self.toolbox.store(on, Ordering::Release);
            return;
        }
        if action == Action::Install {
            if on {
                self.background(|host| host.install());
            }
            return;
        }
        if let Action::Theme { id } = &action {
            // Turning the active theme off leaves it active: the page is drawn again as it is.
            if on && let Err(why) = self.pick_theme(id) {
                self.report_theme_failure(&why);
            }
            lock(&self.cache).items_version += 1;
            return;
        }
        let Some(edit) = settings_view::edit(&action, on) else {
            return;
        };
        if let Err(e) = self.commit(&edit) {
            self.report_refusal(&e);
        }
        lock(&self.cache).items_version += 1;
    }

    fn report_refusal(&self, e: &EditError) {
        let tr = self.strings();
        let title = tr.t("phoenix-settings-save-failed");
        let body = e.text(&|key| tr.t(key));
        (self.log)(&format!("settings page: {title} ({body})"));
        std::thread::spawn(move || dialogs::tell(&title, &body));
    }

    fn report_theme_failure(&self, why: &str) {
        let tr = self.strings();
        let title = tr.t("phoenix-settings-theme-failed");
        let body = why.to_string();
        (self.log)(&format!("settings page: {title} ({body})"));
        std::thread::spawn(move || dialogs::tell(&title, &body));
    }

    /// The whole install from a file, on PhoeCord's own thread.
    fn install(&self) {
        let tr = self.strings();
        let title = tr.t("phoenix-settings-install-pick");
        let kind = ("PhoeCord package", "*.zip;*.js;plugin.toml;plugin.wasm");
        let Some(path) = file_dialog::open(&title, kind) else {
            return;
        };
        match packages::stage(&self.store(), &path, self.first_js(&tr)) {
            Ok(candidate) => self.ask_and_commit(&candidate, &tr),
            Err(e) => self.install_failed(&e, &tr),
        }
    }

    /// Downloads the catalog's entry, hash-checked, and asks before it is installed.
    fn catalog_install(&self, id: &str, source: Option<&str>) {
        let tr = self.strings();
        let found = lock(&self.state).catalog.load.find(id, source);
        // The lists were read again meanwhile and it is gone.
        let Some((entry, origin)) = found else {
            return;
        };
        let store = self.store();
        let verify = store.verifier(self.first_js(&tr));
        match stage_entry(&store, &entry, origin.link(), &verify) {
            Ok(candidate) => self.ask_and_commit(&candidate, &tr),
            Err(e) => self.install_failed(&e, &tr),
        }
    }

    /// Installs every update that brings nothing new; the others are asked for one by one.
    fn update_all(&self) {
        let tr = self.strings();
        let ui = packages::localized(&tr);
        let store = self.store();
        let load = lock(&self.state).catalog.load.clone();
        let Load::Ready(lists) = load else {
            return;
        };
        let updates = sources::pending(&lists, &store.list());
        let verify = store.verifier(self.first_js(&tr));
        let done = sources::apply(&store, &updates, &verify);
        let (mut count, mut asking, mut failed) = (0_usize, Vec::new(), Vec::new());
        for applied in done {
            match applied {
                Applied::Done(c) => {
                    (self.log)(&format!("settings page: package {} updated", c.id()));
                    count += 1;
                }
                Applied::Ask(c, _) => asking.push(c),
                Applied::Failed(id, e) => {
                    failed.push(format!("{id}: {}", packages::error_text(&e, &ui)));
                }
            }
        }
        if count > 0
            && let Plugins::Engine(engine) = &self.plugins
            && let Err(e) = packages::engine_refresh(engine, &store)
        {
            failed.push(packages::error_text(&e, &ui));
        }
        let title = tr.t("phoenix-plugins-title");
        if count > 0 || !failed.is_empty() {
            let mut lines = Vec::new();
            if count > 0 {
                lines.push(ui("gui-catalog-updated", &[("count", &count.to_string())]));
            }
            if !failed.is_empty() {
                (self.log)(&format!(
                    "settings page: not updated: {}",
                    failed.join("; ")
                ));
                lines.extend(failed);
            }
            dialogs::tell(&title, &lines.join("\n"));
        }
        for c in asking {
            self.ask_and_commit(&c, &tr);
        }
    }

    /// The toast while the first `.js` plugin's code is checked. The dialogs are the system's own
    /// and wait for an answer, so this is a toast.
    fn first_js(&self, tr: &Localizer) -> impl Fn() + Send + Sync + 'static {
        let checking = tr.t("plugin-check-first-js");
        move || {
            let overlay = crate::hooks::overlay::shared();
            let mut overlay = overlay.lock().unwrap_or_else(PoisonError::into_inner);
            overlay.toast("PhoeCord", &checking);
        }
    }

    fn install_failed(&self, e: &phoecord_catalog::store::Error, tr: &Localizer) {
        let why = packages::error_text(e, &packages::localized(tr));
        (self.log)(&format!("settings page: package not installed ({why})"));
        dialogs::tell(&tr.t("phoenix-settings-install-failed"), &why);
    }

    /// Says what the staged `candidate` asks for and where it is from; installs it on a yes.
    fn ask_and_commit(&self, candidate: &phoecord_catalog::store::Candidate, tr: &Localizer) {
        let ui = packages::localized(tr);
        let store = self.store();
        let mut confirm = packages::confirm(candidate, &ui);
        packages::add_origin(&mut confirm, &store, &self.sources(), candidate, &ui);
        if !dialogs::ask(&confirm.title, &settings_view::dialog_body(&confirm)) {
            return store.discard(candidate);
        }
        let installed = match &self.plugins {
            Plugins::Engine(engine) => packages::engine_install(engine, &store, candidate),
            Plugins::Proxy(_) => store.commit(candidate),
        };
        match installed {
            Ok(id) => {
                (self.log)(&format!("settings page: package {id} installed"));
                let name = phoecord_catalog::asks::plain(&candidate.manifest.manifest.name);
                let done = ui("phoenix-settings-install-done", &[("name", &name)]);
                dialogs::tell(&confirm.title, &done);
            }
            Err(e) => self.install_failed(&e, tr),
        }
    }
}

impl crate::hooks::account::Source for Arc<Host> {
    fn items(&self) -> Arc<Vec<Item>> {
        Host::items(self)
    }

    fn actions(&self) -> MutexGuard<'_, Actions> {
        Host::actions(self)
    }
}

impl crate::hooks::panel_buttons::Toggles for Arc<Host> {
    fn shown(&self, plugin: &str) -> bool {
        !crate::ui::show_button::off(plugin)
    }

    fn text(&self, key: &str, seconds: u32) -> String {
        /// Drawn every frame: made again only for another text, or after a while, as the
        /// language may have changed.
        static LAST: Mutex<Option<(String, u32, Instant, String)>> = Mutex::new(None);
        const FRESH: std::time::Duration = std::time::Duration::from_secs(5);
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((k, s, at, text)) = &*last
            && (k.as_str(), *s) == (key, seconds)
            && at.elapsed() < FRESH
        {
            return text.clone();
        }
        let mut args = phoecord_i18n::Args::new();
        args.set("seconds", seconds.to_string());
        let text = self.strings().t_args(key, &args);
        *last = Some((key.into(), seconds, Instant::now(), text.clone()));
        text
    }

    fn enabled(&self, plugin: &str) -> bool {
        // The proxy's list of plugins and their settings: a click's edit is checked against it.
        self.ask_the_proxy();
        self.drawn_config().is_enabled(plugin)
    }

    fn switched(&self, plugin: &str, key: &str) -> Option<bool> {
        let config = self.drawn_config();
        let set = config.plugins.get(plugin).and_then(|t| t.get(key));
        Some(set.and_then(toml::Value::as_bool).unwrap_or(true))
    }

    fn switch(&self, plugin: &str, key: &str, on: bool) {
        // The settings page's own switch: the same edit, written the same way, so the proxy
        // (or the engine) applies it as it applies a switch there.
        self.save(Ok(Some(settings::Edit::Set {
            plugin: plugin.to_owned(),
            key: key.to_owned(),
            value: phoecord_core::Val::Bool(on),
        })));
        lock(&self.cache).items_version += 1;
    }
}

impl crate::hooks::toolbox::ToolboxSource for Arc<Host> {
    fn toolbox_open(&self) -> bool {
        self.toolbox.load(Ordering::Acquire)
    }

    fn set_toolbox_open(&self, open: bool) {
        self.toolbox.store(open, Ordering::Release);
    }
}

impl crate::hooks::gif_provider::ProviderSource for Arc<Host> {
    fn provider(&self) -> Option<&'static str> {
        self.ask_the_proxy();
        let config = self.drawn_config();
        if !config.is_enabled(GIF_PROVIDER) {
            return None;
        }
        let setting = config
            .plugins
            .get(GIF_PROVIDER)
            .and_then(|t| t.get("provider"))
            .and_then(|v| v.as_str());
        Some(crate::hooks::gif_provider::shown(setting))
    }

    fn pick(&self, value: &str) {
        self.save(Ok(Some(settings::Edit::Set {
            plugin: GIF_PROVIDER.to_owned(),
            key: "provider".to_owned(),
            value: phoecord_core::Val::Str(value.to_owned()),
        })));
        lock(&self.cache).section = None;
        lock(&self.cache).items_version += 1;
    }
}

const GIF_PROVIDER: &str = "gif_provider_switcher";

/// Linux's message boxes: the desktop's, through `zenity` or `kdialog` (3.4.4).
#[cfg(not(windows))]
mod dialogs {
    pub use crate::ui::file_dialog::{ask, tell};
}

/// Windows' message boxes. `user32` comes from `System32` and is loaded at the first use.
#[cfg(windows)]
mod dialogs {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
        MESSAGEBOX_STYLE,
    };

    type MessageBoxFn = unsafe extern "system" fn(HWND, *const u16, *const u16, u32) -> i32;
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// The address of `name` in the system's `library`.
    fn function(library: &str, name: &'static str) -> Option<unsafe extern "system" fn() -> isize> {
        debug_assert!(name.ends_with('\0'));
        let library = wide(library);
        // SAFETY: both strings are NUL-terminated; the library is taken from `System32` only and
        // stays loaded.
        unsafe {
            let module = LoadLibraryExW(
                library.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if module.is_null() {
                return None;
            }
            GetProcAddress(module, name.as_ptr())
        }
    }

    fn message_box(title: &str, body: &str, style: MESSAGEBOX_STYLE) -> i32 {
        let Some(address) = function("user32.dll", "MessageBoxW\0") else {
            return 0;
        };
        // SAFETY: `MessageBoxW` has this signature.
        let show: MessageBoxFn = unsafe { std::mem::transmute(address) };
        let (title, body) = (wide(title), wide(body));
        // SAFETY: no owner window; both strings are NUL-terminated and outlive the call.
        unsafe {
            show(
                std::ptr::null_mut(),
                body.as_ptr(),
                title.as_ptr(),
                style | MB_SETFOREGROUND | MB_TOPMOST,
            )
        }
    }

    pub fn tell(title: &str, body: &str) {
        message_box(title, body, MB_OK);
    }

    /// Yes or no, with "No" as the default; `false` when the box cannot be shown.
    pub fn ask(title: &str, body: &str) -> bool {
        message_box(title, body, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
    }
}

/// The page `page` that shows its plugin's window.
fn window_page(state: &State, page: PhoeCordPage, ui: crate::ui::packages::Ui<'_>) -> Vec<Node> {
    let Some(plugin) = page.plugin() else {
        return Vec::new();
    };
    section::plugin_window(
        state,
        plugin,
        page.name(&|key| ui(key, &[])),
        plugin_pages::window(plugin).as_ref(),
        plugin_pages::gave_up(plugin),
        ui,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn proxy_host(dir: &std::path::Path) -> Arc<Host> {
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        Host::new(
            Plugins::Proxy("no-such-pipe".into()),
            paths,
            Arc::new(|_| {}),
        )
    }

    #[test]
    fn the_draws_do_not_read_the_config_each_time_but_see_an_edit_at_once() {
        let _alone = lock(&crate::ui::show_button::TEST);
        let dir = tempfile::tempdir().unwrap();
        let host = proxy_host(dir.path());
        Config::default().save(&host.paths.config).unwrap();
        let shown = |host: &Arc<Host>| host.sidebar_pages().contains(&PhoeCordPage::Quests);
        assert!(!shown(&host));
        // As if it had been read this moment, however slow this test runs.
        let read = lock(&host.cache).config.take().unwrap().1;
        lock(&host.cache).config = Some((Instant::now() + Duration::from_secs(600), read));
        std::fs::write(
            &host.paths.config,
            "[plugins.quest_master]\nenabled = true\n",
        )
        .unwrap();
        assert!(!shown(&host), "not read again for this frame");
        host.apply_now();
        assert!(shown(&host), "an edit is seen at once");
    }

    #[test]
    fn a_config_that_does_not_read_is_no_backup_of_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let host = proxy_host(dir.path());
        assert!(host.config_as_saved().is_ok(), "nothing saved yet");
        std::fs::write(&host.paths.config, "language = \"ru\"\n[plugins").unwrap();
        assert!(matches!(
            host.config_as_saved(),
            Err(backup::BackupError::Config(_))
        ));
    }

    #[test]
    fn a_restored_backup_applies_to_the_buttons_at_once() {
        use crate::ui::show_button;
        let _alone = lock(&show_button::TEST);
        let manifests: Vec<Manifest> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().clone())
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let hidden: Config = toml::from_str("[plugins.fake_deafen]\nshowButton = false").unwrap();
        let none = dir.path().join("no-theme.toml");
        let text = backup::export(&hidden, &manifests, &none).unwrap().text;
        let host = proxy_host(dir.path());
        Config::default().save(&host.paths.config).unwrap();
        show_button::apply(&Config::default());
        let plan = backup::plan(&text, &host.config(), &manifests, &none).unwrap();
        host.restore(&plan);
        assert!(show_button::off("fake_deafen"));
        show_button::apply(&Config::default());
    }

    #[test]
    fn the_switches_are_built_off_the_draw_and_an_edit_shows_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: dir.path().join("config.toml"),
            data: dir.path().join("data"),
        };
        let host = Host::new(
            Plugins::Proxy("no-such-pipe".into()),
            paths,
            Arc::new(|_| {}),
        );
        assert!(host.items().is_empty(), "the first draw does not wait");
        let until = Instant::now() + Duration::from_secs(20);
        while host.items().is_empty() || host.building.load(Ordering::Acquire) {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        // As if the proxy had listed the plugin; a build must not take it away meanwhile.
        host.building.store(true, Ordering::Release);
        let version = lock(&host.cache).items_version;
        lock(&host.cache).items = Some(Items {
            at: Instant::now(),
            version,
            items: Arc::new(vec![Item::Switch {
                label: "GameActivityToggle".into(),
                on: false,
                action: Action::Enable {
                    plugin: "game_activity_toggle".into(),
                },
            }]),
        });
        let shown = || {
            host.items().iter().find_map(|item| match item {
                Item::Switch { on, .. } => Some(*on),
                _ => None,
            })
        };
        assert_eq!(shown(), Some(false));
        host.show_enabled("game_activity_toggle", true);
        assert_eq!(shown(), Some(true));
        assert!(lock(&host.cache).items_version > version, "built again");
    }

    #[test]
    fn a_changed_setting_read_at_start_asks_for_a_restart_while_the_plugin_is_on() {
        let _alone = lock(&crate::ui::show_button::TEST);
        let id = phoecord_plugins::app_icon::PLUGIN_ID;
        let info: PluginInfo = serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "version": "1", "description": "",
            "settings": [{"key": "color", "kind": "text", "default": "red", "label": "color"}]
        }))
        .unwrap();
        for on in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let paths = Paths {
                config: dir.path().join("config.toml"),
                data: dir.path().join("data"),
            };
            let mut config = Config::default();
            config.set_enabled(id, on).unwrap();
            config.save(&paths.config).unwrap();
            let host = Host::new(
                Plugins::Proxy("no-such-pipe".into()),
                paths,
                Arc::new(|_| {}),
            );
            lock(&host.cache).infos = Some(Arc::new(vec![info.clone()]));
            host.commit(&settings::Edit::Set {
                plugin: id.into(),
                key: "color".into(),
                value: phoecord_core::Val::Str("pink".into()),
            })
            .unwrap();
            assert_eq!(!lock(&host.state).restart.is_empty(), on);
        }
    }

    #[test]
    fn all_plugins_go_off_and_back_on_with_the_restart_card_following() {
        let _alone = lock(&crate::ui::show_button::TEST);
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: dir.path().join("config.toml"),
            data: dir.path().join("data"),
        };
        let at_start = crate::ui::restart::AT_START[0];
        let mut config = Config::default();
        config.set_enabled(at_start, true).unwrap();
        config.save(&paths.config).unwrap();
        let host = Host::new(
            Plugins::Proxy("no-such-pipe".into()),
            paths,
            Arc::new(|_| {}),
        );
        let info = |id: &str| -> PluginInfo {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "version": "1", "description": ""
            }))
            .unwrap()
        };
        lock(&host.cache).infos = Some(Arc::new(vec![info("no_track"), info(at_start)]));
        let click = |press: section::Press| {
            let key = host.presses().key(&press);
            host.section_press(key, true);
        };
        click(section::Press::AskAllOff);
        assert_eq!(host.enabled_ids().len(), 2, "nothing before the confirm");
        click(section::Press::Yes);
        assert!(host.enabled_ids().is_empty());
        assert!(lock(&host.state).restart.contains(at_start));
        click(section::Press::BackOn);
        assert_eq!(host.enabled_ids().len(), 2);
        assert!(
            lock(&host.state).restart.is_empty(),
            "as Discord started with it"
        );
        assert!(lock(&host.state).notice.is_none());
    }
}

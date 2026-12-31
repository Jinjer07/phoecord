//! The marks after a member's name in the member list on Discord 2.0.x, where a row is a tree of
//! the client's UI nodes, not a GPUI view (`MemberRowView` is gone).
//!
//! The row renderer (the function formatting `member-{}-{}`) builds the name with the member name
//! builder, `builder(user_id, ..) -> node`, and adds that node to the row with
//! `add(row, &parts) -> row` (`phoecord_sigs::table::views::member_nodes`). Each call of the
//! builder is pointed at [`builder_detour`], which notes the user id on this thread, and each call
//! of `add` at [`add_detour`], which runs the add and then appends PhoeCord's marks to the row as
//! text nodes, with the message header's own node functions (`node_new`, `text_color`,
//! `push_text`, `child_node`). A platform is drawn as the client's bundled gray vector icon tinted
//! in the status colour (as Vencord's), a node SVG leaf of the message header's (`svg_new`,
//! `push_svg`); where the leaf is not located it stays a text glyph.
//!
//! macOS (arm64, #1657) draws the voice badge alone, without the tooltip and the click. There the
//! hooks are on the entries of the builder, its copy and the adds, which nothing but the rows calls
//! (`MemberNodes::add_funcs`), and who is in voice comes from the proxy (`hooks::voice_feed`).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! What is drawn comes from the same plugin state the 0.1.0.2498 member-row surfaces read:
//! ForceOwnerCrown's crown and ShowHiddenThings' timeout mark ([`crate::ui::name::style`]),
//! StaffTags' tag ([`crate::ui::name::staff_tag`]) and
//! PlatformIndicators' platforms ([`crate::hooks::member_row::presence`]). UserVoiceShow's voice
//! badge (the reference mod voice-indicator) goes first, right after the name: the client's speaker,
//! crossed microphone or crossed headphones icon in green or red
//! (`phoecord_plugins::user_voice_show::Voice::badge_of`), with where they are as its tooltip and
//! a click that opens the channel ([`super::row_mark`]).
//!
//! The list is narrow, so the tag gives way before the name ([`giving_way`]): its node's style is
//! written through the client's `style_mut`, the call every node style setter starts with.

use crate::hooks::style::{Align, Direction, Length, Style};
use crate::ipc::WireRow;
use crate::ui::name::Icon;
use phoecord_plugins::header_marks::Mark;
use phoecord_plugins::platform_indicators::{Indicator, Platform, Status};
use phoecord_plugins::staff_tags::{Rank, Unknown};
use phoecord_plugins::user_voice_show::Badge;

/// One thing after the name, in `color` (`0xRRGGBBAA`) or the row's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub color: Option<u32>,
    /// A bundled icon drawn instead of `text` where the node SVG leaf is located.
    pub icon: Option<&'static str>,
    /// Narrows, to nothing if it must, before anything else on the row does ([`giving_way`]):
    /// StaffTags' tag, which matters less than the name.
    pub gives_way: bool,
    /// Its tooltip, and whose place in voice a click on it opens ([`super::row_mark`]).
    pub hint: Option<Hint>,
}

/// What the voice badge says when pointed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub text: String,
    pub user: u64,
}

/// The side of a platform icon, in pixels.
pub const ICON_SIZE: f32 = 14.0;

/// The largest node SVG leaf a build may have.
pub const LEAF: usize = 0x100;

/// The longest text a node holds inline: what is appended is cut to it.
pub const INLINE: usize = super::header_nodes::INLINE;

/// The colour of a platform indicator's glyph, by its status (Discord's own status colours).
pub fn status_rgba(status: Status) -> u32 {
    match status {
        Status::Online => 0x23a5_5aff,
        Status::Idle => 0xf0b2_32ff,
        Status::DoNotDisturb => 0xf23f_43ff,
    }
}

/// A voice badge as a piece: the client's icon, or the glyph, in the badge's colour.
pub fn voice_piece(badge: Badge, hint: Option<Hint>) -> Piece {
    Piece {
        text: badge.glyph.to_owned(),
        color: Some(badge.color << 8 | 0xff),
        icon: Some(badge.icon),
        gives_way: false,
        hint,
    }
}

/// The height of the box a piece that gives way sits in: the name's line.
const LINE: Length = Length::Px(20.0);

/// The style of the box around a piece that gives way: it shrinks before the name does, down to
/// nothing. It wraps, and its first line is as high as [`strut`], so a piece that no longer fits
/// beside that lands far below the window: it is there whole or not at all. (The client's nodes do
/// not cut what lies outside them.)
pub fn giving_way() -> Style {
    Style {
        flex: Some(Direction::Row),
        wrap: true,
        align: Some(Align::FlexStart),
        height: Some(LINE),
        // The name's share of the missing width must round to none: it ends in "…" once it is
        // any narrower than its text.
        shrink: Some(1e9),
        min_width: Some(Length::Px(0.0)),
        ..Style::default()
    }
}

/// The first thing in that box: the gap after the name, higher than any window.
pub fn strut() -> Style {
    Style {
        width: Some(Length::Px(4.0)),
        height: Some(Length::Px(20_000.0)),
        shrink: Some(0.0),
        ..Style::default()
    }
}

/// The piece in that box: never narrower than its text.
pub fn whole() -> Style {
    Style {
        shrink: Some(0.0),
        ..Style::default()
    }
}

/// The pieces after a member's name: a space, the voice badge, the name marks, StaffTags' tag, then
/// one icon (or glyph) per platform the member is on, in its status colour. Empty when there is
/// nothing to show. A row with the crown gets no tag: the crown already says who it is.
pub fn pieces(
    voice: Option<(Badge, Option<Hint>)>,
    marks: &[Icon],
    tag: Option<&Mark>,
    platforms: &[Indicator],
) -> Vec<Piece> {
    let tag = tag.filter(|_| !marks.contains(&Icon::Crown));
    let mut out = Vec::new();
    if voice.is_none() && marks.is_empty() && platforms.is_empty() && tag.is_none() {
        return out;
    }
    let plain = |text: &str| Piece {
        text: text.to_owned(),
        color: None,
        icon: None,
        gives_way: false,
        hint: None,
    };
    let glyphs: String = marks.iter().map(|mark| mark.glyph()).collect();
    match voice {
        // The tag brings its own space.
        None if glyphs.is_empty() && tag.is_some() => {}
        None => out.push(plain(&format!(" {glyphs}"))),
        Some((badge, hint)) => {
            out.push(plain(" "));
            out.push(voice_piece(badge, hint));
            if !glyphs.is_empty() {
                out.push(plain(&glyphs));
            }
        }
    }
    if let Some(tag) = tag {
        out.push(Piece {
            text: format!(" {}", tag.text),
            color: Some(tag.color << 8 | 0xff),
            icon: None,
            gives_way: true,
            hint: None,
        });
        if !platforms.is_empty() {
            out.push(plain(" "));
        }
    }
    for indicator in platforms {
        out.push(Piece {
            text: crate::hooks::member_row::platform_glyph(indicator.platform).to_owned(),
            color: Some(status_rgba(indicator.status)),
            icon: Some(crate::hooks::member_row::platform_icon(indicator.platform)),
            gives_way: false,
            hint: None,
        });
    }
    out
}

/// Which of the marks a macOS member row draws from the proxy's answer (`member.value`). The
/// crown is not among them: the client draws its own there (ForceOwnerCrown).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowFlags {
    pub timeouts: bool,
    pub platforms: bool,
    pub staff: bool,
}

/// [`pieces`] from the voice `badge` and what the proxy said of the row, as far as `on` asks. A
/// platform or status this build does not know is left out. `crowned`: the client draws its crown
/// on the owner's row, which then gets no tag, as on Windows.
pub fn row_pieces(row: &WireRow, on: RowFlags, badge: Option<Badge>, crowned: bool) -> Vec<Piece> {
    let marks: &[Icon] = if on.timeouts && row.timed_out {
        &[Icon::Timeout]
    } else {
        &[]
    };
    let platforms: Vec<Indicator> = row
        .platforms
        .iter()
        .filter(|_| on.platforms)
        .filter_map(|(platform, status)| {
            Some(Indicator {
                platform: Platform::ALL.into_iter().find(|p| p.id() == platform)?,
                status: Status::from_id(status)?,
            })
        })
        .collect();
    let tag = row.tag.as_ref();
    let tag = tag.filter(|_| on.staff && !(crowned && row.owner));
    let tag = tag.map(|(text, color)| Mark {
        text: text.clone(),
        color: *color,
    });
    let badge = badge.map(|badge| (badge, None));
    pieces(badge, marks, tag.as_ref(), &platforms)
}

/// The 24 bytes of the client's node text (a `SmolStr` held inline: its length, then the bytes),
/// which owns nothing, so the client's drop of it frees nothing. Text longer than [`INLINE`]
/// bytes is cut at a character boundary.
pub fn inline_text(text: &str) -> [u8; 24] {
    super::header_nodes::inline_text(text)
}

#[cfg(target_os = "macos")]
pub use install::prepare_entries;
#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{Decorate, Explain, prepare};
#[cfg(any(all(windows, target_arch = "x86_64"), target_os = "macos"))]
pub use install::{NodeFns, SvgFns};

/// What the plugins know about one member row, for the log of the first rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowFacts {
    /// The server whose member list is shown: the one the server list has open
    /// (`hooks::open_server::current`).
    pub guild: Option<u64>,
    /// Its owner, when the gateway said so.
    pub owner: Option<u64>,
    pub crown_on: bool,
    pub timeouts_on: bool,
    pub timed_out: bool,
    pub platforms_on: bool,
    /// How many platforms PlatformIndicators knows the member on.
    pub platforms: usize,
    /// UserVoiceShow's badge in the member list is on.
    pub voice_on: bool,
    /// The member is in a voice channel, as far as the gateway said.
    pub in_voice: bool,
    /// What StaffTags knows of the member's rank; `None` when it is off or no server is open.
    pub staff: Option<Result<Option<Rank>, Unknown>>,
}

/// Why `user`'s row gets what it gets: one clause per plugin that is on.
pub fn explain_row(user: u64, facts: RowFacts) -> String {
    let mut why = Vec::new();
    if facts.crown_on || facts.timeouts_on {
        match facts.guild {
            None => why.push("no open server (Home, or the server list not read)".to_owned()),
            Some(guild) => why.push(format!("server {guild}")),
        }
    }
    if facts.crown_on && facts.guild.is_some() {
        why.push(match facts.owner {
            None => "owner unknown".to_owned(),
            Some(owner) if owner == user => "the owner: crown".to_owned(),
            Some(owner) => format!("not the owner ({owner})"),
        });
    }
    if !facts.crown_on {
        why.push("crown off".to_owned());
    }
    if facts.timeouts_on && facts.guild.is_some() {
        let timeout = if facts.timed_out {
            "timed out"
        } else {
            "no timeout"
        };
        why.push(timeout.to_owned());
    }
    if !facts.timeouts_on {
        why.push("timeouts off".to_owned());
    }
    why.push(if facts.platforms_on {
        format!("{} platform(s)", facts.platforms)
    } else {
        "platforms off".to_owned()
    });
    if facts.voice_on {
        why.push(
            if facts.in_voice {
                "in voice"
            } else {
                "not in voice"
            }
            .to_owned(),
        );
    }
    match facts.staff {
        None => {}
        Some(Ok(Some(rank))) => why.push(format!("staff: {}", rank.key())),
        Some(Ok(None)) => why.push("no staff".to_owned()),
        Some(Err(Unknown::Owner)) => why.push("staff: owner unknown, no tag".to_owned()),
        Some(Err(Unknown::Roles)) => why.push("staff: roles unknown, no tag".to_owned()),
    }
    why.join(", ")
}

#[cfg(any(all(windows, target_arch = "x86_64"), target_os = "macos"))]
mod install {
    use super::{ICON_SIZE, LEAF, Piece, inline_text};
    use crate::hook::HookError;
    use crate::hooks::guard::{Breaker, LogFn};
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// `builder(user_id, ..) -> node`: four registers and up to four stack words are passed on;
    /// the spare ones are the caller's own stack, which the builder never reads.
    type BuilderFn = unsafe extern "C-unwind" fn(
        u64,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> *mut c_void;
    /// `add(row, &parts) -> row`.
    type AddFn = unsafe extern "C-unwind" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type ChildNodeFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type NodeNewFn = unsafe extern "C" fn() -> *mut c_void;
    type TextColorFn = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
    type PushTextFn = unsafe extern "C" fn(*mut c_void, *const [u8; 24]) -> *mut c_void;
    /// `svg_new(out, path ptr, path len, size) -> out`.
    type SvgNewFn = unsafe extern "C" fn(*mut u8, *const u8, usize, f32) -> *mut u8;
    /// `push_svg(node, &leaf) -> node`, moving the leaf.
    type PushSvgFn = unsafe extern "C" fn(*mut c_void, *mut u8) -> *mut c_void;
    /// `style_mut(&mut node) -> *mut StyleRefinement`.
    type StyleMutFn = unsafe extern "C" fn(*mut *mut c_void) -> *mut u8;

    /// Room for the client to build a node SVG leaf in.
    #[repr(C, align(16))]
    struct Leaf([u8; LEAF]);

    /// What to draw after a member's name, from the user id.
    pub type Decorate = Box<dyn Fn(u64) -> Vec<Piece> + Send + Sync>;
    /// Why a member's row gets what it gets (the server, its owner, a timeout), for the log of the
    /// first rows.
    pub type Explain = Box<dyn Fn(u64) -> String + Send + Sync>;

    /// The client's node functions, as absolute addresses.
    #[derive(Clone, Copy, Debug)]
    pub struct NodeFns {
        pub child_node: usize,
        pub node_new: usize,
        pub text_color: usize,
        pub push_text: usize,
        /// `style_mut`; without it the tag is as wide as its text.
        pub style: Option<usize>,
        /// The node SVG leaf; without it platforms are text glyphs.
        pub svg: Option<SvgFns>,
    }

    /// The client's node SVG leaf: absolute addresses, and offsets into the leaf.
    #[derive(Clone, Copy, Debug)]
    pub struct SvgFns {
        pub new: usize,
        pub push: usize,
        /// The leaf's colour tag; the packed colour follows it.
        pub color: usize,
        pub size: usize,
    }

    impl SvgFns {
        /// Whether the leaf fits [`Leaf`] and holds its colour.
        fn fits(self) -> bool {
            self.size <= LEAF && self.color >= 4 && self.color + 8 <= self.size
        }
    }

    struct State {
        builders: [Option<BuilderFn>; BUILDERS],
        adds: [Option<AddFn>; ADDS],
        child_node: ChildNodeFn,
        node_new: NodeNewFn,
        text_color: TextColorFn,
        push_text: PushTextFn,
        style_mut: Option<StyleMutFn>,
        svg: Option<Svg>,
        decorate: Decorate,
        explain: Explain,
        log: LogFn,
        breaker: Breaker,
    }

    #[derive(Clone, Copy)]
    struct Svg {
        new: SvgNewFn,
        push: PushSvgFn,
        color: usize,
    }

    /// How many distinct members' rows are logged with [`Explain`].
    const ROWS_SAID: usize = 20;
    /// The members logged so far.
    static SAID: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

    /// One detour per call adding a name, as each may call its own copy of `add`.
    const ADDS: usize = 4;
    /// The builder, and the copies of it macOS keeps (two on Canary 2.0.102295).
    const BUILDERS: usize = 3;
    /// The most builder calls hooked.
    #[cfg(windows)]
    const SITES: usize = 8;
    /// Snowflakes from 2015 on are far above this; anything below is not a user id.
    const MIN_SNOWFLAKE: u64 = 1 << 40;

    static STATE: OnceLock<State> = OnceLock::new();
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    const LOG_FIRST_ROW: u32 = 1;
    const LOG_FIRST_MARK: u32 = 2;

    thread_local! {
        /// The user id the name builder last took on this thread, until the row adds that name.
        static BUILT_FOR: Cell<u64> = const { Cell::new(0) };
    }

    fn once(state: &State, bit: u32, line: impl FnOnce() -> String) {
        if LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            (state.log)(&line());
        }
    }

    /// Keeps what the detours call and draw with.
    ///
    /// # Safety
    /// `fns` must be the client's node functions with the signatures above.
    unsafe fn keep(
        builders: [Option<BuilderFn>; BUILDERS],
        adds: [Option<AddFn>; ADDS],
        fns: NodeFns,
        decorate: Decorate,
        explain: Explain,
        log: LogFn,
    ) -> Result<(), HookError> {
        // SAFETY: the caller's contract for each address and signature.
        let state = unsafe {
            State {
                builders,
                adds,
                child_node: std::mem::transmute::<usize, ChildNodeFn>(fns.child_node),
                node_new: std::mem::transmute::<usize, NodeNewFn>(fns.node_new),
                text_color: std::mem::transmute::<usize, TextColorFn>(fns.text_color),
                push_text: std::mem::transmute::<usize, PushTextFn>(fns.push_text),
                style_mut: fns
                    .style
                    .map(|at| std::mem::transmute::<usize, StyleMutFn>(at)),
                svg: fns.svg.filter(|svg| svg.fits()).map(|svg| Svg {
                    new: std::mem::transmute::<usize, SvgNewFn>(svg.new),
                    push: std::mem::transmute::<usize, PushSvgFn>(svg.push),
                    color: svg.color,
                }),
                decorate,
                explain,
                log,
                breaker: Breaker::new("member_nodes"),
            }
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("member nodes already prepared".into()));
        }
        Ok(())
    }

    /// Points every call of the name builder at [`builder_detour`] and every call adding the name
    /// at [`add_detour`]. Returns how many calls were pointed.
    ///
    /// # Safety
    /// `builder` must be the member name builder, `sites` `call rel32`s of it reading at most
    /// `stack_args <= 4` stack words, `adds` `call rel32`s of two-argument adds of a node to a
    /// row, and `fns` the client's node functions with the signatures above.
    #[cfg(windows)]
    #[expect(
        clippy::too_many_arguments,
        reason = "the located sites, the client's functions and the two callbacks"
    )]
    pub unsafe fn prepare(
        builder: usize,
        stack_args: usize,
        sites: &[usize],
        adds: &[usize],
        fns: NodeFns,
        decorate: Decorate,
        explain: Explain,
        log: LogFn,
    ) -> Result<usize, HookError> {
        if stack_args > 4 || sites.len() > SITES || adds.len() > ADDS {
            return Err(HookError::Detour(format!(
                "{} builder calls, {} adds, {stack_args} stack arguments: more than the hook passes on",
                sites.len(),
                adds.len()
            )));
        }
        let mut originals = [None; ADDS];
        // The adds' own targets, read before any call is pointed elsewhere.
        for (slot, &site) in originals.iter_mut().zip(adds) {
            let target = call_target(site).ok_or_else(|| {
                HookError::Detour(format!("{site:#x} is not a call rel32 of the name add"))
            })?;
            // SAFETY: the caller's contract: a two-argument add.
            *slot = Some(unsafe { std::mem::transmute::<usize, AddFn>(target) });
        }
        // SAFETY: the caller's contract for the address and its signature.
        let builder_fn = unsafe { std::mem::transmute::<usize, BuilderFn>(builder) };
        // SAFETY: the caller's contract for `fns`.
        unsafe {
            keep(
                [Some(builder_fn), None, None],
                originals,
                fns,
                decorate,
                explain,
                log,
            )
        }?;
        let mut pointed = 0;
        for &site in sites {
            // SAFETY: a `call rel32` of the builder (caller's contract); the detour takes and
            // forwards its arguments.
            let old = unsafe {
                crate::hooks::context_menu::redirect_call(
                    site,
                    builder_detour::<0> as *const () as usize,
                )
            }?;
            if old != builder {
                return Err(HookError::Detour(format!(
                    "{site:#x} called {old:#x}, not the name builder"
                )));
            }
            pointed += 1;
        }
        let detours: [usize; ADDS] = [
            add_detour::<0> as *const () as usize,
            add_detour::<1> as *const () as usize,
            add_detour::<2> as *const () as usize,
            add_detour::<3> as *const () as usize,
        ];
        for (&site, detour) in adds.iter().zip(detours) {
            // SAFETY: a `call rel32` of a two-argument add (caller's contract); the detour calls
            // that add (kept above) with both arguments.
            unsafe { crate::hooks::context_menu::redirect_call(site, detour) }?;
            pointed += 1;
        }
        Ok(pointed)
    }

    /// The target of the `call rel32` at `site`.
    #[cfg(windows)]
    fn call_target(site: usize) -> Option<usize> {
        use crate::hooks::abi::Memory;
        let mut b = [0u8; 5];
        if !crate::hooks::ProcessMemory.read(site, &mut b) || b[0] != 0xE8 {
            return None;
        }
        let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]);
        (site + 5).checked_add_signed(rel as isize)
    }

    /// Hooks the entries of the name `builders` and of the `adds`, all absolute addresses, in
    /// `set`; the caller installs it.
    ///
    /// # Safety
    /// `builders` must be the member name builder and its copies, taking register arguments only,
    /// `adds` the two-argument adds of a built name to its row, called from nowhere else, and
    /// `fns` the client's node functions.
    #[cfg(target_os = "macos")]
    pub unsafe fn prepare_entries(
        set: &mut crate::hook::HookSet,
        builders: &[usize],
        adds: &[usize],
        mut fns: NodeFns,
        decorate: Decorate,
        explain: Explain,
        log: LogFn,
    ) -> Result<(), HookError> {
        if builders.len() > BUILDERS || adds.len() > ADDS || adds.is_empty() {
            return Err(HookError::Detour(format!(
                "{} name builders and {} adds",
                builders.len(),
                adds.len()
            )));
        }
        if let Some(svg) = &mut fns.svg {
            // The leaf is returned through `x8`.
            svg.new = crate::macos::call::sret_thunk(svg.new)?;
        }
        let mut names = [None; BUILDERS];
        let detours: [BuilderFn; BUILDERS] = [
            builder_detour::<0>,
            builder_detour::<1>,
            builder_detour::<2>,
        ];
        for ((slot, &at), detour) in names.iter_mut().zip(builders).zip(detours) {
            // SAFETY: the caller's contract; the detour has the builder's ABI, and what the hook
            // gives back is called as the builder.
            *slot = Some(unsafe {
                let hook = set.add(at as *const (), detour as *const ())?;
                std::mem::transmute::<*const (), BuilderFn>(hook.original())
            });
        }
        let mut rows = [None; ADDS];
        let detours: [AddFn; ADDS] = [
            add_detour::<0>,
            add_detour::<1>,
            add_detour::<2>,
            add_detour::<3>,
        ];
        for ((slot, &at), detour) in rows.iter_mut().zip(adds).zip(detours) {
            // SAFETY: as above, for an add.
            *slot = Some(unsafe {
                let hook = set.add(at as *const (), detour as *const ())?;
                std::mem::transmute::<*const (), AddFn>(hook.original())
            });
        }
        // SAFETY: the caller's contract for `fns`, the leaf's constructor behind its thunk.
        unsafe { keep(names, rows, fns, decorate, explain, log) }
    }

    /// Notes the user id the name builder takes, then runs it with every argument as it came.
    unsafe extern "C-unwind" fn builder_detour<const COPY: usize>(
        user_id: u64,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) -> *mut c_void {
        let Some(state) = STATE.get() else {
            return std::ptr::null_mut();
        };
        let Some(builder) = state.builders[COPY] else {
            return std::ptr::null_mut();
        };
        BUILT_FOR.set(user_id);
        // SAFETY: forwards the builder's own arguments.
        unsafe { builder(user_id, a1, a2, a3, a4, a5, a6, a7) }
    }

    /// Adds the built name to the row, then PhoeCord's marks for the user the builder took.
    unsafe extern "C-unwind" fn add_detour<const SITE: usize>(
        row: *mut c_void,
        parts: *mut c_void,
    ) -> *mut c_void {
        let Some(state) = STATE.get() else {
            return row;
        };
        let Some(add) = state.adds[SITE] else {
            return row;
        };
        // SAFETY: forwards the add's own arguments.
        let row = unsafe { add(row, parts) };
        let user = BUILT_FOR.replace(0);
        if user < MIN_SNOWFLAKE || row.is_null() {
            return row;
        }
        once(state, LOG_FIRST_ROW, || {
            "member nodes: first member row built".to_owned()
        });
        state
            .breaker
            .guard(&state.log, || row, || append(state, row, user))
    }

    /// Logs, for the first [`ROWS_SAID`] members, what their row got and why.
    fn say_row(state: &State, user: u64, pieces: &[Piece]) {
        let Ok(mut said) = SAID.try_lock() else {
            return;
        };
        if said.len() >= ROWS_SAID || said.contains(&user) {
            return;
        }
        said.push(user);
        let n = said.len();
        drop(said);
        let drawn: String = pieces.iter().map(|p| p.text.as_str()).collect();
        let drawn = if drawn.trim().is_empty() {
            "nothing".to_owned()
        } else {
            format!("{:?}", drawn.trim())
        };
        (state.log)(&format!(
            "member nodes: row {n}/{ROWS_SAID} user {user}: appended {drawn} ({})",
            (state.explain)(user)
        ));
    }

    /// Appends `user`'s pieces to `row` as text nodes; returns the row's handle.
    fn append(state: &State, mut row: *mut c_void, user: u64) -> *mut c_void {
        let pieces = (state.decorate)(user);
        say_row(state, user, &pieces);
        if pieces.is_empty() {
            return row;
        }
        once(state, LOG_FIRST_MARK, || {
            format!(
                "member nodes: first marks appended ({} pieces)",
                pieces.len()
            )
        });
        for piece in pieces {
            // A piece with a hint is a node of its own, which is what gets the tooltip.
            #[cfg(windows)]
            if let (Some(svg), Some(path), Some(hint)) = (state.svg, piece.icon, &piece.hint) {
                // SAFETY: as below; the node is PhoeCord's own until the row takes it.
                let next = unsafe {
                    let node = (state.node_new)();
                    if node.is_null() {
                        break;
                    }
                    let node = push_icon(svg, node, path, piece.color);
                    if node.is_null() {
                        break;
                    }
                    let node = crate::hooks::row_mark::dress(node, &hint.text, hint.user);
                    if node.is_null() {
                        break;
                    }
                    (state.child_node)(row, node)
                };
                if next.is_null() {
                    break;
                }
                row = next;
                continue;
            }
            if let (Some(svg), Some(path)) = (state.svg, piece.icon) {
                // SAFETY: as below, on the render thread inside the row renderer.
                let next = unsafe { push_icon(svg, row, path, piece.color) };
                if next.is_null() {
                    break;
                }
                row = next;
                continue;
            }
            let boxed = state.style_mut.filter(|_| piece.gives_way);
            // The box has a gap of its own.
            let text = inline_text(if boxed.is_some() {
                piece.text.trim_start()
            } else {
                &piece.text
            });
            // SAFETY: on the render thread inside the row renderer, where the client makes its own
            // nodes; each call takes a live handle and returns one, and `push_text` moves 24 bytes
            // of an inline text that owns nothing.
            unsafe {
                let mut node = (state.node_new)();
                if node.is_null() {
                    break;
                }
                if let Some(rgba) = piece.color {
                    node = (state.text_color)(node, rgba);
                    if node.is_null() {
                        break;
                    }
                }
                node = (state.push_text)(node, &raw const text);
                if node.is_null() {
                    break;
                }
                if let Some(style_mut) = boxed {
                    node = give_way(state, style_mut, node);
                    if node.is_null() {
                        break;
                    }
                }
                let next = (state.child_node)(row, node);
                if next.is_null() {
                    break;
                }
                row = next;
            }
        }
        row
    }

    /// `node` in a box that gives way ([`super::giving_way`]); null when the client makes no node.
    ///
    /// # Safety
    /// `style_mut` must be the client's, `node` a live node handle, and the call be on the render
    /// thread while the client builds its nodes.
    unsafe fn give_way(state: &State, style_mut: StyleMutFn, mut node: *mut c_void) -> *mut c_void {
        // SAFETY: the caller's contract: each node's own `StyleRefinement`, of the layout the
        // element locators check, which [`crate::hooks::style::write`] fills only where unset.
        let write = |node: &mut *mut c_void, wanted: &crate::hooks::style::Style| unsafe {
            let style = style_mut(node);
            let written = !style.is_null() && crate::hooks::style::write(style, wanted);
            written.then_some(style)
        };
        // SAFETY: as where the client makes its own nodes; each call takes a live handle and
        // returns one.
        unsafe {
            if let Some(style) = write(&mut node, &super::whole()) {
                crate::hooks::style::set_nowrap(style);
            }
            let (mut around, mut strut) = ((state.node_new)(), (state.node_new)());
            if around.is_null() || strut.is_null() {
                return std::ptr::null_mut();
            }
            write(&mut around, &super::giving_way());
            write(&mut strut, &super::strut());
            around = (state.child_node)(around, strut);
            if around.is_null() {
                return around;
            }
            (state.child_node)(around, node)
        }
    }

    /// Adds the bundled icon at `path`, in `rgba` (`0xRRGGBBAA`), to `row` as a node SVG leaf;
    /// returns the row's handle.
    ///
    /// # Safety
    /// `svg` must hold the client's leaf functions, `row` be a live node handle, and the call be
    /// on the render thread while the client builds its nodes.
    unsafe fn push_icon(
        svg: Svg,
        row: *mut c_void,
        path: &'static str,
        rgba: Option<u32>,
    ) -> *mut c_void {
        let mut leaf = Leaf([0; LEAF]);
        let out = leaf.0.as_mut_ptr();
        // SAFETY: the caller's contract; the leaf is at least the client's size and holds the
        // colour at `color` (checked in `prepare`), and `push` moves it out, so it is not dropped
        // here.
        unsafe {
            (svg.new)(out, path.as_ptr(), path.len(), ICON_SIZE);
            if let Some(rgba) = rgba {
                out.add(svg.color).cast::<u32>().write_unaligned(1);
                out.add(svg.color + 4).cast::<u32>().write_unaligned(rgba);
            }
            (svg.push)(row, out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stand-ins for the client's functions in their arm64 shapes, noting what they are given.
    #[cfg(target_os = "macos")]
    mod client {
        use std::ffi::c_void;
        use std::sync::Mutex;

        pub static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());

        pub fn note(call: String) {
            CALLS.lock().unwrap().push(call);
        }

        /// The icon's leaf, returned through `x8`.
        #[repr(C)]
        pub struct Icon {
            head: u64,
            tint: [u32; 2],
            rest: [u64; 5],
        }

        #[inline(never)]
        pub extern "C-unwind" fn builder(user: u64, a: usize, b: usize) -> *mut c_void {
            note(format!("build {user} {a} {b}"));
            0x10 as *mut c_void
        }
        #[inline(never)]
        pub extern "C-unwind" fn copy(user: u64, a: usize, b: usize) -> *mut c_void {
            note(format!("copy {user} {a} {b}"));
            0x20 as *mut c_void
        }
        #[inline(never)]
        pub extern "C-unwind" fn add(row: *mut c_void, parts: *mut c_void) -> *mut c_void {
            note(format!("add {row:?} {parts:?}"));
            row
        }
        pub extern "C" fn child_node(row: *mut c_void, node: *mut c_void) -> *mut c_void {
            note(format!("child {row:?} {node:?}"));
            row
        }
        pub extern "C" fn node_new() -> *mut c_void {
            0x30 as *mut c_void
        }
        pub extern "C" fn text_color(node: *mut c_void, rgba: u32) -> *mut c_void {
            note(format!("color {rgba:x}"));
            node
        }
        pub unsafe extern "C" fn push_text(
            node: *mut c_void,
            text: *const [u8; 24],
        ) -> *mut c_void {
            // SAFETY: the hook's own inline text.
            note(format!(
                "text {:?}",
                unsafe { &*text } == &super::inline_text(" ")
            ));
            node
        }
        pub unsafe extern "C" fn svg_new(path: *const u8, len: usize, size: f32) -> Icon {
            // SAFETY: the hook's own path.
            let path = unsafe { std::slice::from_raw_parts(path, len) };
            note(format!("svg {} {size}", str::from_utf8(path).unwrap()));
            Icon {
                head: 7,
                tint: [0; 2],
                rest: [9; 5],
            }
        }
        pub unsafe extern "C" fn svg_push(row: *mut c_void, leaf: *const Icon) -> *mut c_void {
            // SAFETY: the leaf the hook had built.
            let leaf = unsafe { &*leaf };
            let whole = leaf.head == 7 && leaf.rest == [9; 5];
            note(format!("push {row:?} {:x?} {whole}", leaf.tint));
            row
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_row_gets_the_badge_of_who_its_name_was_built_for() {
        use phoecord_plugins::state::Quiet;
        use std::ffi::c_void;
        const IN_VOICE: u64 = 1 << 50;
        let fns = NodeFns {
            child_node: client::child_node as *const () as usize,
            node_new: client::node_new as *const () as usize,
            text_color: client::text_color as *const () as usize,
            push_text: client::push_text as *const () as usize,
            style: None,
            svg: Some(SvgFns {
                new: client::svg_new as *const () as usize,
                push: client::svg_push as *const () as usize,
                color: 8,
                size: size_of::<client::Icon>(),
            }),
        };
        let builders = [
            client::builder as *const () as usize,
            client::copy as *const () as usize,
        ];
        let adds = [client::add as *const () as usize];
        let mut set = crate::hook::HookSet::new();
        // SAFETY: the stand-ins above have the client's shapes.
        set.install_new(|set| unsafe {
            prepare_entries(
                set,
                &builders,
                &adds,
                fns,
                Box::new(|user| {
                    let badge = (user == IN_VOICE).then(|| Badge::of(Some(Quiet::Muted)));
                    pieces(badge.map(|badge| (badge, None)), &[], None, &[])
                }),
                Box::new(|_| String::new()),
                std::sync::Arc::new(|_: &str| {}),
            )
        })
        .unwrap();
        type Build = extern "C-unwind" fn(u64, usize, usize) -> *mut c_void;
        type Add = extern "C-unwind" fn(*mut c_void, *mut c_void) -> *mut c_void;
        let row = 0x40 as *mut c_void;
        // Called through pointers the optimizer does not follow, as the client's code would.
        let add = std::hint::black_box(client::add as Add);
        let drawn = |build: Option<Build>, user: u64| {
            client::CALLS.lock().unwrap().clear();
            if let Some(build) = build {
                std::hint::black_box(build)(user, 1, 2);
            }
            assert_eq!(add(row, 0x50 as *mut c_void), row);
            std::mem::take(&mut *client::CALLS.lock().unwrap())
        };
        let badge = [
            "add 0x40 0x50",
            "text true",
            "child 0x40 0x30",
            "svg icons/MicrophoneSlash.svg 14",
            "push 0x40 [1, f23f43ff] true",
        ];
        for (build, name) in [(client::builder as Build, "build"), (client::copy, "copy")] {
            let calls = drawn(Some(build), IN_VOICE);
            assert_eq!(calls[0], format!("{name} {IN_VOICE} 1 2"));
            assert_eq!(calls[1..], badge);
        }
        // Not in voice, and an add no name was built for.
        assert_eq!(drawn(Some(client::builder), 1 << 51).len(), 2);
        assert_eq!(drawn(None, 0), ["add 0x40 0x50"]);
    }

    #[test]
    fn a_row_says_why_it_got_no_crown() {
        let on = RowFacts {
            crown_on: true,
            timeouts_on: true,
            platforms_on: false,
            ..RowFacts::default()
        };
        assert_eq!(
            explain_row(7, on),
            "no open server (Home, or the server list not read), platforms off"
        );
        let known = RowFacts {
            guild: Some(5),
            ..on
        };
        assert_eq!(
            explain_row(7, known),
            "server 5, owner unknown, no timeout, platforms off"
        );
        let owner = RowFacts {
            owner: Some(7),
            timed_out: true,
            ..known
        };
        assert_eq!(
            explain_row(7, owner),
            "server 5, the owner: crown, timed out, platforms off"
        );
        assert!(explain_row(8, owner).contains("not the owner (7)"));
        let off = RowFacts {
            platforms_on: true,
            platforms: 2,
            ..RowFacts::default()
        };
        assert_eq!(
            explain_row(7, off),
            "crown off, timeouts off, 2 platform(s)"
        );
    }

    #[test]
    fn the_proxys_row_is_drawn_as_far_as_the_plugins_are_on() {
        let row = WireRow {
            owner: true,
            timed_out: true,
            platforms: vec![
                ("mobile".into(), "idle".into()),
                ("toaster".into(), "online".into()),
            ],
            tag: Some(("[Admin]".into(), 0x00FF00)),
        };
        assert!(row_pieces(&row, RowFlags::default(), None, false).is_empty());
        let on = RowFlags {
            timeouts: true,
            platforms: true,
            staff: true,
        };
        let platform = Indicator {
            platform: Platform::Mobile,
            status: Status::Idle,
        };
        let tag = Mark {
            text: "[Admin]".into(),
            color: 0x00FF00,
        };
        let badge = Badge::of(None);
        assert_eq!(
            row_pieces(&row, on, Some(badge), false),
            pieces(
                Some((badge, None)),
                &[Icon::Timeout],
                Some(&tag),
                &[platform]
            )
        );
        let none = WireRow::default();
        assert_eq!(
            row_pieces(&none, on, Some(badge), false),
            pieces(Some((badge, None)), &[], None, &[])
        );
        // The client's crown on the owner's row stands for the tag.
        assert_eq!(
            row_pieces(&row, on, None, true),
            pieces(None, &[Icon::Timeout], None, &[platform])
        );
    }

    #[test]
    fn nothing_to_show_appends_nothing() {
        assert!(pieces(None, &[], None, &[]).is_empty());
    }

    #[test]
    fn marks_lead_and_platforms_follow_in_their_colours() {
        let p = pieces(
            None,
            &[Icon::Crown, Icon::Timeout],
            None,
            &[Indicator {
                platform: Platform::Mobile,
                status: Status::Idle,
            }],
        );
        assert_eq!(p[0].text, " 👑⏱");
        assert_eq!(p[0].color, None);
        assert_eq!(p[0].icon, None);
        assert_eq!(p[1].text, "📱");
        assert_eq!(p[1].icon, Some("icons/MobilePhone.svg"));
        assert_eq!(p[1].color, Some(0xf0b2_32ff));
        // Platforms alone still get the space before them.
        let only = pieces(
            None,
            &[],
            None,
            &[Indicator {
                platform: Platform::Desktop,
                status: Status::Online,
            }],
        );
        assert_eq!(only[0].text, " ");
        assert_eq!(only[1].color, Some(0x23a5_5aff));
    }

    #[test]
    fn the_voice_badge_comes_right_after_the_name() {
        use phoecord_plugins::state::Quiet;
        let hint = Hint {
            text: "Alpha / #Lounge".into(),
            user: 7,
        };
        let p = pieces(Some((Badge::of(None), None)), &[Icon::Crown], None, &[]);
        assert_eq!(p[0].text, " ");
        assert_eq!(p[1].icon, Some("icons/VoiceNormal.svg"));
        assert_eq!(p[1].color, Some(0x23a5_5aff));
        assert_eq!(p[2].text, "👑");
        let alone = pieces(
            Some((Badge::of(Some(Quiet::Deafened)), Some(hint.clone()))),
            &[],
            None,
            &[],
        );
        assert_eq!(alone.len(), 2, "no empty marks piece");
        assert_eq!(p[1].hint, None);
        assert_eq!((&alone[0].hint, &alone[1].hint), (&None, &Some(hint)));
        assert_eq!(alone[1].icon, Some("icons/HeadphonesSlash.svg"));
        assert_eq!(alone[1].color, Some(0xf23f_43ff));
        let facts = RowFacts {
            voice_on: true,
            in_voice: true,
            ..RowFacts::default()
        };
        assert!(explain_row(7, facts).ends_with("platforms off, in voice"));
    }

    #[test]
    fn a_staff_tag_stands_between_the_marks_and_the_platforms() {
        let tag = Mark {
            text: "[Admin]".into(),
            color: 0x00FF00,
        };
        let platform = Indicator {
            platform: Platform::Mobile,
            status: Status::Online,
        };
        let texts = |pieces: Vec<Piece>| pieces.into_iter().map(|p| p.text).collect::<Vec<_>>();
        let alone = pieces(None, &[], Some(&tag), &[]);
        assert!(alone[0].gives_way);
        assert_eq!(alone[0].color, Some(0x00FF_00FF));
        assert_eq!(texts(alone), [" [Admin]"]);
        let all = pieces(None, &[Icon::Timeout], Some(&tag), &[platform]);
        assert_eq!(
            all.iter().map(|p| p.gives_way).collect::<Vec<_>>(),
            [false, true, false, false],
            "only the tag gives way"
        );
        let all = texts(all);
        assert_eq!(all[..3], [" ⏱", " [Admin]", " "]);
        assert_eq!(all.len(), 4, "then the platform");
        let owner = texts(pieces(None, &[Icon::Crown], Some(&tag), &[platform]));
        assert_eq!(owner[0], " 👑");
        assert_eq!(owner.len(), 2, "the crown, then the platform: no tag");
        // The longest tag fits a node's text.
        let longest = phoecord_plugins::staff_tags::TEXT_MAX + " []".len();
        assert!(longest <= INLINE);
        let facts = RowFacts {
            staff: Some(Err(Unknown::Roles)),
            ..RowFacts::default()
        };
        assert!(explain_row(7, facts).ends_with("roles unknown, no tag"));
    }

    /// A tag's box shrinks before the name and can go to nothing; what is in it does not shrink,
    /// but goes to the line far below.
    #[test]
    fn a_tag_gives_way_first_and_is_there_whole_or_not_at_all() {
        let style = giving_way();
        // 100 pixels missing beside a name of 200: its share is below what an `f32` can tell.
        let share = 100.0 * 200.0 / (200.0 + style.shrink.unwrap_or(1.0) * 40.0);
        assert_eq!(200.0_f32 - share, 200.0);
        assert_eq!(style.min_width, Some(Length::Px(0.0)));
        assert!(style.wrap);
        assert_eq!(style.height, Some(LINE), "the row keeps its height");
        assert_eq!((strut().shrink, whole().shrink), (Some(0.0), Some(0.0)));
    }

    #[test]
    fn node_text_is_inline_and_cut_at_a_character() {
        let t = inline_text(" 👑");
        assert_eq!(t[0], 5);
        assert_eq!(&t[1..6], " 👑".as_bytes());
        assert!(t[6..].iter().all(|b| *b == 0));
        // 6 crowns are 24 bytes: cut to 5 (20 bytes), never inside one.
        let long = inline_text(&"👑".repeat(6));
        assert_eq!(long[0], 20);
        assert!(std::str::from_utf8(&long[1..21]).is_ok());
        assert_eq!(inline_text("")[0], 0);
    }
}

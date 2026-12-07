//! AlwaysAnimate: animate what can be animated (Vencord: AlwaysAnimate).
//!
//! Ported from Vencord `src/plugins/alwaysAnimate/index.ts` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; author FieryFlames). Vencord makes every `canAnimate` of the
//! client true, so animated avatars, server icons and banners move without a hover, and also
//! animates status emojis, the server banner of discovery, gradient role colours and nameplates.
//!
//! Here (task P.46) the work is the loader's: with this plugin on at start, the picture URL hook
//! (`hooks::cdn`) passes the avatar, user banner and group chat icon builders a copy of their
//! options with animation allowed, so the client asks for the animated picture (`.gif`) of an
//! animated hash wherever it draws one. Nothing in the traffic changes, and a change needs a
//! client restart. Not ported: server icons and banners (their builders take a size and a flag,
//! not the options record, and the flag's meaning is not read yet), status emojis, gradient role
//! colours and nameplates (no hook on them yet).

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "always_animate";

pub struct AlwaysAnimate {
    manifest: Manifest,
}

impl AlwaysAnimate {
    pub fn new() -> AlwaysAnimate {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "AlwaysAnimate",
            env!("CARGO_PKG_VERSION"),
            "Animates anything that can be animated",
        );
        m.authors = vec!["FieryFlames".into()];
        m.vencord = Some("AlwaysAnimate".into());
        AlwaysAnimate { manifest: m }
    }
}

impl Default for AlwaysAnimate {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for AlwaysAnimate {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader's picture URL hook does the work; nothing in the traffic changes.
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

    #[test]
    fn it_reacts_to_nothing() {
        let p = AlwaysAnimate::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}

//! SoftwareVideoDecode: streams and cameras are decoded on the processor, not the graphics card.
//!
//! On some AMD and Intel graphics cards a stream shows green or flashing pictures when the
//! card's own video decoder plays it, and the client has no switch for it: Voice & Video only
//! turns OpenH264 on or off, and the media engine's decoder choice reads no setting. With this
//! plugin on, the loader changes one branch in the media engine (`discord_media_core.dll`) as it
//! loads, so that every received video decoder is built the way the engine builds one for a codec
//! it has no hardware decoder for: with the software decoder alone
//! (`phoecord-loader/src/hooks/video_decode.rs`, `phoecord_sigs::video_decode`). The engine's own
//! log (`libdiscord.log`) then says `Video decoder selected` with a software decoder (`wmf-sw`,
//! `dav1d`, `libvpx`) for each stream. H265 also has the engine's direct DXVA HEVC decoder, which
//! that branch does not reach; the loader turns it off with the engine's own environment switch
//! (`LIBDISCORD_MEDIA_DIRECT_HEVC_DECODE=0`) before the engine starts.
//!
//! The processor works harder for a big stream, and a codec with no software decoder on the
//! computer (HEVC without Microsoft's HEVC extension) cannot be shown, so the engine asks for
//! another codec as it does when a decoder fails. The plugin is only the switch and reacts to no
//! traffic; it takes effect when the client starts. Windows only.
//!
//! `[plugins.software_video_decode]`, off by default, no settings.

// DISCORD-BUG: streams are green or flash on some cards and the client has no setting to decode on the processor; remove when it has one or such streams look right with this plugin off (docs/DISCORD-BUGS.md).

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "software_video_decode";

pub struct SoftwareVideoDecode {
    manifest: Manifest,
}

impl SoftwareVideoDecode {
    pub fn new() -> SoftwareVideoDecode {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "SoftwareVideoDecode",
            env!("CARGO_PKG_VERSION"),
            "Decode streams and cameras on the processor instead of the graphics card",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        SoftwareVideoDecode { manifest: m }
    }
}

impl Default for SoftwareVideoDecode {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SoftwareVideoDecode {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader's patch of the media engine does the work; nothing in the traffic changes.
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
    fn it_is_a_switch_only() {
        let p = SoftwareVideoDecode::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }
}

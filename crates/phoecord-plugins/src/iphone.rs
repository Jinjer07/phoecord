//! Whether the client is Discord on an iPhone (`phoecord dev phone`), for the plugins that prepare
//! data for a client's own rules.
//!
//! The iPhone runs Discord's old client (React Native), whose rules are not Phoenix's. `IDENTIFY`
//! names the app, not which of the two clients is in it, so what a plugin does here has to be
//! harmless in Phoenix too.

use phoecord_core::{Event, EventKind};
use std::sync::atomic::{AtomicBool, Ordering};

const IDENTIFY: i64 = 2;

/// What the last `IDENTIFY` said. `false` until one was seen: a PhoeCord started while Discord
/// runs knows it only once Discord connects anew.
#[derive(Default)]
pub struct Iphone(AtomicBool);

impl Iphone {
    /// Whether [`Iphone::see`] needs `event`: for `Plugin::wants`.
    pub fn wants(event: &EventKind) -> bool {
        matches!(event, EventKind::Send { op: IDENTIFY })
    }

    /// Reads an `IDENTIFY`; other events are passed over.
    pub fn see(&self, event: &Event<'_>) {
        if let Event::Send {
            op: IDENTIFY,
            payload,
        } = event
        {
            let os = payload.str_at(&["d", "properties", "os"]);
            self.0.store(os == Some("iOS"), Ordering::Relaxed);
        }
    }

    pub fn is(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What clients other than the iPhone's say in `properties.os`, and one that says nothing known.
#[cfg(test)]
pub(crate) const OTHERS: [&str; 5] = ["Windows", "Mac OS X", "Linux", "Android", ""];

/// An `IDENTIFY` from `os`, given to `plugin`.
#[cfg(test)]
pub(crate) fn identify(plugin: &dyn phoecord_core::Plugin, os: &str) {
    assert!(plugin.wants(&EventKind::Send { op: IDENTIFY }));
    let mut payload = crate::testutil::j(&format!(
        r#"{{"op":2,"d":{{"properties":{{"os":"{os}"}}}}}}"#
    ));
    let event = Event::Send {
        op: IDENTIFY,
        payload: &mut payload,
    };
    let verdict = plugin.on_event(&mut crate::testutil::Rec::default(), event);
    assert_eq!(verdict, phoecord_core::Verdict::Pass);
}

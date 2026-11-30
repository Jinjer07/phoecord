//! The pictures to show instead of the client's own (task 2.3.8): a user's banner and an avatar
//! decoration. The picture URL hook of the loader reads [`shared_pictures`]; no built-in plugin
//! fills it yet, only the loader from `[plugins.picture_hook]`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

/// The longest URL accepted.
pub const MAX_URL: usize = 2048;

/// Replacement picture URLs: banners by user id, decorations by the decoration's asset.
#[derive(Debug, Default)]
pub struct PictureOverrides {
    banners: RwLock<HashMap<u64, String>>,
    decorations: RwLock<HashMap<String, String>>,
}

/// An `https` URL with a host part, no spaces or control characters, at most [`MAX_URL`] bytes.
fn usable(url: &str) -> bool {
    url.len() <= MAX_URL
        && url.strip_prefix("https://").is_some_and(|r| !r.is_empty())
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl PictureOverrides {
    /// Shows `url` as `user`'s banner. `false`: the URL is not accepted.
    pub fn set_banner(&self, user: u64, url: &str) -> bool {
        let ok = usable(url);
        if ok {
            self.banners
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(user, url.to_string());
        }
        ok
    }

    pub fn banner(&self, user: u64) -> Option<String> {
        self.banners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&user)
            .cloned()
    }

    /// Shows `url` for the decoration `asset`. `false`: no asset or the URL is not accepted.
    pub fn set_decoration(&self, asset: &str, url: &str) -> bool {
        let ok = !asset.is_empty() && usable(url);
        if ok {
            self.decorations
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(asset.to_string(), url.to_string());
        }
        ok
    }

    pub fn decoration(&self, asset: &str) -> Option<String> {
        self.decorations
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(asset)
            .cloned()
    }

    pub fn is_empty(&self) -> bool {
        self.banners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
            && self
                .decorations
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
    }
}

/// The overrides of this process, which the picture URL hook reads.
pub fn shared_pictures() -> Arc<PictureOverrides> {
    static SHARED: OnceLock<Arc<PictureOverrides>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_banner_and_a_decoration_are_kept_by_their_keys() {
        let p = PictureOverrides::default();
        assert!(p.is_empty());
        assert!(p.set_banner(7, "https://example.org/b.png"));
        assert!(p.set_decoration("a_asset", "https://example.org/d.png"));
        assert!(!p.is_empty());
        assert_eq!(p.banner(7).as_deref(), Some("https://example.org/b.png"));
        assert_eq!(p.banner(8), None);
        assert_eq!(
            p.decoration("a_asset").as_deref(),
            Some("https://example.org/d.png")
        );
        assert_eq!(p.decoration("other"), None);
    }

    #[test]
    fn only_clean_https_urls_are_accepted() {
        let p = PictureOverrides::default();
        let long = format!("https://example.org/{}", "a".repeat(MAX_URL));
        for bad in [
            "",
            "https://",
            "http://example.org/a.png",
            "file:///c:/a.png",
            "https://example.org/a b.png",
            "https://example.org/a\n.png",
            long.as_str(),
        ] {
            assert!(!p.set_banner(7, bad), "{bad:?}");
            assert!(!p.set_decoration("a", bad), "{bad:?}");
        }
        assert!(!p.set_decoration("", "https://example.org/a.png"));
        assert!(p.is_empty());
    }
}

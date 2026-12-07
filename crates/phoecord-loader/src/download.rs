//! Saving a Discord attachment to the Downloads folder (task P.49, DirectFileDownload), as
//! Vencord's native `saveAttachment` hands it to Electron's download manager.
//!
//! Only `https` links of Discord's attachment hosts are taken (Vencord's `ALLOWED_HOSTS`:
//! `cdn.discordapp.com`, `media.discordapp.net`). The file is written on a thread of its own,
//! straight to disk, so a large video does not hold the plugin chain; [`start`] answers with the
//! path at once. A file that cannot be fetched whole is removed. The request carries no
//! credentials and follows no redirects.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Vencord's `ALLOWED_HOSTS`.
pub const HOSTS: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];
/// The largest file saved (Discord's own upload limit is lower).
pub const MAX_FILE: u64 = 2 << 30;
/// How long one download may take.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Whether `url` may be downloaded: `https`, one of [`HOSTS`], no spaces or control characters.
pub fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    HOSTS.contains(&host.to_ascii_lowercase().as_str())
        && !url.chars().any(|c| c.is_control() || c == ' ')
}

/// `name` as a Windows file name: no folders, no reserved characters, no trailing dots or
/// spaces, not a device name; `attachment` when nothing is left.
pub fn file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if device {
        out.insert(0, '_');
    }
    if out.trim().is_empty() {
        "attachment".into()
    } else {
        out.chars().take(200).collect()
    }
}

/// A path in `dir` for `name` that no file has: `name`, else `stem (1).ext`, `stem (2).ext`…
pub fn unique(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..10_000)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// The Downloads folder: `%USERPROFILE%\Downloads` (or `$HOME/Downloads`) when it exists, else
/// the temporary folder.
pub fn downloads() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join("Downloads"))
        .filter(|d| d.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

fn fetch_to(url: &str, path: &Path) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .proxy(None)
        .build()
        .into();
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut reader = resp.body_mut().with_config().limit(MAX_FILE).reader();
    std::io::copy(&mut reader, &mut file).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())
}

/// Starts saving `url` as `name` in the Downloads folder; the path it will have, or `None` when
/// the link is refused.
pub fn start(url: &str, name: &str) -> Option<String> {
    if !allowed(url) {
        return None;
    }
    let path = unique(&downloads(), &file_name(name));
    // Claim the name now, so two downloads at once get two names.
    std::fs::File::create(&path).ok()?;
    let (url, at) = (url.to_string(), path.clone());
    std::thread::spawn(move || {
        if let Err(e) = fetch_to(&url, &at) {
            let _ = std::fs::remove_file(&at);
            crate::log::Logger::from_env().log(&format!("DirectFileDownload: not saved ({e})"));
        }
    });
    Some(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_discords_attachment_hosts_over_https() {
        assert!(allowed(
            "https://cdn.discordapp.com/attachments/1/2/a.png?ex=1"
        ));
        assert!(allowed(
            "https://MEDIA.discordapp.net/attachments/1/2/a.mp4"
        ));
        assert!(!allowed("http://cdn.discordapp.com/attachments/1/2/a.png"));
        assert!(!allowed("https://cdn.discordapp.com.evil.example/a.png"));
        assert!(!allowed("https://example.com/cdn.discordapp.com/a.png"));
        assert!(!allowed("https://cdn.discordapp.com/a b.png"));
    }

    #[test]
    fn names_are_made_safe_and_unique() {
        assert_eq!(file_name("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(file_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(file_name("con.txt"), "_con.txt");
        assert_eq!(file_name("COM1"), "_COM1");
        assert_eq!(file_name("report. "), "report");
        assert_eq!(file_name(""), "attachment");
        let dir = std::env::temp_dir().join(format!("phoecord-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique(&dir, "a.png"), dir.join("a.png"));
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        std::fs::write(dir.join("a (1).png"), b"x").unwrap();
        assert_eq!(unique(&dir, "a.png"), dir.join("a (2).png"));
        std::fs::write(dir.join("noext"), b"x").unwrap();
        assert_eq!(unique(&dir, "noext"), dir.join("noext (1)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

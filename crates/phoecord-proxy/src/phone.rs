//! A phone's way into the proxy (iOS, the network way of `docs/phase-5/ai/ios-facts.md`): a listener
//! of its own on the computer's address in the local network. The usual listener ([`crate::server`])
//! still serves this computer only.
//!
//! The phone opens a link with a secret key, new at every start. The first address that does is the
//! phone until PhoeCord stops: no other gets in, even with the link. It may use the proxy for
//! Discord's hosts only. The phone's Wi-Fi gets an automatic proxy configuration (PAC) under the same
//! key, so only Discord's traffic comes here, and with the computer off the phone goes direct.
//!
//! The link and the configuration travel over plain HTTP: `SECURITY.md` says what that means.

use crate::ca::{Authority, CONSTRAINED_TO};
use crate::rest::{Body, empty, full};
use crate::server;
use crate::{Proxy, mic_relay};
use anyhow::{Context, Result, ensure};
use hyper::body::Incoming;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, OnceLock};
use tokio::net::TcpListener;

/// No `0`, `1`, `l` or `o`: the key may be typed by hand. 32 letters, 5 bits each.
const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
/// 130 bits.
const KEY_LEN: usize = 26;

/// Who may come in: the key, and the first phone that showed it. Both live in memory only. No
/// `Debug`, so that the key cannot slip into a log.
pub struct Door {
    key: String,
    phone: OnceLock<IpAddr>,
}

impl Door {
    /// A door with a new key.
    pub fn new() -> Result<Door> {
        Ok(Door {
            key: new_key()?,
            phone: OnceLock::new(),
        })
    }

    /// The page to open on the phone. It holds the key: for the user's eyes, never for a log.
    pub fn link(&self, listen: SocketAddr) -> String {
        format!("http://{listen}/{}/", self.key)
    }

    /// What a path asks for, when it begins with the key.
    fn wanted<'a>(&self, path: &'a str) -> Option<&'a str> {
        let (key, rest) = path.strip_prefix('/')?.split_once('/')?;
        same(key.as_bytes(), self.key.as_bytes()).then_some(rest)
    }

    /// `ip` showed the key: whether it is the phone, which the first one to do so becomes.
    fn admit(&self, ip: IpAddr) -> bool {
        let phone = *self.phone.get_or_init(|| {
            tracing::info!("phone: {ip} showed the key and is the phone until PhoeCord stops");
            ip
        });
        if phone != ip {
            tracing::warn!("phone: refused {ip}: it has the link, but {phone} came first");
        }
        phone == ip
    }

    fn admitted(&self, ip: IpAddr) -> bool {
        self.phone.get() == Some(&ip)
    }
}

fn new_key() -> Result<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0u8; KEY_LEN];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("no random numbers for the phone's key"))?;
    Ok(bytes
        .iter()
        .map(|b| LETTERS[usize::from(b % 32)] as char)
        .collect())
}

/// Compared without an early exit on the first differing byte.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// An address of a home network: never one of the internet.
fn is_local(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4.is_private() || v4.is_link_local())
}

/// This computer's address in the local network: the one its default route leaves by. Nothing is
/// sent. With a VPN on this may be the VPN's.
pub fn own_address() -> Result<IpAddr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    s.connect((Ipv4Addr::new(192, 0, 2, 1), 9))
        .context("this computer is in no network")?;
    Ok(s.local_addr()?.ip())
}

/// Listen for the phone on `ip`, which has to be an address of a local network: neither all of the
/// computer's addresses at once nor a public one.
pub async fn bind(ip: IpAddr, port: u16) -> Result<TcpListener> {
    ensure!(is_local(&ip), "{ip} is not an address in a local network");
    Ok(TcpListener::bind((ip, port)).await?)
}

/// `AA:BB:...` as the iPhone shows it, to compare the certificate that arrived with this one.
pub fn fingerprint(ca: &Authority) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, &ca.ca_der);
    let hex: Vec<String> = hash.as_ref().iter().map(|b| format!("{b:02X}")).collect();
    hex.join(":")
}

pub async fn serve(app: Arc<Proxy>, listener: TcpListener, door: Arc<Door>) -> Result<()> {
    app.spawn_timers();
    let own = listener.local_addr()?;
    loop {
        let (sock, peer) = server::next_connection(|| listener.accept()).await;
        if !is_local(&peer.ip()) {
            continue;
        }
        sock.set_nodelay(true).ok();
        let (app, door) = (app.clone(), door.clone());
        tokio::spawn(async move {
            let svc = service_fn(move |req| {
                let answer = front(&app, &door, own, req, peer);
                std::future::ready(Ok::<_, Infallible>(answer))
            });
            if let Err(e) = http1::Builder::new()
                .serve_connection(TokioIo::new(sock), svc)
                .with_upgrades()
                .await
            {
                tracing::debug!("phone connection: {e}");
            }
        });
    }
}

fn status(code: StatusCode) -> Response<Body> {
    let mut r = Response::new(empty());
    *r.status_mut() = code;
    r
}

fn page(kind: &'static str, body: impl Into<bytes::Bytes>) -> Response<Body> {
    let mut r = Response::new(full(body));
    let h = r.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn front(
    app: &Arc<Proxy>,
    door: &Door,
    own: SocketAddr,
    req: Request<Incoming>,
    peer: SocketAddr,
) -> Response<Body> {
    if req.method() == Method::CONNECT {
        return connect(app, door, req, peer);
    }
    // Nothing else of the usual listener is here: no identity, no dev console.
    if req.method() != Method::GET || req.uri().authority().is_some() {
        return status(StatusCode::NOT_FOUND);
    }
    let Some(wanted) = door.wanted(req.uri().path()) else {
        return status(StatusCode::NOT_FOUND);
    };
    let answer = match wanted {
        "" => page("text/html; charset=utf-8", steps(door, own, &app.ca)),
        "phoecord.crt" => page("application/x-x509-ca-cert", app.ca.ca_der.to_vec()),
        "proxy.pac" => page(
            "application/x-ns-proxy-autoconfig",
            pac(&app.cfg().intercept, own),
        ),
        _ => return status(StatusCode::NOT_FOUND),
    };
    // Another one with the link gets the answer of a wrong key.
    if !door.admit(peer.ip()) {
        return status(StatusCode::NOT_FOUND);
    }
    answer
}

fn connect(
    app: &Arc<Proxy>,
    door: &Door,
    req: Request<Incoming>,
    peer: SocketAddr,
) -> Response<Body> {
    if !door.admitted(peer.ip()) {
        tracing::warn!("phone: refused {}: it is not the phone", peer.ip());
        return status(StatusCode::FORBIDDEN);
    }
    let Some(auth) = req.uri().authority().cloned() else {
        return status(StatusCode::BAD_REQUEST);
    };
    let host = auth.host().to_string();
    // Not a proxy for anything else: this computer's own ports are out of reach too.
    if auth.port_u16() != Some(443) || !is_discord(&host) {
        return status(StatusCode::FORBIDDEN);
    }
    let app = app.clone();
    tokio::spawn(mic_relay::CLIENT.scope(peer, async move {
        let io = match hyper::upgrade::on(req).await {
            Ok(u) => TokioIo::new(u),
            Err(e) => return tracing::debug!("CONNECT upgrade failed: {e}"),
        };
        let result = if app.cfg().intercepts(&host) {
            server::mitm(app, io, host.clone()).await
        } else {
            match app.upstream_route() {
                Ok(route) => server::tunnel(io, &host, 443, route).await,
                Err(e) => Err(e),
            }
        };
        if let Err(e) = result {
            tracing::debug!("phone: {host}: {e:#}");
        }
    }));
    Response::new(empty())
}

/// Whether `host` is one the CA may sign for.
fn is_discord(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    CONSTRAINED_TO.iter().any(|d| {
        host.strip_suffix(d)
            .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
    })
}

/// The proxy configuration: the hosts PhoeCord opens up come here, everything else goes direct, and
/// so do those when nobody answers here.
fn pac(intercept: &[String], own: SocketAddr) -> String {
    let safe = |p: &&String| {
        p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-*".contains(&b))
    };
    let tests: Vec<String> = intercept
        .iter()
        .filter(safe)
        .filter(|p| is_discord(p))
        .map(|p| format!("shExpMatch(host, \"{}\")", p.to_ascii_lowercase()))
        .collect();
    let any = if tests.is_empty() {
        "false".to_string()
    } else {
        tests.join(" ||\n      ")
    };
    format!(
        "function FindProxyForURL(url, host) {{\n  host = host.toLowerCase();\n  if ({any})\n    return \"PROXY {own}; DIRECT\";\n  return \"DIRECT\";\n}}\n"
    )
}

/// The page with the steps. In English only while this is a trial (`phoecord dev phone`).
fn steps(door: &Door, own: SocketAddr, ca: &Authority) -> String {
    let link = door.link(own);
    let print = fingerprint(ca);
    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>PhoeCord on this iPhone</title>
<style>:root{{color-scheme:light dark}}body{{font:17px/1.5 system-ui;margin:0 auto;max-width:36em;padding:1.2em}}li{{margin:.8em 0}}code{{font-size:.85em;overflow-wrap:anywhere;user-select:all;-webkit-user-select:all}}</style>
</head><body>
<h1>PhoeCord on this iPhone</h1>
<p>A trial. Discord stays as it is; its traffic goes through PhoeCord on your computer, which can read it. Do this only in a Wi-Fi network you trust.</p>
<ol>
<li><a href="phoecord.crt">Download the certificate</a> and allow it.</li>
<li>Settings, General, VPN &amp; Device Management: open the profile. Under More Details its SHA-256 fingerprint has to be the one on the computer's screen. Then install it.<br><code>{print}</code></li>
<li>Settings, General, About, Certificate Trust Settings: switch the PhoeCord certificate on. Without this step Discord loads forever.</li>
<li>Settings, Wi-Fi, the (i) beside this network, Configure Proxy, Automatic. The URL:<br><code>{link}proxy.pac</code></li>
<li>Close Discord completely and open it again.</li>
</ol>
<p>To undo it: Configure Proxy, Off; then remove the profile.</p>
</body></html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Paths};
    use phoecord_plugin_runtime::Chain;
    use std::path::PathBuf;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("phoecord-phone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_first_phone_is_the_only_one() {
        let door = Door::new().unwrap();
        let (first, second): (IpAddr, IpAddr) = (
            "192.168.1.20".parse().unwrap(),
            "192.168.1.21".parse().unwrap(),
        );
        assert!(!door.admitted(first));
        assert!(door.admit(first));
        assert!(!door.admit(second), "even with the link");
        assert!(door.admitted(first) && !door.admitted(second));
        assert!(door.admit(first), "the phone reads its configuration again");
    }

    #[test]
    fn every_start_has_a_new_key() {
        let (a, b) = (Door::new().unwrap().key, Door::new().unwrap().key);
        assert_ne!(a, b);
        assert_eq!(a.len(), KEY_LEN);
        assert!(a.bytes().all(|c| LETTERS.contains(&c)));
    }

    #[test]
    fn only_the_whole_key_opens() {
        let d = Door::new().unwrap();
        let k = d.key.clone();
        assert_eq!(d.wanted(&format!("/{k}/")), Some(""));
        assert_eq!(d.wanted(&format!("/{k}/proxy.pac")), Some("proxy.pac"));
        for bad in [
            "/".to_string(),
            "//proxy.pac".into(),
            format!("/{k}"),
            format!("/{}/", &k[1..]),
            format!("/{k}x/"),
        ] {
            assert_eq!(d.wanted(&bad), None, "{bad}");
        }
    }

    #[test]
    fn local_networks_and_discord_only() {
        let ip = |s: &str| is_local(&s.parse().unwrap());
        assert!(ip("192.168.1.20") && ip("10.0.0.2") && ip("172.20.10.2"));
        assert!(!ip("8.8.8.8") && !ip("0.0.0.0") && !ip("127.0.0.1") && !ip("::"));
        assert!(is_discord("discord.com") && is_discord("Gateway.Discord.gg."));
        assert!(!is_discord("notdiscord.com") && !is_discord("discord.com.example.org"));
        assert!(!is_discord("127.0.0.1") && !is_discord("localhost"));
    }

    #[test]
    fn the_configuration_names_discord_and_falls_back() {
        let own = "192.168.1.5:18464".parse().unwrap();
        let mut hosts = Config::default().intercept;
        hosts.push("example.com".into());
        hosts.push("x\").discord.com".into());
        let p = pac(&hosts, own);
        assert!(p.contains("shExpMatch(host, \"discord.com\")"), "{p}");
        assert!(p.contains("\"gateway-*.discord.gg\""), "{p}");
        assert!(p.contains("PROXY 192.168.1.5:18464; DIRECT"), "{p}");
        assert!(!p.contains("example.com") && !p.contains("x\""), "{p}");
        assert!(pac(&[], own).contains("if (false)"));
    }

    async fn ask(addr: SocketAddr, request: &str) -> String {
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(request.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let n = tokio::time::timeout(std::time::Duration::from_secs(5), c.read(&mut b))
                .await
                .expect("an answer")
                .unwrap();
            assert_ne!(n, 0, "closed without an answer");
            head.push(b[0]);
        }
        String::from_utf8(head).unwrap()
    }

    /// Over a real socket on this computer's own local address; skipped where there is none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_phone_gets_in_with_the_key_and_to_discord_only() {
        let Some(ip) = own_address().ok().filter(is_local) else {
            eprintln!("skipped: no local network");
            return;
        };
        let dir = folder("listener");
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let app = Proxy::new(paths, Config::default(), Chain::default(), false).unwrap();
        let door = Arc::new(Door::new().unwrap());
        let listener = bind(ip, 0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(app, listener, door.clone()));

        let get = |path: String| format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n");
        let to = |host: &str| format!("CONNECT {host} HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert!(ask(addr, &to("discord.com:443")).await.contains(" 403 "));
        for closed in ["/", server::IDENTITY_PATH, "/__phoecord/dev/stream"] {
            assert!(ask(addr, &get(closed.into())).await.contains(" 404 "));
        }
        let missing = get(format!("/{}/other", door.key));
        assert!(ask(addr, &missing).await.contains(" 404 "));
        assert!(!door.admitted(ip));

        let pac = ask(addr, &get(format!("/{}/proxy.pac", door.key))).await;
        assert!(pac.contains(" 200 ") && pac.contains("x-ns-proxy-autoconfig"));
        assert!(ask(addr, &to("discord.com:443")).await.contains(" 200 "));
        for other in ["example.com:443", "discord.com:80", "127.0.0.1:443"] {
            assert!(ask(addr, &to(other)).await.contains(" 403 "), "{other}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The same socket, with another phone let in before: the link alone is worth nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_second_phone_is_refused_with_the_link() {
        let Some(ip) = own_address().ok().filter(is_local) else {
            eprintln!("skipped: no local network");
            return;
        };
        let dir = folder("second");
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let app = Proxy::new(paths, Config::default(), Chain::default(), false).unwrap();
        let door = Arc::new(Door::new().unwrap());
        assert!(door.admit("192.0.2.7".parse().unwrap()));
        let listener = bind(ip, 0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(app, listener, door.clone()));
        let page = format!("GET /{}/ HTTP/1.1\r\nHost: {addr}\r\n\r\n", door.key);
        assert!(ask(addr, &page).await.contains(" 404 "));
        let discord = "CONNECT discord.com:443 HTTP/1.1\r\nHost: discord.com:443\r\n\r\n";
        assert!(ask(addr, discord).await.contains(" 403 "));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn never_listens_on_every_address() {
        for ip in ["0.0.0.0", "8.8.8.8", "::"] {
            assert!(bind(ip.parse().unwrap(), 0).await.is_err());
        }
    }
}

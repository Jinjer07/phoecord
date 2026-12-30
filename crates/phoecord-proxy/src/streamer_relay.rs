//! StreamerModeOnStream's way to the client on macOS (P.73, #1657): the plugin runs here, the
//! switch is in the client. The loader there subscribes with `streamer.sub` once it has the
//! client's switch; [`StreamerRelay`] pushes it what the plugin asks for (`streamer.push`). With no
//! loader subscribed the plugin is refused, as on a host without the client.
//!
//! Several clients can share one proxy: a wish goes to the loader of the client whose traffic the
//! plugin saw ([`crate::mic_relay::CLIENT`]), since that client's user started the stream.

use crate::ipc::reply_to;
use phoecord_loader::ipc::Msg;
use phoecord_transport::streamer_mode::StreamerModeSink;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

/// One client's `streamer.sub` connection.
struct Loader {
    id: u64,
    pid: Option<u32>,
    /// What to switch to next; a newer wish replaces one not sent yet.
    wish: Option<bool>,
}

#[derive(Default)]
struct State {
    loaders: Vec<Loader>,
    last: u64,
}

impl State {
    /// The loader of process `from`. With no way to tell, only one that is alone.
    fn target(&mut self, from: Option<u32>) -> Option<&mut Loader> {
        let alone = self.loaders.len() == 1;
        self.loaders.iter_mut().find(|l| {
            let unknown = from.is_none() || l.pid.is_none();
            (from.is_some() && l.pid == from) || (alone && unknown)
        })
    }
}

pub struct StreamerRelay {
    state: Mutex<State>,
    changed: Condvar,
    process_of: fn(SocketAddr) -> Option<u32>,
}

/// The proxy's relay.
pub fn shared() -> Arc<StreamerRelay> {
    static RELAY: OnceLock<Arc<StreamerRelay>> = OnceLock::new();
    RELAY
        .get_or_init(|| Arc::new(StreamerRelay::new(crate::peer::process_of)))
        .clone()
}

impl StreamerRelay {
    fn new(process_of: fn(SocketAddr) -> Option<u32>) -> StreamerRelay {
        StreamerRelay {
            state: Mutex::default(),
            changed: Condvar::new(),
            process_of,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pushes the wishes for process `pid` on `writer` until that breaks or the same client
    /// subscribes again; a keep-alive every `tick`. Returns why it ended.
    pub fn serve<W: Write>(&self, writer: &mut W, pid: Option<u32>, tick: Duration) -> String {
        let me = {
            let mut s = self.state();
            s.last += 1;
            let id = s.last;
            s.loaders.retain(|l| l.pid != pid);
            s.loaders.push(Loader {
                id,
                pid,
                wish: None,
            });
            id
        };
        self.changed.notify_all();
        let end = loop {
            let on = {
                let idle = |s: &mut State| s.loaders.iter().any(|l| l.id == me && l.wish.is_none());
                let (mut s, _) = self
                    .changed
                    .wait_timeout_while(self.state(), tick, idle)
                    .unwrap_or_else(PoisonError::into_inner);
                let Some(loader) = s.loaders.iter_mut().find(|l| l.id == me) else {
                    break "streamer push: the client subscribed again".to_string();
                };
                loader.wish.take()
            };
            if let Err(e) = reply_to(writer, &Msg::StreamerPush { on }) {
                break format!("streamer push: write failed: {e}");
            }
        };
        self.state().loaders.retain(|l| l.id != me);
        end
    }
}

impl StreamerModeSink for StreamerRelay {
    fn set(&self, _plugin: &str, on: bool) -> Result<(), String> {
        // Looked up before the lock: it reads the system's connection table.
        let from = crate::mic_relay::CLIENT
            .try_with(|peer| (self.process_of)(*peer))
            .ok()
            .flatten();
        let mut s = self.state();
        let loader = s
            .target(from)
            .ok_or("no loader in this client has its streamer mode switch")?;
        loader.wish = Some(on);
        drop(s);
        self.changed.notify_all();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_loader::ipc::decode_line;

    /// Keeps the lines written, and breaks once it has `left` more.
    struct Lines(Arc<Mutex<Vec<Msg>>>, usize);

    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.1 == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.1 -= 1;
            let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
            self.0.lock().unwrap().push(decode_line(line).unwrap());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn until(what: impl Fn() -> bool) {
        for _ in 0..2_000 {
            if what() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("it did not come");
    }

    #[test]
    fn a_wish_reaches_the_loader_and_is_refused_without_one() {
        let relay = Arc::new(StreamerRelay::new(|_| None));
        assert!(relay.set("p", true).is_err());
        let got = Arc::new(Mutex::new(Vec::new()));
        let (serving, lines) = (relay.clone(), got.clone());
        let loader = std::thread::spawn(move || {
            serving.serve(&mut Lines(lines, 2), Some(7), Duration::from_secs(60))
        });
        until(|| !relay.state().loaders.is_empty());
        relay.set("p", true).unwrap();
        until(|| got.lock().unwrap().len() == 1);
        relay.set("p", false).unwrap();
        until(|| got.lock().unwrap().len() == 2);
        relay.set("p", true).unwrap();
        assert!(loader.join().unwrap().contains("write failed"));
        let push = |on| Msg::StreamerPush { on: Some(on) };
        assert_eq!(*got.lock().unwrap(), [push(true), push(false)]);
        assert!(relay.set("p", true).is_err(), "it is gone");
    }

    #[test]
    fn a_quiet_connection_is_kept_alive() {
        let relay = StreamerRelay::new(|_| None);
        let got = Arc::new(Mutex::new(Vec::new()));
        relay.serve(&mut Lines(got.clone(), 1), None, Duration::from_millis(1));
        assert_eq!(*got.lock().unwrap(), [Msg::StreamerPush { on: None }]);
    }

    #[test]
    fn a_wish_goes_only_to_the_client_that_streams() {
        let loader = |id, pid| Loader {
            id,
            pid,
            wish: None,
        };
        let mut s = State {
            loaders: vec![loader(1, Some(10)), loader(2, Some(20))],
            last: 2,
        };
        assert_eq!(s.target(Some(20)).map(|l| l.id), Some(2));
        assert!(s.target(Some(30)).is_none());
        assert!(s.target(None).is_none(), "two, and no way to tell");
        s.loaders.pop();
        assert_eq!(s.target(None).map(|l| l.id), Some(1));
        assert!(s.target(Some(30)).is_none(), "another known client");
        s.loaders = vec![loader(3, None)];
        assert_eq!(s.target(Some(30)).map(|l| l.id), Some(3));
    }
}

//! VoicePing on macOS (arm64, #1657): the socket calls of Phoenix's voice engine, for the
//! keepalives it exchanges with the voice server ([`crate::voice_ping`]).
//!
//! The engine is `libdiscord_media_core.dylib`, in the client's own process. It sends its packets
//! with `sendto` and takes them in with `recvfrom` or `recvmsg`, each through one slot of its
//! `__got` (Canary 2.0.102346). Those three slots are swapped, so nobody else's sockets are
//! touched: every other image calls through slots of its own. An engine in a process of its own
//! (`Discord Helper (Media Engine)`) is out of reach: the library never comes, nothing is hooked.
//!
//! Each hook makes the engine's own call with the engine's own arguments and returns its result,
//! and costs a packet one comparison of its length; with VoicePing's `others` the header of each
//! incoming voice packet is noted too ([`crate::voice_quality`]). The bypass's fake packets are Windows only.

use super::{mach, microphone, volume};
use crate::hooks::skip;
use crate::log::Logger;
use crate::voice_ping::{self, Kind};
use libc::{c_int, c_void, msghdr, size_t, sockaddr, socklen_t, ssize_t};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

type SendTo = unsafe extern "C" fn(
    c_int,
    *const c_void,
    size_t,
    c_int,
    *const sockaddr,
    socklen_t,
) -> ssize_t;
type RecvFrom = unsafe extern "C" fn(
    c_int,
    *mut c_void,
    size_t,
    c_int,
    *mut sockaddr,
    *mut socklen_t,
) -> ssize_t;
type RecvMsg = unsafe extern "C" fn(c_int, *mut msghdr, c_int) -> ssize_t;

/// The keepalive in a packet of eight bytes.
///
/// # Safety
/// `packet` is null or readable for `len` bytes.
#[inline]
unsafe fn keepalive(packet: *const c_void, len: usize) -> Option<(Kind, u32)> {
    if len != 8 || packet.is_null() {
        return None;
    }
    // SAFETY: 8 readable bytes (caller's contract); no alignment is asked of them.
    voice_ping::packet(unsafe { packet.cast::<[u8; 8]>().read_unaligned() })
}

/// `len` bytes came in on `socket`: an answer is matched with its request.
///
/// # Safety
/// As [`keepalive`].
#[inline]
unsafe fn note_answer(socket: c_int, packet: *const c_void, len: usize) {
    // SAFETY: forwarded from the caller.
    if let Some((Kind::Answer, number)) = unsafe { keepalive(packet, len) } {
        voice_ping::shared().answered(socket as usize, number, voice_ping::clock());
    }
}

/// VoicePing's `others` is on: the headers of the voice packets that come in are noted.
static OTHERS: AtomicBool = AtomicBool::new(false);

/// Starts noting the voice packets that come in (VoicePing's `others`).
pub fn note_voices() {
    OTHERS.store(true, Ordering::Relaxed);
}

/// `len` bytes came in: a voice packet's RTP header, while `others` is on.
///
/// # Safety
/// As [`keepalive`].
#[inline]
unsafe fn note_voice(packet: *const c_void, len: usize) {
    if len < 12 || packet.is_null() || !OTHERS.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: 12 readable bytes (caller's contract); no alignment is asked of them.
    let head = unsafe { packet.cast::<[u8; 12]>().read_unaligned() };
    if let Some(rtp) = crate::voice_quality::rtp(&head) {
        let now = crate::voice_quality::clock_us();
        crate::voice_quality::shared()
            .get_or_insert_with(Default::default)
            .packet(rtp, now);
    }
}

/// `got` bytes came in on `socket`, the first `len` of them at `packet`.
///
/// # Safety
/// As [`keepalive`].
#[inline]
unsafe fn note_incoming(socket: c_int, packet: *const c_void, len: usize, got: ssize_t) {
    let Ok(got) = usize::try_from(got) else {
        return;
    };
    // SAFETY: forwarded from the caller.
    unsafe {
        if got == 8 {
            note_answer(socket, packet, len.min(got));
        } else {
            note_voice(packet, len.min(got));
        }
    }
}

unsafe extern "C" fn send_to(
    socket: c_int,
    buf: *const c_void,
    len: size_t,
    flags: c_int,
    to: *const sockaddr,
    to_len: socklen_t,
) -> ssize_t {
    // SAFETY: the arguments are the engine's own, valid as `sendto` asks. Noted before the call,
    // which sets `errno` last.
    unsafe {
        if let Some((Kind::Request, number)) = keepalive(buf, len) {
            voice_ping::shared().sent(socket as usize, number, voice_ping::clock());
        }
        (libc::sendto as SendTo)(socket, buf, len, flags, to, to_len)
    }
}

unsafe extern "C" fn recv_from(
    socket: c_int,
    buf: *mut c_void,
    len: size_t,
    flags: c_int,
    from: *mut sockaddr,
    from_len: *mut socklen_t,
) -> ssize_t {
    // SAFETY: the arguments are the engine's own, valid as `recvfrom` asks; it wrote `got` bytes
    // to `buf`. After a failed call nothing runs that could change `errno`.
    unsafe {
        let got = (libc::recvfrom as RecvFrom)(socket, buf, len, flags, from, from_len);
        note_incoming(socket, buf, len, got);
        got
    }
}

unsafe extern "C" fn recv_msg(socket: c_int, msg: *mut msghdr, flags: c_int) -> ssize_t {
    // SAFETY: the arguments are the engine's own, valid as `recvmsg` asks (a message with its
    // buffers); it wrote `got` bytes to them, of which only those in the first are read.
    unsafe {
        let got = (libc::recvmsg as RecvMsg)(socket, msg, flags);
        if got > 0
            && let Some(m) = msg.as_ref()
            && m.msg_iovlen > 0
            && let Some(first) = m.msg_iov.as_ref()
        {
            note_incoming(socket, first.iov_base, first.iov_len, got);
        }
        got
    }
}

/// What each slot holds and what it gets.
fn hooks() -> [(&'static str, usize, usize); 3] {
    [
        (
            "sendto",
            libc::sendto as SendTo as usize,
            send_to as SendTo as usize,
        ),
        (
            "recvfrom",
            libc::recvfrom as RecvFrom as usize,
            recv_from as RecvFrom as usize,
        ),
        (
            "recvmsg",
            libc::recvmsg as RecvMsg as usize,
            recv_msg as RecvMsg as usize,
        ),
    ]
}

/// The one place in `slots` that holds `function`: an import dyld has filled in.
fn slot_of(slots: &[usize], function: usize) -> Option<usize> {
    let mut places = slots
        .iter()
        .enumerate()
        .filter(|(_, held)| **held == function);
    let (at, _) = places.next()?;
    places.next().is_none().then_some(at)
}

/// Swaps the word at `slot` from `old` to `new`.
///
/// # Safety
/// `slot` is an import slot of an image that stays loaded, and `new` has its function's signature.
unsafe fn swap(slot: usize, old: usize, new: usize) -> Result<(), &'static str> {
    // SAFETY: a plain query of the system's page size.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let first = (slot & !(page - 1)) as u64;
    let protect = |rights| {
        // SAFETY: the page of this process's own image that holds the slot; it stays readable.
        let kr = unsafe { mach::mach_vm_protect(mach::task(), first, page as u64, 0, rights) };
        kr == mach::KERN_SUCCESS
    };
    if !protect(mach::VM_PROT_READ | mach::VM_PROT_WRITE | mach::VM_PROT_COPY) {
        return Err("cannot make the import table writable");
    }
    // SAFETY: eight aligned bytes of a mapped image (caller's contract), written atomically: a
    // thread that calls through the slot meanwhile reads the old or the new one.
    let swapped = unsafe { AtomicUsize::from_ptr(slot as *mut usize) }
        .compare_exchange(old, new, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok();
    if !protect(mach::VM_PROT_READ) {
        return Err("cannot make the import table read-only again");
    }
    swapped.then_some(()).ok_or("an import slot has changed")
}

/// Puts the hooks into `slots`, an image's `__got`: all three or none.
///
/// # Safety
/// The slots are an image's that stays loaded for the life of the process, filled in by dyld.
unsafe fn install(slots: &[AtomicUsize]) -> Result<(), String> {
    let held: Vec<usize> = slots.iter().map(|s| s.load(Ordering::SeqCst)).collect();
    let mut found = Vec::with_capacity(3);
    for (name, original, hook) in hooks() {
        let at = slot_of(&held, original).ok_or_else(|| format!("no one slot of {name}"))?;
        found.push((slots[at].as_ptr() as usize, original, hook));
    }
    for (done, &(slot, original, hook)) in found.iter().enumerate() {
        // SAFETY: the slot of that very import, and a hook with its signature.
        if let Err(e) = unsafe { swap(slot, original, hook) } {
            // This one may be in too: its table could not be closed again.
            for &(slot, original, hook) in &found[..=done] {
                // SAFETY: as above; a slot that does not hold the hook is left alone.
                let _ = unsafe { swap(slot, hook, original) };
            }
            return Err(e.into());
        }
    }
    Ok(())
}

/// Waits for the engine and puts the hooks in.
fn run() -> Result<(), String> {
    let (code, _) = microphone::wait_for_engine()?;
    // SAFETY: an address in the engine's code, which `wait_for_engine` keeps loaded.
    let slots = unsafe { volume::import_slots(code) }.ok_or("the engine has no import table")?;
    // SAFETY: `wait_for_engine` has waited for the load to end, so dyld has filled the slots in.
    unsafe { install(slots) }
}

/// Starts noting the keepalives (VoicePing is on), on a thread of its own. Out until a live test
/// (`skip::not_run_on_mac`).
pub fn watch(log: &Logger) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if skip::skipped("patches") {
        return;
    }
    if let Some(why) = skip::not_run_on_mac("voice_ping") {
        return log.log(&format!("voice ping: off ({why})"));
    }
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("phoecord-voice-flow".into())
        .spawn(|| {
            let log = Logger::from_env();
            match panic::catch_unwind(AssertUnwindSafe(run)) {
                Ok(Ok(())) => log.log("voice ping: the voice engine's keepalives are noted"),
                Ok(Err(e)) => log.log(&format!("voice ping: no ping ({e})")),
                Err(_) => log.log("voice ping: no ping (the install panicked)"),
            }
        });
    match started {
        Ok(_) => log.log("voice ping: waiting for the voice engine"),
        Err(e) => log.log(&format!("voice ping: no ping (no thread: {e})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::os::fd::AsRawFd;

    /// A page of its own, as `__DATA_CONST` is: the slots are written through the protection.
    fn table(words: &[usize]) -> &'static [AtomicUsize] {
        // SAFETY: a fresh private page, filled, then made read-only; never unmapped.
        unsafe {
            let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
            let at = libc::mmap(
                std::ptr::null_mut(),
                page,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            assert_ne!(at, libc::MAP_FAILED);
            std::ptr::copy_nonoverlapping(words.as_ptr(), at.cast(), words.len());
            assert_eq!(libc::mprotect(at, page, libc::PROT_READ), 0);
            std::slice::from_raw_parts(at.cast(), words.len())
        }
    }

    fn held(table: &[AtomicUsize]) -> Vec<usize> {
        table.iter().map(|s| s.load(Ordering::SeqCst)).collect()
    }

    #[test]
    fn the_three_slots_are_swapped_and_no_other() {
        let [send, from, msg] = hooks();
        let slots = table(&[7, from.1, 9, send.1, msg.1]);
        // SAFETY: a table of this test's own.
        unsafe { install(slots) }.unwrap();
        assert_eq!(held(slots), [7, from.2, 9, send.2, msg.2]);
    }

    #[test]
    fn a_missing_or_doubled_import_changes_nothing() {
        let [send, from, msg] = hooks();
        for words in [vec![send.1, from.1, 9], vec![send.1, from.1, msg.1, send.1]] {
            let slots = table(&words);
            // SAFETY: as above.
            assert!(unsafe { install(slots) }.is_err());
            assert_eq!(held(slots), words);
        }
    }

    /// A voice packet is noted only while `others` is on, by its header alone.
    #[test]
    fn a_members_voice_is_followed_while_others_is_on() {
        const SSRC: u32 = 0x00C0_FFEE;
        const USER: u64 = 990_000_000_000_000_021;
        let come = |from: u16| {
            for seq in from..from + 60 {
                let mut packet = [0u8; 20];
                packet[..2].copy_from_slice(&[0x80, crate::voice_quality::OPUS]);
                packet[2..4].copy_from_slice(&seq.to_be_bytes());
                packet[4..8].copy_from_slice(&(u32::from(seq) * 960).to_be_bytes());
                packet[8..12].copy_from_slice(&SSRC.to_be_bytes());
                // SAFETY: a buffer of this frame.
                unsafe { note_incoming(-1, packet.as_ptr().cast(), packet.len(), 20) };
            }
        };
        let heard = || {
            // Two seconds on: a step of the count is over.
            let now = crate::voice_quality::clock_us() / 1_000 + 2_000;
            let mut calls = crate::voice_quality::shared();
            calls.as_mut().and_then(|calls| calls.member(USER, now))
        };
        crate::voice_quality::hear(
            crate::voice_quality::shared().get_or_insert_with(Default::default),
            crate::voice_quality::Said::Sends {
                user: USER,
                ssrc: SSRC,
            },
        );
        come(1);
        assert!(heard().is_none(), "off");
        note_voices();
        come(100);
        assert!(heard().is_some());
        // SAFETY: nothing is read of a failed call or an empty packet.
        unsafe {
            note_incoming(-1, std::ptr::null(), 64, -1);
            note_incoming(-1, std::ptr::null(), 64, 20);
        }
    }

    /// A request out through the engine's `sendto`, its answer back through both ways in.
    #[test]
    fn a_keepalive_on_a_real_socket_is_a_sample() {
        let (client, server) = (
            UdpSocket::bind("127.0.0.1:0").unwrap(),
            UdpSocket::bind("127.0.0.1:0").unwrap(),
        );
        client.connect(server.local_addr().unwrap()).unwrap();
        server.connect(client.local_addr().unwrap()).unwrap();
        let socket = client.as_raw_fd();
        for (number, message) in [(1u8, false), (2, true)] {
            let request = [0x13, 0x37, 0xca, 0xfe, 0, 0, 0, number];
            // SAFETY: a connected socket, so no address; buffers of this frame.
            let sent =
                unsafe { send_to(socket, request.as_ptr().cast(), 8, 0, std::ptr::null(), 0) };
            assert_eq!(sent, 8);
            let mut got = [0; 8];
            assert_eq!(server.recv(&mut got).unwrap(), 8);
            assert_eq!(got, request);
            server
                .send(&[0x13, 0x37, 0xf0, 0x0d, 0, 0, 0, number])
                .unwrap();
            let mut answer = [0u8; 64];
            // SAFETY: a buffer of this frame, and a message that holds it.
            let len = unsafe {
                if message {
                    let mut part = libc::iovec {
                        iov_base: answer.as_mut_ptr().cast(),
                        iov_len: answer.len(),
                    };
                    let mut msg: msghdr = std::mem::zeroed();
                    (msg.msg_iov, msg.msg_iovlen) = (&mut part, 1);
                    recv_msg(socket, &mut msg, 0)
                } else {
                    let none = std::ptr::null_mut();
                    recv_from(socket, answer.as_mut_ptr().cast(), 64, 0, none, none.cast())
                }
            };
            assert_eq!(len, 8);
            // Matched: the same answer finds no request any more.
            let (socket, now) = (socket as usize, voice_ping::clock());
            assert!(!voice_ping::shared().answered(socket, number.into(), now));
        }
        assert!(voice_ping::shared().reading(voice_ping::clock()).is_some());
    }
}

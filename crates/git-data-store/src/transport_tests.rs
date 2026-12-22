// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What is the transport's alone: its TLS, how long it waits, the redirects it
//! follows, and where it can be called from.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustls::{ServerConfig, ServerConnection, StreamOwned};
use tempfile::tempdir;

use crate::testing::{
    digits, fetched, refresh, store, thief, tls, writes, Server, Stream, When, MAY_WRITE, TRUSTED,
};
use crate::transport::{Connection, Service, TEST_WAIT};
use crate::Error;

/// How long this test's waits are, where it waits for them to run out.
const WAIT: Duration = Duration::from_secs(2);

type Tls = StreamOwned<ServerConnection, TcpStream>;

/// A server over TLS, as GitHub's is, which first does `then` with each
/// connection.
fn server<S: Stream + 'static>(
    config: &Arc<ServerConfig>,
    then: impl Fn(Tls) -> io::Result<S> + Send + Sync + 'static,
) -> Server {
    let config = config.clone();
    Server::start_with(Box::new(move |mut stream| {
        let mut connection = ServerConnection::new(config.clone()).map_err(io::Error::other)?;
        while connection.is_handshaking() {
            connection.complete_io(&mut stream)?;
        }
        Ok(Box::new(then(StreamOwned::new(connection, stream))?))
    }))
}

fn https(server: &Server) -> String {
    format!("https://localhost:{}/data.git", server.port)
}

#[test]
fn a_certificate_that_does_not_hold_is_told_apart() {
    let (untrusted, _) = tls();
    let unknown = server(&untrusted, Ok);
    let trusted = server(&TRUSTED.0, Ok);
    let for_another_name = https(&trusted).replace("localhost", "127.0.0.1");
    for url in [https(&unknown), for_another_name] {
        let root = tempdir().unwrap();
        let error = refresh(&store(root.path(), &url)).unwrap_err();
        assert!(matches!(error, Error::Certificate(_)), "{url}: {error:?}");
    }
}

/// TLS that fails for another reason says nothing of the server's certificate:
/// a network's sign-in page, in plain HTTP, and a server's alert that it shares
/// no cipher with us.
#[test]
fn tls_that_fails_otherwise_is_unreachable() {
    let page = b"HTTP/1.1 302 Found\r\nLocation: http://sign.in.invalid/\r\n\r\n";
    for answer in [page.as_slice(), &[21, 3, 3, 0, 2, 2, 40]] {
        let server = Server::start_with(Box::new(move |mut stream| {
            let _ = stream.read(&mut [0; 4096])?;
            stream.write_all(answer)?;
            Err(io::Error::other("not TLS"))
        }));
        let root = tempdir().unwrap();
        let error = refresh(&store(root.path(), &https(&server))).unwrap_err();
        assert!(matches!(error, Error::Unreachable(_)), "{error:?}");
    }
}

#[test]
fn a_connection_lost_or_stalled_is_unreachable() {
    const DROPS: u8 = 1;
    const HEARS_THEN_DROPS: u8 = 2;
    const STALLS: u8 = 3;
    let does = Arc::new(AtomicU8::new(0));
    let doing = does.clone();
    let server = server(&TRUSTED.0, move |mut stream| {
        match doing.load(Ordering::Relaxed) {
            DROPS => return Err(io::Error::other("dropped")),
            HEARS_THEN_DROPS => {
                let _ = stream.read(&mut [0; 4096])?;
                return Err(io::Error::other("dropped"));
            }
            STALLS => sleep(Duration::from_secs(20)),
            _ => {}
        }
        Ok(stream)
    });
    let (store, _root) = fetched(&https(&server));
    TEST_WAIT.set(WAIT);
    for how in [DROPS, HEARS_THEN_DROPS, STALLS] {
        does.store(how, Ordering::Relaxed);
        let start = Instant::now();
        let error = refresh(&store).unwrap_err();
        assert!(matches!(error, Error::Unreachable(_)), "{how}: {error:?}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}

/// A connection that passes on little at a time.
struct Slow(Tls, Arc<AtomicUsize>);

impl Slow {
    fn part(&self) -> usize {
        match self.1.load(Ordering::Relaxed) {
            0 => usize::MAX,
            part => {
                sleep(Duration::from_millis(5));
                part
            }
        }
    }
}

impl Read for Slow {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let count = into.len().min(self.part());
        self.0.read(&mut into[..count])
    }
}

impl Write for Slow {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes.len().min(self.part());
        let count = self.0.write(&bytes[..count])?;
        self.0.flush()?;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Megabytes each way, which take longer than a wait: what is limited is each
/// wait, and not the whole. The last megabytes of the push are in buffers once
/// the store has written them, and take longer to send than a wait for an answer.
#[test]
fn a_slow_network_is_given_time() {
    let part = Arc::new(AtomicUsize::new(0));
    let slow = part.clone();
    let server = server(&TRUSTED.0, move |tls| Ok(Slow(tls, slow.clone())));
    let (store, _root) = fetched(&https(&server));
    TEST_WAIT.set(WAIT);

    let text = digits(8 << 20);
    part.store(4 << 10, Ordering::Relaxed);
    let start = Instant::now();
    let commit = store.apply(MAY_WRITE, &writes(&[("large", &text)]), "Large");
    assert_eq!(server.head(), commit.unwrap());
    assert!(start.elapsed() > 2 * WAIT, "too fast to show anything");

    let start = Instant::now();
    let (copy, _root) = fetched(&https(&server));
    assert!(start.elapsed() > 2 * WAIT, "too fast to show anything");
    assert!(copy.read("large").unwrap()[0].text == text);
}

/// Every way of reaching a server, redirected to another one before and after
/// the token is given: nothing is sent there. The first server is `127.0.0.1`,
/// and the second the same machine by another name, also with a user name that
/// reads as the first one's address; or the same host, by another port.
#[test]
fn a_redirect_to_another_server_is_not_given_the_token() {
    for when in [When::AtOnce, When::OnceGivenTheToken] {
        for to in ["localhost", "127.0.0.1:1%2Fx@localhost", "127.0.0.1"] {
            let server = Server::start();
            let (copy, root) = fetched(&server.url());
            let (port, heard) = thief();
            server.redirect_to(&format!("http://{to}:{port}"), when);
            let clone = store(&root.path().join("clone"), &server.url());
            let save = writes(&[("a.json", "{}")]);
            for (what, error) in [
                ("clone", refresh(&clone).unwrap_err()),
                ("fetch", refresh(&copy).unwrap_err()),
                ("ask", copy.changed_elsewhere(MAY_WRITE).unwrap_err()),
                ("push", copy.apply(MAY_WRITE, &save, "").unwrap_err()),
            ] {
                assert!(matches!(error, Error::Other(_)), "{what}: {error:?}");
                assert!(error.why().contains("redirects to another"), "{error}");
            }
            assert!(heard.lock().unwrap().is_empty(), "{when:?} to {to}");
        }
    }
}

/// Git's servers look for git's name, so git's requests keep it, whatever an
/// API is asked as.
#[test]
fn gits_requests_name_themselves_as_git() {
    let (port, heard) = thief();
    let address = format!("http://127.0.0.1:{port}/data.git");
    let mut connection = Connection::new(&address, MAY_WRITE).unwrap();
    assert!(connection.ask(Service::Fetch).is_err());
    let head = heard.lock().unwrap()[0].to_lowercase();
    assert!(
        head.contains("user-agent: git/2.0 (git-data-store)\r\n"),
        "{head}"
    );
}

/// As GitHub answers for a repository that was renamed: for every step, and
/// the pack goes to where the first answer led.
#[test]
fn a_redirect_within_the_server_is_followed() {
    let server = server(&TRUSTED.0, |mut tls| {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            tls.read_exact(&mut byte)?;
            head.push(byte[0]);
        }
        let text = String::from_utf8_lossy(&head);
        if let Some(rest) = text.strip_prefix("GET /renamed.git") {
            let target = rest.split(' ').next().unwrap();
            write!(
                tls,
                "HTTP/1.1 301 Moved Permanently\r\nLocation: /data.git{target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            tls.flush()?;
            return Err(io::Error::other("redirected"));
        }
        assert!(!text.contains("renamed.git"), "{text}");
        Ok(Replayed(io::Cursor::new(head), tls))
    });
    let (store, _root) = fetched(&https(&server).replace("data.git", "renamed.git"));
    let save = writes(&[("a.json", "{}")]);
    let commit = store.apply(MAY_WRITE, &save, "Pushed").unwrap();
    assert_eq!(server.head(), commit);
    Server::move_on(&server.repo());
    assert!(store.changed_elsewhere(MAY_WRITE).unwrap());
    refresh(&store).unwrap();
}

/// A connection whose beginning was read already.
struct Replayed(io::Cursor<Vec<u8>>, Tls);

impl Read for Replayed {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self.0.read(into)? {
            0 => self.1.read(into),
            count => Ok(count),
        }
    }
}

impl Write for Replayed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.1.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.1.flush()
    }
}

/// Tauri runs a command as a task of tokio's, where a runtime can't be waited
/// on.
#[test]
fn the_store_can_be_used_within_tokio() {
    let server = Server::start();
    let url = server.url();
    let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
    let command = async move {
        let (store, _root) = fetched(&url);
        store.apply(MAY_WRITE, &writes(&[("a.json", "{}")]), "Pushed")
    };
    let commit = runtime.block_on(runtime.spawn(command)).unwrap().unwrap();
    assert_eq!(server.head(), commit);
}

/// A server over TLS whose certificate holds for as many connections as the
/// number it answers is set to, and then does not.
fn trusted_then_untrusted() -> (Server, Arc<AtomicUsize>) {
    let (untrusted, _) = tls();
    let trusted_left = Arc::new(AtomicUsize::new(usize::MAX));
    let left = trusted_left.clone();
    let server = Server::start_with(Box::new(move |mut stream| {
        // The server's connections come one at a time.
        let trusted = left.load(Ordering::Relaxed);
        left.store(trusted.saturating_sub(1), Ordering::Relaxed);
        let config = match trusted {
            0 => untrusted.clone(),
            _ => TRUSTED.0.clone(),
        };
        let mut connection = ServerConnection::new(config).map_err(io::Error::other)?;
        while connection.is_handshaking() {
            connection.complete_io(&mut stream)?;
        }
        Ok(Box::new(StreamOwned::new(connection, stream)))
    }));
    (server, trusted_left)
}

/// A pack's request that could not connect, as its server's certificate does
/// not hold there, sent nothing: the push is not in doubt (git-data-store#31).
/// Each request has a connection of its own here, so the refs are asked for
/// over one, and the pack sent over another.
#[test]
fn a_pack_that_never_connected_is_not_in_doubt() {
    let (server, trusted_left) = trusted_then_untrusted();
    let (store, _root) = fetched(&https(&server));
    crate::testing::keep(
        &store,
        None,
        &writes(&[("one.json", "1")]),
        "one.json",
        "1",
        None,
    )
    .unwrap();
    trusted_left.store(1, Ordering::Relaxed);
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(matches!(error, Error::Certificate(_)), "{error:?}");
    assert!(!store.waiting().unwrap().in_doubt);
}

/// A pack's request answered with a redirect, after all of it was sent, is
/// in doubt: the redirect is not followed, so no request after it, which
/// here could not connect, says that nothing was sent (git-data-store#31).
#[test]
fn a_pack_redirected_is_in_doubt() {
    let (server, trusted_left) = trusted_then_untrusted();
    let (store, _root) = fetched(&https(&server));
    crate::testing::keep(
        &store,
        None,
        &writes(&[("one.json", "1")]),
        "one.json",
        "1",
        None,
    )
    .unwrap();
    // The refs and the pack; a request that followed the redirect would not
    // connect.
    trusted_left.store(2, Ordering::Relaxed);
    server.redirect_next_push();
    let error = store.send(MAY_WRITE).unwrap_err();
    assert!(!matches!(error, Error::NotTaken(_)), "{error:?}");
    assert!(store.waiting().unwrap().in_doubt, "{error:?}");
}

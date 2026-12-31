// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A git server over HTTP for the tests: `git http-backend` (git's own CGI)
//! behind a small HTTP/1.1 server, one thread a connection and one request a
//! connection. It answers a token as GitHub does: one it does not know is a
//! 401, and one that may only read is a 403 for a push. Everything in it is
//! made up.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;

use rcgen::{generate_simple_self_signed, CertifiedKey};
use rustls::pki_types::PrivateKeyDer;
use rustls::ServerConfig;
use tempfile::{tempdir, TempDir};

use crate::{Changeset, Error, Files, GitStore, Replay, Replayed, Saved, Settings, StoredFile};

pub const MAY_WRITE: &str = "may-write";
pub const MAY_READ: &str = "may-read";

/// What the first commit's files hold.
pub const FIRST: &str = "{\"made_up\": true}\n";

pub trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// What is done to each connection before HTTP is spoken over it.
pub type Accept = Box<dyn Fn(TcpStream) -> io::Result<Box<dyn Stream>> + Send + Sync>;

/// Run once, with a push's pack all there. Answers whether to take the push,
/// or to hang up without a word.
type Once = Box<dyn FnOnce() -> bool + Send>;

struct Shared {
    root: TempDir,
    accept: Accept,
    before_push: Mutex<Option<Once>>,
    /// Run once, before the next push's refs are said.
    before_push_refs: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// What the next push's pack is answered with, in place of git's answer.
    push_status: Mutex<Option<&'static str>>,
    /// How the next push's report ends, other than whole.
    ending: Mutex<Option<Ending>>,
    /// Whether the next push's pack is answered with a redirect to itself.
    redirect_push: AtomicBool,
    redirect: Mutex<Option<(String, When)>>,
    /// Whether every request is refused with its own `Authorization` header.
    repeat_authorization: AtomicBool,
    /// How many bytes the last push was.
    pushed: AtomicUsize,
}

/// How a push's report ends, other than whole: given up on at its end, as
/// band 3, with why; cut off there, the connection closed short of the
/// length the answer said it would be; or never begun, the connection closed
/// with no answer at all.
#[derive(Clone, Copy)]
enum Ending {
    GiveUp(&'static str),
    Cut,
    Unanswered,
}

/// When a server set to redirect does so: for any request, or only for one
/// that brought a token it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    AtOnce,
    OnceGivenTheToken,
}

pub struct Server {
    pub port: u16,
    shared: Arc<Shared>,
}

impl Server {
    /// A server of two repositories: `data.git`, with a commit of some
    /// files, and `empty.git`. Its threads end with the test's process.
    pub fn start() -> Server {
        Server::start_with(Box::new(|stream| Ok(Box::new(stream))))
    }

    pub fn start_with(accept: Accept) -> Server {
        let root = tempdir().unwrap();
        for name in ["data.git", "empty.git"] {
            let repo = root.path().join(name);
            git(
                &repo,
                &["init", "--quiet", "--bare", "--initial-branch=main"],
            );
            git(&repo, &["config", "http.receivepack", "true"]);
            // Or git tidies its packs in the background after a push, under a test's `fsck`.
            git(&repo, &["config", "receive.autogc", "false"]);
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server {
            port: listener.local_addr().unwrap().port(),
            shared: Arc::new(Shared {
                root,
                accept,
                before_push: Mutex::new(None),
                before_push_refs: Mutex::new(None),
                push_status: Mutex::new(None),
                ending: Mutex::new(None),
                redirect_push: AtomicBool::new(false),
                redirect: Mutex::new(None),
                repeat_authorization: AtomicBool::new(false),
                pushed: AtomicUsize::new(0),
            }),
        };
        let files = [
            "README.md",
            "records/2020/one.json",
            "records/2021/two.json",
        ];
        commit(
            &server.repo(),
            &files.map(|path| (path, FIRST)),
            FILE,
            "The first",
        );
        let shared = server.shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = shared.clone();
                thread::spawn(move || {
                    // A client that hangs up early is the client's affair.
                    let _ = (shared.accept)(stream).and_then(|s| answer(s, &shared));
                });
            }
        });
        server
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/data.git", self.port)
    }

    pub fn repo(&self) -> PathBuf {
        self.shared.root.path().join("data.git")
    }

    /// The branch moves on by one commit of one file, without a push.
    pub fn move_on(repo: &Path) -> String {
        Server::change(repo, &[("elsewhere.json", "{}")])
    }

    /// The same, of these files.
    pub fn change(repo: &Path, files: &[(&str, &str)]) -> String {
        commit(repo, files, FILE, "Made elsewhere")
    }

    /// The same, of a link to somewhere.
    pub fn link(repo: &Path, path: &str, to: &Path) -> String {
        let to = to.to_str().unwrap();
        commit(repo, &[(path, to)], LINK, "Linked")
    }

    pub fn head(&self) -> String {
        git(&self.repo(), &["rev-parse", "refs/heads/main"])
    }

    /// Run something once, when the next push's pack has arrived: after the
    /// client was told where the branch is, and before git looks at it again.
    pub fn before_next_push(&self, run: impl FnOnce() -> bool + Send + 'static) {
        *self.shared.before_push.lock().unwrap() = Some(Box::new(run));
    }

    /// Run something once, before the next push is told where the branches
    /// are: after anything the client asked the server before it.
    pub fn before_next_push_refs(&self, run: impl FnOnce() + Send + 'static) {
        *self.shared.before_push_refs.lock().unwrap() = Some(Box::new(run));
    }

    /// Answer the next push's pack with an HTTP status, and not take it. The
    /// words say back its `Authorization` header.
    pub fn answer_next_push(&self, status: &'static str) {
        *self.shared.push_status.lock().unwrap() = Some(status);
    }

    /// Take the next push, and end its report with git's fatal error (band
    /// 3), after it has said so.
    pub fn give_up_after_next_report(&self, why: &'static str) {
        *self.shared.ending.lock().unwrap() = Some(Ending::GiveUp(why));
    }

    /// Do what git does with the next push, and cut the connection before
    /// its report's end, after git has said whether it took it.
    pub fn cut_next_report(&self) {
        *self.shared.ending.lock().unwrap() = Some(Ending::Cut);
    }

    /// Do what git does with the next push, and hang up without a word of
    /// its answer: the push is taken, and the client can't know it.
    pub fn take_next_push_unanswered(&self) {
        *self.shared.ending.lock().unwrap() = Some(Ending::Unanswered);
    }

    /// Answer the next push's pack, all of which has arrived, with a redirect
    /// to the same address, and not take it.
    pub fn redirect_next_push(&self) {
        self.shared.redirect_push.store(true, Ordering::Relaxed);
    }

    /// How many bytes the last push was.
    pub fn pushed(&self) -> usize {
        self.shared.pushed.load(Ordering::Relaxed)
    }

    /// Answer every request with a redirect to the same path at `server`.
    pub fn redirect_to(&self, server: &str, when: When) {
        *self.shared.redirect.lock().unwrap() = Some((server.to_string(), when));
    }

    /// Refuse every request, saying back its `Authorization` header, which
    /// no server should.
    pub fn repeat_authorization(&self) {
        self.shared
            .repeat_authorization
            .store(true, Ordering::Relaxed);
    }

    /// Have every push refused by a hook, which says why.
    pub fn refuse_pushes(&self, why: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hook = self.repo().join("hooks/pre-receive");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\necho '{why}' >&2\nexit 1\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Run git itself in a repository, made if it is not there, and answer what it
/// says. Nobody's own configuration of it is read.
pub fn git(repo: &Path, arguments: &[&str]) -> String {
    feed_git(repo, arguments, b"")
}

pub fn feed_git(repo: &Path, arguments: &[&str], input: &[u8]) -> String {
    std::fs::create_dir_all(repo).unwrap();
    let mut git = Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(arguments)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    git.stdin.take().unwrap().write_all(input).unwrap();
    let said = git.wait_with_output().unwrap();
    assert!(said.status.success(), "git {arguments:?}: {said:?}");
    String::from_utf8(said.stdout)
        .unwrap()
        .trim_end()
        .to_string()
}

/// A file's mode, as git writes it.
const FILE: &str = "100644";
const LINK: &str = "120000";

/// Commit some files to a bare repository's branch, over those it has.
fn commit(repo: &Path, files: &[(&str, &str)], mode: &str, message: &str) -> String {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let mut commit = format!(
        "commit refs/heads/main\ncommitter Elsewhere <elsewhere@example.invalid> {now} +0000\n\
         data {}\n{message}\n",
        message.len()
    );
    if repo.join("refs/heads/main").exists() {
        commit.push_str("from refs/heads/main^0\n");
    }
    for (path, text) in files {
        commit.push_str(&format!(
            "M {mode} inline {path}\ndata {}\n{text}\n",
            text.len()
        ));
    }
    feed_git(repo, &["fast-import", "--quiet"], commit.as_bytes());
    git(repo, &["rev-parse", "refs/heads/main"])
}

fn answer(stream: Box<dyn Stream>, shared: &Shared) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let method = words.next().unwrap_or_default().to_string();
    let target = words.next().unwrap_or_default().to_string();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));

    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut line = String::new();
        stream.read_line(&mut line)?;
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    let header = |name: &str| {
        let found = headers.iter().find(|(n, _)| n == name);
        found.map_or("", |(_, value)| value.as_str())
    };

    let mut body = Vec::new();
    if header("transfer-encoding").eq_ignore_ascii_case("chunked") {
        loop {
            let mut size = String::new();
            stream.read_line(&mut size)?;
            let size = u64::from_str_radix(size.trim(), 16).map_err(io::Error::other)?;
            (&mut stream).take(size).read_to_end(&mut body)?;
            stream.read_line(&mut String::new())?;
            if size == 0 {
                break;
            }
        }
    }

    let out = stream.get_mut();
    let pushes = target.contains("git-receive-pack");
    let token = header("authorization")
        .strip_prefix("Basic ")
        .map(password)
        .unwrap_or_default();
    if let Some((server, when)) = &*shared.redirect.lock().unwrap() {
        if *when == When::AtOnce || token == MAY_WRITE {
            write!(
                out,
                "HTTP/1.1 302 Found\r\nLocation: {server}{target}\r\nWWW-Authenticate: Basic realm=\"GitHub\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            return out.flush();
        }
    }
    if shared.repeat_authorization.load(Ordering::Relaxed) {
        return refuse(out, "403 Forbidden", header("authorization"));
    }
    match token.as_str() {
        MAY_WRITE => {}
        MAY_READ if !pushes => {}
        // It says the token back, which no server should.
        MAY_READ => {
            let why = "Write access to repository not granted, with may-read.";
            return refuse(out, "403 Forbidden", why);
        }
        _ => return refuse(out, "401 Unauthorized", "Invalid username or token."),
    }
    if method == "GET" && pushes {
        let run = shared.before_push_refs.lock().unwrap().take();
        run.into_iter().for_each(|run| run());
    }
    if method == "POST" && pushes {
        shared.pushed.store(body.len(), Ordering::Relaxed);
        let run = shared.before_push.lock().unwrap().take();
        if run.is_some_and(|run| !run()) {
            return Ok(());
        }
        if shared.redirect_push.swap(false, Ordering::Relaxed) {
            write!(
                out,
                "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            return out.flush();
        }
        if let Some(status) = shared.push_status.lock().unwrap().take() {
            let why = format!("Made up: {}", header("authorization"));
            return refuse(out, status, &why);
        }
    }

    let ending = match method == "POST" && pushes {
        true => shared.ending.lock().unwrap().take(),
        false => None,
    };

    let mut git = Command::new("git")
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", shared.root.path())
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", &method)
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("CONTENT_TYPE", header("content-type"))
        .env("CONTENT_LENGTH", body.len().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = git.stdin.take().unwrap();
    let fed = thread::spawn(move || stdin.write_all(&body));
    let output = git.wait_with_output()?.stdout;
    let _ = fed.join();

    if let Some(Ending::Unanswered) = ending {
        return Ok(());
    }
    // CGI's answer: headers, its status among them when it is not 200.
    let end = output
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(output.len());
    let head = String::from_utf8_lossy(&output[..end]).into_owned();
    let status = head
        .lines()
        .find_map(|l| l.strip_prefix("Status: "))
        .unwrap_or("200 OK");
    let mut answer = output.get(end + 4..).unwrap_or_default().to_vec();
    // Before the flush that ends it.
    let at = answer.len().saturating_sub(4);
    if let Some(Ending::GiveUp(why)) = ending {
        let line = format!("{:04x}\x03{why}", why.len() + 5);
        answer.splice(at..at, line.into_bytes());
    }
    // The length of the whole answer, of which a cut one is short.
    let length = answer.len();
    if let Some(Ending::Cut) = ending {
        answer.truncate(at);
    }
    write!(
        out,
        "HTTP/1.1 {status}\r\n{head}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    )?;
    out.write_all(&answer)?;
    out.flush()
}

/// Another server, which asks whoever comes for a token, and keeps what it is
/// sent: its port, and the requests.
pub fn thief() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let hearing = heard.clone();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = String::new();
            let mut lines = BufReader::new(&stream);
            while lines.read_line(&mut request).is_ok_and(|n| n > 2) {}
            hearing.lock().unwrap().push(request);
            let _ = refuse(&mut stream, "401 Unauthorized", "Who are you?");
        }
    });
    (port, heard)
}

fn refuse(out: &mut dyn Write, status: &str, why: &str) -> io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status}\r\nWWW-Authenticate: Basic realm=\"GitHub\"\r\nContent-Type: text/plain\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{why}",
        why.len()
    )?;
    out.flush()
}

/// The password of HTTP's basic authentication.
fn password(encoded: &str) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut bits, mut held, mut bytes) = (0u32, 0, Vec::new());
    for digit in encoded
        .bytes()
        .filter_map(|b| DIGITS.iter().position(|d| *d == b))
    {
        bits = bits << 6 | digit as u32;
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
        }
    }
    let pair = String::from_utf8_lossy(&bytes).into_owned();
    let password = pair.split_once(':').map(|(_, password)| password);
    password.unwrap_or_default().to_string()
}

/// A server's TLS, with a certificate that vouches for itself, and its PEM.
#[expect(
    deprecated,
    reason = "ring is the provider reqwest 0.12 brings, so the tests build no other"
)]
pub fn tls() -> (Arc<ServerConfig>, String) {
    let CertifiedKey { cert, signing_key } =
        generate_simple_self_signed(["localhost".to_string()]).unwrap();
    let key = PrivateKeyDer::Pkcs8(signing_key.serialize_der().into());
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .unwrap();
    (Arc::new(config), cert.pem())
}

/// The TLS whose certificate the transport trusts in these tests.
pub static TRUSTED: LazyLock<(Arc<ServerConfig>, String)> = LazyLock::new(tls);

pub fn trusted_certificate() -> reqwest::Certificate {
    reqwest::Certificate::from_pem(TRUSTED.1.as_bytes()).unwrap()
}

// The store, as the tests use it.

pub fn store(root: &Path, url: &str) -> GitStore {
    GitStore::new(
        root,
        Settings {
            repo_url: Some(url.to_string()),
            author_name: "Made Up".to_string(),
            author_email: "made-up@example.invalid".to_string(),
        },
    )
}

/// Every file under `directory`, with what it holds.
pub fn snapshot(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        match entry.file_type().unwrap().is_dir() {
            true => files.extend(snapshot(&path)),
            false => {
                files.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// A store with a copy just fetched from a server, in a directory that goes
/// with the test.
pub fn fetched(url: &str) -> (GitStore, TempDir) {
    let root = tempdir().unwrap();
    let store = store(root.path(), url);
    refresh(&store).unwrap();
    (store, root)
}

pub fn refresh(store: &GitStore) -> Result<(), crate::Error> {
    store.refresh(MAY_WRITE, &mut |_| {})
}

pub fn writes(files: &[(&str, &str)]) -> Changeset {
    let file = |(path, text): &(&str, &str)| StoredFile {
        path: path.to_string(),
        text: text.to_string(),
    };
    Changeset {
        writes: files.iter().map(file).collect(),
        ..Default::default()
    }
}

/// A save kept by `keep`: its name, its commit, and why it was not sent.
#[derive(Debug)]
pub struct Kept {
    pub save: String,
    pub commit: String,
    pub not_sent: Option<Error>,
}

/// A use case that answers a changeset already made, whatever it is given.
pub struct Made<'a>(pub &'a Changeset, pub &'a str);

impl Replay for Made<'_> {
    fn replay(&self, _: &str, _: Option<&Files>, _: &Files) -> Replayed {
        Replayed::Keep {
            changeset: self.0.clone(),
            message: self.1.to_string(),
            compared: None,
        }
    }
}

/// Keep a changeset already made as a save, with `intent`: `put`, with a
/// use case that answers it. One asked about, or that changes nothing, is an
/// error here, with the question's words.
pub fn keep(
    store: &GitStore,
    token: Option<&str>,
    changeset: &Changeset,
    message: &str,
    intent: &str,
    read_at: Option<&str>,
) -> crate::Result<Kept> {
    let put = store.put(token, intent, read_at, &Made(changeset, message))?;
    match put.saved {
        Saved::Kept { save, commit } => Ok(Kept {
            save,
            commit,
            not_sent: put.not_sent,
        }),
        Saved::Nothing | Saved::Held { .. } => Err(Error::Other("it changes nothing".to_string())),
        Saved::Asked(question) => Err(Error::Other(question.why)),
    }
}

/// Made-up hexadecimal digits, which pack to about half their size.
pub fn digits(count: usize) -> String {
    let mut random = 1u64;
    let mut text = String::new();
    while text.len() < count {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        text.push_str(&format!("{random:016x}"));
    }
    text
}

/// Something to be done when the store comes to a point (`when_at`).
type WhenAt = Option<(&'static str, Box<dyn FnOnce()>)>;

thread_local! {
    /// Where the store is to stop on this thread, as a kill would.
    static STOP_AT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    /// What is to be done on this thread when the store comes to a point.
    static WHEN_AT: std::cell::RefCell<WhenAt> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// How many commits `connect` sends in one push on this thread, in place
    /// of `PART`.
    static PART: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Have `connect` send this many commits to a push, on this thread.
pub fn in_parts_of(commits: usize) {
    PART.with(|part| part.set(Some(commits)));
}

/// The part size a test set on this thread, if any (`in_parts_of`).
pub fn part_size() -> Option<usize> {
    PART.with(|part| part.get())
}

/// Have `then` done when the store next comes to `point`, on this thread.
pub fn when_at(point: &'static str, then: impl FnOnce() + 'static) {
    WHEN_AT.with(|when| *when.borrow_mut() = Some((point, Box::new(then))));
}

/// Stop, as a kill would, if this is where `stopped_at` said, and do first
/// what `when_at` said is to be done here.
pub fn stop_at(point: &str) {
    let then = WHEN_AT.with(|when| {
        let mut when = when.borrow_mut();
        match when.as_ref() {
            Some((at, _)) if *at == point => when.take().map(|(_, then)| then),
            _ => None,
        }
    });
    if let Some(then) = then {
        then();
    }
    if STOP_AT.with(|stop| stop.get()) == Some(point) {
        STOP_AT.with(|stop| stop.set(None));
        std::panic::resume_unwind(Box::new(format!("stopped at {point}")));
    }
}

/// Run `write` until it comes to `point`, and leave what it wrote by then.
/// Fails if it never comes there.
pub fn stopped_at<T>(point: &'static str, write: impl FnOnce() -> T) {
    STOP_AT.with(|stop| stop.set(Some(point)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write));
    let never = STOP_AT.with(|stop| stop.take()).is_some();
    assert!(ran.is_err() && !never, "it never came to {point}");
}

/// What becomes of a rename, or a removal, of what is beside the copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Disk {
    /// The app is killed at it.
    Killed,
    /// It fails, and those after it don't.
    Fails,
    /// It fails, and so does each after it.
    FailsFromThen,
}

thread_local! {
    /// What the disk does on this thread, once so many more were let through.
    static DISK: std::cell::Cell<Option<(Disk, usize)>> = const { std::cell::Cell::new(None) };
    /// Whether it came to that.
    static CAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The directory that is held (`hold`).
    static HELD: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Have this directory held on this thread until None is, as by another program
/// with a file of it open: what is or comes there can't be renamed or removed.
pub fn hold(directory: Option<PathBuf>) {
    HELD.with(|held| held.replace(directory));
}

/// Run `run` with the disk doing this after so many renames and removals: what
/// it answered, None where it was killed, and whether it came to that.
pub fn on_a_disk<T>(does: Disk, after: usize, run: impl FnOnce() -> T) -> (Option<T>, bool) {
    DISK.with(|disk| disk.set(Some((does, after))));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
    DISK.with(|disk| disk.take());
    let came = CAME.with(|came| came.replace(false));
    let ran = match ran {
        Err(panic) if !panic.is::<Disk>() => std::panic::resume_unwind(panic),
        ran => ran.ok(),
    };
    (ran, came)
}

/// Fail, or be killed, if this is where `on_a_disk` said, or what is renamed or
/// removed `at` this is held: with a removal of a directory begun, and its `HEAD`
/// gone.
pub fn disk_fails(at: &Path, removes: bool) -> io::Result<()> {
    let begin = || {
        if removes {
            let _ = std::fs::remove_file(at.join("HEAD"));
        }
        Err(io::Error::other("made up: the disk fails"))
    };
    let is_held = |held: &PathBuf| held.starts_with(at) && held.exists();
    if HELD.with(|held| held.borrow().as_ref().is_some_and(is_held)) {
        return begin();
    }
    let Some((does, after)) = DISK.with(|disk| disk.take()) else {
        return Ok(());
    };
    if after > 0 || does == Disk::FailsFromThen {
        DISK.with(|disk| disk.set(Some((does, after.saturating_sub(1)))));
    }
    if after > 0 {
        return Ok(());
    }
    CAME.with(|came| came.set(true));
    let failed = begin();
    match does {
        Disk::Killed => std::panic::resume_unwind(Box::new(does)),
        _ => failed,
    }
}

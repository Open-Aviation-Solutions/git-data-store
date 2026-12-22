// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A made-up server on this machine to sign in to, a clock that moves only
//! when it is told to, and an ear for secrets. Everything in it is made up.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use super::*;

/// What every made-up token and code begins with, so that one is found
/// wherever it comes out.
pub const SECRET: &str = "hush-";
pub const HOUR: i64 = 60 * 60 * 1000;
pub const REPOSITORY: &str = "https://example.test/amelia/logbook.git";
/// Where the code is entered, which a server may give with the code in it.
pub const WHERE: &str = "https://example.test/device?user_code=hush-WDJB-MJHT";

/// What the server does with one request: `first`, and then answers, or hangs
/// up without a word.
pub struct Answer {
    first: Option<Box<dyn FnOnce() + Send>>,
    raw: Option<String>,
}

pub fn raw(raw: &str) -> Answer {
    Answer {
        first: None,
        raw: Some(raw.to_string()),
    }
}

pub fn status(status: u16, body: &str) -> Answer {
    let length = body.len();
    raw(&format!(
        "HTTP/1.1 {status} Said\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    ))
}

pub fn says(answer: Value) -> Answer {
    status(200, &answer.to_string())
}

pub fn error(code: &str) -> Answer {
    says(json!({ "error": code }))
}

pub fn hangs_up() -> Answer {
    Answer {
        first: None,
        raw: None,
    }
}

impl Answer {
    /// The same answer, once `first` was done with the request already here.
    pub fn after(self, first: impl FnOnce() + Send + 'static) -> Answer {
        Answer {
            first: Some(Box::new(first)),
            ..self
        }
    }
}

pub fn code() -> Answer {
    code_every(json!(5))
}

pub fn code_every(interval: Value) -> Answer {
    says(json!({
        "device_code": "hush-device",
        "user_code": "hush-WDJB-MJHT",
        "verification_uri": WHERE,
        "expires_in": 900,
        "interval": interval,
    }))
}

/// The nth pair of tokens the server gives, for eight hours and six months.
pub fn grant(n: usize) -> Answer {
    says(json!({
        "access_token": format!("hush-access-{n}"),
        "expires_in": 28800,
        "refresh_token": format!("hush-refresh-{n}"),
        "refresh_token_expires_in": 15724800,
    }))
}

/// Every way of failing that a server has, each repeating a secret wherever
/// it can.
pub fn failures_that_repeat_a_secret() -> Vec<Answer> {
    let mut answers = vec![
        hangs_up(),
        raw("hush-this is not HTTP\r\n\r\n"),
        raw("HTTP/1.1 200 hush-reason\r\nhush header\r\n\r\n"),
        raw("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhush-cut short"),
        raw("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nhush-no size\r\n"),
        status(200, &"hush-".repeat(100_000)),
    ];
    for code in [
        200, 201, 302, 307, 400, 401, 403, 404, 418, 429, 500, 502, 503,
    ] {
        let bodies = [
            json!({ "error": "hush-error", "error_description": "hush-why" }).to_string(),
            json!({ "error": "invalid_grant", "error_description": "hush-why" }).to_string(),
            json!({ "error": { "message": "hush-why" } }).to_string(),
            json!({ "hush-field": "hush-value" }).to_string(),
            json!(["hush-value"]).to_string(),
            "<html>hush-page</html>".to_string(),
            "{\"access_token\": \"hush-unended".to_string(),
        ];
        for body in bodies {
            let length = body.len();
            answers.push(raw(&format!(
                "HTTP/1.1 {code} hush-reason\r\nLocation: http://127.0.0.1:9/hush-place\r\n\
                 Content-Type: hush/type\r\nWWW-Authenticate: Bearer error=\"hush-why\"\r\n\
                 Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            )));
        }
    }
    answers
}

type Form = BTreeMap<String, String>;

pub fn form(fields: &[(&str, &str)]) -> Form {
    let owned = |&(name, value): &(&str, &str)| (name.to_string(), value.to_string());
    fields.iter().map(owned).collect()
}

/// A server that gives each answer in turn, one request a connection. A GET,
/// which asks an API, it refuses as GitHub's does where the request names
/// itself as git, or not at all: that takes no answer's turn.
pub struct Fake {
    pub port: u16,
    answers: Arc<Mutex<VecDeque<Answer>>>,
    sent: Arc<Mutex<Vec<(String, Form)>>>,
    heads: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    pub fn start(answers: impl IntoIterator<Item = Answer>) -> Fake {
        hear_logs();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Fake {
            port: listener.local_addr().unwrap().port(),
            answers: Arc::new(Mutex::new(answers.into_iter().collect())),
            sent: Arc::default(),
            heads: Arc::default(),
        };
        let (answers, sent) = (server.answers.clone(), server.sent.clone());
        let heads = server.heads.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (answers, sent) = (answers.clone(), sent.clone());
                let heads = heads.clone();
                // One of its own, so that an answer's `first` may ask too.
                thread::spawn(move || {
                    let (head, request) = read(&stream);
                    let refused = head.starts_with("get ") && !named_as_no_git(&head);
                    heads.lock().unwrap().push(head);
                    sent.lock().unwrap().push(request);
                    let answer = match refused {
                        true => Some(status(403, "<html>Made-up refusal of a name.</html>")),
                        false => answers.lock().unwrap().pop_front(),
                    };
                    let mut answer =
                        answer.unwrap_or_else(|| status(418, "asked more often than expected"));
                    if let Some(first) = answer.first.take() {
                        first();
                    }
                    let _ = (&stream).write_all(answer.raw.unwrap_or_default().as_bytes());
                });
            }
        });
        server
    }

    pub fn answers(&self, answer: Answer) {
        self.answers.lock().unwrap().push_back(answer);
    }

    /// The requests so far, each its path and its form.
    pub fn sent(&self) -> Vec<(String, Form)> {
        self.sent.lock().unwrap().clone()
    }

    /// Each request's first line and headers, in lower case.
    pub fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }

    pub fn server(&self) -> SignInServer {
        let at = |path| format!("http://127.0.0.1:{}{path}", self.port);
        SignInServer::new("client", &at("/code"), &at("/token")).unwrap()
    }

    pub fn sign_in(&self, keep: impl Keep + 'static, clock: &TestClock) -> SignIn {
        SignIn {
            clock: Box::new(clock.clone()),
            ..SignIn::new(self.server(), keep)
        }
    }
}

/// Whether a request's head, in lower case, has a `User-Agent` that does not
/// begin as git's does.
fn named_as_no_git(head: &str) -> bool {
    let name = head
        .lines()
        .find_map(|line| line.strip_prefix("user-agent:"));
    name.map(str::trim)
        .is_some_and(|name| !name.is_empty() && !name.starts_with("git/"))
}

fn read(stream: &TcpStream) -> (String, (String, Form)) {
    let mut lines = BufReader::new(stream);
    let (mut head, mut path, mut length) = (String::new(), String::new(), 0);
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line).unwrap_or(0) <= 2 {
            break;
        }
        head += &line.to_lowercase();
        if path.is_empty() {
            path = line.split(' ').nth(1).unwrap_or_default().to_string();
        } else if let Some(count) = line.to_lowercase().strip_prefix("content-length:") {
            length = count.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    lines.read_exact(&mut body).unwrap();
    let query = format!("http://form/?{}", String::from_utf8(body).unwrap());
    let query = reqwest::Url::parse(&query).unwrap();
    (head, (path, query.query_pairs().into_owned().collect()))
}

/// A clock that moves only when it is paused on or set, and notes each pause.
#[derive(Clone)]
pub struct TestClock {
    at: Arc<AtomicI64>,
    elapsed: Arc<AtomicI64>,
    pub paused: Arc<Mutex<Vec<Duration>>>,
}

pub fn clock() -> TestClock {
    TestClock {
        at: Arc::new(AtomicI64::new(1_000_000_000)),
        elapsed: Arc::default(),
        paused: Arc::default(),
    }
}

impl TestClock {
    pub fn moves(&self, milliseconds: i64) {
        self.elapsed.fetch_add(milliseconds, Ordering::SeqCst);
        self.is_changed_by(milliseconds);
    }
    /// Put forward or back, with no time gone by.
    pub fn is_changed_by(&self, milliseconds: i64) {
        self.at.fetch_add(milliseconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> i64 {
        self.at.load(Ordering::SeqCst)
    }
    fn elapsed(&self) -> i64 {
        self.elapsed.load(Ordering::SeqCst)
    }
    fn pause(&self, _: &DeviceCode, wait: Duration) {
        self.paused.lock().unwrap().push(wait);
        self.moves(wait.as_millis() as i64);
    }
}

/// A sign-in with the first pair of tokens, whose token lasts `left` more.
pub fn kept(clock: &TestClock, left: i64) -> Kept {
    Kept {
        access_token: Token::new("hush-access-1"),
        expires_at: Some(clock.now() + left),
        refresh_token: Some(Token::new("hush-refresh-1")),
        refresh_expires_at: Some(clock.now() + 4000 * HOUR),
        repository: None,
        account: None,
    }
}

pub fn keeps(kept: Kept) -> KeptInMemory {
    let keep = KeptInMemory::default();
    keep.save(&kept).unwrap();
    keep
}

/// A host's keep that fails as it is told to.
#[derive(Clone, Default)]
pub struct Failing {
    pub inner: KeptInMemory,
    pub loads: Arc<AtomicBool>,
    pub saves: Arc<AtomicBool>,
    pub clears: Arc<AtomicBool>,
}

pub fn set(fails: &AtomicBool, to: bool) {
    fails.store(to, Ordering::SeqCst);
}

fn unless(fails: &AtomicBool) -> std::result::Result<(), NotKept> {
    match fails.load(Ordering::SeqCst) {
        true => Err(NotKept),
        false => Ok(()),
    }
}

impl Keep for Failing {
    fn load(&self) -> std::result::Result<Option<Kept>, NotKept> {
        unless(&self.loads)?;
        self.inner.load()
    }
    fn save(&self, kept: &Kept) -> std::result::Result<(), NotKept> {
        unless(&self.saves)?;
        self.inner.save(kept)
    }
    fn clear(&self) -> std::result::Result<(), NotKept> {
        unless(&self.clears)?;
        self.inner.clear()
    }
}

/// A host's keep that does something as it is asked to save, and then saves.
pub struct OnSave<F>(pub KeptInMemory, pub F);

impl<F: Fn() + Send + Sync> Keep for OnSave<F> {
    fn load(&self) -> std::result::Result<Option<Kept>, NotKept> {
        self.0.load()
    }
    fn save(&self, kept: &Kept) -> std::result::Result<(), NotKept> {
        (self.1)();
        self.0.save(kept)
    }
    fn clear(&self) -> std::result::Result<(), NotKept> {
        self.0.clear()
    }
}

/// Neither how it is shown nor how it is debugged has a secret in it.
pub fn shows_no_secret(what: &str, error: &SignInError) {
    for shown in [
        format!("{error:?}"),
        format!("{error:#?}"),
        error.to_string(),
    ] {
        assert!(!shown.contains(SECRET), "{what}: {shown}");
    }
}

/// Every line logged by any test of this program, as far as it matters.
struct Ear {
    heard: AtomicUsize,
    secrets: Mutex<Vec<String>>,
}

static EAR: Ear = Ear {
    heard: AtomicUsize::new(0),
    secrets: Mutex::new(Vec::new()),
};

impl log::Log for Ear {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        self.heard.fetch_add(1, Ordering::Relaxed);
        let line = format!("{}: {}", record.target(), record.args());
        if line.contains(SECRET) {
            self.secrets.lock().unwrap().push(line);
        }
    }
    fn flush(&self) {}
}

fn hear_logs() {
    if log::set_logger(&EAR).is_ok() {
        log::set_max_level(log::LevelFilter::Trace);
    }
}

pub fn no_secret_was_logged() {
    let secrets = EAR.secrets.lock().unwrap().clone();
    assert!(secrets.is_empty(), "{secrets:?}");
    assert!(EAR.heard.load(Ordering::Relaxed) > 0, "nothing was heard");
}

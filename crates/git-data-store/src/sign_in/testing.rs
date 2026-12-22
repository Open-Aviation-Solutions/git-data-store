// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A made-up server on this machine to sign in to, a clock that moves only
//! when it is told to, and an ear for secrets. Everything in it is made up.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{json, Value};

use super::*;

/// What every made-up token and code begins with, so that one is found
/// wherever it comes out.
pub const SECRET: &str = "hush-";
/// Where the code is entered, which a server may give with the code in it.
pub const WHERE: &str = "https://example.test/device?user_code=hush-WDJB-MJHT";

/// What the server does with one request: answers, or hangs up without a word.
pub struct Answer {
    raw: Option<String>,
}

pub fn raw(raw: &str) -> Answer {
    Answer {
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

pub fn hangs_up() -> Answer {
    Answer { raw: None }
}

pub fn code() -> Answer {
    says(json!({
        "device_code": "hush-device",
        "user_code": "hush-WDJB-MJHT",
        "verification_uri": WHERE,
        "expires_in": 900,
        "interval": 5,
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

/// A server that gives each answer in turn, one request a connection.
pub struct Fake {
    pub port: u16,
    answers: Arc<Mutex<VecDeque<Answer>>>,
    sent: Arc<Mutex<Vec<(String, Form)>>>,
}

impl Fake {
    pub fn start(answers: impl IntoIterator<Item = Answer>) -> Fake {
        hear_logs();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Fake {
            port: listener.local_addr().unwrap().port(),
            answers: Arc::new(Mutex::new(answers.into_iter().collect())),
            sent: Arc::default(),
        };
        let (answers, sent) = (server.answers.clone(), server.sent.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let request = read(&stream);
                sent.lock().unwrap().push(request);
                let answer = answers.lock().unwrap().pop_front();
                let answer =
                    answer.unwrap_or_else(|| status(418, "asked more often than expected"));
                let _ = (&stream).write_all(answer.raw.unwrap_or_default().as_bytes());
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

    pub fn server(&self) -> SignInServer {
        let at = |path| format!("http://127.0.0.1:{}{path}", self.port);
        SignInServer::new("client", &at("/code"), &at("/token")).unwrap()
    }

    pub fn sign_in(&self, clock: &TestClock) -> SignIn {
        SignIn {
            clock: Box::new(clock.clone()),
            ..SignIn::new(self.server())
        }
    }
}

fn read(stream: &TcpStream) -> (String, Form) {
    let mut lines = BufReader::new(stream);
    let (mut path, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line).unwrap_or(0) <= 2 {
            break;
        }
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
    (path, query.query_pairs().into_owned().collect())
}

/// A clock that moves only when it is set.
#[derive(Clone)]
pub struct TestClock {
    pub at: Arc<AtomicI64>,
}

pub fn clock() -> TestClock {
    TestClock {
        at: Arc::new(AtomicI64::new(1_000_000_000)),
    }
}

impl Clock for TestClock {
    fn now(&self) -> i64 {
        self.at.load(Ordering::SeqCst)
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

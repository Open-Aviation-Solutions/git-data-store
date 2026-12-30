// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How git reaches the server: git's smart HTTP over `reqwest`. `protocol`
//! speaks git, and this carries it.

use std::error::Error as _;
use std::future::Future;
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use bytes::{Buf, Bytes};
use futures_util::stream;
#[cfg(feature = "sign-in")]
use reqwest::header::{HeaderMap, USER_AGENT};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::redirect::Policy;
use reqwest::{Body, Client, Method, RequestBuilder, Response, StatusCode, Url};
use tokio::runtime::{self, Runtime};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::error::without_token;
use crate::{Error, Result};

/// How long each wait on the server may take, and not the whole of a request.
/// While a request is sent it is longer, by `Sending::wait`.
const WAIT: Duration = Duration::from_secs(30);

/// How much of a request is gathered before it is sent on: a pack is
/// written in pieces of a few bytes.
const PART: usize = 64 * 1024;

/// How much of what `reqwest` took of a request may not have been sent yet, in
/// hyper's buffer (400 KB) and the system's (4 MB at most, as Linux is set by
/// default). How much is there can't be asked through `reqwest`.
const UNSENT: usize = 4608 * 1024;

/// How much of that a network must send in the time of one wait: 17 KB a
/// second.
const SENT_IN_A_WAIT: usize = 512 * 1024;

/// What is said of a token the server does not know (401). The server's own
/// words are about passwords.
const REFUSED: &str = "the sign-in or the token was refused, or does not reach that repository";

/// A runtime of its own, so that the store can be called from anywhere. Tauri
/// runs a command on a tokio worker, where `block_on` and `reqwest::blocking`
/// panic.
static NETWORK: LazyLock<Runtime> = LazyLock::new(|| {
    runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("git-network")
        .enable_all()
        .build()
        .expect("a thread for the network")
});

/// One server, for as long as something is asked of it: the address the settings
/// name, or where it says that has moved to, and the token. Nothing here goes
/// anywhere else.
pub(crate) struct Connection {
    client: Client,
    repository: String,
    token: String,
}

/// Which of git's two services is asked.
#[derive(Clone, Copy)]
pub(crate) enum Service {
    Fetch,
    Push,
}

impl Service {
    pub fn name(self) -> &'static str {
        match self {
            Service::Fetch => "git-upload-pack",
            Service::Push => "git-receive-pack",
        }
    }
}

impl Connection {
    pub fn new(url: &str, token: &str) -> Result<Connection> {
        let address = checked(url, "the repository's address")?;
        Ok(Connection {
            client: client(&address, same_server()).map_err(raise_from)?,
            repository: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.repository))
            // GitHub's convention, which GitLab and Gitea accept too
            // (INSTRUCTIONS.md, "What holds").
            .basic_auth("x-access-token", Some(&self.token))
    }

    /// Ask a service for its refs, which comes before anything is sent to it.
    /// Git's version 0, as no other is asked for.
    pub fn ask(&mut self, service: Service) -> Result<Exchange> {
        let name = service.name();
        let question = format!("/info/refs?service={name}");
        let request = self.request(Method::GET, &question);
        let answer = wait_for(request.send())?.map_err(raise_from)?;
        let answer = accepted(
            answer,
            &format!("application/x-{name}-advertisement"),
            &self.token,
        )?;
        // What follows goes straight to where this was redirected, as git's does.
        self.repository = answer
            .url()
            .as_str()
            .strip_suffix(&question)
            .ok_or_else(|| other("redirected to what is no git repository"))?
            .to_string();
        Ok(Exchange {
            sending: None,
            answer: Some(answer),
            held: Bytes::new(),
        })
    }

    /// Begin a request to a service: written first, and then read.
    pub fn send(&self, service: Service) -> Exchange {
        let name = service.name();
        let (body, parts) = mpsc::channel::<Option<Bytes>>(1);
        let parts = stream::unfold(parts, |mut parts| async {
            let part = match parts.recv().await {
                Some(part) => Ok(part?),
                // Dropped part-way. The request must not seem to be whole.
                None => Err(io::Error::other("the request was given up")),
            };
            Some((part, parts))
        });
        let result = format!("application/x-{name}-result");
        let request = self
            .request(Method::POST, &format!("/{name}"))
            .header(CONTENT_TYPE, format!("application/x-{name}-request"))
            .header(ACCEPT, &result)
            .body(Body::wrap_stream(parts));
        Exchange {
            sending: Some(Sending {
                gathered: Vec::new(),
                passed: 0,
                body,
                answer: Task(NETWORK.spawn(request.send())),
                result,
                token: self.token.clone(),
                never_connected: Arc::default(),
            }),
            answer: None,
            held: Bytes::new(),
        }
    }
}

/// An address a token may be sent to; `what` names it when it is refused.
pub(crate) fn checked(url: &str, what: &str) -> Result<Url> {
    let refuse = |why: &str| Err(Error::Other(format!("{what} {why}")));
    let Ok(address) = Url::parse(url) else {
        return refuse("is not one");
    };
    // Over http the token can be read on the way, so it must not leave this
    // machine.
    if address.scheme() != "https" && !(address.scheme() == "http" && is_this_machine(&address)) {
        return refuse("must begin with https://");
    }
    // It would be written to the disk with the rest of the address, and
    // sent as well as the token.
    if has_user(&address) {
        return refuse("holds a user name, a password or a token: leave it out");
    }
    Ok(address)
}

/// The most that is read of an answer to `post_form`.
#[cfg(feature = "sign-in")]
const FORM_ANSWER: usize = 64 * 1024;

/// And to `get`: a hundred repositories, each of several KB, are under 1 MB.
#[cfg(feature = "sign-in")]
const API_ANSWER: usize = 4 * 1024 * 1024;

/// POST a form to an address that was `checked`, for the sign-in, and answer
/// the status with the body. No redirect is followed, not even within the
/// server: the form holds a code or a token, and one that is good once may be
/// spent by then. Each has a connection of its own, so that none is sent over
/// one that was lost since the last.
#[cfg(feature = "sign-in")]
pub(crate) fn post_form(url: &Url, form: &[(&str, &str)]) -> Result<(StatusCode, Vec<u8>)> {
    let request = client(url, Policy::none())
        .map_err(raise_from)?
        .post(url.clone())
        .header(ACCEPT, "application/json")
        .form(form);
    // Within one wait, all of it: an answer is short.
    wait_for(async move {
        let mut answer = request.send().await?;
        let mut body = Vec::new();
        while let Some(part) = answer.chunk().await? {
            body.extend_from_slice(&part);
            if body.len() > FORM_ANSWER {
                // Longer than any answer to a sign-in: not one.
                body.clear();
                break;
            }
        }
        Ok::<_, reqwest::Error>((answer.status(), body))
    })?
    .map_err(raise_from)
}

/// What `get` names itself, in place of the name `client` gives git's
/// requests: GitHub's API answers a name that begins with `git/` with a 403 and
/// a web page (git-data-store#74).
#[cfg(feature = "sign-in")]
const API_AGENT: &str = "git-data-store";

/// GET what a server's own API has at an address that was `checked`, with a
/// token, and answer the status, the headers and the body. No redirect is
/// followed here either. As with git's answers, each wait for more of it is
/// limited and not the whole; how much is read is, too. An answer longer than
/// that is none of the API's, and its body is answered as empty.
#[cfg(feature = "sign-in")]
pub(crate) fn get(
    url: &Url,
    token: &str,
    headers: &[(&str, &str)],
) -> Result<(StatusCode, HeaderMap, Vec<u8>)> {
    let client = client(url, Policy::none()).map_err(raise_from)?;
    // A request's own header is sent in place of the client's, not beside it.
    let request = client
        .get(url.clone())
        .header(USER_AGENT, API_AGENT)
        .bearer_auth(token);
    let with = |request: RequestBuilder, &(name, value): &(&str, &str)| request.header(name, value);
    let request = headers.iter().fold(request, with);
    let mut answer = wait_for(request.send())?.map_err(raise_from)?;
    let (status, headers) = (answer.status(), answer.headers().clone());
    let mut body = Vec::new();
    loop {
        let (part, rest) = wait_for(async move { (answer.chunk().await, answer) })?;
        let Some(part) = part.map_err(raise_from)? else {
            break;
        };
        body.extend_from_slice(&part);
        if body.len() > API_ANSWER {
            body.clear();
            break;
        }
        answer = rest;
    }
    Ok((status, headers, body))
}

fn is_this_machine(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let ip = host.trim_matches(['[', ']']).parse::<IpAddr>();
    host == "localhost" || ip.is_ok_and(|ip| ip.is_loopback())
}

fn has_user(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}

fn other(why: &str) -> Error {
    Error::Other(why.to_string())
}

fn raise_from(error: reqwest::Error) -> Error {
    let error = error.without_url();
    let mut why = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        why = format!("{why}: {cause}");
        source = cause.source();
    }
    if certificate_refused(&error) {
        Error::Certificate(why)
    } else if error.is_redirect() || error.is_builder() {
        Error::Other(why)
    } else {
        Error::Unreachable(why)
    }
}

/// Whether it was the server's certificate that failed. TLS fails for other
/// reasons too: what answers is a network's sign-in page in plain HTTP, or
/// shares no cipher with us.
#[cfg(not(target_os = "ios"))]
fn certificate_refused(error: &(dyn std::error::Error + 'static)) -> bool {
    // An `io::Error` passes over the error it holds when asked for its source,
    // and here one holds another.
    let cause = match error.downcast_ref::<io::Error>() {
        Some(error) => error.get_ref().map(|held| held as _),
        None => error.source(),
    };
    matches!(
        error.downcast_ref(),
        Some(rustls::Error::InvalidCertificate(_))
    ) || cause.is_some_and(certificate_refused)
}

/// There TLS is the system's, whose errors come through native-tls without
/// their code but in how they are written for debugging. This is written from
/// what pilot-logbook-tauri#56 saw in the simulator, and has not been run there.
#[cfg(target_os = "ios")]
fn certificate_refused(error: &reqwest::Error) -> bool {
    apples_certificate_code(&format!("{error:?}"))
}

/// Whether an error of Security.framework's, so written, is about the
/// certificate: one the system does not trust is `Error { code: -67843, … }`,
/// and one for another name -67602. A connection lost during TLS is -9806.
#[cfg(any(target_os = "ios", test))]
fn apples_certificate_code(written: &str) -> bool {
    written.split("code: ").skip(1).any(|rest| {
        let end = rest
            .find(|c: char| c != '-' && !c.is_ascii_digit())
            .unwrap_or(rest.len());
        matches!(
            rest[..end].parse::<i32>(),
            // Its codes for certificates and the trust in them; a chain that
            // can't be made; and what SecureTransport says of a certificate: a
            // chain that is invalid, one that is bad, of an unknown root, with
            // no root, expired or not yet valid, and of another name.
            Ok(-67_999..=-67_000 | -25_318 | -9_808..=-9_807 | -9_815..=-9_812 | -9_843)
        )
    })
}

#[cfg(test)]
thread_local! {
    /// How long this thread's waits are, so that a test need not take as long.
    pub(crate) static TEST_WAIT: std::cell::Cell<Duration> = const { std::cell::Cell::new(WAIT) };
}

fn wait() -> Duration {
    #[cfg(test)]
    return TEST_WAIT.get();
    #[cfg(not(test))]
    WAIT
}

/// Do a piece of work on the network's thread, and wait for it on this one.
fn wait_for<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Result<T> {
    wait_up_to(wait(), work)
}

fn wait_up_to<T: Send + 'static>(
    wait: Duration,
    work: impl Future<Output = T> + Send + 'static,
) -> Result<T> {
    let (done, outcome) = std::sync::mpsc::channel();
    NETWORK.spawn(async move { done.send(tokio::time::timeout(wait, work).await) });
    match outcome.recv() {
        Ok(Ok(outcome)) => Ok(outcome),
        Ok(Err(_)) => Err(Error::Unreachable(format!(
            "the server did not answer within {} s",
            wait.as_secs()
        ))),
        Err(_) => Err(other("the network's thread panicked")),
    }
}

/// The redirects git's requests follow.
fn same_server() -> Policy {
    // git follows the first request's redirect, to anywhere. Here it must be
    // to the same scheme, host and port, whatever the request: the token goes
    // with it. A request to a service itself (its POST) is not followed, as
    // git's is not: it may have been sent whole, and a request after it that
    // could not connect would not say so (git-data-store#31). Its redirect is
    // then an answer that is not git's, which leaves a push in doubt.
    Policy::custom(|attempt| {
        let first = &attempt.previous()[0];
        if [Service::Fetch, Service::Push]
            .iter()
            .any(|service| first.path().ends_with(&format!("/{}", service.name())))
        {
            attempt.stop()
        } else if attempt.url().origin() != first.origin() || has_user(attempt.url()) {
            attempt.error("the server redirects to another one")
        } else if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

/// What asks the server at `address`, following the redirects `redirect` does.
fn client(address: &Url, redirect: Policy) -> reqwest::Result<Client> {
    let mut client = Client::builder()
        // Servers look for git's name in it.
        .user_agent("git/2.0 (git-data-store)")
        .redirect(redirect)
        .referer(false)
        // What the tests' server speaks. Tauri's HTTP plugin turns HTTP/2 on
        // for the `reqwest` they share, and no test here would show its ways.
        .http1_only();
    if address.scheme() != "https" {
        // A proxy would be handed the token. Over https it sees only the host.
        client = client.no_proxy();
    }
    #[cfg(test)]
    {
        client = client.add_root_certificate(crate::testing::trusted_certificate());
    }
    client.build()
}

/// An answer that is git's, or the server's refusal, with its words. The token
/// is taken out of them before they are cut, as part of one is harder to know.
fn accepted(mut answer: Response, content_type: &str, token: &str) -> Result<Response> {
    let status = answer.status();
    let is = answer.headers().get(CONTENT_TYPE).cloned();
    let is = is.as_ref().and_then(|v| v.to_str().ok()).unwrap_or("");
    if status.is_success() {
        return match is == content_type {
            true => Ok(answer),
            false => Err(other(&format!("the answer is not git's, but {is:?}"))),
        };
    }
    if status == StatusCode::UNAUTHORIZED {
        return Err(Error::TokenRefused(REFUSED.to_string()));
    }
    let words = match is.starts_with("text/plain") {
        true => wait_for(async move { answer.chunk().await }),
        false => Ok(Ok(None)),
    };
    let words = words
        .ok()
        .and_then(|words| words.ok())
        .flatten()
        .unwrap_or_default();
    let words = without_token(&String::from_utf8_lossy(&words), token);
    let words: String = words.chars().take(500).collect();
    let why = match words.trim() {
        "" => format!("HTTP status {status}"),
        words => format!("{words} (HTTP status {status})"),
    };
    Err(match status {
        StatusCode::FORBIDDEN => Error::TokenRefused(why),
        _ => Error::Other(why),
    })
}

/// A request and its answer, each passed on as it comes, and neither held
/// whole: all of the first is written, and then the second is read.
pub(crate) struct Exchange {
    sending: Option<Sending>,
    answer: Option<Response>,
    /// What has come and not been read yet.
    held: Bytes,
}

struct Sending {
    gathered: Vec<u8>,
    /// How much was passed on.
    passed: usize,
    /// Takes the body's parts, and then None for its end.
    body: mpsc::Sender<Option<Bytes>>,
    answer: Task,
    result: String,
    /// To take it out of a refusal's words.
    token: String,
    /// Set if the request failed before it had a connection to the server
    /// (git-data-store#31).
    never_connected: Arc<AtomicBool>,
}

/// The request, which is given up when this is dropped, as it is when a wait
/// for it runs out. What the system's buffer holds or has room for then is
/// still sent: a request whose end is in it can yet reach the server whole.
struct Task(JoinHandle<reqwest::Result<Response>>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Sending {
    /// How long to wait, given what may still have to be sent meanwhile.
    fn wait(&self) -> Duration {
        let waits = self.passed.min(UNSENT) as f64 / SENT_IN_A_WAIT as f64;
        wait().mul_f64(1.0 + waits)
    }

    /// Pass on a part. Whether the request still took it.
    fn pass(&self, part: Option<Bytes>) -> Result<bool> {
        let body = self.body.clone();
        wait_up_to(self.wait(), async move { body.send(part).await.is_ok() })
    }

    fn pass_gathered(&mut self) -> Result<bool> {
        let part = std::mem::take(&mut self.gathered);
        self.passed += part.len();
        Ok(part.is_empty() || self.pass(Some(part.into()))?)
    }

    fn answer(self) -> Result<Response> {
        let wait = self.wait();
        let mut task = self.answer;
        let answer = wait_up_to(wait, async move { (&mut task.0).await.ok() })?
            .ok_or_else(|| other("the request panicked"))?
            .map_err(|error| {
                let connect = error.is_connect();
                let error = raise_from(error);
                if connect || matches!(error, Error::Certificate(_)) {
                    self.never_connected.store(true, Ordering::Relaxed);
                }
                error
            })?;
        accepted(answer, &self.result, &self.token)
    }
}

impl Exchange {
    /// Whether the request, once it has failed, never had a connection to the
    /// server, so that nothing of it was sent: no connection could be made
    /// (the name not found, the connection refused), or the server's
    /// certificate did not hold. Asked of the request before it is read.
    pub fn never_connected(&self) -> Arc<AtomicBool> {
        let sending = self.sending.as_ref();
        sending.map_or_else(Arc::default, |sending| sending.never_connected.clone())
    }
}

impl Write for Exchange {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(sending) = &mut self.sending else {
            return Err(other("the request was sent already").into());
        };
        sending.gathered.extend_from_slice(bytes);
        if sending.gathered.len() >= PART && !sending.pass_gathered()? {
            // It ended before it was whole: lost, or refused.
            let answer = self.sending.take().map(Sending::answer);
            let why = match answer {
                Some(Err(error)) => error,
                _ => other("the server answered before it had the whole request"),
            };
            return Err(why.into());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Exchange {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if let Some(mut sending) = self.sending.take() {
            // One that ended early says why in its answer.
            let _ = sending.pass_gathered()? && sending.pass(None)?;
            self.answer = Some(sending.answer()?);
        }
        while self.held.is_empty() {
            let Some(mut answer) = self.answer.take() else {
                return Ok(0);
            };
            let (part, answer) = wait_for(async move { (answer.chunk().await, answer) })?;
            if let Some(part) = part.map_err(raise_from)? {
                self.held = part;
                self.answer = Some(answer);
            }
        }
        let count = self.held.len().min(into.len());
        self.held.copy_to_slice(&mut into[..count]);
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// A connection to a server that so far only listens.
    fn connected(server: &TcpListener) -> Connection {
        TEST_WAIT.set(Duration::from_millis(500));
        let url = format!("http://{}/data.git", server.local_addr().unwrap());
        Connection::new(&url, "").unwrap()
    }

    /// As when the rest of a pack can't be made: the server
    /// must not take the part it has for the whole.
    #[test]
    fn a_request_given_up_does_not_end_as_a_whole_one() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let connection = connected(&server);
        let mut request = connection.send(Service::Push);
        request.write_all(&[b'x'; PART]).unwrap();
        let (mut connection, _) = server.accept().unwrap();
        connection.read_exact(&mut [0; 1024]).unwrap();
        drop(request);
        let mut rest = Vec::new();
        let _ = connection.read_to_end(&mut rest);
        assert!(!rest.is_empty());
        assert!(!rest.ends_with(b"0\r\n\r\n"), "it ended as a whole one");
    }

    /// A save that was reported as failed, and dropped here, must not be sent
    /// to its end afterwards.
    #[test]
    fn a_request_that_ran_out_of_time_is_not_sent_on() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let part = [b'x'; PART];

        // How many parts are taken when the server reads nothing. One fewer
        // leaves room for the request's end, which hyper has not come to then.
        let connection = connected(&server);
        let mut request = connection.send(Service::Push);
        let taken = (0..).take_while(|_| request.write_all(&part).is_ok());
        let taken = taken.count();
        drop(request);
        drop(server.accept().unwrap());

        let connection = connected(&server);
        let mut request = connection.send(Service::Push);
        for _ in 0..taken - 1 {
            request.write_all(&part).unwrap();
        }
        let error = request.read(&mut [0]).unwrap_err();
        assert!(error.to_string().contains("did not answer"), "{error}");
        drop(request);

        let (mut connection, _) = server.accept().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut sent = Vec::new();
        let _ = connection.read_to_end(&mut sent);
        assert!(!sent.is_empty());
        assert!(!sent.ends_with(b"0\r\n\r\n"), "all of it was sent");
    }

    #[test]
    fn a_servers_words_may_hold_anything() {
        let error = Error::Unreachable("a\0b secret".into()).without("secret");
        assert_eq!(error, Error::Unreachable("a b (the token)".into()));
    }

    /// Made up, of the shapes of GitHub's two kinds: the first's header ends
    /// in padding, and the second's in none.
    fn tokens() -> [String; 2] {
        let long = "11MADEUP0madeUpMadeUp_".to_string() + &"notAToken5".repeat(6);
        [
            format!("ghu_{}", "MadeUp".repeat(6)),
            format!("github_pat_{long:0<82}"),
        ]
    }

    /// The base64 that git's requests have the token in.
    fn in_base64(token: &str) -> String {
        let connection = Connection::new("https://git.invalid/a.git", token).unwrap();
        let request = connection.request(Method::GET, "").build().unwrap();
        let header = request.headers()["authorization"].to_str().unwrap();
        header.strip_prefix("Basic ").unwrap().to_string()
    }

    #[test]
    fn a_servers_words_are_without_the_token_in_every_form() {
        let renewed = in_base64("renewed-since");
        for token in tokens() {
            let base64 = in_base64(&token);
            let wrapped = |columns: usize, end: &str| {
                let lines: Vec<_> = base64.as_bytes().chunks(columns).collect();
                String::from_utf8(lines.join(end.as_bytes())).unwrap()
            };
            let cut = &token[..token.len() - 1];
            for (words, clean) in [
                (format!("for {token}, no"), "for (the token), no"),
                (format!("{token}{token}"), "(the token)(the token)"),
                (format!("é{token}é, no"), "é(the token)é, no"),
                // Cut short, at the end of the words and within them.
                (format!("for {cut}"), "for (the token)"),
                (format!("for {cut}\n"), "for (the token) "),
                (format!("for {}", &token[..12]), "for (the token)"),
                (format!("for {cut}; no"), "for (the token); no"),
                (format!("for {cut}\0no"), "for (the token) no"),
                (format!("for {cut}…"), "for (the token)…"),
                // The words end at the header, whole, cut short or renewed.
                (format!("Basic {base64} no"), "Basic (the token)"),
                (format!("Basic {renewed}, no"), "Basic (the token)"),
                (format!("Basic {}", &base64[..30]), "Basic (the token)"),
                (format!("{base64}, {base64}."), "(the token)"),
                (format!("{base64}/{token}/a"), "(the token)"),
                (format!("{base64}{cut}"), "(the token)"),
                (format!("{token}{base64}"), "(the token)(the token)"),
                (format!("{cut}{base64}"), "(the token)(the token)"),
                // Broken over lines, as they are and as a push's are joined.
                (wrapped(76, "\n") + " no", "(the token)"),
                (wrapped(76, "\r\n  ") + " no", "(the token)"),
                (wrapped(76, "; ") + " no", "(the token)"),
                (wrapped(76, "\nremote: "), "(the token)"),
            ] {
                let error = Error::Other(words.clone()).without(&token);
                assert_eq!(error.why(), clean, "{words:?}");
            }
        }
    }

    /// By the character and not the byte, and where a token cut short is
    /// followed by what it goes on with: the first letter of another. This one
    /// has its own beginning in it again.
    #[test]
    fn a_token_of_any_letters_is_taken_out() {
        let token = "añadido-made-up-añadido-made-ü";
        let cut = "añadido-made-up-";
        for (words, clean) in [
            (format!("é{token}ü"), "é(the token)ü"),
            (format!("{cut}é; ñ"), "(the token)é; ñ"),
            (format!("for {cut}{token}, no"), "for (the token), no"),
            ("añadido-mad é".to_string(), "añadido-mad é"),
        ] {
            let error = Error::Other(words).without(token);
            assert_eq!(error.why(), clean);
        }
    }

    #[test]
    fn other_words_of_a_servers_stay() {
        let [short, long] = tokens();
        for token in [&short, &long, ""] {
            for words in [
                "github_pat_ and ghu_ begin tokens; use one",
                "use a token that begins ghu_",
                "tokens must begin with github_pat_",
                "x-access-token: refused; see a/b/c+d==",
                "eC1hY2Nlc3M is no header",
            ] {
                let error = Error::Other(words.into()).without(token);
                assert_eq!(error.why(), words);
            }
        }
    }

    /// The refusal's words are cut, and the token is out of them by then.
    #[test]
    fn a_long_refusal_shows_no_part_of_the_token() {
        let [_, token] = tokens();
        for said in [token.as_str(), &token[..60], &in_base64(&token)] {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/data.git", server.local_addr().unwrap());
            let body = ".".repeat(440) + said;
            let answering = std::thread::spawn(move || {
                let (mut stream, _) = server.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]).unwrap();
                let length = body.len();
                write!(
                    stream,
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\n\
                     Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            });
            let mut connection = Connection::new(&url, &token).unwrap();
            let error = connection.ask(Service::Fetch).err().unwrap();
            answering.join().unwrap();
            let clean = ".".repeat(440) + "(the token) (HTTP status 403 Forbidden)";
            assert_eq!(error, Error::TokenRefused(clean));
        }
    }

    #[test]
    fn the_token_goes_over_http_to_this_machine_alone() {
        let goes = |url: &str| Connection::new(url, "secret").is_ok();
        for url in [
            "https://git.invalid/a.git",
            "http://localhost:8080/a.git",
            "http://127.0.0.1/a.git",
            "http://[::1]:8080/a.git",
        ] {
            assert!(goes(url), "{url}");
        }
        for url in [
            "http://git.invalid/a.git",
            "http://127.0.0.1.git.invalid/a.git",
            "http://localhost.git.invalid/a.git",
            "http://192.168.1.2/a.git",
            "git://localhost/a.git",
        ] {
            assert!(!goes(url), "{url}");
        }
    }

    /// The errors as pilot-logbook-tauri#56 read them in the iOS simulator:
    /// there is no iOS here to raise them.
    #[test]
    fn apples_codes_tell_a_certificate_from_a_lost_connection() {
        let written = |code: i32| {
            format!("reqwest::Error {{ kind: Request, source: Error {{ code: {code}, message: \"…\" }} }}")
        };
        for certificate in [-67843, -67602, -9807, -9813, -9843] {
            assert!(
                apples_certificate_code(&written(certificate)),
                "{certificate}"
            );
        }
        for lost in [-9806, -9805, -9816, 61, -36] {
            assert!(!apples_certificate_code(&written(lost)), "{lost}");
        }
        assert!(!apples_certificate_code(
            "Os { code: 61, kind: ConnectionRefused }"
        ));
        assert!(!apples_certificate_code("no code at all"));
    }
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Signing in to the server that holds the repository, by the device flow
//! (RFC 8628): the person enters a code at the server, in their own browser,
//! and the application is given a token. With the feature `sign-in` alone.
//!
//! It is for the host, and no page needs a token from it: what a page shows is
//! the code to enter ([`DeviceCode`]), whether it is still waited for
//! ([`Step`]), and who is signed in ([`SignedIn`]). Before each call of the
//! store's that takes a token, the host asks for one good now
//! ([`SignIn::token_for`]).
//!
//! Where the sign-in is kept is the host's ([`Keep`]); nothing is written
//! here. No token or code is in an error, a log or a `Debug`, and neither are
//! the server's own words, which could repeat one.
//!
//! As the store's, every call waits for the disk or the network, and can be
//! made from any thread, and from within tokio.

mod flow;
#[cfg(test)]
mod renewal_tests;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::Error;

use flow::Tokens;

pub use flow::SignInServer;

type Result<T> = std::result::Result<T, SignInError>;

/// A token, or a code that is as good as one. Its `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(secret: impl Into<String>) -> Token {
        Token(secret.into())
    }

    /// The token itself, to send to the server it is for, or to keep.
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Token(not shown)")
    }
}

/// A sign-in as it is kept: its tokens, the repository they are for, and whose
/// they are. The host spells it as it likes, and keeps all of it as one: a
/// refresh token is good once, so an old one put back with a new token is no
/// sign-in. Times are in milliseconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub access_token: Token,
    /// When the token stops working; none if the server gave it no end.
    pub expires_at: Option<i64>,
    /// Renews the token, once; none if the server gave none.
    pub refresh_token: Option<Token>,
    /// When the refresh token stops working; none if the server gave it no end.
    pub refresh_expires_at: Option<i64>,
    /// The address of the repository the sign-in is for; none until it is found.
    pub repository: Option<String>,
    /// The account signed in, as the server names it; none until it is known.
    pub account: Option<String>,
}

/// Where a host keeps the sign-in: a phone's Keystore or Keychain, or a file
/// only the user can read, outside the copy of the repository.
///
/// It is called one call at a time by each `SignIn`, and must not call it back.
pub trait Keep: Send + Sync {
    /// What is kept, or none; none too for what can't be read as a sign-in.
    fn load(&self) -> std::result::Result<Option<Kept>, NotKept>;
    /// Keep this in place of what is kept, whole or not at all, and answer
    /// once it would outlast the application being killed.
    fn save(&self, kept: &Kept) -> std::result::Result<(), NotKept>;
    /// Forget what is kept. Done already where nothing is.
    fn clear(&self) -> std::result::Result<(), NotKept>;
}

/// A host's keep failed. It has no room for why, which could hold what was
/// being kept: the host notes that itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotKept;

/// A sign-in kept in memory alone, for an application's tests. Its clones are
/// the one keep.
#[derive(Debug, Clone, Default)]
pub struct KeptInMemory(Arc<Mutex<Option<Kept>>>);

impl Keep for KeptInMemory {
    fn load(&self) -> std::result::Result<Option<Kept>, NotKept> {
        Ok(lock(&self.0).clone())
    }
    fn save(&self, kept: &Kept) -> std::result::Result<(), NotKept> {
        *lock(&self.0) = Some(kept.clone());
        Ok(())
    }
    fn clear(&self) -> std::result::Result<(), NotKept> {
        *lock(&self.0) = None;
        Ok(())
    }
}

/// What went wrong, by kind: the words are the application's. What `Display`
/// says is for a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInError {
    /// The person said no at the server.
    Denied,
    /// The code ran out before it was entered.
    CodeExpired,
    /// The wait was stopped (`DeviceCode::stop`), and nobody was signed in.
    Stopped,
    /// The server refused the application or its request, by the standard's
    /// error code (or GitHub's), where it is one known here.
    Refused(&'static str),
    /// There is no sign-in here to give a token: none was made, or it is over,
    /// and the person signs in again.
    Ended(Ended),
    /// No sign-in kept here is for the repository a token was asked for.
    NotForRepository,
    /// The sign-in kept is no longer the one asked with: another was made
    /// meanwhile, or it was renewed. Ask again with `SignIn::token`'s.
    Changed,
    /// The host's keep failed. Where that was in keeping or forgetting, nobody
    /// is signed in as far as this `SignIn` goes, whatever the keep holds; a
    /// host whose keep may still hold a sign-in notes that beside it, so as
    /// not to load it once it starts again.
    NotKept,
    /// The server was not reached, or what answered was not it deciding
    /// anything, as the store says it of a save: `Error::Unreachable` or
    /// `Error::Certificate`. The same may be asked again.
    OutOfReach(Error),
    /// None of the kinds above: an address that can't be used, or an answer
    /// that is not a sign-in's.
    Other(String),
}

/// Why there is no sign-in here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Nobody is signed in: none was made, or it was signed out of.
    NotSignedIn,
    /// Its token ran out, and the server gave nothing to renew it with.
    Expired,
    /// It went unused for as long as its refresh token lasts.
    Unused,
    /// The server would not renew it, by its error code as in
    /// `SignInError::Refused`: its access was revoked there, or the answer to
    /// an earlier renewal was lost, among others.
    Refused(&'static str),
}

impl SignInError {
    fn from_transport(error: Error) -> SignInError {
        match error {
            Error::Unreachable(_) | Error::Certificate(_) => SignInError::OutOfReach(error),
            _ => SignInError::Other("the request could not be made".to_string()),
        }
    }
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            SignInError::Denied => f.write_str("the sign-in was denied at the server"),
            SignInError::CodeExpired => f.write_str("the code ran out before it was entered"),
            SignInError::Stopped => f.write_str("the sign-in was stopped"),
            SignInError::Refused(code) => write!(f, "the server refused the sign-in: {code}"),
            SignInError::Ended(Ended::NotSignedIn) => f.write_str("nobody is signed in"),
            SignInError::Ended(Ended::Expired) => f.write_str("the sign-in has expired"),
            SignInError::Ended(Ended::Unused) => f.write_str("the sign-in ended, unused"),
            SignInError::Ended(Ended::Refused(code)) => {
                write!(f, "the server would not renew the sign-in: {code}")
            }
            SignInError::NotForRepository => {
                f.write_str("no sign-in kept here is for that repository")
            }
            SignInError::Changed => f.write_str("the sign-in kept here has changed"),
            SignInError::NotKept => f.write_str("the sign-in could not be kept here"),
            SignInError::OutOfReach(why) => why.fmt(f),
            SignInError::Other(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for SignInError {}

impl From<NotKept> for SignInError {
    fn from(_: NotKept) -> Self {
        SignInError::NotKept
    }
}

/// Who is signed in, as a page may be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    /// The address of the repository it is for; none until it is found.
    pub repository: Option<String>,
    /// The account, as the server names it; none until it is known.
    pub account: Option<String>,
}

/// A code for the person to enter at the server, and what is polled with,
/// which stays in here. A host shares it (an `Arc`) between what waits and what
/// may stop the wait.
pub struct DeviceCode {
    /// What the person enters.
    pub user_code: String,
    /// Where they enter it.
    pub verification_uri: String,
    /// When the code stops working, in milliseconds since 1970.
    pub expires_at: i64,
    device_code: Token,
    /// Held while the server is asked: one poll at a time. Taken before `state`.
    polling: Mutex<Polling>,
    /// Held while the sign-in is kept, so that a stop comes before it or after.
    state: Mutex<State>,
    stopped: Condvar,
}

struct Polling {
    interval: i64,
    next: i64,
    /// Why the last poll was not answered, if it was not.
    unreached: Option<Error>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Waiting,
    SignedIn,
    Stopped,
}

impl DeviceCode {
    /// Stop waiting for the code: once this answers, nobody is signed in by
    /// it, even if the token came with a poll under way, unless they were
    /// already. It waits for no server, and wakes a `SignIn::wait`.
    pub fn stop(&self) {
        let mut state = lock(&self.state);
        if *state == State::Waiting {
            *state = State::Stopped;
        }
        self.stopped.notify_all();
    }
}

impl fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("DeviceCode")
            .field("verification_uri", &self.verification_uri)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// What one step of the wait came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The code is not entered yet: take a step again in `again_in`.
    Pending { again_in: Duration },
    /// The server was not reached at the last poll. The code is still good:
    /// take a step again in `again_in`.
    OutOfReach { again_in: Duration, why: Error },
    /// The person is signed in, and the sign-in kept.
    SignedIn,
}

/// The time, handed in so that the tests need not wait for it.
trait Clock: Send + Sync {
    /// In milliseconds since 1970.
    fn now(&self) -> i64;
    /// Wait this long, or until the code is stopped.
    fn pause(&self, code: &DeviceCode, wait: Duration);
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |since| since.as_millis() as i64)
    }
    fn pause(&self, code: &DeviceCode, wait: Duration) {
        let waiting = |state: &mut State| *state == State::Waiting;
        let state = lock(&code.state);
        drop(code.stopped.wait_timeout_while(state, wait, waiting));
    }
}

/// RFC 8628, section 3.5: each `slow_down` adds this to the interval.
const SLOW_DOWN: i64 = 5_000;

/// A token is renewed this long before it ends, in milliseconds, so that one
/// handed out outlasts the call it is for.
const EARLY: i64 = 5 * 60 * 1000;

/// The sign-in of one application to one server. A host makes one for each
/// keep, and shares it: what it does in turn is in turn within it alone.
pub struct SignIn {
    server: SignInServer,
    keep: Box<dyn Keep>,
    /// Held over a whole renewal, the server's answer and all: a refresh token
    /// is good once, so all who ask share one renewal. Taken before `keeping`.
    renewing: Mutex<()>,
    /// Held over each use of the keep, and never while a server is asked.
    keeping: Mutex<Keeping>,
    clock: Box<dyn Clock>,
}

#[derive(Default)]
struct Keeping {
    /// Whether the keep failed to keep or forget a sign-in: what it holds is
    /// not used until it keeps another.
    failed: bool,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut shown = f.debug_struct("SignIn");
        shown.field("server", &self.server).finish_non_exhaustive()
    }
}

impl SignIn {
    pub fn new(server: SignInServer, keep: impl Keep + 'static) -> SignIn {
        SignIn {
            server,
            keep: Box::new(keep),
            renewing: Mutex::default(),
            keeping: Mutex::default(),
            clock: Box::new(SystemClock),
        }
    }

    /// Begin signing in: ask for a code for the person to enter.
    pub fn begin(&self) -> Result<DeviceCode> {
        let code = self.server.code(self.clock.now())?;
        Ok(DeviceCode {
            user_code: code.user_code,
            verification_uri: code.verification_uri,
            expires_at: code.expires_at,
            device_code: code.device_code,
            polling: Mutex::new(Polling {
                interval: code.interval,
                next: self.clock.now().saturating_add(code.interval),
                unreached: None,
            }),
            state: Mutex::new(State::Waiting),
            stopped: Condvar::new(),
        })
    }

    /// One step of the wait: ask the server whether the code was entered, if
    /// its interval has passed, and keep the sign-in if it was, for no
    /// repository yet. Asked sooner, it answers as the last poll did. Not
    /// asking again is stopping, but for a poll under way
    /// (`DeviceCode::stop`).
    ///
    /// An error ends the wait: `Denied`, `CodeExpired`, `Stopped`, `NotKept`,
    /// or a request the server turned down. `OutOfReach` as an error is a
    /// code whose time ran out with the server not reached: whether it was
    /// entered is not known.
    pub fn step(&self, code: &DeviceCode) -> Result<Step> {
        let mut polling = lock(&code.polling);
        match *lock(&code.state) {
            State::Waiting => {}
            State::SignedIn => return Ok(Step::SignedIn),
            State::Stopped => return Err(SignInError::Stopped),
        }
        let now = self.clock.now();
        let left = polling.next.saturating_sub(now);
        // More is left than an interval only if the clock was put back.
        if left > 0 && left <= polling.interval {
            return Ok(polling.waiting(left));
        }
        let answer = self.server.poll(&code.device_code, now);

        let mut state = lock(&code.state);
        if *state == State::Stopped {
            return Err(SignInError::Stopped);
        }
        let error = match answer {
            Ok(tokens) => {
                self.save(&mut lock(&self.keeping), &tokens.kept(None, None))?;
                *state = State::SignedIn;
                return Ok(Step::SignedIn);
            }
            Err(error) => error,
        };
        let (unreached, at_the_end) = match error {
            SignInError::Refused("authorization_pending") => (None, SignInError::CodeExpired),
            SignInError::Refused("slow_down") => {
                polling.interval = polling.interval.saturating_add(SLOW_DOWN);
                (None, SignInError::CodeExpired)
            }
            SignInError::OutOfReach(ref why) => (Some(why.clone()), error),
            SignInError::Refused("access_denied") => return Err(SignInError::Denied),
            SignInError::Refused("expired_token") => return Err(SignInError::CodeExpired),
            error => return Err(error),
        };
        // Asked first, and only then timed: a person back late from the server
        // may have approved in time, and the server is the one that knows.
        let now = self.clock.now();
        if now >= code.expires_at {
            return Err(at_the_end);
        }
        polling.unreached = unreached;
        polling.next = now.saturating_add(polling.interval);
        Ok(polling.waiting(polling.interval))
    }

    /// Wait until the person has entered the code, a `step` at a time. It ends
    /// as a step does, and with `Stopped` at once when the code is stopped.
    /// `on_reach` is told why when the server is first not reached, and told
    /// `None` when it next answers, and at no other time.
    pub fn wait(&self, code: &DeviceCode, on_reach: &mut dyn FnMut(Option<&Error>)) -> Result<()> {
        let mut was_reached = true;
        loop {
            let (again_in, why) = match self.step(code)? {
                Step::SignedIn => return Ok(()),
                Step::Pending { again_in } => (again_in, None),
                Step::OutOfReach { again_in, why } => (again_in, Some(why)),
            };
            if was_reached != why.is_none() {
                was_reached = why.is_none();
                on_reach(why.as_ref());
            }
            self.clock.pause(code, again_in);
        }
    }

    /// Who is signed in, or none. The sign-in may yet turn out to have ended.
    pub fn signed_in(&self) -> Result<Option<SignedIn>> {
        let kept = self.load(&lock(&self.keeping))?;
        Ok(kept.map(|kept| SignedIn {
            repository: kept.repository,
            account: kept.account,
        }))
    }

    /// A token that is good now, renewed first if it is about to end, for
    /// asking the server what the sign-in reaches. For the repository once
    /// found, ask `token_for`.
    ///
    /// `Ended` and `NotKept` are for the person to sign in again. With
    /// `OutOfReach`, or a request the server turned down (`Other`), the
    /// sign-in stands, and the next to ask tries again.
    pub fn token(&self) -> Result<Token> {
        Ok(self.good()?.access_token)
    }

    /// A token that is good now, as `token` answers one, for `repository`
    /// alone: `NotForRepository` where the sign-in kept is for another, or for
    /// none yet, or there is none. That is asked before anything is renewed,
    /// so that no refresh token is spent for a repository it is not for.
    pub fn token_for(&self, repository: &str) -> Result<Token> {
        let is_for_it = |kept: &Kept| kept.repository.as_deref() == Some(repository);
        let kept = self.load(&lock(&self.keeping))?;
        if !kept.as_ref().is_some_and(is_for_it) {
            return Err(SignInError::NotForRepository);
        }
        // Another may have signed in while it was renewed.
        let kept = Some(self.good()?).filter(is_for_it);
        Ok(kept.ok_or(SignInError::NotForRepository)?.access_token)
    }

    /// Note the repository the sign-in is for, found by asking the server with
    /// `token`: `token_for` then answers for that one. `Changed` where another
    /// sign-in is kept by now, which never found it.
    pub fn reaches(&self, token: &Token, repository: &str) -> Result<()> {
        self.note(token, |kept| kept.repository = Some(repository.to_string()))
    }

    /// Note whose sign-in it is, as the server names the account when asked
    /// with `token`, and as `reaches` does.
    pub fn signed_in_as(&self, token: &Token, account: &str) -> Result<()> {
        self.note(token, |kept| kept.account = Some(account.to_string()))
    }

    fn note(&self, token: &Token, found: impl FnOnce(&mut Kept)) -> Result<()> {
        let mut keeping = lock(&self.keeping);
        let kept = self.load(&keeping)?;
        let mut kept = kept.ok_or(SignInError::Ended(Ended::NotSignedIn))?;
        if kept.access_token != *token {
            return Err(SignInError::Changed);
        }
        found(&mut kept);
        self.save(&mut keeping, &kept)
    }

    /// The sign-in kept, renewed first if its token is about to end. What is
    /// kept is read again once the server has answered, and decides: someone
    /// may have signed out meanwhile, or signed in again, or another process
    /// may have renewed it first.
    fn good(&self) -> Result<Kept> {
        let _alone = lock(&self.renewing);
        let mut asked: Option<(Token, Result<Tokens>)> = None;
        loop {
            let mut keeping = lock(&self.keeping);
            let kept = self.load(&keeping)?;
            let kept = kept.ok_or(SignInError::Ended(Ended::NotSignedIn))?;
            if let Some((with, answer)) = asked.take() {
                if kept.refresh_token.as_ref() == Some(&with) {
                    return self.settle(&mut keeping, kept, answer);
                }
                // Not the one asked for any more: what came back is dropped.
            }
            let now = self.clock.now();
            let ends_by = |end: Option<i64>, time| end.is_some_and(|end| end <= time);
            if !ends_by(kept.expires_at, now.saturating_add(EARLY)) {
                return Ok(kept);
            }
            let Some(refresh_token) = kept.refresh_token else {
                return self.end(&mut keeping, Ended::Expired);
            };
            if ends_by(kept.refresh_expires_at, now) {
                return self.end(&mut keeping, Ended::Unused);
            }
            // Not held while the server is asked: signing out does not wait for it.
            drop(keeping);
            let answer = self.server.renew(&refresh_token, now);
            asked = Some((refresh_token, answer));
        }
    }

    /// What the server answered to renewing `kept`, which is still what is
    /// kept. The new tokens are kept before any is handed out: the old refresh
    /// token is spent, so a new one used and not kept could never be renewed.
    fn settle(&self, keeping: &mut Keeping, kept: Kept, answer: Result<Tokens>) -> Result<Kept> {
        let tokens = match answer {
            Ok(tokens) => tokens,
            Err(SignInError::Refused(code)) => return self.end(keeping, Ended::Refused(code)),
            Err(error) => return Err(error),
        };
        let mut renewed = tokens.kept(kept.repository, kept.account);
        if renewed.refresh_token.is_none() {
            // RFC 6749, section 6: the server may give no new one, and the old
            // one is then still good.
            renewed.refresh_token = kept.refresh_token;
            renewed.refresh_expires_at = kept.refresh_expires_at;
        }
        self.save(keeping, &renewed)?;
        Ok(renewed)
    }

    fn end(&self, keeping: &mut Keeping, why: Ended) -> Result<Kept> {
        self.clear(keeping)?;
        Err(SignInError::Ended(why))
    }

    /// Forget the sign-in here, and what a renewal under way brings back. The
    /// server is told nothing: the token lasts until it ends.
    pub fn sign_out(&self) -> Result<()> {
        self.clear(&mut lock(&self.keeping))
    }

    fn load(&self, keeping: &Keeping) -> Result<Option<Kept>> {
        match keeping.failed {
            true => Ok(None),
            false => Ok(self.keep.load()?),
        }
    }

    /// Keep a sign-in, or be signed out: what was kept before is not used in
    /// its place, as its refresh token may be spent.
    fn save(&self, keeping: &mut Keeping, kept: &Kept) -> Result<()> {
        let saved = self.keep.save(kept);
        keeping.failed = saved.is_err();
        if saved.is_err() {
            // So that it is not found once the application starts again.
            let _ = self.keep.clear();
        }
        Ok(saved?)
    }

    fn clear(&self, keeping: &mut Keeping) -> Result<()> {
        let cleared = self.keep.clear();
        keeping.failed = cleared.is_err();
        Ok(cleared?)
    }
}

impl Polling {
    fn waiting(&self, left: i64) -> Step {
        let again_in = Duration::from_millis(left.max(0) as u64);
        match self.unreached.clone() {
            None => Step::Pending { again_in },
            Some(why) => Step::OutOfReach { again_in, why },
        }
    }
}

/// What a thread that panicked held is still whole: each is set in one go.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

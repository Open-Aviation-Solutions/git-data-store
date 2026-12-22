// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Signing in to the server that holds the repository, by the device flow
//! (RFC 8628): the person enters a code at the server, in their own browser,
//! and the application is given a token. With the feature `sign-in` alone.
//!
//! It is for the host, and no page needs a token from it: what a page shows is
//! the code to enter ([`DeviceCode`]), whether it is still waited for
//! ([`Step`]), and who is signed in ([`SignedIn`]).
//!
//! Where the sign-in is kept is the host's ([`Keep`]); nothing is written
//! here. No token or code is in an error, a log or a `Debug`, and neither are
//! the server's own words, which could repeat one.
//!
//! As the store's, every call waits for the disk or the network, and can be
//! made from any thread, and from within tokio.

mod flow;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::Error;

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
/// It is called one call at a time by each `SignIn`, whose other calls wait for
/// it: `step`, `signed_in` and `sign_out`, from any thread. So it must neither
/// call that `SignIn` nor wait for a thread that does. A host whose keep needs
/// one thread (the main one, say) makes none of those calls on it. Only
/// `DeviceCode::stop` never waits for the keep.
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
    /// The wait was stopped (`DeviceCode::stop`, or `SignIn::sign_out`), and
    /// nobody was signed in by it.
    Stopped,
    /// The server refused the application or its request, by the standard's
    /// error code (or GitHub's), where it is one known here.
    Refused(&'static str),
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
    /// Where they enter it: `https://`, but on this machine itself. It may hold
    /// the code too.
    pub verification_uri: String,
    /// When the code stops working, in milliseconds since 1970.
    pub expires_at: i64,
    device_code: Token,
    /// When the code runs out, by `Clock::elapsed`.
    runs_out: i64,
    /// `Keeping::sign_outs` as the code was asked for.
    sign_outs: u64,
    /// Held over a poll, and the keeping of what it brings: one at a time.
    polling: Mutex<Polling>,
    /// How the wait ended, once it has. Held for a moment, with no lock taken
    /// under it, and never over the server or the keep: a stop waits for
    /// neither.
    ended: Mutex<Option<Result<()>>>,
    has_ended: Condvar,
}

/// Its times are by `Clock::elapsed`.
struct Polling {
    interval: i64,
    next: i64,
    /// Why the last poll was not answered, if it was not.
    unreached: Option<Error>,
}

impl DeviceCode {
    /// Stop waiting for the code: nobody is then signed in by it, even if the
    /// token comes with a poll under way. It waits for neither the server nor
    /// the keep, so any thread may call it, and it wakes a `SignIn::wait`.
    ///
    /// A stop that comes once the sign-in is being kept is too late, as one
    /// after it is: the step answers `SignedIn`, and so does
    /// `SignIn::signed_in`, which waits for the keep. To be signed out
    /// whichever came first, use `SignIn::sign_out`.
    pub fn stop(&self) {
        let _ = self.end(Err(SignInError::Stopped));
    }

    /// End the wait so, unless it ended before, and answer how it did.
    fn end(&self, how: Result<()>) -> Result<Step> {
        let how = lock(&self.ended).get_or_insert(how).clone();
        self.has_ended.notify_all();
        how.map(|()| Step::SignedIn)
    }
}

impl fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("DeviceCode")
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
    /// In milliseconds since 1970, as the device has it: a person may change it.
    fn now(&self) -> i64;
    /// Milliseconds gone by, from no time in particular: no change of the
    /// clock moves it. It may stand still while the device sleeps.
    fn elapsed(&self) -> i64;
    /// Wait this long, or until the wait for the code has ended.
    fn pause(&self, code: &DeviceCode, wait: Duration);
}

struct SystemClock(Instant);

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |since| since.as_millis() as i64)
    }
    fn elapsed(&self) -> i64 {
        self.0.elapsed().as_millis() as i64
    }
    fn pause(&self, code: &DeviceCode, wait: Duration) {
        let ended = lock(&code.ended);
        drop(
            code.has_ended
                .wait_timeout_while(ended, wait, |ended| ended.is_none()),
        );
    }
}

/// RFC 8628, section 3.5: each `slow_down` adds this to the interval.
const SLOW_DOWN: i64 = 5_000;

/// The sign-in of one application to one server. A host makes one for each
/// keep, and shares it: what it does in turn is in turn within it alone.
pub struct SignIn {
    server: SignInServer,
    keep: Box<dyn Keep>,
    /// Held over each use of the keep, and never while a server is asked. A
    /// `DeviceCode`'s `polling` is taken before it, and its `ended` after.
    keeping: Mutex<Keeping>,
    clock: Box<dyn Clock>,
}

#[derive(Default)]
struct Keeping {
    /// Whether the keep failed to keep or forget a sign-in: what it holds is
    /// not used until it keeps another.
    failed: bool,
    /// How often the person has signed out: a wait begun before the last is
    /// over.
    sign_outs: u64,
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
            keeping: Mutex::default(),
            clock: Box::new(SystemClock(Instant::now())),
        }
    }

    /// Begin signing in: ask for a code for the person to enter.
    pub fn begin(&self) -> Result<DeviceCode> {
        let sign_outs = lock(&self.keeping).sign_outs;
        let (now, elapsed) = (self.clock.now(), self.clock.elapsed());
        let code = self.server.code(now)?;
        let lasts = code.expires_at.saturating_sub(now);
        Ok(DeviceCode {
            user_code: code.user_code,
            verification_uri: code.verification_uri,
            expires_at: code.expires_at,
            device_code: code.device_code,
            runs_out: elapsed.saturating_add(lasts),
            sign_outs,
            polling: Mutex::new(Polling {
                interval: code.interval,
                next: self.clock.elapsed().saturating_add(code.interval),
                unreached: None,
            }),
            ended: Mutex::default(),
            has_ended: Condvar::new(),
        })
    }

    /// One step of the wait: ask the server whether the code was entered, if
    /// its interval has passed, and keep the sign-in if it was, for no
    /// repository yet. Asked sooner, it answers as the last poll did. Not
    /// asking again is stopping, but for a poll under way
    /// (`DeviceCode::stop`). Its `SignIn` is the one that began the code.
    ///
    /// An error ends the wait: `Denied`, `CodeExpired`, `Stopped` (by a
    /// `sign_out` too), `NotKept`, or a request the server turned down.
    /// `OutOfReach` as an error is a code whose time ran out with the server
    /// not reached: whether it was entered is not known. However it ended,
    /// each later step answers the same, and asks the server nothing.
    pub fn step(&self, code: &DeviceCode) -> Result<Step> {
        let mut polling = lock(&code.polling);
        if let Some(how) = lock(&code.ended).clone() {
            return how.map(|()| Step::SignedIn);
        }
        if lock(&self.keeping).sign_outs != code.sign_outs {
            return code.end(Err(SignInError::Stopped));
        }
        let left = polling.next.saturating_sub(self.clock.elapsed());
        if left > 0 {
            return Ok(polling.waiting(left));
        }
        let answer = self.server.poll(&code.device_code, self.clock.now());
        let error = match answer {
            Ok(tokens) => return self.signs_in(code, &tokens.kept(None, None)),
            Err(error) => error,
        };
        let (unreached, at_the_end) = match error {
            SignInError::Refused("authorization_pending") => (None, SignInError::CodeExpired),
            SignInError::Refused("slow_down") => {
                polling.interval = polling.interval.saturating_add(SLOW_DOWN);
                (None, SignInError::CodeExpired)
            }
            SignInError::OutOfReach(ref why) => (Some(why.clone()), error),
            SignInError::Refused("access_denied") => return code.end(Err(SignInError::Denied)),
            SignInError::Refused("expired_token") => {
                return code.end(Err(SignInError::CodeExpired));
            }
            error => return code.end(Err(error)),
        };
        // Asked first, and only then timed: a person back late from the server
        // may have approved in time, and the server is the one that knows.
        let elapsed = self.clock.elapsed();
        if elapsed >= code.runs_out {
            return code.end(Err(at_the_end));
        }
        polling.unreached = unreached;
        polling.next = elapsed.saturating_add(polling.interval);
        Ok(polling.waiting(polling.interval))
    }

    /// Keep the sign-in that `code` brought, unless the wait was stopped or
    /// the person signed out since it began.
    fn signs_in(&self, code: &DeviceCode, kept: &Kept) -> Result<Step> {
        let mut keeping = lock(&self.keeping);
        if keeping.sign_outs != code.sign_outs {
            return code.end(Err(SignInError::Stopped));
        }
        // Not kept until it is, and a stop comes too late from here on.
        let not_kept = code.end(Err(SignInError::NotKept));
        if not_kept != Err(SignInError::NotKept) {
            return not_kept;
        }
        self.save(&mut keeping, kept)?;
        *lock(&code.ended) = Some(Ok(()));
        Ok(Step::SignedIn)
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

    /// Forget the sign-in here, and stop every wait for a code begun before:
    /// once this answers, none of them signs anybody in. It waits for the
    /// keep, and for no server. The server is told nothing: the token lasts
    /// until it ends.
    pub fn sign_out(&self) -> Result<()> {
        let mut keeping = lock(&self.keeping);
        keeping.sign_outs += 1;
        self.clear(&mut keeping)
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
        // Failed until it has not: a keep may panic.
        keeping.failed = true;
        let saved = self.keep.save(kept);
        keeping.failed = saved.is_err();
        if saved.is_err() {
            // So that it is not found once the application starts again.
            let _ = self.keep.clear();
        }
        Ok(saved?)
    }

    fn clear(&self, keeping: &mut Keeping) -> Result<()> {
        keeping.failed = true;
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

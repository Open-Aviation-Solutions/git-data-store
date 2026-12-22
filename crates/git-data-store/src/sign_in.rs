// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Signing in to the server that holds the repository, by the device flow
//! (RFC 8628): the person enters a code at the server, in their own browser,
//! and the application is given a token. So far it asks for the code: the wait
//! for it, and the token, are the next parts of git-data-store#61. With the feature `sign-in` alone.
//!
//! It is for the host, and no page needs a token from it: what a page shows is
//! the code to enter ([`DeviceCode`]). Nothing is written here. No token or
//! code is in an error, a log or a `Debug`, and neither are the server's own
//! words, which could repeat one.
//!
//! As the store's, every call waits for the disk or the network, and can be
//! made from any thread, and from within tokio.

mod flow;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::Error;

pub use flow::SignInServer;

type Result<T> = std::result::Result<T, SignInError>;

/// What went wrong, by kind: the words are the application's. What `Display`
/// says is for a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInError {
    /// The server refused the application or its request, by the standard's
    /// error code (or GitHub's), where it is one known here.
    Refused(&'static str),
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
            SignInError::Refused(code) => write!(f, "the server refused the sign-in: {code}"),
            SignInError::OutOfReach(why) => why.fmt(f),
            SignInError::Other(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for SignInError {}

/// A code for the person to enter at the server.
pub struct DeviceCode {
    /// What the person enters.
    pub user_code: String,
    /// Where they enter it: `https://`, but on this machine itself. It may hold
    /// the code too.
    pub verification_uri: String,
    /// When the code stops working, in milliseconds since 1970.
    pub expires_at: i64,
}

impl fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("DeviceCode")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// The time, handed in so that the tests need not wait for it.
trait Clock: Send + Sync {
    /// In milliseconds since 1970.
    fn now(&self) -> i64;
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        since.map_or(0, |since| since.as_millis() as i64)
    }
}

/// The sign-in of one application to one server.
pub struct SignIn {
    server: SignInServer,
    clock: Box<dyn Clock>,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut shown = f.debug_struct("SignIn");
        shown.field("server", &self.server).finish_non_exhaustive()
    }
}

impl SignIn {
    pub fn new(server: SignInServer) -> SignIn {
        SignIn {
            server,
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
        })
    }
}

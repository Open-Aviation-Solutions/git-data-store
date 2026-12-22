// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What is said to the server that signs a person in: the device flow's two
//! requests (RFC 8628), and the one that renews a token (RFC 6749, section 6).
//! Nothing here is any one server's, and nothing the
//! server says is passed on in its own words: it could repeat what it was sent.

use reqwest::{StatusCode, Url};
use serde_json::{Map, Value};

use super::{Kept, SignInError, Token};
use crate::transport::{checked, post_form};
use crate::Error;

/// The error codes a server answers with, of the standards' (RFC 6749, section
/// 5.2, and RFC 8628, section 3.5) and GitHub's: the only ones named in an
/// error, each as it is spelled here.
const CODES: [&str; 15] = [
    "access_denied",
    "authorization_pending",
    "bad_refresh_token",
    "bad_verification_code",
    "device_flow_disabled",
    "expired_token",
    "incorrect_client_credentials",
    "incorrect_device_code",
    "invalid_client",
    "invalid_grant",
    "invalid_request",
    "invalid_scope",
    "slow_down",
    "unauthorized_client",
    "unsupported_grant_type",
];

/// Those that say, of a renewal, that the refresh token itself is no good. Any
/// other is about the request, the application or something on the way, and
/// says nothing of the sign-in.
pub(super) const RENEWS_NO_MORE: [&str; 3] = [
    // GitHub's "Generating a user access token for a GitHub App": the refresh
    // token is "invalid or expired".
    "bad_refresh_token",
    // RFC 6749, section 5.2: "invalid, expired, revoked" or another client's.
    "invalid_grant",
    // GitHub's answer to a refresh token used already, as pilot-logbook has it
    // (`web/tests/sign-in.test.ts`). GitHub documents it for a wrong client id,
    // for which the refresh token is no good either.
    "incorrect_client_credentials",
];

/// The server signed in with: its two endpoints, and the client the
/// application is to it.
#[derive(Debug, Clone)]
pub struct SignInServer {
    client_id: String,
    device_code_url: Url,
    token_url: Url,
}

/// A token, and what renews it, as `Kept` has them.
pub(super) struct Tokens {
    pub access_token: Token,
    pub expires_at: Option<i64>,
    pub refresh_token: Option<Token>,
    pub refresh_expires_at: Option<i64>,
}

impl Tokens {
    pub fn kept(self, repository: Option<String>, account: Option<String>) -> Kept {
        Kept {
            access_token: self.access_token,
            expires_at: self.expires_at,
            refresh_token: self.refresh_token,
            refresh_expires_at: self.refresh_expires_at,
            repository,
            account,
        }
    }
}

/// A code just asked for.
pub(super) struct Code {
    pub device_code: Token,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: i64,
    /// The least time between polls, in milliseconds.
    pub interval: i64,
}

impl SignInServer {
    /// `client_id` is the application's own, and public: the device flow has
    /// no secret. The addresses are where a code is asked for, and where the
    /// token is polled for and renewed. Each must be `https://`, but to this
    /// machine itself, and hold no user name or password.
    pub fn new(
        client_id: &str,
        device_code_url: &str,
        token_url: &str,
    ) -> Result<SignInServer, SignInError> {
        Ok(SignInServer {
            client_id: client_id.to_string(),
            device_code_url: address(device_code_url, "the address a code is asked for at")?,
            token_url: address(token_url, "the address a token is asked for at")?,
        })
    }

    /// Ask for a code for the person to enter.
    pub(super) fn code(&self, now: i64) -> Result<Code, SignInError> {
        let answer = self.ask(&self.device_code_url, &[])?;
        let (Some(device_code), Some(user_code), Some(verification_uri), Some(expires_at)) = (
            text(&answer, "device_code"),
            text(&answer, "user_code"),
            text(&answer, "verification_uri"),
            after(&answer, "expires_in", now),
        ) else {
            return Err(other("the server answered without a code"));
        };
        let interval = answer.get("interval").and_then(Value::as_f64);
        // RFC 8628, section 3.2: five seconds when the server names none.
        let interval = interval.filter(|&seconds| seconds > 0.0).unwrap_or(5.0);
        // A page may open it as it is.
        let verification_uri = address(verification_uri, "the address the code is entered at")?;
        Ok(Code {
            device_code: Token::new(device_code),
            user_code: user_code.to_string(),
            verification_uri: verification_uri.to_string(),
            expires_at,
            interval: milliseconds(interval),
        })
    }

    /// Ask once whether the person has entered the code. While they have not,
    /// that is `Refused` as `authorization_pending` or `slow_down`.
    pub(super) fn poll(&self, device_code: &Token, now: i64) -> Result<Tokens, SignInError> {
        let form = [
            ("device_code", device_code.secret()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ];
        tokens(&self.ask(&self.token_url, &form)?, now)
    }

    /// Renew a token with its refresh token, which this may use up, whether or
    /// not the answer arrives.
    pub(super) fn renew(&self, refresh_token: &Token, now: i64) -> Result<Tokens, SignInError> {
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.secret()),
        ];
        tokens(&self.ask(&self.token_url, &form)?, now)
    }

    /// POST a form and read the JSON answer. An `error` it names is `Refused`,
    /// whatever the status (GitHub answers 200 with one), but one that is no
    /// code known here with a status of the server's own failure: a gateway
    /// may say `error` too, and has refused nothing.
    fn ask(&self, url: &Url, form: &[(&str, &str)]) -> Result<Map<String, Value>, SignInError> {
        let mut form = form.to_vec();
        form.push(("client_id", &self.client_id));
        let (status, body) = post_form(url, &form).map_err(SignInError::from_transport)?;
        let answer = match serde_json::from_slice(&body) {
            Ok(Value::Object(answer)) => Some(answer),
            _ => None,
        };
        let error = answer.as_ref().and_then(|answer| text(answer, "error"));
        if let Some(code) = CODES.iter().find(|code| Some(**code) == error) {
            return Err(SignInError::Refused(code));
        }
        if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
            return Err(out_of_reach("the server could not answer", status));
        }
        if error.is_some() {
            return Err(SignInError::Refused("an error code not known here"));
        }
        if !status.is_success() {
            // A redirect among them, which is not followed.
            let status = status.as_u16();
            let why = format!("the server turned down the request (HTTP status {status})");
            return Err(SignInError::Other(why));
        }
        // As a network's own sign-in page is.
        answer.ok_or_else(|| {
            out_of_reach(
                "something other than the server answered, or it gave no answer that can be read",
                status,
            )
        })
    }
}

/// An address that is `https://`, or to this machine itself (`checked`).
fn address(url: &str, what: &str) -> Result<Url, SignInError> {
    checked(url, what).map_err(|error| SignInError::Other(error.why().to_string()))
}

fn other(why: &str) -> SignInError {
    SignInError::Other(why.to_string())
}

fn out_of_reach(why: &str, status: StatusCode) -> SignInError {
    let status = status.as_u16();
    SignInError::OutOfReach(Error::Unreachable(format!("{why} (HTTP status {status})")))
}

fn tokens(answer: &Map<String, Value>, now: i64) -> Result<Tokens, SignInError> {
    let Some(access_token) = text(answer, "access_token") else {
        return Err(other("the server answered without a token"));
    };
    Ok(Tokens {
        access_token: Token::new(access_token),
        expires_at: after(answer, "expires_in", now),
        refresh_token: text(answer, "refresh_token").map(Token::new),
        refresh_expires_at: after(answer, "refresh_token_expires_in", now),
    })
}

/// A field's text, or none where it is empty.
fn text<'a>(answer: &'a Map<String, Value>, field: &str) -> Option<&'a str> {
    let text = answer.get(field)?.as_str()?;
    (!text.is_empty()).then_some(text)
}

/// A number of seconds from now as a time.
fn after(answer: &Map<String, Value>, field: &str, now: i64) -> Option<i64> {
    let seconds = answer.get(field)?.as_f64()?;
    Some(now.saturating_add(milliseconds(seconds)))
}

fn milliseconds(seconds: f64) -> i64 {
    (seconds * 1000.0) as i64
}

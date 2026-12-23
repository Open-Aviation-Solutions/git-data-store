// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What is GitHub's own: where a GitHub App's sign-in is made ([`server`]),
//! and what one reaches ([`Api`]): the account, and the repositories that App
//! is installed on. It answers what GitHub says and decides nothing: which
//! repository is wanted, and what to say where there is none or several, are
//! the application's.
//!
//! As the store's calls do, each takes a token and never keeps it, and fails as
//! they do, with an [`Error`]. It asks everything with that one token, so
//! another caller's renewal may end the token part-way, and the call is then
//! refused as a whole. A host asks again once:
//!
//! ```no_run
//! # use git_data_store::sign_in::{github, SignIn};
//! # use git_data_store::Error;
//! # fn find(sign_in: &SignIn) -> Result<(), Box<dyn std::error::Error>> {
//! let api = github::Api::default();
//! let mut token = sign_in.token()?;
//! let mut found = api.installations(&token);
//! if let Err(Error::TokenRefused(_)) = found {
//!     sign_in.refused(&token)?;
//!     token = sign_in.token()?;
//!     found = api.installations(&token);
//! }
//! let repositories: Vec<_> = found?.into_iter().flat_map(|on| on.repositories).collect();
//! // Where an application wants the only one, say. Before it says that there is
//! // none, it looks for an installation that is `suspended` or `unreadable`, and
//! // says what `installations` does of single sign-on.
//! if let [repository] = &repositories[..] {
//!     sign_in.reaches(&token, &repository.url)?;
//! }
//! # Ok(())
//! # }
//! ```

use std::collections::{BTreeMap, BTreeSet};

use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::{StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{SignInServer, Token};
use crate::transport::{checked, get};
use crate::{Error, Result};

/// The version of GitHub's API that is asked for, which it answers for at least
/// two years after the next one is out, and then with 410 (its documentation,
/// "API Versions").
const VERSION: &str = "2026-03-10";

/// How many of a list are asked for at a time: the most that GitHub gives.
const PAGE: usize = 100;

/// GitHub, to sign in to by the device flow. `client_id` is that of the
/// application's own GitHub App, which has the device flow turned on.
pub fn server(client_id: &str) -> SignInServer {
    SignInServer::new(
        client_id,
        "https://github.com/login/device/code",
        "https://github.com/login/oauth/access_token",
    )
    .expect("GitHub's addresses are https")
}

/// GitHub's API, asked with a token of a sign-in to it.
#[derive(Debug, Clone)]
pub struct Api(Url);

/// The account signed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Its username, which can be changed.
    pub login: String,
    /// Its number, which can't. GitHub links a commit to the account by the
    /// address `{id}+{login}@users.noreply.github.com`, whatever becomes of the
    /// username.
    pub id: u64,
    /// The name on its profile, if there is one.
    pub name: Option<String>,
    /// The email shown to everybody on its profile. None where none is, which
    /// is not an account without one.
    pub email: Option<String>,
}

/// The App installed on one account, where the person signed in can reach a
/// repository of it. That account may be another's: an organisation the person
/// is in, or the owner of a repository they work on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    /// The username of the account it is on (an enterprise's short name, if it
    /// is on one); none where GitHub names none.
    pub account: Option<String>,
    /// Whether it is suspended, which keeps the App from that account. Its
    /// repositories are then not asked for, and `repositories` is empty.
    pub suspended: bool,
    /// Whether GitHub refused to list its repositories, or no longer finds it:
    /// an organisation may let in only some networks, or ask for a sign-in of
    /// its own, or the App was removed just now. `repositories` is then empty,
    /// which does not mean that there are none.
    pub unreadable: bool,
    /// Those the App is installed on and the person can reach. It may be none.
    /// It is empty, too, where they are not known: `suspended`, `unreadable`.
    pub repositories: Vec<Repository>,
}

/// A repository the App is installed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// `owner/name`, as a person knows it.
    pub full_name: String,
    /// Its address, for the store's settings and `SignIn::reaches`. It is the
    /// one it has now: a repository that was renamed since is another here.
    pub url: String,
    /// Whether everybody can read it, as GitHub said when it was asked.
    pub visibility: Visibility,
}

/// Whether everybody can read a repository. It is what GitHub said as it
/// listed it, and can be changed there at any time after: a host to which it
/// matters asks again.
///
/// It goes by GitHub's `private`, and by its `visibility` only to say less: that
/// alone makes no repository private or public. What to do about each case is the
/// host's. One that keeps something from the public goes on only with `Private`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// GitHub said `private: true`, and its `visibility` was `private` or not
    /// given. Not everybody can read it, which is not to say who can.
    Private,
    /// GitHub said `private: true` and `visibility: internal`: everybody in the
    /// enterprise that its organisation is in can read it. GitHub's schema for
    /// the list has that `visibility`, and its GraphQL documentation has
    /// `isPrivate` as "private or internal"; it was not tried against GitHub.
    Internal,
    /// GitHub said `private: false`, and its `visibility` was `public` or not
    /// given: everybody can read it.
    Public,
    /// GitHub didn't say, or not so that it can be relied on: there was no
    /// `private`, or a null one; or the two contradict each other; or the
    /// `visibility` is a word not known here. It may be public.
    NotSaid,
}

#[derive(Deserialize)]
struct UserAnswer {
    login: String,
    id: u64,
    name: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize, PartialEq)]
struct InstallationAnswer {
    id: u64,
    account: Option<AccountAnswer>,
    suspended_at: Option<String>,
}

/// An enterprise has a `slug`, and no `login`.
#[derive(Deserialize, PartialEq)]
struct AccountAnswer {
    login: Option<String>,
    slug: Option<String>,
}

#[derive(Deserialize, PartialEq)]
struct RepositoryAnswer {
    full_name: String,
    clone_url: String,
    private: Option<bool>,
    visibility: Option<String>,
}

/// Why nothing was read.
enum Unread {
    /// GitHub itself refused what was asked for (403), or has no such thing for
    /// this person (404), with the status. It is not the token (401) or a limit.
    Refused(StatusCode),
    Failed(Error),
}

impl From<Error> for Unread {
    fn from(error: Error) -> Unread {
        Unread::Failed(error)
    }
}

impl From<Unread> for Error {
    fn from(unread: Unread) -> Error {
        match unread {
            Unread::Refused(status) => turned_down(status),
            Unread::Failed(error) => error,
        }
    }
}

type Read<T> = std::result::Result<T, Unread>;

impl Default for Api {
    fn default() -> Api {
        Api::at("https://api.github.com").expect("GitHub's address is https")
    }
}

impl Api {
    /// The API at another address, as a test's server has. It must be
    /// `https://`, but to this machine itself, and hold no user name or
    /// password.
    pub fn at(url: &str) -> Result<Api> {
        checked(url, "the address of GitHub's API").map(Api)
    }

    /// Whose sign-in it is. `SignIn::signed_in_as` notes its login.
    pub fn account(&self, token: &Token) -> Result<Account> {
        let user: UserAnswer = read(self.ask("/user", None, token)?)?;
        let some = |text: Option<String>| text.filter(|text| !text.is_empty());
        Ok(Account {
            login: user.login,
            id: user.id,
            name: some(user.name),
            email: some(user.email),
        })
    }

    /// Everywhere the App is installed that the person signed in can reach,
    /// with its repositories: all that GitHub lists, or an error. None where it
    /// lists none. One whose repositories GitHub refuses to list is
    /// `unreadable`, and hides no other.
    ///
    /// **An organisation that uses single sign-on may be missing, with nothing
    /// to say so**: GitHub lets a sign-in reach it only if the person had a
    /// session with it in the browser as they authorised the App. So a host that
    /// doesn't find what it wants tells the person to start one, at
    /// `https://github.com/orgs/ORGANIZATION-NAME/sso`, then to revoke the App's
    /// authorisation and sign in again (GitHub's "SAML and GitHub Apps").
    ///
    /// It is a request for the installations, and one for each of them, one
    /// after another. A list of more than a hundred is a request for each
    /// hundred, and all but the last are asked for twice, to see that nothing
    /// changed. So it takes a while for an account that reaches thousands of
    /// repositories.
    ///
    /// `TokenRefused` is for `SignIn::refused`. With `Unreachable` the same may
    /// be asked again later: GitHub was not reached or could not answer, it was
    /// asked too often, or its list changed as it was read.
    pub fn installations(&self, token: &Token) -> Result<Vec<Installation>> {
        let found = self.list("/user/installations", "installations", token)?;
        let installation = |found: InstallationAnswer| {
            let suspended = found.suspended_at.is_some();
            let path = format!("/user/installations/{}/repositories", found.id);
            let listed = match suspended {
                true => Ok(Vec::new()),
                false => self.list(&path, "repositories", token),
            };
            // The token was good for the installations a moment ago, so a
            // refusal is about this one.
            let (repositories, unreadable) = match listed {
                Ok(repositories) => (repositories, false),
                Err(Unread::Refused(_)) => (Vec::new(), true),
                Err(Unread::Failed(error)) => return Err(error),
            };
            Ok(Installation {
                account: found.account.and_then(|on| on.login.or(on.slug)),
                suspended,
                unreadable,
                repositories: repositories
                    .into_iter()
                    .map(repository)
                    .collect::<Result<_>>()?,
            })
        };
        found.into_iter().map(installation).collect()
    }

    /// The whole of a list, a page at a time, as it was when its last page was
    /// read. Each page says how many there are in all: that must not change, and
    /// that many must come, none of them twice. One removed and another added
    /// leave the number as it was, and could move one past a page's edge unread,
    /// so the pages before the last are then read again, and must hold what they
    /// did: the same items, in any order, with all that is read of each as it was. So a repository
    /// made public meanwhile is not answered as private.
    fn list<T: DeserializeOwned + PartialEq>(
        &self,
        path: &str,
        of: &str,
        token: &Token,
    ) -> Read<Vec<T>> {
        let changed = || unreachable("GitHub's list changed as it was read");
        let mut pages: Vec<Vec<(u64, T)>> = Vec::new();
        let mut have = 0;
        let mut total = None;
        loop {
            let (count, more) = self.page(path, of, pages.len() + 1, token)?;
            let no_more = more.is_empty();
            have += more.len() as u64;
            pages.push(more);
            if *total.get_or_insert(count) != count || have > count || (no_more && have < count) {
                return Err(changed().into());
            }
            if have == count {
                break;
            }
        }
        let ids: BTreeSet<u64> = pages.iter().flatten().map(|(id, _)| *id).collect();
        if (ids.len() as u64) < have {
            return Err(changed().into());
        }
        for (before, page) in pages[..pages.len() - 1].iter().enumerate() {
            let (_, again) = self.page(path, of, before + 1, token)?;
            if by_id(page) != by_id(&again) {
                return Err(changed().into());
            }
        }
        Ok(pages.into_iter().flatten().map(|(_, item)| item).collect())
    }

    /// A page of a list: how many there are in all, and those on it, each with
    /// its id.
    fn page<T: DeserializeOwned>(
        &self,
        path: &str,
        of: &str,
        page: usize,
        token: &Token,
    ) -> Read<(u64, Vec<(u64, T)>)> {
        let query = format!("per_page={PAGE}&page={page}");
        let mut answer = self.ask(path, Some(&query), token)?;
        let count = answer.get("total_count").and_then(Value::as_u64);
        let items: Vec<Value> = read(answer.remove(of).unwrap_or_default())?;
        let ids = items.iter().map(|item| item.get("id")?.as_u64()).collect();
        let (count, ids): (u64, Vec<u64>) = count.zip(ids).ok_or_else(not_githubs)?;
        let items: Vec<T> = read(items)?;
        Ok((count, ids.into_iter().zip(items).collect()))
    }

    /// GET a path of the API's, and read the JSON answer. Nothing GitHub says is
    /// passed on in its own words, which could repeat the token.
    fn ask(&self, path: &str, query: Option<&str>, token: &Token) -> Read<Map<String, Value>> {
        let mut url = self.0.clone();
        url.set_path(&format!("{}{path}", url.path().trim_end_matches('/')));
        url.set_query(query);
        let headers = [
            ("accept", "application/vnd.github+json"),
            ("x-github-api-version", VERSION),
        ];
        let (status, headers, body) = get(&url, token.secret(), &headers)?;
        let answer = serde_json::from_slice(&body).ok();
        if status == StatusCode::UNAUTHORIZED {
            let why = "GitHub refused the sign-in (HTTP status 401)";
            return Err(Error::TokenRefused(why.to_string()).into());
        }
        let status_is = format!("(HTTP status {})", status.as_u16());
        if status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::FORBIDDEN && asked_too_often(&headers, answer.as_ref()))
        {
            return Err(unreachable(&format!("GitHub was asked too often {status_is}")).into());
        }
        if status.is_server_error() {
            return Err(unreachable(&format!("GitHub could not answer {status_is}")).into());
        }
        // As a network's own sign-in page is, or one cut short for its length.
        let unread = || {
            unreachable("something other than GitHub answered, or gave no answer that can be read")
        };
        if matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND) {
            // GitHub's own says why. A proxy's is about no installation.
            return Err(match said(answer.as_ref(), "message") {
                Some(_) => Unread::Refused(status),
                None => unread().into(),
            });
        }
        if !status.is_success() {
            // A redirect among them, which is not followed.
            return Err(turned_down(status).into());
        }
        answer.ok_or_else(|| unread().into())
    }
}

/// The items of a page, whatever order they came in.
fn by_id<T>(page: &[(u64, T)]) -> BTreeMap<u64, &T> {
    page.iter().map(|(id, item)| (*id, item)).collect()
}

/// Whether a 403 is for asking too often, and nothing of the token's: GitHub's
/// "Rate limits for the REST API". Of the second kind of limit only the words
/// may say so, and it documents no exact ones: "abuse detection" is what it
/// said once. In doubt it is a limit, as the call then fails, and no
/// organisation is named as refusing.
fn asked_too_often(headers: &HeaderMap, answer: Option<&Map<String, Value>>) -> bool {
    let names = |field, limits: &[&str]| {
        let words = said(answer, field).unwrap_or_default().to_lowercase();
        limits.iter().any(|limit| words.contains(limit))
    };
    headers.contains_key(RETRY_AFTER)
        || headers
            .get("x-ratelimit-remaining")
            .is_some_and(|left| left == "0")
        || names("message", &["rate limit", "abuse detection"])
        || names("documentation_url", &["rate-limit"])
}

/// The text GitHub gave as a field of its answer, if it did.
fn said<'a>(answer: Option<&'a Map<String, Value>>, field: &str) -> Option<&'a str> {
    answer?.get(field)?.as_str()
}

fn repository(found: RepositoryAnswer) -> Result<Repository> {
    // A token will be sent there.
    checked(&found.clone_url, "the address GitHub gave of a repository")?;
    Ok(Repository {
        full_name: found.full_name,
        url: found.clone_url,
        visibility: match (found.private, found.visibility.as_deref()) {
            (Some(true), None | Some("private")) => Visibility::Private,
            (Some(true), Some("internal")) => Visibility::Internal,
            (Some(false), None | Some("public")) => Visibility::Public,
            _ => Visibility::NotSaid,
        },
    })
}

/// Part of an answer, as `T`. Why it is not one is not said: that holds what it
/// is instead.
fn read<T: DeserializeOwned>(answer: impl Into<Value>) -> Result<T> {
    serde_json::from_value(answer.into()).map_err(|_| not_githubs())
}

fn turned_down(status: StatusCode) -> Error {
    let status = status.as_u16();
    Error::Other(format!(
        "GitHub turned down the request (HTTP status {status})"
    ))
}

fn not_githubs() -> Error {
    Error::Other("the answer is not one of GitHub's API".to_string())
}

fn unreachable(why: &str) -> Error {
    Error::Unreachable(why.to_string())
}

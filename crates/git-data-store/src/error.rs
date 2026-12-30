// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::{fmt, io};

/// What went wrong, with why: in the server's or git's words where there are
/// any. The token is never in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The repository is not where the copy is, so a save was not made. Refresh,
    /// work the save out again, and try again.
    MovedOn(String),
    /// The repository was reached and refused the save: a hook, a protected
    /// branch, a token that may not write.
    NotTaken(String),
    /// Anything but a save was refused for its token (HTTP status 401 or 403).
    TokenRefused(String),
    /// The server was not reached, or stopped answering, or what answered did
    /// not speak TLS with us.
    Unreachable(String),
    /// The server's certificate does not hold: it was reached, and may not be
    /// the one it says it is. Nothing was sent to it.
    Certificate(String),
    /// git could not use the copy here. A refresh fetches another in its place.
    Damaged(String),
    /// The settings name no repository, as for a copy started on the device
    /// (`GitStore::start`): there is no server to ask, and nothing was sent.
    NoRepository(String),
    /// The repository a copy started on the device was to be connected to
    /// (`GitStore::connect`) has a history that is not the copy's: a branch
    /// at a commit the copy's history does not have, or only another branch.
    /// Nothing was sent, and nothing changed here: what to offer then is the
    /// application's (git-data-store#38).
    HasOtherHistory(String),
    /// A store with no repository in its settings, over a copy started on the
    /// device whose `connect` was stopped once its history was sent: the copy
    /// is now the repository's at `url`, and such a store reads none. Call
    /// `connect` again with that address in the settings, before anything
    /// else: it finishes the connect, and the copy is then read through that
    /// store (git-data-store#38, #40).
    Connecting { url: String, why: String },
    /// A `GitStore::disconnect` was stopped part-way over the copy here, from
    /// the repository at `url`: the copy is still that repository's, and
    /// nothing else reads or writes it. Call `disconnect` again, with that
    /// address in the settings, before anything else: it finishes, and the
    /// copy is then one started on the device (git-data-store#39).
    Disconnecting { url: String, why: String },
    /// The application could not replay a save (`Replayed::Failed`), with its
    /// why: the records as they are could not be read, say, or the save's
    /// intent is of a version it does not read (git-data-store#26). `save` is
    /// the id of the save waiting that failed (`WaitingSave::id`), which
    /// `GitStore::drop_save` takes, and none for a save not kept yet: one
    /// arriving, or an answer's new save. The try that failed wrote nothing:
    /// no save was kept, dropped, put in question or sent by it, and the next
    /// replay tries them all again. What an earlier round of `replay_apart`
    /// wrote stands, and `waiting` says what it was.
    ReplayFailed { save: Option<String>, why: String },
    /// A repository's copy was not disconnected (`GitStore::disconnect`), as
    /// `saves` saves waiting here have no commit: in question, or to be tried.
    /// They are not in the history, and would be lost. The person answers or
    /// drops them first (`in_place_of`, `drop_save`), or they are tried at a
    /// replay. Nothing changed (git-data-store#39).
    SavesNotInHistory { saves: usize, why: String },
    /// The copy here is another repository's than the settings' name, so it
    /// was not disconnected (`GitStore::disconnect`). Nothing changed: the
    /// person names that repository again, or signs out (git-data-store#54).
    OtherRepository(String),
    /// There is no copy here to disconnect (`GitStore::disconnect`). Nothing
    /// changed (git-data-store#54).
    NoCopy(String),
    /// The saves waiting here and the copy disagree (`Waiting::disagreement`
    /// says how), so nothing is kept, sent, applied, replayed or disconnected
    /// until the person decides, through `start_again`. Where the server's
    /// branch was last fetched not being known is one. Nothing changed
    /// (git-data-store#54).
    Disagreement(String),
    /// A push from here may have reached the server, or may still
    /// (`Waiting::in_doubt`), so the saves are not started again, replayed
    /// or disconnected: a refresh says which, or they are sent again. Nothing
    /// changed (git-data-store#54).
    InDoubt(String),
    /// The copy's history is not where the server's branch was last fetched,
    /// so it was not disconnected (`GitStore::disconnect`): saves wait on what
    /// the branch has moved past, which would be sent nowhere, or the branch
    /// here is behind it, after a save pushed and not shown, which would be
    /// lost. The person refreshes, and replays any saves waiting, first.
    /// Nothing changed (git-data-store#54).
    NotOnServersBranch(String),
    /// A save waiting here has a commit that is not here, as after a copy was
    /// replaced, so the copy was not disconnected (`GitStore::disconnect`): a
    /// refresh says whether the server has it. Nothing changed
    /// (git-data-store#54).
    CommitNotHere(String),
    /// The system failed at the copy here, or at what is kept beside it: a
    /// full disk, a file or directory that can't be written or read, as
    /// `is_the_systems` tells it by the kind of `io::Error`. Not damage, which
    /// is `Damaged`: a refresh does not fetch another copy for it, and the
    /// call may work once the device lets it (git-data-store#54).
    Disk(String),
    /// None of the kinds above.
    Other(String),
}

impl Error {
    /// Why, without which kind of failure it was.
    pub fn why(&self) -> &str {
        match self {
            Error::MovedOn(why)
            | Error::NotTaken(why)
            | Error::TokenRefused(why)
            | Error::Unreachable(why)
            | Error::Certificate(why)
            | Error::Damaged(why)
            | Error::NoRepository(why)
            | Error::HasOtherHistory(why)
            | Error::Connecting { why, .. }
            | Error::Disconnecting { why, .. }
            | Error::ReplayFailed { why, .. }
            | Error::SavesNotInHistory { why, .. }
            | Error::OtherRepository(why)
            | Error::NoCopy(why)
            | Error::Disagreement(why)
            | Error::InDoubt(why)
            | Error::NotOnServersBranch(why)
            | Error::CommitNotHere(why)
            | Error::Disk(why)
            | Error::Other(why) => why,
        }
    }

    /// Which kind of failure it is, as a word a host keys its own words by
    /// (git-data-store#96): the variant's name in snake case.
    ///
    /// `no_copy` and `other_repository` come of `disconnect` and `may_disconnect`
    /// alone, and other calls that meet the same answer `other` (git-data-store#106):
    /// a page that wants to know ahead of one asks `copy_here` or the sync state.
    pub fn kind(&self) -> &'static str {
        // Every variant by name, so that a new one is given its word here.
        match self {
            Error::MovedOn(_) => "moved_on",
            Error::NotTaken(_) => "not_taken",
            Error::TokenRefused(_) => "token_refused",
            Error::Unreachable(_) => "unreachable",
            Error::Certificate(_) => "certificate",
            Error::Damaged(_) => "damaged",
            Error::NoRepository(_) => "no_repository",
            Error::HasOtherHistory(_) => "has_other_history",
            Error::Connecting { .. } => "connecting",
            Error::Disconnecting { .. } => "disconnecting",
            Error::ReplayFailed { .. } => "replay_failed",
            Error::SavesNotInHistory { .. } => "saves_not_in_history",
            Error::OtherRepository(_) => "other_repository",
            Error::NoCopy(_) => "no_copy",
            Error::Disagreement(_) => "disagreement",
            Error::InDoubt(_) => "in_doubt",
            Error::NotOnServersBranch(_) => "not_on_servers_branch",
            Error::CommitNotHere(_) => "commit_not_here",
            Error::Disk(_) => "disk",
            Error::Other(_) => "other",
        }
    }

    /// The repository's address, of `connecting` and `disconnecting`: the one
    /// to make the call again with.
    pub fn url(&self) -> Option<&str> {
        match self {
            Error::Connecting { url, .. } | Error::Disconnecting { url, .. } => Some(url),
            _ => None,
        }
    }

    /// How many saves are not in the history, of `saves_not_in_history`.
    pub fn saves(&self) -> Option<usize> {
        match self {
            Error::SavesNotInHistory { saves, .. } => Some(*saves),
            _ => None,
        }
    }

    /// The id of the save waiting that stopped a replay (`ReplayFailed`'s
    /// `save`), which `GitStore::drop_save` takes. None for a save not kept yet.
    pub fn failed_save(&self) -> Option<&str> {
        match self {
            Error::ReplayFailed { save, .. } => save.as_deref(),
            _ => None,
        }
    }

    /// Of an `io::Error` met in the copy: damage, or the system's.
    pub(crate) fn over_the_copy(error: io::Error) -> Error {
        match is_the_systems(&error) {
            true => Error::Disk(error.to_string()),
            false => Error::Damaged(error.to_string()),
        }
    }

    /// The same, should the server's words in it repeat the token.
    pub(crate) fn without(mut self, token: &str) -> Error {
        match &mut self {
            Error::MovedOn(why)
            | Error::NotTaken(why)
            | Error::TokenRefused(why)
            | Error::Unreachable(why)
            | Error::Certificate(why)
            | Error::Damaged(why)
            | Error::NoRepository(why)
            | Error::HasOtherHistory(why)
            | Error::Connecting { why, .. }
            | Error::Disconnecting { why, .. }
            | Error::ReplayFailed { why, .. }
            | Error::SavesNotInHistory { why, .. }
            | Error::OtherRepository(why)
            | Error::NoCopy(why)
            | Error::Disagreement(why)
            | Error::InDoubt(why)
            | Error::NotOnServersBranch(why)
            | Error::CommitNotHere(why)
            | Error::Disk(why)
            | Error::Other(why) => *why = without_token(why, token),
        }
        self
    }
}

/// What the base64 of git's header (`transport.rs`) begins with, whatever the
/// token: that of `x-access-token:`, 15 bytes, and so of no byte after it.
const HEADERS_BEGINNING: &str = "eC1hY2Nlc3MtdG9rZW46";

/// The least of a token's beginning that is taken out where the words end in
/// it, so that ordinary words stay. Up to seven characters can so be left:
/// `ghu_` and three more, or `github_`.
const CUT_SHORT: usize = 8;

const TAKEN_OUT: &str = "(the token)";

/// The server's words in one line, without the token: as it stands, whole or
/// cut short by the words' end, and then in git's header. The token goes
/// first, as the header's base64 would run on into one right after it.
pub(crate) fn without_token(words: &str, token: &str) -> String {
    let mut words = match token {
        "" => words.to_string(),
        token => words.replace(token, TAKEN_OUT),
    };
    let ended = words.trim_end();
    let cut = |most| ended.strip_suffix(token.get(..most)?);
    if let Some(before) = (CUT_SHORT..token.len()).rev().find_map(cut) {
        words = format!("{before}{TAKEN_OUT}");
    }

    let (mut clean, mut rest) = (String::new(), words.as_str());
    while let Some(next) = rest.chars().next() {
        rest = if let Some(after) = after_header(rest) {
            clean.push_str(TAKEN_OUT);
            after
        } else {
            clean.push(if next.is_control() { ' ' } else { next });
            &rest[next.len_utf8()..]
        };
    }
    clean
}

/// What follows git's header, if the words begin with it. It is known by its
/// beginning and not by the token in hand, which may have been renewed since
/// the header was sent; and it may be cut short, or broken over lines.
fn after_header(words: &str) -> Option<&str> {
    let mut rest = words;
    for letter in HEADERS_BEGINNING.chars() {
        rest = over_a_break(rest.strip_prefix(letter)?);
    }
    loop {
        let run = rest.trim_start_matches(is_base64);
        rest = over_a_break(run);
        if rest == run {
            break;
        }
    }
    // The padding, which ends it.
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    Some(rest.strip_prefix('=').unwrap_or(rest))
}

/// The words from the next line on, where they are at a line's end and base64
/// may go on there: the end is a control character, or the `; ` a push's lines
/// are joined with (`protocol.rs`). An ordinary word there can't be told from
/// base64, and goes too if no padding came before it: better that than any of
/// a token shown.
fn over_a_break(words: &str) -> &str {
    let next = words.trim_start_matches(|c: char| c.is_control() || c == ';' || c == ' ');
    let ends = |c: char| c.is_control() || c == ';';
    match words[..words.len() - next.len()].contains(ends) && next.starts_with(is_base64) {
        true => next,
        false => words,
    }
}

fn is_base64(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '+' || c == '/'
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.why())
    }
}

impl std::error::Error for Error {}

/// For what reads from the server through `Read`, or writes to it through
/// `Write`. `raised` finds it again.
impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        io::Error::other(error)
    }
}

/// An `io::Error` of the system's is the disk's (`is_the_systems`), and any
/// other is none of the kinds.
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        raised(&error).unwrap_or_else(|| match is_the_systems(&error) {
            true => Error::Disk(error.to_string()),
            false => Error::Other(error.to_string()),
        })
    }
}

/// gitoxide's own failure, over the copy here or what was fetched into it.
impl From<gix_error::Error> for Error {
    fn from(error: gix_error::Error) -> Self {
        if let Some(raised) = error.iter_errors().find_map(raised) {
            return raised;
        }
        let why = error
            .iter_errors()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(": ");
        match error.iter_errors().any(is_the_systems) {
            true => Error::Disk(why),
            false => Error::Damaged(why),
        }
    }
}

/// An error of ours that came by way of an `io::Error`.
fn raised(error: &(dyn std::error::Error + 'static)) -> Option<Error> {
    let held = error.downcast_ref::<io::Error>()?.get_ref()?;
    held.downcast_ref::<Error>().cloned()
}

/// Whether the system failed (a full disk, say), and not what is kept here or
/// was sent. It is told by the kind of error, as gitoxide and what it uses make
/// `io::Error`s of their own, some of them of the system's without its number.
fn is_the_systems(error: &(dyn std::error::Error + 'static)) -> bool {
    use io::ErrorKind::*;
    error.downcast_ref::<io::Error>().is_some_and(|error| {
        let about_what_was_read = matches!(
            error.kind(),
            NotFound | NotADirectory | IsADirectory | InvalidData | InvalidInput | UnexpectedEof
        );
        !about_what_was_read && error.kind() != Other
    })
}

#[cfg(test)]
mod tests {
    use super::Error::{self, *};

    /// Every variant's word, with the address and the count that some carry.
    #[test]
    fn each_failure_has_its_word_and_what_it_carries() {
        let why = || "why".to_string();
        let words = [
            (MovedOn(why()), "moved_on"),
            (NotTaken(why()), "not_taken"),
            (TokenRefused(why()), "token_refused"),
            (Unreachable(why()), "unreachable"),
            (Certificate(why()), "certificate"),
            (Damaged(why()), "damaged"),
            (NoRepository(why()), "no_repository"),
            (HasOtherHistory(why()), "has_other_history"),
            (OtherRepository(why()), "other_repository"),
            (NoCopy(why()), "no_copy"),
            (Disagreement(why()), "disagreement"),
            (InDoubt(why()), "in_doubt"),
            (NotOnServersBranch(why()), "not_on_servers_branch"),
            (CommitNotHere(why()), "commit_not_here"),
            (Disk(why()), "disk"),
            (Other(why()), "other"),
        ];
        let told = |error: &Error| (error.kind(), error.url().map(str::to_string), error.saves());
        for (error, word) in words {
            assert_eq!(told(&error), (word, None, None));
        }

        let failed = ReplayFailed {
            save: None,
            why: why(),
        };
        assert_eq!(told(&failed), ("replay_failed", None, None));
        assert_eq!(failed.failed_save(), None);
        let kept = ReplayFailed {
            save: Some("an-id".to_string()),
            why: why(),
        };
        assert_eq!(kept.failed_save(), Some("an-id"));
        assert_eq!(MovedOn(why()).failed_save(), None);
        let (url, why) = ("https://example.com/data".to_string(), why());
        let not_in_history = SavesNotInHistory {
            saves: 2,
            why: why.clone(),
        };
        assert_eq!(
            told(&not_in_history),
            ("saves_not_in_history", None, Some(2))
        );
        let connecting = Connecting {
            url: url.clone(),
            why: why.clone(),
        };
        assert_eq!(told(&connecting), ("connecting", Some(url.clone()), None));
        let disconnecting = Disconnecting {
            url: url.clone(),
            why,
        };
        assert_eq!(told(&disconnecting), ("disconnecting", Some(url), None));
    }
}

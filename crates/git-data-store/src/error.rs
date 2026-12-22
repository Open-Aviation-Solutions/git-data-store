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
    /// The copy here is damaged: git could not use it. Nothing replaces it
    /// unasked (git-data-store#59): a refresh is refused with this, and the
    /// copy is as it was, until the caller allows a fresh one in its place
    /// (`GitStore::refresh_replacing_damaged`,
    /// `GitStore::refresh_if_replacing_damaged`).
    ///
    /// `readable` is for the person to be asked well: how much of the copy
    /// `GitStore::read` still answers. It is worked out for a
    /// refusal of a refresh (`replay_apart`'s included) and of `disconnect`
    /// or `may_disconnect`, where it is always `Some`; any other call that
    /// met damage does not look, and answers `None`.
    Damaged {
        readable: Option<Readable>,
        why: String,
    },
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

/// How much of a damaged copy's files can still be read through the store
/// asked (`Error::Damaged`, git-data-store#59).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Readable {
    /// Every file: the damage is elsewhere, in the history, say.
    All,
    /// The commit shown can be read, and something under it can't: a read of
    /// what is damaged fails, and the others are answered.
    Part,
    /// Nothing: the copy's branch or its commit can't be read, or the store
    /// refuses to read it, as one that doesn't say whose it is, or another
    /// repository's.
    Nothing,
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
            | Error::Damaged { why, .. }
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

    /// Of an `io::Error` met in the copy: damage, or the system's.
    pub(crate) fn over_the_copy(error: io::Error) -> Error {
        match is_the_systems(&error) {
            true => Error::Disk(error.to_string()),
            false => Error::damaged(error.to_string()),
        }
    }

    /// Damage met at the copy, with whether its files can be read not looked
    /// at (`GitStore::telling_readable` does).
    pub(crate) fn damaged(why: impl Into<String>) -> Error {
        Error::Damaged {
            readable: None,
            why: why.into(),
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
            | Error::Damaged { why, .. }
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

/// The server's words in one line, without the token.
pub(crate) fn without_token(words: &str, token: &str) -> String {
    let words = words.replace(char::is_control, " ");
    match token {
        "" => words,
        token => words.replace(token, "(the token)"),
    }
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
            false => Error::damaged(why),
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

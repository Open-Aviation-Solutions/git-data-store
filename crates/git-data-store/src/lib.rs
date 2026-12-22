// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An application's data repository as a bare git copy in a directory,
//! fetched and pushed with gitoxide, its files read straight from git's
//! storage. It only moves bytes: what the files mean, and what a save changes,
//! is the application's, handed to the store as a [`Changeset`], with the
//! patterns that name files ([`pattern_matches`]).
//!
//! Every call waits for the disk, and those given a token for the network too:
//! none is for a thread that must not block. They can be made from any thread,
//! and from within tokio. Calls over one directory wait for each other, within
//! this process alone: no two processes may use one directory.

mod changeset;
mod copies;
mod driver;
mod error;
mod files;
mod pack;
mod packing;
mod pattern;
mod protocol;
mod repository;
mod save;
mod sync_state;
mod three_way;
mod transport;
mod waiting;

#[cfg(test)]
mod connect_tests;
#[cfg(test)]
mod copy_here_tests;
#[cfg(test)]
mod damage_tests;
#[cfg(test)]
mod device_tests;
#[cfg(test)]
mod disconnect_tests;
#[cfg(test)]
mod driver_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod sync_state_tests;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod transport_tests;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use gix_hash::ObjectId;

pub use changeset::{Changeset, StoredFile};
pub use driver::{
    Dropped, InQuestion, Put, Question, QuestionKind, Replay, Replayed, ReplayedApart, Saved,
    REPLAY_ROUNDS,
};
pub use error::{Error, Readable};
pub use files::Files;
pub use pattern::{pattern_covers, pattern_matches, pattern_prefix};
pub use sync_state::{SyncState, SyncStateKind};
pub use three_way::{three_way, Base, Compared, Comparison, FieldClash};

use copies::Place;
use files::Reading;
use protocol::{Answer, Refs};
use repository::Repository;
use transport::{Connection, Service};
use waiting::{Entry, Journal, Record, Unconfirmed, Writer};

type Result<T> = std::result::Result<T, Error>;

/// Told how far a refresh has come, in words, as it goes. It is called while
/// the refresh holds the copy, so it asks nothing of the store: a call over
/// the same copy would wait for ever (`copy_here` answers an error instead).
pub type Progress<'a> = &'a mut dyn FnMut(&str);

/// Which repository, and whose name its commits are made in. Its address is
/// where git goes, and where a token is sent, whatever the copy's own
/// configuration says. It holds no token: each call that needs one is given it.
///
/// With no address, the copy is one started on the device (`GitStore::start`):
/// its commits are its history, nothing waits to be sent, and every call that
/// would ask a server is `Error::NoRepository`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub repo_url: Option<String>,
    pub author_name: String,
    pub author_email: String,
}

/// What is kept here and not yet on the server. Spelled so for a host as
/// it is here, each field by its name, and null where there is none.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Waiting {
    /// In the order they are replayed, the order they were tried: the order
    /// they were first saved, but after an answer in another's place, those
    /// on the branch, then the answer, then each save tried again after it.
    pub saves: Vec<WaitingSave>,
    /// When the server's branch was last fetched, in seconds since 1970.
    pub fetched: Option<i64>,
    /// When the server last held every save made here, as far as is known.
    pub backed_up: Option<i64>,
    /// Why the saves waiting and the copy disagree, if they do, as after a
    /// `waiting.json` brought back from a backup, or lost: what was not written
    /// by a write the store journals. Nothing is then sent, kept or moved, and
    /// the person decides (pilot-logbook#414): `start_again` drops what is
    /// shown since the server's branch was last fetched, and hands back the
    /// saves.
    pub disagreement: Option<String>,
    /// Whether a send may have reached the server, or may still, and nothing
    /// has said yet whether it did (`unconfirmed` in the file): `start_again`
    /// is refused until a refresh finds the server's branch moved from where
    /// the push would move it from, or a send is taken. A push known not to
    /// have been taken (it failed before its pack was sent, or the server
    /// refused it) leaves none (git-data-store#31).
    pub in_doubt: bool,
}

/// A save kept here and not yet on the server, spelled for a host as
/// `Waiting` is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WaitingSave {
    /// The store's name for it, the same as `Saved::Kept`'s `save`: its own,
    /// tied to no commit, and the same however often it is committed again.
    /// A save kept before 0.6.0 keeps the name it had, its first commit's.
    pub id: String,
    /// What it asked, as the application gave it to `put`: opaque to the store.
    pub intent: String,
    /// The full id of the commit it was read at (`put`'s `read_at`), whose
    /// files `files_at` reads. None for a save kept by a store before 0.5.0,
    /// which did not note it: what it was read at is not known.
    pub read_at: Option<String>,
    /// When it was first saved, in seconds since 1970.
    pub saved: i64,
    /// Whether it is a commit here, to be sent. If not, it is in question, or
    /// to be tried: tried at the next replay (`replay_apart`) or answer.
    pub committed: bool,
    /// Whether it is in question: `replay_apart` found that it no longer fits,
    /// and the person is to be asked. It is not shown among the records.
    pub in_question: bool,
    /// For a save in question, the earlier save in question whose first
    /// commit wrote the record it is asked about, by its id, if there is one.
    pub depends_on: Option<String>,
}

/// The data repository's copy, in a directory of the store's own.
///
/// What is read is the commit its one branch is at: the files here, which are
/// the server's branch and the saves kept here and not yet sent. Where the
/// server's branch was last known to be is a second ref. A refresh and a save
/// put what they bring in git's storage beside what is there, and then move
/// the branch, as their last step: until then the copy reads as it was.
///
/// `apply` is a commit and a push, and refused while saves wait. `put` is a
/// commit here, if the application's use case finds that the save fits, kept
/// with what it asked, and then a push of every save waiting; one that is not
/// sent waits, and is shown. A copy that is damaged is fetched again only
/// where the caller allows it (`refresh_replacing_damaged`): the saves that
/// waited in it are then sent, if the server has them, and to be tried if
/// not.
pub struct GitStore {
    settings: Settings,
    place: Place,
}

/// A file inside the copy, there when a save failed at what the copy holds: a
/// refresh, which might not find that damage itself, then takes the copy for
/// damaged (`look_over`).
const DAMAGED: &str = "damaged";

/// Why nothing noted as waiting beside a damaged copy is not nothing waiting
/// (`GitStore::waiting`).
const CANT_BE_TOLD: &str =
    "the copy here is damaged, and no save is noted beside it: whether any was kept in it and \
     not sent can't be told";

/// A file inside the copy, there when it was made, or taken up, by a store
/// that keeps saves beside it: one with no server's ref is then not taken to
/// be the server's, as one made before is (`made_before_saves_were_kept`).
/// `start` always writes it, and a copy is started here only with it
/// (`copy_here`).
const KEEPS_SAVES: &str = "keeps-saves";

impl GitStore {
    /// `root` is made if it is not there. What an app that was killed left in
    /// it is cleared up by whatever is asked first.
    pub fn new(root: impl AsRef<Path>, settings: Settings) -> Self {
        GitStore {
            settings,
            place: Place::new(root.as_ref()),
        }
    }

    fn files(&self) -> Files {
        Files::new(&self.place.copy)
    }

    /// The settings' address, or `NoRepository` without one: before anything
    /// is asked of a server, so that nothing is.
    fn url(&self) -> Result<&str> {
        self.settings.repo_url.as_deref().ok_or_else(|| {
            Error::NoRepository(
                "the copy was started on this device, and has no repository to ask".to_string(),
            )
        })
    }

    /// Make a copy here with no repository, on `main` with an empty first
    /// commit, so that a branch at no commit is always damage. It is made apart
    /// and put in place whole, so a kill leaves none or this. Nothing is
    /// fetched or sent, and nothing is kept beside it: until a repository is
    /// connected, its commits are its history, and none waits
    /// (git-data-store#3).
    ///
    /// Done already where such a copy is here. Refused where the settings name
    /// a repository (a refresh makes that copy), or where there is a copy of a
    /// repository here, or saves of one kept beside it (`forget_copy` first);
    /// and `Damaged` over a copy that is neither (`copy_here`).
    pub fn start(&self) -> Result<()> {
        let _held = self.place.enter();
        if self.settings.repo_url.is_some() {
            return Err(Error::Other(
                "a copy of the settings' repository is made by refreshing it, not started here"
                    .to_string(),
            ));
        }
        let root = self.place.copy.parent().unwrap_or(Path::new("."));
        match self.what_is_here()? {
            CopyHere::None => {}
            // It may have been stopped before the rename was synced.
            CopyHere::Started => return repository::sync(root),
            CopyHere::Repository => {
                return Err(self.a_repositorys("there is a copy of a repository here already"))
            }
            CopyHere::Damaged => return Err(damaged_with_no_repository()),
        }
        self.no_saves_kept()?;
        let apart = &self.place.apart;
        let made = (|| {
            let repo = Repository::init(apart, None)?;
            let (nothing, message) = (Changeset::default(), "Start on this device");
            let now = gix_date::Time::now_local_or_utc();
            let (first, _) =
                save::commit(&repo, None, &nothing, message, &self.settings, (now, now))?;
            repo.set_branch("main", first)?;
            // What tells it from a repository's (`copy_here`): not noted, not made.
            fs::write(apart.join(KEEPS_SAVES), "")?;
            // Synced, as the commit and the branch are already: there is no
            // server to fetch it again from.
            for file in ["config", "HEAD", KEEPS_SAVES] {
                fs::File::open(apart.join(file))?.sync_all()?;
            }
            for directory in ["objects/info", "objects/pack", ""] {
                repository::sync(&apart.join(directory))?;
            }
            step("start: made apart");
            self.place.replace()?;
            repository::sync(root)
        })();
        made.inspect_err(|_| self.drop_apart())
    }

    /// Refused where a repository's saves are kept, or may be: a store with no
    /// repository neither starts over them nor says that none waits.
    fn no_saves_kept(&self) -> Result<()> {
        match self.place.waiting.try_exists()? {
            true => Err(Error::Other(
                "saves of a repository are kept here, and would be lost".to_string(),
            )),
            false => Ok(()),
        }
    }

    /// What the copy here is, by what is on the disk, whatever the settings
    /// name (git-data-store#3), and the one place that says so. A host asks
    /// this to know what to open on, and not `holds_repository` with
    /// `exists`, which answer whether a copy can be used (git-data-store#40):
    ///
    /// - **a repository's** (`Repository`): anything of a repository's in it,
    ///   an address in its configuration or a ref of where the server's
    ///   branch was (`repository::shows_a_repository`), or saves of a
    ///   repository kept beside it (`waiting.json`). So it is too with no
    ///   commit yet (fetched from an empty repository), once a `connect` has
    ///   written its journal, and until a `disconnect` has finished. While
    ///   either's journal is there, a store with no address answers
    ///   `Error::Connecting` or `Error::Disconnecting` over it, with the
    ///   repository's address as a value (`url`);
    /// - **started here** (`Started`): none of that, and `keeps-saves`, which
    ///   `start` always writes and a copy made before saves were kept lacks;
    /// - **damaged** (`Damaged`): anything else. A refresh with an address
    ///   that the caller allows to replace it fetches another
    ///   (`refresh_replacing_damaged`); with none it is `Error::Damaged`, as
    ///   nothing can fetch it again;
    /// - **none** (`None`): no copy.
    ///
    /// Damage to what is there doesn't count: a copy started here whose
    /// configuration, `HEAD` or branch is damaged is still one started here,
    /// and never replaced by a refresh. Where the disk won't say whether a
    /// file is there, that is the error, and the file is not taken to be
    /// absent. It waits for the other calls over the copy, as they do, so it
    /// is never read part-way through one.
    ///
    /// Asked from within another call over the copy, on its thread (from a
    /// refresh's `Progress`, or `in_place_of`'s `intent`), it is an error, and
    /// does not wait for that call for ever. A callback asks nothing of the
    /// store, on any thread: one on another that the callback waits for
    /// would wait for ever.
    pub fn copy_here(&self) -> Result<CopyHere> {
        self.not_from_within()?;
        let _held = self.place.enter();
        self.what_is_here()
    }

    /// An error where this thread holds the copy's place already, as a
    /// callback of another call over it would: the lock is not re-entrant,
    /// and waiting for it would be for ever (`copy_here`, `sync_state`).
    fn not_from_within(&self) -> Result<()> {
        if self.place.held_here() {
            return Err(Error::Other(
                "asked from within another call over the copy, which holds it: a callback \
                 asks nothing of the store"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// `copy_here`, with the copy's place held already. A copy set aside to
    /// be replaced, and not put back, is an error, not none.
    fn what_is_here(&self) -> Result<CopyHere> {
        let copy = &self.place.copy;
        if self.place.set_aside()? {
            return Err(Error::Other(
                "the copy here was set aside part-way through a refresh, and could not be put \
                 back: try again"
                    .to_string(),
            ));
        }
        Ok(if !copy.try_exists()? {
            CopyHere::None
        } else if repository::shows_a_repository(copy) || self.place.waiting.try_exists()? {
            CopyHere::Repository
        } else if copy.join(KEEPS_SAVES).try_exists()? {
            CopyHere::Started
        } else {
            CopyHere::Damaged
        })
    }

    /// Why a store with no repository in its settings refuses a repository's
    /// copy: `Connecting` where it is one started here whose `connect` was
    /// stopped once its history was sent, as the journal says;
    /// `Disconnecting` where a `disconnect` was stopped part-way; and
    /// `Other`, with `why`, otherwise. Such a store does not finish the connect: the
    /// copy would then be a repository's, which it reads none of
    /// (git-data-store#3), and keeping a save over it would leave the save
    /// waiting nowhere.
    fn a_repositorys(&self, why: &str) -> Error {
        if let Err(disconnecting) = self.not_disconnecting() {
            return disconnecting;
        }
        match Record::connecting(&self.place.waiting) {
            Some(url) => Error::Connecting {
                why: format!(
                    "the copy started here was being connected to {url}, and was stopped \
                     once its history was sent: connect again, with that repository in the \
                     settings, before anything else"
                ),
                url,
            },
            None => Error::Other(why.to_string()),
        }
    }

    /// Refused where the copy here was started on the device: a refresh
    /// would put a repository's in its place, and its history would be lost.
    /// Connecting a repository is not a refresh (pilot-training#17).
    fn not_started_here(&self) -> Result<()> {
        match self.what_is_here()? == CopyHere::Started {
            true => Err(Error::Other(
                "the copy here was started on this device, with no repository: a refresh \
                 would put a repository's in its place"
                    .to_string(),
            )),
            false => Ok(()),
        }
    }

    /// Connect a copy started on the device to the settings' repository, and
    /// send it the history (git-data-store#38). Nothing is fetched into the
    /// copy. The server is asked for its refs first:
    ///
    /// - with no branch at all (an empty repository), the whole history is
    ///   sent, the first commit `start` made included, and the copy's branch
    ///   is made there at its tip;
    /// - with that branch at a commit of the copy's history (a connect cut
    ///   short after its push), what comes after it is sent, or nothing;
    /// - with anything else, it is `Error::HasOtherHistory`: nothing is sent,
    ///   and nothing changes here.
    ///
    /// Until the last part's push is known to be taken, the copy is still one
    /// started here, and connecting again asks the refs again. Once it is, the copy is
    /// made the repository's, as a clone would have left it: its address, the
    /// server's ref at the tip, and `waiting.json` with nothing waiting. That
    /// is journaled, and the journal is the step that shows: a kill after it
    /// is finished by the next use (`finish_connecting`, then `saves`).
    ///
    /// Done already where the copy is the settings' repository's. Refused with
    /// no repository in the settings (`NoRepository`), with no copy, and over
    /// another repository's copy.
    ///
    /// The history is sent a part at a time, `PART` commits to a push, each
    /// making the branch or moving it on from where the last left it, so that
    /// only one part's objects are held in memory. A connect stopped between
    /// parts is taken up from the server's branch by the next, and a branch
    /// found to be another's between parts is `HasOtherHistory`.
    ///
    /// `on_progress` is told `Sending commits: 0 of {total}` as the push
    /// starts, with `total` the commits to send, and `Sending commits: {sent}
    /// of {total}` after each part; with none to send, nothing is said. Like
    /// a refresh's `Progress`, it is called while the copy is held, so it
    /// asks nothing of the store.
    pub fn connect(&self, token: &str, on_progress: Progress) -> Result<()> {
        let url = self.url()?;
        let _held = self.place.enter();
        match self.what_is_here()? {
            CopyHere::Started => {}
            CopyHere::Repository => {
                self.not_disconnecting()?;
                if !self.is_settings(url)? {
                    return Err(Error::Other(
                        "the copy here is another repository's, and not one started here"
                            .to_string(),
                    ));
                }
                // Connected, perhaps by a connect stopped part-way, which
                // this finishes.
                let repo = Repository::open(&self.place.copy)?;
                return self.saves(&repo).map(drop);
            }
            CopyHere::None => {
                return Err(Error::Other(
                    "there is no copy started here to connect: start one first".to_string(),
                ))
            }
            CopyHere::Damaged => {
                return Err(Error::damaged(
                    "the copy here is damaged, and is neither a repository's nor one started \
                     on this device: there is nothing to connect",
                ))
            }
        }
        let repo = Repository::open(&self.place.copy)?;
        // What would stop the copy from being the repository's once the server
        // has its history, checked before anything is sent or written.
        repo.with_address(url)?;
        let (branch, tip) = started_at(&repo)?;
        let history = history(&repo, tip)?;
        let refs = remote_refs(url, token)?;
        let (mut base, unsent) = to_send(&refs, &branch, &history)?;
        if !unsent.is_empty() {
            // A part at a time, each push making the branch or moving it on
            // from where the last left it, so that only one part's objects
            // are held at once (git-data-store#42). Stopped between parts,
            // the next connect takes it up from the server's branch.
            let total = unsent.len();
            on_progress(&format!("Sending commits: 0 of {total}"));
            let mut sent = 0;
            for part in unsent.chunks(part_size()) {
                let end = part[part.len() - 1];
                let made = save::sent_with(&repo, part)?;
                match push(url, token, &branch, base, end, &made).map_err(Failed::error) {
                    Ok(()) => {}
                    // The server's branch was made or moved while this was
                    // under way, or since the last part: by an earlier push
                    // of this copy's landing late, so that it is at this
                    // part's end, or by another's.
                    Err(Error::MovedOn(why)) => {
                        let refs = remote_refs(url, token)?;
                        if refs.at(&branch) != Some(end) {
                            to_send(&refs, &branch, &history)?;
                            return Err(Error::MovedOn(why));
                        }
                    }
                    Err(error) => return Err(error),
                }
                drop(made);
                base = Some(end);
                sent += part.len();
                on_progress(&format!("Sending commits: {sent} of {total}"));
                step("connect: part pushed");
            }
            step("connect: pushed");
        }
        // The server has the history. Whose the copy is is noted first, over
        // any note left of another repository (0.9's `disconnect` leaves it):
        // in a copy started here it says nothing, so this can stop anywhere.
        self.note_keeps_saves(&self.place.copy)?;
        fs::File::open(self.place.copy.join(KEEPS_SAVES))?.sync_all()?;
        step("connect: whose it is noted");
        // The journal is the step that shows:
        // from it on, the copy is the repository's (`copy_here`).
        let mut record = Record::read(&self.place.waiting, url)?;
        record.fetched = Some(waiting::now());
        record.backed_up = record.fetched;
        record.journal = Some(journal(Writer::Connect, tip, tip, None));
        record.write(&self.place.waiting)?;
        step("connect: journal written");
        repo.set_address(url)?;
        step("connect: address written");
        move_refs(&repo, &branch, tip, tip)?;
        step("connect: origin moved");
        record.journal = None;
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note that a connect was done; the next use will: {error}");
        }
        Ok(())
    }

    /// Finish a connect stopped once its journal was written and before the
    /// copy's address was (`connect`): with it, the copy is the settings'
    /// repository's, and `saves` finishes the rest. Nothing else writes an
    /// address into a copy, and only over a configuration that has none.
    fn finish_connecting(&self, url: &str) {
        let Ok(repo) = Repository::open(&self.place.copy) else {
            return;
        };
        if !repo.has_no_address() {
            return;
        }
        let record = Record::read(&self.place.waiting, url);
        let journal = record.ok().and_then(|record| record.journal);
        if journal.is_some_and(|journal| journal.writer == Writer::Connect) {
            if let Err(error) = repo.set_address(url) {
                log::warn!("could not finish connecting the copy; the next use will: {error}");
            }
        }
    }

    /// Disconnect the settings' repository's copy, and keep it as one started
    /// on the device (git-data-store#39). Nothing is fetched or sent, and no
    /// token is needed. The records and their history stay: the saves waiting
    /// that are commits are on the branch already, and are simply no longer
    /// waiting. The copy is then one started here (`copy_here`): no address in
    /// its configuration, no ref of the server's branches, no `waiting.json`,
    /// and `keeps-saves` in it. It is read, and saved to, through a store with
    /// no address, and connecting it again is `connect`.
    ///
    /// Refused, with nothing changed, each by a kind of `Error` of its own
    /// (git-data-store#54), which `may_disconnect` tells ahead: while a save
    /// waiting is not in the history, one with no commit, in question or to
    /// be tried (`SavesNotInHistory`, with how many), or one whose commit is
    /// not here (`CommitNotHere`: a refresh says whether the server has it);
    /// while the saves and the copy disagree (`Disagreement`), while a push
    /// is in doubt (`InDoubt`), while the copy's history is not on where the
    /// server's branch was last fetched (`NotOnServersBranch`: saves waiting
    /// on what it has moved past, or the branch behind it), and over a copy
    /// a save found damaged (`Damaged`): each is settled first. Over another
    /// repository's copy it is `OtherRepository`, with none `NoCopy`, and
    /// over a damaged one `Damaged`, found as a refresh finds it before it
    /// fetches (`look_over`). A journal left by a write stopped
    /// part-way, a `connect`'s included, is finished first.
    ///
    /// Journaled: `waiting.json` with no saves and the journal, then the
    /// server's refs removed, then the address, then `waiting.json`. Until the
    /// last, the copy is still a repository's, and every call but this one is
    /// refused over it (`Error::Disconnecting`); calling this again finishes
    /// it. Done already where
    /// the copy is one started here. With no repository in the settings, it
    /// is `NoRepository`.
    pub fn disconnect(&self) -> Result<()> {
        let url = self.url()?;
        let _held = self.place.enter();
        self.telling_readable(self.disconnect_from(url))
    }

    fn disconnect_from(&self, url: &str) -> Result<()> {
        match self.to_disconnect(url)? {
            ToDisconnect::Done => return Ok(()),
            ToDisconnect::Stopped => {}
            ToDisconnect::Ready(saves) => self.begin_disconnecting(saves)?,
        }
        // No longer a note of whose the copy is (`noted_repository`).
        fs::File::create(self.place.copy.join(KEEPS_SAVES))?.sync_all()?;
        repository::forget_server(&self.place.copy)?;
        step("disconnect: server's refs removed");
        Repository::open(&self.place.copy)?.remove_address()?;
        step("disconnect: address removed");
        fs::remove_file(&self.place.waiting)?;
        repository::sync(self.place.copy.parent().unwrap_or(Path::new(".")))
    }

    /// Whether `disconnect` would disconnect the copy here now: the error it
    /// would answer, and nothing where it would disconnect it, finish one
    /// stopped part-way, or find it done already (git-data-store#54). Nothing
    /// is changed, but a write stopped part-way that every call puts right.
    /// It is asked under the place's lock, through the checks `disconnect`
    /// makes itself, so that what it answers is what `disconnect` would, by
    /// the same kinds of `Error`:
    ///
    /// - `NoRepository`, with none in the settings;
    /// - `NoCopy`, `OtherRepository`, or `Damaged` (a copy that can't be
    ///   read, or one a save found damaged);
    /// - `Disconnecting`, where another repository's `disconnect` was stopped;
    /// - `Disagreement`, `InDoubt`, `NotOnServersBranch`,
    ///   `SavesNotInHistory` or `CommitNotHere`, for what disconnecting would
    ///   lose;
    /// - `Disk`, where the system fails to say.
    ///
    /// The person may still change the copy between this and `disconnect`,
    /// which checks again. Asked from within another call over the copy, it
    /// is an error, as `copy_here` is.
    pub fn may_disconnect(&self) -> Result<()> {
        self.not_from_within()?;
        let url = self.url()?;
        let _held = self.place.enter();
        self.telling_readable(self.to_disconnect(url)).map(drop)
    }

    /// What `disconnect` is to do here, with the copy's place held, or why it
    /// is refused: the checks it and `may_disconnect` share. Nothing is
    /// written, but a write stopped part-way put right (`saves`).
    fn to_disconnect(&self, url: &str) -> Result<ToDisconnect> {
        match self.what_is_here()? {
            CopyHere::Repository => {}
            CopyHere::Started => return Ok(ToDisconnect::Done),
            CopyHere::None => {
                return Err(Error::NoCopy(
                    "there is no copy here to disconnect".to_string(),
                ))
            }
            CopyHere::Damaged => {}
        }
        match Record::disconnecting(&self.place.waiting) {
            None => {}
            Some(stopped) if waiting::same_repository(&stopped, url) => {
                return Ok(ToDisconnect::Stopped)
            }
            Some(_) => {
                self.not_disconnecting()?;
                return Ok(ToDisconnect::Stopped);
            }
        }
        if !self.is_settings(url)? {
            return Err(Error::OtherRepository(
                "the copy here is another repository's than the settings'".to_string(),
            ));
        }
        self.look_over(url)?;
        let repo = Repository::open(&self.place.copy)?;
        let saves = self.saves(&repo)?;
        let origin = saves.settled()?;
        // What the server's branch was last fetched at is to be in the
        // history kept: a save waiting on what it has moved past would be
        // sent nowhere once disconnected, and a branch behind it, after a
        // save pushed and not shown, would lose that save.
        let on = match saves.chain.is_empty() {
            true => saves.tip,
            false => saves.base,
        };
        if on != origin {
            return Err(Error::NotOnServersBranch(
                "the server's branch, as last fetched, is not where the copy's history is: \
                 refresh, and replay any saves waiting, before disconnecting"
                    .to_string(),
            ));
        }
        if saves.record.unconfirmed.is_some() {
            return Err(Error::InDoubt(
                "saves sent from here may have reached the server, or may still: refresh, or \
                 send them again, before disconnecting"
                    .to_string(),
            ));
        }
        let record = &saves.record;
        let uncommitted = record.saves.iter().filter(|save| save.commit.is_none());
        let uncommitted = uncommitted.count();
        if uncommitted > 0 {
            return Err(Error::SavesNotInHistory {
                saves: uncommitted,
                why: format!(
                    "{uncommitted} of the saves waiting here are not in the history, in \
                     question or to be tried, and would be lost: answer them, or drop them, \
                     before disconnecting"
                ),
            });
        }
        let here = |save: &Entry| {
            save.commit
                .as_deref()
                .and_then(commit_id)
                .map(|id| repo.has(id))
        };
        if !record.saves.iter().all(|save| here(save) == Some(true)) {
            return Err(Error::CommitNotHere(
                "a save waiting here has a commit that is not here: refresh, to see whether \
                 the server has it, before disconnecting"
                    .to_string(),
            ));
        }
        Ok(ToDisconnect::Ready(Box::new(saves)))
    }

    /// Write the journal that from then on has every call but `disconnect`
    /// refused, once `to_disconnect` found nothing would be lost.
    fn begin_disconnecting(&self, mut saves: Box<Saves>) -> Result<()> {
        let keeps_saves = self.place.copy.join(KEEPS_SAVES);
        if !keeps_saves.try_exists()? {
            // A copy made before saves were kept: what makes it one started
            // here once the rest is gone.
            fs::write(&keeps_saves, "")?;
            fs::File::open(&keeps_saves)?.sync_all()?;
            repository::sync(&self.place.copy)?;
        }
        let record = &mut saves.record;
        record.saves.clear();
        record.journal = Some(journal(Writer::Disconnect, saves.tip, saves.tip, None));
        record.write(&self.place.waiting)?;
        step("disconnect: journal written");
        Ok(())
    }

    /// Refused where a `disconnect` was stopped part-way
    /// (`Error::Disconnecting`): only calling it again finishes it, and
    /// nothing else is to be read or written until then.
    fn not_disconnecting(&self) -> Result<()> {
        match Record::disconnecting(&self.place.waiting) {
            Some(url) => Err(Error::Disconnecting {
                why: format!(
                    "the copy here was being disconnected from {url}, and was stopped \
                     part-way: disconnect again, with that repository in the settings, before \
                     anything else"
                ),
                url,
            }),
            None => Ok(()),
        }
    }

    /// The files here, unless they are another repository's (another client's
    /// refresh may have replaced the settings' own), or the copy is damaged
    /// so that it can't be told.
    fn own_files(&self) -> Result<Files> {
        if self.settings.repo_url.is_none() {
            return match self.what_is_here()? {
                CopyHere::None => Ok(self.files()),
                CopyHere::Started => {
                    started_at(&Repository::open(&self.place.copy)?)?;
                    Ok(self.files())
                }
                CopyHere::Repository => {
                    Err(self
                        .a_repositorys("the copy here is a repository's, and not one started here"))
                }
                CopyHere::Damaged => Err(damaged_with_no_repository()),
            };
        }
        let url = self.url()?;
        self.not_disconnecting()?;
        if self.place.copy.try_exists()? && !self.is_settings(url)? {
            return Err(Error::Other(
                "the copy here is now another repository's".to_string(),
            ));
        }
        Ok(self.files())
    }

    /// The files here, once what a kill left is put right (`saves`), so that
    /// nothing is read, and replayed on, that is no longer to be shown.
    /// Refused while the branch shows saves to be tried, as when the
    /// disk would not let `start_again` move it off them. Saves that can't be
    /// read leave the files to be read as they are: nothing is known to put
    /// right.
    fn shown_files(&self) -> Result<Files> {
        let files = self.own_files()?;
        // In a copy started here, no save waits.
        if self.settings.repo_url.is_none() || !files.exists() {
            return Ok(files);
        }
        let saves = Repository::open(&self.place.copy).and_then(|repo| self.saves(&repo));
        match saves {
            Ok(saves) if saves.shows_dropped() => Err(Error::Other(
                "the files here still show saves that are to be tried, and \
                 could not be moved off them: try again"
                    .to_string(),
            )),
            Ok(_) => Ok(files),
            Err(error) => {
                log::warn!("could not put right the saves waiting before a read: {error}");
                Ok(files)
            }
        }
    }

    /// The files matching a pattern, with their text, by path. Like `list` and
    /// `version`, refused where the copy is another repository's.
    pub fn read(&self, pattern: &str) -> Result<Vec<StoredFile>> {
        let _held = self.place.enter();
        self.shown_files()?.read(pattern)
    }

    /// The paths matching a pattern, in order; no file is read.
    pub fn list(&self, pattern: &str) -> Result<Vec<String>> {
        let _held = self.place.enter();
        self.shown_files()?.list(pattern)
    }

    /// Whether there is a usable copy here: one on a branch with a commit.
    /// What the copy here is, whatever its branch, is `copy_here`.
    pub fn exists(&self) -> bool {
        let _held = self.place.enter();
        self.files().exists()
    }

    /// Whether there is a usable copy here of the settings' repository, and
    /// not another's. With no repository in the settings, whether there is a
    /// usable one started here.
    /// What the copy here is, whatever the settings name, is `copy_here`.
    pub fn holds_repository(&self) -> bool {
        let _held = self.place.enter();
        self.is_of_repository() && self.files().exists()
    }

    /// Which version of the files these are, for display.
    pub fn version(&self) -> Result<String> {
        let _held = self.place.enter();
        self.shown_files()?.version()
    }

    /// The full id of the commit the branch is at when this is asked.
    ///
    /// To read for a save, ask this first, then read everything through
    /// `files_at` of that commit. Its `Files` is fixed to that commit, so what
    /// was read and the `read_at` sent back with the save can't differ, however
    /// the branch moves in between. A `read_at` newer than what the person saw
    /// would make a change from elsewhere look seen: the silent overwrite the
    /// design exists to stop.
    pub fn commit(&self) -> Result<String> {
        let _held = self.place.enter();
        self.shown_files()?.commit()
    }

    /// The files as they were at a commit, such as the one a save was read at:
    /// none where that commit is not here. Nothing is removed from the copy's
    /// storage (`start_again` moves only refs, and packing keeps every
    /// object), so a commit once here is still read after the branch moved
    /// off it. A copy fetched again (`replace`) holds only what the server
    /// sent: a commit made here, or one the server has since dropped, is then
    /// not here. Refused where the copy is another repository's, and for what
    /// is not a commit's id.
    pub fn files_at(&self, commit: &str) -> Result<Option<Files>> {
        let _held = self.place.enter();
        let files = self.own_files()?;
        let id = commit_id(commit)
            .ok_or_else(|| Error::Other(format!("{commit:?} is not a commit's id")))?;
        if !self.place.copy.try_exists()? {
            return Ok(None);
        }
        let repo = Repository::open(&self.place.copy)?;
        Ok(repo.has_commit(id)?.then(|| files.at(id)))
    }

    /// Whether the branch is elsewhere on the server than here. It only asks,
    /// and nothing waits for it. Not asked of a copy of another repository
    /// than the settings name, nor with no copy: a refresh would replace that
    /// one, not bring it up to date.
    ///
    /// While saves wait here, or disagree with the copy, it is asked of where
    /// the server's branch was last fetched, and not of what is shown. A copy
    /// of a repository with no commit has changed once the server has one.
    pub fn changed_elsewhere(&self, token: &str) -> Result<bool> {
        let url = self.url()?;
        let (branch, known) = {
            let _held = self.place.enter();
            if !self.is_of_repository() {
                return Ok(false);
            }
            let repo = Repository::open(&self.place.copy)?;
            let branch = repo.branch()?;
            // A copy of a repository that had no commit: none waits on it.
            if repo.at(&branch)?.is_none() {
                (branch, None)
            } else {
                let saves = self.saves(&repo)?;
                let known = match saves.chain.is_empty() && saves.disagreement.is_none() {
                    true => saves.tip,
                    false => saves.origin.unwrap_or(saves.tip),
                };
                (saves.branch, Some(known))
            }
        };
        let now = remote_branch(url, token, &branch)?;
        Ok(now.is_some() && now != known)
    }

    /// Bring the files up to date with the repository: into the copy here when
    /// it is that repository's, or else (none, or another's) as a fresh copy,
    /// which takes its place once it is whole. One that fails leaves the files
    /// as they were. A repository with no commit is refused, unless there are
    /// no files here for it to replace.
    ///
    /// **A copy that is damaged is never replaced** (git-data-store#59): that
    /// is refused as `Error::Damaged`, with how much of it can still be
    /// read, whether the damage was found before anything was fetched or by
    /// the fetch itself. The copy is then as it was, but for what the fetch
    /// left in its storage, where nothing shows it. What only that copy holds,
    /// other than the saves waiting, would be lost with it, so the caller asks
    /// the person, and allows it by `refresh_replacing_damaged`. A copy that
    /// doesn't say whose it is, or that lost its branch, is damaged, and not
    /// another repository's or an empty one's (`look_over`). Until 0.10.0 a
    /// refresh replaced a damaged copy, and said so only in the log.
    ///
    /// A save is not checked against the files it was worked out from. This
    /// relies on one client using the copy at a time, which refreshes, reads
    /// and saves in one go; nothing here enforces it.
    ///
    /// Saves waiting here are never dropped. They stay shown, on the records
    /// they were made on, until they are sent or `start_again`; but those the
    /// server turns out to have already are shown as its. Where the saves and
    /// the copy disagree (`Waiting::disagreement`), only where the server's
    /// branch is is noted.
    pub fn refresh(&self, token: &str, on_progress: Progress) -> Result<()> {
        self.bring(token, on_progress, May::Nothing)
    }

    /// `refresh`, allowed to replace a copy that is damaged, for this one call
    /// (git-data-store#59): what the person chose, once told what may be lost.
    /// Over any other copy, or none, it is `refresh`: a sound copy is brought
    /// up to date where it is, and one started on the device is refused.
    ///
    /// It also reads what the saves waiting need, which `refresh` does not, so
    /// that it replaces a copy whose damage only `replay_apart` met.
    ///
    /// The saves waiting are kept. A copy that is replaced takes their commits
    /// with it: those the server has were sent, and the others are then to be
    /// tried, so replay them at once (`replay_apart`). Any other commit that
    /// only the damaged copy held is gone. Where the server can't be reached,
    /// or has no commit, the damaged copy is still here as it was.
    pub fn refresh_replacing_damaged(&self, token: &str, on_progress: Progress) -> Result<()> {
        self.bring(token, on_progress, May::Damaged)
    }

    fn bring(&self, token: &str, on_progress: Progress, may: May) -> Result<()> {
        self.url()?;
        let _held = self.place.enter();
        if self.brought_up_to_date(token, on_progress, may)? {
            return Ok(());
        }
        self.clone_apart(token, on_progress)?;
        // Files that can't be listed may still be there to save, and so may
        // those of a branch that was lost.
        let none_here = match self.files().reading() {
            Ok(Reading::Usable) => self.files().list("**").is_ok_and(|paths| paths.is_empty()),
            Ok(Reading::AtNone) => {
                repository::had_a_commit(&self.place.copy).is_ok_and(|shown| !shown)
            }
            _ => false,
        };
        if !none_here && !Files::new(&self.place.apart).exists() {
            self.drop_apart();
            return Err(no_commit());
        }
        self.replace()
    }

    /// Refresh, but only if `accept` takes what was fetched: it is given the
    /// files, and its error is the one returned. When the files here are
    /// another repository's, or there are none, the ones fetched are kept
    /// apart until accepted, so a refusal, or a fetch that fails, leaves the
    /// ones here as they were. When they are this repository's already, they
    /// are brought up to date where they are, and stay whatever `accept` says.
    ///
    /// Refused as `Error::Damaged` over a copy that is damaged, this
    /// repository's or another's, as `refresh` is, with `accept` not asked:
    /// `refresh_if_replacing_damaged` is the take that the caller allows to
    /// replace it.
    ///
    /// Everything else asked of this directory waits until `accept` answers,
    /// so it must ask nothing of a store itself.
    ///
    /// Refused where the copy here was started on the device: its history
    /// would be lost. `refresh_if_replacing_started` is the take that the
    /// caller allows to replace it.
    pub fn refresh_if<E: From<Error>>(
        &self,
        token: &str,
        accept: impl FnOnce(&Files) -> std::result::Result<(), E>,
        on_progress: Progress,
    ) -> std::result::Result<(), E> {
        self.take_if(token, accept, on_progress, May::Nothing)
    }

    /// `refresh_if`, allowed to replace a copy that is damaged, for this one
    /// call (git-data-store#59), as `refresh_replacing_damaged` is. The fresh
    /// copy is put in its place only once `accept` takes it: a refusal, a
    /// repository with no commit, or a fetch that fails leaves the damaged
    /// copy as it was. Over any other copy, or none, it is `refresh_if`, and
    /// one started on the device is refused.
    pub fn refresh_if_replacing_damaged<E: From<Error>>(
        &self,
        token: &str,
        accept: impl FnOnce(&Files) -> std::result::Result<(), E>,
        on_progress: Progress,
    ) -> std::result::Result<(), E> {
        self.take_if(token, accept, on_progress, May::Damaged)
    }

    /// `refresh_if`, allowed to replace a copy started on the device
    /// (git-data-store#49): the person chose to use the repository's on this
    /// device instead. Over any other copy, or none, it is `refresh_if`, and
    /// so refused over a repository's that is damaged. One started here is
    /// replaced whether it is damaged or not, as all of it goes either way.
    ///
    /// Over a copy started here, the repository's is fetched apart, as for
    /// another repository's copy, and put in its place only once `accept`
    /// takes it. A refusal, a repository with no commit, or a fetch that
    /// fails drops what was fetched, and leaves the copy started here as it
    /// was, its saves and history with it. Once it is replaced, its history is
    /// gone: nothing of it is sent, and nothing waits. The settings name the
    /// repository taken; from then on the copy is that repository's, read
    /// through a store whose settings name it.
    pub fn refresh_if_replacing_started<E: From<Error>>(
        &self,
        token: &str,
        accept: impl FnOnce(&Files) -> std::result::Result<(), E>,
        on_progress: Progress,
    ) -> std::result::Result<(), E> {
        self.take_if(token, accept, on_progress, May::Started)
    }

    /// `refresh_if`, over what the caller allows to be replaced. A copy
    /// started here is never of the settings' repository (it has no address),
    /// so it is fetched apart; and it keeps no `waiting.json`, so `replace`
    /// starts from none waiting.
    fn take_if<E: From<Error>>(
        &self,
        token: &str,
        accept: impl FnOnce(&Files) -> std::result::Result<(), E>,
        on_progress: Progress,
        may: May,
    ) -> std::result::Result<(), E> {
        self.url()?;
        let _held = self.place.enter();
        if self.brought_up_to_date(token, on_progress, may)? {
            return accept(&self.files());
        }
        self.clone_apart(token, on_progress)?;
        let fetched = Files::new(&self.place.apart);
        let taken = match fetched.exists() {
            true => accept(&fetched),
            false => Err(no_commit().into()),
        };
        match taken {
            Ok(()) => Ok(self.replace()?),
            Err(refused) => {
                self.drop_apart();
                Err(refused)
            }
        }
    }

    /// The one place that says whether a fresh copy may take the place of the
    /// one here (git-data-store#59), for every call that would put it there
    /// (`bring`, `take_if`). True where the copy here was brought up to date
    /// where it is, and there is nothing to replace; false where a fresh one
    /// is to be fetched apart: over no copy, another repository's sound one,
    /// or what the caller allows (`may`). Anything else is the refusal.
    fn brought_up_to_date(&self, token: &str, on_progress: Progress, may: May) -> Result<bool> {
        // What is here is asked either way: a copy set aside and not put
        // back, or a disk that won't say, stops every refresh.
        match may {
            May::Started => drop(self.what_is_here()?),
            May::Nothing | May::Damaged => self.not_started_here()?,
        }
        self.not_disconnecting()?;
        let in_place = self.look_over(self.url()?).and_then(|usable| {
            if usable {
                if may == May::Damaged {
                    self.read_for_the_saves()?;
                }
                self.update(token, on_progress)?;
            }
            Ok(usable)
        });
        match self.telling_readable(in_place) {
            Err(Error::Damaged { why, .. }) if may == May::Damaged => {
                log::warn!("the copy is damaged, so another is fetched: {why}");
                Ok(false)
            }
            told => told,
        }
    }

    /// Read what the saves waiting need of the copy here: what a send takes of
    /// their commits, and what a replay gives the application, the files each
    /// was read at and those shown. A replay is stopped by damage in any of
    /// them, which a refresh reads only where the server's commit has it too.
    /// So it is looked for where a replacement is allowed, or the refresh would
    /// find the copy sound, and the replay be stopped again, for ever.
    fn read_for_the_saves(&self) -> Result<()> {
        let repo = Repository::open(&self.place.copy)?;
        let saves = self.saves(&repo)?;
        save::sent_with(&repo, &saves.chain)?;
        let read_at = saves.record.saves.iter();
        let read_at = read_at.filter_map(|save| commit_id(save.read_at.as_deref()?));
        let commits: BTreeSet<_> = read_at.chain(saves.chain.last().copied()).collect();
        for commit in commits {
            // One not here went with a copy replaced.
            if repo.has_commit(commit)? {
                files::read(&repo, commit, "**")?;
            }
        }
        Ok(())
    }

    /// Look over the copy here, as far as can be with nothing fetched, for
    /// what a fresh copy in its place would lose. True for the settings'
    /// repository's, usable, to be brought up to date where it is. False where
    /// nothing would be lost: no copy, one started here (which the callers
    /// refuse themselves), one of a repository that had no commit, and another
    /// repository's that is sound, every file read. `Error::Damaged` for
    /// anything else, and `sync_state` and `disconnect` ask this too, so that
    /// what they call damaged is what a refresh refuses.
    fn look_over(&self, url: &str) -> Result<bool> {
        let ours = self.is_settings(url)?;
        if self.what_is_here()? != CopyHere::Repository {
            return Ok(false);
        }
        // First, as what the system won't read is not damage, noted or not.
        let reading = self.files().reading()?;
        if self.place.copy.join(DAMAGED).try_exists()? {
            return Err(Error::damaged("a save found the copy here damaged"));
        }
        match reading {
            Reading::Usable if ours => {
                let repo = Repository::open(&self.place.copy)?;
                self.saves(&repo).map(|_| true)
            }
            Reading::Usable => self.files().read("**").map(|_| false),
            Reading::Damaged => Err(Error::damaged(
                "the copy here is not on a branch at a commit that can be read",
            )),
            Reading::AtNone => {
                let record = Record::read(&self.place.waiting, url).ok();
                match self.lost_its_branch(record.as_ref())? {
                    true => Err(Error::damaged("the branch of the copy here is lost")),
                    false => Ok(false),
                }
            }
        }
    }

    /// Whether a copy whose branch is at no commit had one: what is in it
    /// shows that it did (`had_a_commit`), or a save noted here has its commit
    /// in it. One put in place over a save, of a repository with no commit,
    /// left the save none (`replace`), as its journal says until that is noted.
    fn lost_its_branch(&self, record: Option<&Record>) -> Result<bool> {
        let saved = record.cloned().is_some_and(|mut record| {
            record.settle(None, None);
            record.saves.iter().any(|save| save.commit.is_some())
        });
        // Looked at either way, as what the system won't read is its error.
        Ok(repository::had_a_commit(&self.place.copy)? || saved)
    }

    /// Damage, told with how much `read` still answers of the files here; but
    /// where the system won't read them, that failure, as what is damaged and
    /// what is only not to be read now can't then be told apart.
    fn telling_readable<T>(&self, done: Result<T>) -> Result<T> {
        let why = match done {
            Err(Error::Damaged { why, .. }) => why,
            done => return done,
        };
        let usable = self.files().usable()?;
        let read = self.files().read("**");
        let readable = match (self.own_files(), read) {
            (Err(error @ Error::Disk(_)), _) | (_, Err(error @ Error::Disk(_))) => {
                return Err(error)
            }
            (Ok(_), Ok(_)) if usable => Readable::All,
            (Ok(_), Err(_)) if usable => Readable::Part,
            _ => Readable::Nothing,
        };
        Err(Error::Damaged {
            readable: Some(readable),
            why,
        })
    }

    /// Write and delete as the changeset says, as one commit that is pushed: all
    /// of it is kept, or none. `MovedOn` if the repository is not where the copy
    /// is. Answers the commit's id. Refused while saves made by `put` wait to
    /// be sent, as it would be made on them, and while the saves and the copy
    /// disagree.
    ///
    /// A write takes the place of a link, and is refused where a directory is,
    /// or beneath what is not one. A delete of what is not there is refused.
    /// There is nothing to prune, as git holds no empty directories.
    pub fn apply(&self, token: &str, changeset: &Changeset, message: &str) -> Result<String> {
        self.url()?;
        let _held = self.place.enter();
        self.is_ours()?;
        let saved = self.noting_damage(self.save(token, changeset, message))?;
        self.pack_loose();
        Ok(saved)
    }

    fn save(&self, token: &str, changeset: &Changeset, message: &str) -> Result<String> {
        let repo = Repository::open(&self.place.copy)?;
        let saves = self.saves(&repo)?;
        saves.settled()?;
        if !saves.chain.is_empty() {
            return Err(Error::Other(
                "saves made here are waiting to be sent: send them first".to_string(),
            ));
        }
        let (branch, base) = (&saves.branch, saves.tip);
        let url = self.url()?;
        self.pushes_to_settings(&repo)?;
        let now = gix_date::Time::now_local_or_utc();
        let (commit, made) = save::commit(
            &repo,
            Some(base),
            changeset,
            message,
            &self.settings,
            (now, now),
        )?;
        push(url, token, branch, Some(base), commit, &made).map_err(Failed::error)?;
        step("apply: pushed");
        // The save is kept, whatever becomes of this: the copy reads as before
        // it until the next refresh. Where the server's branch is first, then
        // the branch: between the two, the server's has all that is shown,
        // and nothing waits, which needs nothing put right (`saves`).
        let noted = repo.set_ref(&server_ref(branch), commit);
        step("apply: origin moved");
        if let Err(error) = noted.and_then(|()| repo.set_branch(branch, commit)) {
            log::warn!("could not show a save that was pushed: {error}");
        }
        Ok(commit.to_string())
    }

    /// Pack what saves left loose, now and then (`packing.rs`). A save is
    /// made whatever becomes of it.
    fn pack_loose(&self) {
        let packed = Repository::open(&self.place.copy)
            .and_then(|repo| packing::pack_loose(&repo, &self.place.packing, packing::LOOSE));
        if let Err(error) = packed {
            log::warn!("could not pack what saves left loose: {error}");
        }
    }

    /// Show saves kept on the branch's commit, up to `tip`: the saves as they
    /// will be, with the journal, then the branch, then the saves without it.
    /// A kill between leaves them made if the branch is at `tip`, and as they
    /// were `before` if not (`Record::settle`). An error is saves not made,
    /// and the file as it was; but for one where the branch could not be moved
    /// and then could not be read: the next use settles that by where it is.
    fn show_kept(
        &self,
        repo: &Repository,
        saves: &mut Saves,
        origin: ObjectId,
        before: Vec<Entry>,
        commit: ObjectId,
    ) -> Result<()> {
        let record = &mut saves.record;
        record.journal = Some(journal(Writer::Keep, commit, origin, Some(before.clone())));
        record.write(&self.place.waiting)?;
        step("keep: journal written");
        if let Err(error) = repo.set_branch(&saves.branch, commit) {
            // gitoxide moves the branch, and then it is synced: it may have
            // moved all the same. Where that can't be read, the journal is
            // left for the next use to settle by where the branch is then.
            step("keep: branch may not have moved");
            match repo.at(&saves.branch) {
                Ok(at) if at != Some(commit) => {
                    record.saves = before;
                    record.journal = None;
                    if let Err(error) = record.write(&self.place.waiting) {
                        log::warn!("could not undo a save not made; the next use will: {error}");
                    }
                    return Err(error);
                }
                Ok(_) => {}
                Err(unread) => {
                    log::warn!(
                        "could not read whether the save was made; the next use will: {unread}"
                    );
                    return Err(error);
                }
            }
            log::warn!("the save is shown, and the disk may not hold it yet: {error}");
        }
        step("keep: branch moved");
        record.journal = None;
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note that a save was made; the next use will: {error}");
        }
        saves.tip = commit;
        saves.shown = commit;
        Ok(())
    }

    /// Send every save waiting here, as one push that moves the server's branch
    /// on from where it was last fetched: never by force. `MovedOn` if it is
    /// known to be elsewhere, or found to be: refresh, then `start_again`.
    /// With none waiting, nothing is asked of the server. Refused while the
    /// saves and the copy disagree.
    pub fn send(&self, token: &str) -> Result<()> {
        self.url()?;
        let _held = self.place.enter();
        self.is_ours()?;
        self.noting_damage(self.send_here(token))
    }

    /// `send`, with the copy's place held already, and no note left of damage.
    fn send_here(&self, token: &str) -> Result<()> {
        let repo = Repository::open(&self.place.copy)?;
        let mut saves = self.saves(&repo)?;
        self.send_waiting(&repo, token, &mut saves)
    }

    fn send_waiting(&self, repo: &Repository, token: &str, saves: &mut Saves) -> Result<()> {
        let origin = saves.settled()?;
        if saves.chain.is_empty() {
            return Ok(());
        }
        if saves.base != origin {
            return Err(moved_on());
        }
        self.pushes_to_settings(repo)?;
        let made = save::sent_with(repo, &saves.chain)?;
        let (branch, tip) = (&saves.branch, saves.tip);
        // Noted before the push, as what becomes of a push is not always
        // known, or noted: `start_again` waits until something says.
        let pushing = Some(Unconfirmed {
            base: origin.to_string(),
            tip: tip.to_string(),
        });
        let before = saves.record.unconfirmed.clone();
        if before != pushing {
            saves.record.unconfirmed = pushing;
            saves.record.write(&self.place.waiting)?;
            step("send: unconfirmed noted");
        }
        match push(self.url()?, token, branch, Some(origin), tip, &made) {
            Ok(()) => {}
            Err(Failed::InDoubt(error)) => return Err(error),
            // Known not to have been taken, this push leaves no doubt: what
            // was noted before it stands (git-data-store#31).
            Err(Failed::NotTaken(error)) => {
                if saves.record.unconfirmed != before {
                    saves.record.unconfirmed = before;
                    if let Err(error) = saves.record.write(&self.place.waiting) {
                        log::warn!("could not note that a push was not taken: {error}");
                    }
                }
                return Err(error);
            }
        }
        step("send: pushed");
        // They are sent, whatever becomes of this. Until the journal is
        // written they wait, the next send is `MovedOn`, and the next refresh
        // finds them on the server.
        let sent: BTreeSet<_> = saves.chain.drain(..).map(|id| id.to_string()).collect();
        let record = &mut saves.record;
        record.saves.retain(|save| {
            save.commit
                .as_ref()
                .is_none_or(|commit| !sent.contains(commit))
        });
        if record.saves.is_empty() {
            record.backed_up = Some(waiting::now());
        }
        record.unconfirmed = None;
        record.journal = Some(journal(Writer::Send, tip, tip, None));
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note that the saves waiting were sent: {error}");
            return Ok(());
        }
        step("send: journal written");
        (saves.origin, saves.base) = (Some(tip), tip);
        if let Err(error) = repo.set_ref(&server_ref(branch), tip) {
            log::warn!("could not note where the server's branch is; the next use will: {error}");
            return Ok(());
        }
        step("send: origin moved");
        record.journal = None;
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note that a send was done; the next use will: {error}");
        }
        Ok(())
    }

    /// What is waiting here to be sent, and when the server was last fetched
    /// and last held everything, and whether the saves and the copy disagree.
    /// Refused where the copy is another repository's. Where the copy can't
    /// be used (none, or one so damaged that its branch or what waits on it
    /// can't be read, or that it doesn't say whose it is), the saves noted
    /// still wait, and with any, that the copy can't be read is the
    /// disagreement. With none noted beside a copy that is damaged so, the
    /// disagreement is that it can't be told whether any was kept in it, as
    /// the note of them may be lost too: never that nothing waits
    /// (git-data-store#59).
    /// Where the system fails to read it, that is the error.
    /// With no repository in the settings, refused where one's saves are kept.
    pub fn waiting(&self) -> Result<Waiting> {
        let _held = self.place.enter();
        self.waiting_here()
    }

    /// `waiting`, with the copy's place held already (`sync_state`).
    fn waiting_here(&self) -> Result<Waiting> {
        let files = self.own_files();
        let Some(url) = self.settings.repo_url.as_deref() else {
            files?;
            // A copy started here: its commits are its history. With no copy,
            // a repository's saves may be left.
            self.no_saves_kept()?;
            return Ok(Waiting::default());
        };
        let read = files.and_then(|files| match files.reading()? {
            Reading::Usable => self.saves(&Repository::open(&self.place.copy)?).map(Some),
            Reading::AtNone => Ok(None),
            Reading::Damaged => Err(Error::damaged("the copy here can't be read")),
        });
        let (record, disagreement) = match read {
            Ok(Some(saves)) => (saves.record, saves.disagreement),
            Ok(None) | Err(Error::Damaged { .. }) => {
                let record = Record::read(&self.place.waiting, url)?;
                let damaged = match read {
                    Ok(_) => {
                        self.place.copy.try_exists()? && self.lost_its_branch(Some(&record))?
                    }
                    Err(_) => true,
                };
                let disagreement = match record.saves.is_empty() {
                    false => Some(
                        "the copy here can't be read, so the saves waiting here can't be \
                         checked against it",
                    ),
                    true => damaged.then_some(CANT_BE_TOLD),
                };
                (record, disagreement.map(str::to_string))
            }
            Err(error) => return Err(error),
        };
        Ok(Waiting {
            saves: record.saves.iter().map(waiting_save).collect(),
            fetched: record.fetched,
            backed_up: record.backed_up,
            disagreement,
            in_doubt: record.unconfirmed.is_some(),
        })
    }

    /// Start again from where the server's branch was last fetched: drop the
    /// commits shown since, and keep the saves, every one to be tried, at the
    /// next replay (`replay_apart`) or answer. It is the way out of a
    /// disagreement (`Waiting::disagreement`), which is the person's to
    /// decide: a replay does not need it. Answers them, in the order they were first
    /// saved. Those whose commits the server's branch has, as it was last
    /// fetched, were sent: they are dropped, and not answered. Refresh first,
    /// to start from where the server's branch is now: a save whose commit is
    /// not here stays committed until a refresh says whether the server has
    /// it. Commits shown that no save names, as where
    /// the saves and the copy disagree, are dropped too.
    ///
    /// Once the saves are noted, it answers them, even if the branch could not
    /// be moved: until it is, nothing is read (`read`, `list`, `version`).
    ///
    /// Refused after a send that pushed, or may have, and did not note what
    /// became of it, until a refresh finds the server's branch moved from
    /// where the push would move it from, or a send is taken: what it sent
    /// would be handed back, and sent twice.
    pub fn start_again(&self) -> Result<Vec<WaitingSave>> {
        let _held = self.place.enter();
        self.is_ours()?;
        if self.settings.repo_url.is_none() {
            // A copy started here: none waits.
            return Ok(Vec::new());
        }
        let repo = Repository::open(&self.place.copy)?;
        let mut saves = self.saves(&repo)?;
        if saves.record.unconfirmed.is_some() {
            return Err(Error::InDoubt(
                "saves sent from here may have reached the server, or may still: refresh, or \
                 send them again, first"
                    .to_string(),
            ));
        }
        let origin = saves.origin.ok_or_else(|| {
            Error::Other("where the server's branch is is not known: refresh first".to_string())
        })?;
        let record = &mut saves.record;
        let here = |save: &Entry| {
            let commit = save.commit.as_deref().and_then(commit_id);
            commit.filter(|id| repo.has(*id))
        };
        // Those the server's branch has, as far as it was last fetched, were
        // sent, and are not to be tried.
        let committed: BTreeSet<_> = record.saves.iter().filter_map(here).collect();
        let sent = reached(&repo, origin, &committed, None)?;
        record
            .saves
            .retain(|save| !here(save).is_some_and(|id| sent.contains(&id)));
        for save in &mut record.saves {
            // One whose commit is not here waits for the next refresh to say
            // whether the server has it.
            if here(save).is_some() {
                save.commit = None;
            }
        }
        // The saves first, with the journal, then the branch: a kill between
        // leaves it to the next use, which moves it before anything is read.
        record.journal = Some(journal(Writer::StartAgain, origin, origin, None));
        record.write(&self.place.waiting)?;
        step("start again: journal written");
        match move_refs(&repo, &saves.branch, origin, origin) {
            Ok(()) => {
                step("start again: branch moved");
                record.journal = None;
                if let Err(error) = record.write(&self.place.waiting) {
                    log::warn!("could not note that the branch moved; the next use will: {error}");
                }
            }
            Err(error) => {
                log::warn!("could not show the server's branch; the next use will: {error}")
            }
        }
        Ok(record.saves.iter().map(waiting_save).collect())
    }

    /// The saves kept here, held together with the copy. A write its journal
    /// names is put right first: finished, or undone (`Record::settle`).
    /// Nothing else is put right: where the two then disagree, that is said
    /// (`Saves::disagreement`) and nothing is moved or dropped. They agree
    /// where:
    /// - the saves whose commits are here are those on the branch, one on the
    ///   other, and they can be sent if the first is on where the server's
    ///   branch was last fetched, and are `MovedOn` if not;
    /// - with none, the server's has all that is shown: the branch is where
    ///   it was last fetched, or behind it, as after a save that was pushed
    ///   and could not be shown;
    /// - a save whose commit is not here at all waits, committed, for the next
    ///   refresh to say whether the server has it.
    ///
    /// A journal that the disk will not let it finish is finished in what is
    /// answered (`tip`, `origin`), and said (`unfinished`): a write is refused
    /// until it can be, and a read while the branch shows saves that
    /// `start_again` dropped.
    fn saves(&self, repo: &Repository) -> Result<Saves> {
        self.not_disconnecting()?;
        let branch = repo.branch()?;
        let mut shown = repo
            .at(&branch)?
            .ok_or_else(|| Error::Other("the copy here has no commit to save on".to_string()))?;
        let mut origin = repo.at_ref(&server_ref(&branch))?;
        let mut record = Record::read(&self.place.waiting, self.url()?)?;
        let mut tip = shown;
        let mut unfinished = None;
        if record.journal.is_some() {
            let (at, there) = (shown.to_string(), origin.map(|id| id.to_string()));
            let forward = record.settle(Some(&at), there.as_deref());
            let finished = (|| {
                if let Some(journal) = &forward {
                    let (to_branch, to_origin) =
                        (unread(&journal.branch)?, unread(&journal.origin)?);
                    (tip, origin) = (to_branch, Some(to_origin));
                    move_refs(repo, &branch, to_origin, to_branch)?;
                    shown = to_branch;
                }
                record.write(&self.place.waiting)
            })();
            if let Err(error) = finished {
                log::warn!("could not finish a write that was stopped; the next use will: {error}");
                record.journal = forward;
                unfinished = Some(error);
            }
        }

        let mut named = BTreeSet::new();
        for save in &record.saves {
            if let Some(commit) = save.commit.as_deref() {
                // One whose commit is not here waits for a refresh.
                let id = unread(commit)?;
                if repo.has(id) {
                    named.insert(id);
                }
            }
        }
        if origin.is_none() && self.made_before_saves_were_kept(&record)? {
            // A copy made before saves were kept here, which is the server's.
            match repo.set_ref(&server_ref(&branch), tip) {
                Ok(()) => {
                    if let Err(error) = self.note_keeps_saves(&self.place.copy) {
                        log::warn!("could not note that the copy keeps saves: {error}");
                    }
                }
                Err(error) => log::warn!("could not note where the server's branch is: {error}"),
            }
            origin = Some(tip);
        }
        let mut chain = Vec::new();
        let mut at = tip;
        while named.contains(&at) {
            chain.push(at);
            let (_, parents, _) = repo.commit(at)?;
            let Some(parent) = parents.first() else {
                chain.clear();
                break;
            };
            at = *parent;
        }
        chain.reverse();
        // A commit here made on one that is not is damage, not a save that
        // went with a copy replaced: those are told by their own commits.
        if !chain.is_empty() && !repo.has(at) {
            return Err(repo.missing(at));
        }
        let disagreement = match origin {
            _ if chain.len() != named.len() => {
                Some("the copy does not show the saves waiting here as they were kept")
            }
            None => Some("where the server's branch was last fetched is not known"),
            Some(origin) if named.is_empty() && !reaches(repo, origin, tip)? => {
                Some("the copy shows commits that no save waiting here names")
            }
            Some(_) => None,
        };
        Ok(Saves {
            record,
            branch,
            tip,
            shown,
            origin,
            chain,
            base: at,
            disagreement: disagreement.map(str::to_string),
            unfinished,
        })
    }

    /// Whether the copy is one made before saves were kept here: none has
    /// been noted beside it, it never had the file of them, and it was not
    /// made, or taken up, by a store that keeps them (`KEEPS_SAVES`). Only
    /// such a copy is taken to be the server's when where the server's branch
    /// was is not known; any other is a disagreement.
    fn made_before_saves_were_kept(&self, record: &Record) -> Result<bool> {
        Ok(record.saves.is_empty()
            && !self.place.waiting.try_exists()?
            && !self.place.copy.join(KEEPS_SAVES).try_exists()?)
    }

    /// Note in a copy of the settings' repository that it is one this store
    /// keeps saves beside, and whose it is, on a line of its own: so that a
    /// copy put in another's place says so itself, whatever becomes of
    /// `waiting.json` after (`noted_repository`).
    fn note_keeps_saves(&self, copy: &Path) -> Result<()> {
        Ok(fs::write(
            copy.join(KEEPS_SAVES),
            format!("{}\n", self.url()?),
        )?)
    }

    /// Which repository the copy here was noted to be of when it was made,
    /// beside what its configuration says: in the copy itself, or for one made
    /// by a store that noted it nowhere there (before 0.10.0), in
    /// `waiting.json`. None where neither says.
    fn noted_repository(&self) -> Option<String> {
        let noted = fs::read_to_string(self.place.copy.join(KEEPS_SAVES)).ok();
        noted
            .and_then(|noted| noted.strip_suffix('\n').map(str::to_string))
            .or_else(|| Record::repository(&self.place.waiting))
    }

    /// Refused where there is no copy of the settings' repository, or with
    /// none in the settings, no copy started here.
    fn is_ours(&self) -> Result<()> {
        match (self.is_of_repository(), &self.settings.repo_url) {
            (true, _) => Ok(()),
            (false, Some(url)) => {
                self.not_disconnecting()?;
                self.is_settings(url)?;
                Err(Error::Other(
                    "there is no copy here of the settings' repository: refresh first".to_string(),
                ))
            }
            (false, None) => match self.what_is_here()? {
                CopyHere::Repository => {
                    Err(self
                        .a_repositorys("the copy here is a repository's, and not one started here"))
                }
                CopyHere::Damaged => Err(damaged_with_no_repository()),
                CopyHere::None | CopyHere::Started => Err(Error::Other(
                    "there is no copy started here: start one first".to_string(),
                )),
            },
        }
    }

    fn pushes_to_settings(&self, repo: &Repository) -> Result<()> {
        match repo.pushes_to(self.url()?)? {
            true => Ok(()),
            false => Err(Error::Other(
                "the copy's configuration sends git to another address than the settings'"
                    .to_string(),
            )),
        }
    }

    /// Leave a note in the copy of damage a save met, as a refresh may not
    /// come upon it.
    fn noting_damage<T>(&self, done: Result<T>) -> Result<T> {
        if matches!(done, Err(Error::Damaged { .. })) {
            let _ = fs::write(self.place.copy.join(DAMAGED), "");
        }
        done
    }

    /// Put the copy fetched apart in the place of the one here, and note when
    /// it was fetched. The saves whose commits it has were sent. The others'
    /// commits go with the old copy, and they are to be tried. While
    /// saves wait, or the old copy's journal is unfinished, that is journaled,
    /// and a kill is put right by whether the copy in place is the new one
    /// (`Record::settle`): finished, or undone, with the file as it was. So
    /// the old copy's journal is never finished on the new copy, and is
    /// carried, to be put right on the old one if that is still in place.
    ///
    /// Whose the new copy is is noted in the copy itself, before it is put in
    /// place (`noted_repository`), and that it is at no commit in the journal:
    /// so what is noted is never behind the copy in place, wherever this stops.
    fn replace(&self) -> Result<()> {
        let noted = (|| -> Result<(Record, Option<Record>, bool)> {
            let mut record = Record::read(&self.place.waiting, self.url()?)?;
            let original = record.clone();
            // A write the old copy did not finish: its refs no longer matter.
            let old = Repository::open(&self.place.copy).ok();
            let old = old.and_then(|repo| {
                let branch = repo.branch().ok()?;
                let at = |name: &str| repo.at_ref(name).ok().flatten().map(|id| id.to_string());
                Some((at(&head(&branch)), at(&server_ref(&branch))))
            });
            let (at, there) = old.unwrap_or_default();
            let unsettled = record.journal.is_some();
            record.settle(at.as_deref(), there.as_deref());

            let apart = Repository::open(&self.place.apart)?;
            let there = apart.branch().and_then(|branch| apart.at(&branch))?;
            // A push that may still land keeps `start_again` waiting, but
            // not on a copy undone, whose file is put back as it was.
            let settled = there.is_none_or(|there| {
                let unconfirmed = record.unconfirmed.as_ref();
                unconfirmed.is_none_or(|push| push.settled_by(&there.to_string()))
            });
            let has = |commit: &str| commit_id(commit).is_some_and(|id| apart.has(id));
            let committed = record.saves.iter().any(|save| save.commit.is_some());
            record
                .saves
                .retain(|save| !save.commit.as_deref().is_some_and(has));
            for save in &mut record.saves {
                save.commit = None;
            }
            record.fetched = Some(waiting::now());
            if record.saves.is_empty() {
                record.backed_up = record.fetched;
            }
            if !committed && !unsettled {
                return Ok((record, None, settled));
            }
            let there = there.map(|there| there.to_string()).unwrap_or_default();
            record.journal = Some(Journal {
                writer: Writer::Replace,
                branch: there.clone(),
                origin: there,
                undo: Some(original.saves.clone()),
                carried: original.journal.clone().map(Box::new),
            });
            record.write(&self.place.waiting)?;
            step("replace: journal written");
            Ok((record, Some(original), settled))
        })();
        let (mut record, original, settled) = noted.inspect_err(|_| self.drop_apart())?;
        if let Err(error) = self.place.replace() {
            // The old copy stays, and so does the file as it was with it.
            if let Some(original) = original {
                if let Err(error) = original.write(&self.place.waiting) {
                    log::warn!("could not undo the saves noted; the next use will: {error}");
                }
            }
            return Err(error.into());
        }
        step("replace: copy replaced");
        // The new copy's ref is where the server's branch is. Not before it is
        // in place: a replace undone leaves this as it was.
        record.unconfirmed = record.unconfirmed.filter(|_| !settled);
        record.journal = None;
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note when the repository was fetched: {error}");
        }
        Ok(())
    }

    /// Whether the copy here is of the repository the settings name, or with
    /// none, one started here (`copy_here`), whether it can be read or not.
    fn is_of_repository(&self) -> bool {
        match self.settings.repo_url.as_deref() {
            Some(url) => self.is_settings(url).unwrap_or(false),
            None => matches!(self.what_is_here(), Ok(CopyHere::Started)),
        }
    }

    /// Whether the copy here is the settings' repository's (true), or none,
    /// one started here, or shown to be another repository's (false).
    /// `Error::Damaged` where it is a repository's that can't be shown to be
    /// either: its configuration can't be read, names no address or one cut
    /// off, or names another than the settings' where what was noted when it
    /// was made (`noted_repository`) isn't that one too (git-data-store#59).
    fn is_settings(&self, url: &str) -> Result<bool> {
        match self.what_is_here()? {
            CopyHere::Repository => {}
            CopyHere::None | CopyHere::Started => return Ok(false),
            CopyHere::Damaged => {
                return Err(Error::damaged(
                    "the copy here is neither a repository's nor one started on this device",
                ))
            }
        }
        self.finish_connecting(url);
        let repo = Repository::open(&self.place.copy)?;
        if repo.is_of(url) {
            return Ok(true);
        }
        // Another repository's `connect`, stopped before the address was
        // written: not damage, and refused by what reads `waiting.json`.
        if repo.has_no_address() && Record::connecting(&self.place.waiting).is_some() {
            return Ok(false);
        }
        let noted = self.noted_repository();
        match repo.address()? {
            Some(named)
                if !waiting::same_repository(&named, url)
                    && noted.is_none_or(|noted| waiting::same_repository(&noted, &named)) =>
            {
                Ok(false)
            }
            _ => Err(Error::damaged(
                "the copy's configuration does not say which repository it is of",
            )),
        }
    }

    /// Fetch into the copy here, and note what was fetched (`fetched`).
    /// `Error::Damaged` for a copy that turns out to be damaged, before
    /// anything of it but its storage is changed (once a write stopped
    /// part-way is put right, as by every call).
    fn update(&self, token: &str, on_progress: Progress) -> Result<()> {
        let repo = Repository::open(&self.place.copy)?;
        let saves = self.saves(&repo)?;
        if let Some(error) = saves.unfinished {
            return Err(error);
        }
        let branch = &saves.branch;
        let url = self.url()?;
        let Some((_, there)) = fetch(&repo, url, token, Some(branch), on_progress)? else {
            return Err(Error::Other(format!(
                "the repository no longer has a branch named {branch}"
            )));
        };
        files::read(&repo, there, "**")?;
        self.fetched(&repo, saves, there)
    }

    /// Note a fetch of the server's branch, at `there`: the saves it has were
    /// sent, and those whose commits were not here and it lacks are to be
    /// tried. Show it, unless saves wait on what is shown: not a
    /// merge. Journaled, and finished by the next use if it is stopped.
    ///
    /// Where the saves and the copy disagree, only where the server's branch
    /// is, and when, are noted: nothing is moved or dropped.
    fn fetched(&self, repo: &Repository, saves: Saves, there: ObjectId) -> Result<()> {
        let Saves {
            mut record,
            branch,
            tip,
            chain,
            base,
            disagreement,
            ..
        } = saves;
        record.fetched = Some(waiting::now());
        // A push that may still land, as the server's branch is where it
        // would move it from, stays unconfirmed.
        let there_now = there.to_string();
        record.unconfirmed = record
            .unconfirmed
            .filter(|push| !push.settled_by(&there_now));
        if disagreement.is_some() {
            repo.set_ref(&server_ref(&branch), there)?;
            if let Err(error) = record.write(&self.place.waiting) {
                log::warn!("could not note when the repository was fetched: {error}");
            }
            return Ok(());
        }
        let committed = record
            .saves
            .iter()
            .filter_map(|save| save.commit.as_deref());
        let committed: BTreeSet<ObjectId> = committed.filter_map(commit_id).collect();
        let unknown: BTreeSet<_> = committed.iter().filter(|id| !chain.contains(id)).collect();
        // What is behind where the saves were made on is the server's, unless
        // some were not here, which could be anywhere on it.
        let stop = unknown.is_empty().then_some(base);
        let sent = reached(repo, there, &committed, stop)?;
        record.saves.retain(|save| {
            let commit = save.commit.as_deref().and_then(commit_id);
            !commit.is_some_and(|id| sent.contains(&id))
        });
        for save in &mut record.saves {
            let commit = save.commit.as_deref().and_then(commit_id);
            if commit.is_some_and(|id| unknown.contains(&id)) {
                save.commit = None;
            }
        }
        let waits = chain.iter().any(|id| !sent.contains(id));
        let shown = if waits { tip } else { there };
        if record.saves.is_empty() {
            record.backed_up = record.fetched;
        }
        record.journal = Some(journal(Writer::Refresh, shown, there, None));
        record.write(&self.place.waiting)?;
        step("refresh: journal written");
        move_refs(repo, &branch, there, shown)?;
        step("refresh: branch moved");
        record.journal = None;
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note that a refresh was done; the next use will: {error}");
        }
        Ok(())
    }

    /// Clone to `place.apart`, and leave nothing there if that fails. The
    /// server's own branch alone is fetched.
    fn clone_apart(&self, token: &str, on_progress: Progress) -> Result<()> {
        let url = self.url()?;
        let cloned = (|| {
            let repo = Repository::init(&self.place.apart, Some(url))?;
            self.note_keeps_saves(&self.place.apart)?;
            if let Some((branch, commit)) = fetch(&repo, url, token, None, on_progress)? {
                repo.set_head(&branch)?;
                show(&repo, &branch, commit)?;
            }
            Ok(())
        })();
        cloned.map_err(|error| {
            self.drop_apart();
            match error {
                // It is not the copy here that failed.
                Error::Damaged { why, .. } => Error::Other(why),
                error => error,
            }
        })
    }

    fn drop_apart(&self) {
        if let Err(error) = copies::remove(&self.place.apart) {
            log::warn!("could not drop a copy that was not taken; the next use will: {error}");
        }
    }
}

/// Remove the copy under `root`, whichever repository's it is: what signing
/// out does to it.
pub fn forget_copy(root: impl AsRef<Path>) -> Result<()> {
    let place = Place::new(root.as_ref());
    let _held = place.enter();
    Ok(place.forget()?)
}

/// What the copy here is (`GitStore::copy_here`). Spelled so for a host:
/// `"none"`, `"repository"`, `"started"` or `"damaged"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CopyHere {
    /// There is no copy: none was fetched or started, or it was forgotten.
    None,
    /// A repository's copy, whichever repository's, with a commit or not:
    /// a refresh, `connect` or `disconnect` with that repository in the
    /// settings is what goes on with it.
    Repository,
    /// A copy started on the device (`GitStore::start`), with no repository:
    /// read and saved to through a store with no address.
    Started,
    /// A copy that is neither: with an address, a refresh that the caller
    /// allows to replace it fetches it again; any other call is
    /// `Error::Damaged`.
    Damaged,
}

/// The branch of a copy started here, and the commit it is at. `start` gave it
/// its first, so a branch at none was lost.
fn started_at(repo: &Repository) -> Result<(String, ObjectId)> {
    let branch = repo.branch()?;
    match repo.at(&branch)? {
        Some(commit) => Ok((branch, commit)),
        None => Err(Error::damaged(format!(
            "the copy's branch {branch} is lost"
        ))),
    }
}

/// The commits from the first to `tip`, oldest first: a copy started here has
/// one line of them.
fn history(repo: &Repository, tip: ObjectId) -> Result<Vec<ObjectId>> {
    let mut history = vec![tip];
    while let Some(parent) = repo.commit(history[history.len() - 1])?.1.first() {
        history.push(*parent);
    }
    history.reverse();
    Ok(history)
}

/// What of a copy's history, oldest first, is to be sent, by the server's refs,
/// and where its branch must be for it (`connect`): all of it, where the
/// server has no branch; what comes after its branch, where that is in the
/// history; and `HasOtherHistory` for anything else.
fn to_send<'a>(
    refs: &Refs,
    branch: &str,
    history: &'a [ObjectId],
) -> Result<(Option<ObjectId>, &'a [ObjectId])> {
    match refs.at(branch) {
        None if !refs.has_branches() => Ok((None, history)),
        Some(there) => match history.iter().position(|id| *id == there) {
            Some(at) => Ok((Some(there), &history[at + 1..])),
            None => Err(other_history(&format!(
                "its {branch} is at a commit not in this copy's history"
            ))),
        },
        None => Err(other_history(&format!(
            "it has other branches, and no {branch}"
        ))),
    }
}

/// A repository whose history is not a copy's started here.
pub(crate) fn other_history(why: &str) -> Error {
    Error::HasOtherHistory(format!(
        "the repository has a history of its own ({why}): nothing was sent, and the copy \
         is as it was"
    ))
}

/// Show a commit made on the branch of a copy started here: the one step that
/// shows it.
fn show_here(repo: &Repository, branch: &str, commit: ObjectId) -> Result<()> {
    if let Err(error) = repo.set_branch(branch, commit) {
        // It may have moved all the same, as in `show_kept`.
        if !matches!(repo.at(branch), Ok(Some(at)) if at == commit) {
            return Err(error);
        }
        log::warn!("the save is shown, and the disk may not hold it yet: {error}");
    }
    Ok(())
}

/// A copy that is neither a repository's nor one started here, with no
/// repository to fetch it again from.
fn damaged_with_no_repository() -> Error {
    Error::damaged(
        "the copy here is damaged, and is neither a repository's nor one started on this \
         device: with no repository, there is none to fetch again",
    )
}

fn no_commit() -> Error {
    Error::Other(
        "the repository has no commit, so there is nothing to fetch: it needs a first \
         commit"
            .to_string(),
    )
}

fn head(branch: &str) -> String {
    format!("refs/heads/{branch}")
}

/// Which copies a refresh may put a fresh one in the place of, besides another
/// repository's sound one: what each public call allows, so that neither is
/// allowed where the other was meant.
#[derive(Clone, Copy, PartialEq)]
enum May {
    Nothing,
    /// One started on the device (`refresh_if_replacing_started`).
    Started,
    /// One that is damaged (`refresh_replacing_damaged`,
    /// `refresh_if_replacing_damaged`).
    Damaged,
}

/// Where the server's branch was last known to be: the ref git would have.
fn server_ref(branch: &str) -> String {
    format!("refs/remotes/origin/{branch}")
}

/// The saves kept here, held together with the copy (`GitStore::saves`).
/// What `disconnect` is to do here (`to_disconnect`).
enum ToDisconnect {
    /// Nothing: the copy is one started here already.
    Done,
    /// Finish one stopped part-way, whose journal is written.
    Stopped,
    /// Disconnect it, with nothing lost: these are the saves it ends.
    Ready(Box<Saves>),
}

struct Saves {
    record: Record,
    branch: String,
    /// What is to be shown: what the next save is made on.
    tip: ObjectId,
    /// What the branch is at, which is the tip unless the disk would not let
    /// a journaled write move it there.
    shown: ObjectId,
    /// Where the server's branch was last known to be, if it is known.
    origin: Option<ObjectId>,
    /// The commits waiting to be sent, from the oldest, ending at the tip.
    chain: Vec<ObjectId>,
    /// What the first of them was made on (the tip, with none). They can be
    /// sent if it is the origin, and are `MovedOn` if not.
    base: ObjectId,
    /// Why the saves and the copy disagree, if they do: nothing is sent,
    /// kept or moved until the person decides, by `start_again`
    /// (pilot-logbook#414).
    disagreement: Option<String>,
    /// Why a journaled write could not be finished, if it could not.
    unfinished: Option<Error>,
}

impl Saves {
    /// Whether the branch is still where `start_again` was moving it off,
    /// whose saves are to be tried: what it shows is not to be read, or
    /// replayed on.
    fn shows_dropped(&self) -> bool {
        let journal = self.record.journal.as_ref();
        journal.is_some_and(|journal| journal.writer == Writer::StartAgain)
            && self.shown != self.tip
    }

    /// Where the server's branch was last fetched, unless the saves and the
    /// copy disagree, or a journaled write is not finished: a write is
    /// refused until then.
    fn settled(&self) -> Result<ObjectId> {
        if let Some(error) = &self.unfinished {
            return Err(error.clone());
        }
        match (&self.disagreement, self.origin) {
            (None, Some(origin)) => Ok(origin),
            (why, _) => Err(Error::Disagreement(format!(
                "{}: start again from the server's records, or keep nothing here until then",
                why.as_deref()
                    .unwrap_or("where the server's branch is is not known")
            ))),
        }
    }
}

/// A commit's id, as the file of saves waiting has it.
fn commit_id(hex: &str) -> Option<ObjectId> {
    ObjectId::from_hex(hex.as_bytes()).ok()
}

/// The same, refused if it is not one.
fn unread(hex: &str) -> Result<ObjectId> {
    commit_id(hex).ok_or_else(|| {
        Error::Other("the saves waiting here can't be read: a commit's id".to_string())
    })
}

fn journal(
    writer: Writer,
    branch: ObjectId,
    origin: ObjectId,
    undo: Option<Vec<Entry>>,
) -> Journal {
    Journal {
        writer,
        branch: branch.to_string(),
        origin: origin.to_string(),
        undo,
        carried: None,
    }
}

/// Move `refs/remotes/origin/<branch>`, then the branch, where they are not
/// at these already.
fn move_refs(repo: &Repository, branch: &str, origin: ObjectId, to: ObjectId) -> Result<()> {
    if repo.at_ref(&server_ref(branch))? != Some(origin) {
        repo.set_ref(&server_ref(branch), origin)?;
    }
    step("origin moved");
    if repo.at(branch)? != Some(to) {
        repo.set_branch(branch, to)?;
    }
    Ok(())
}

/// How many commits `connect` sends in one push, at most (git-data-store#42):
/// a part's objects are what it holds in memory at once.
const PART: usize = 100;

/// `PART`, or in a test the size it set (`testing::in_parts_of`), so that a
/// short history is sent in several parts.
#[cfg(test)]
fn part_size() -> usize {
    testing::part_size().unwrap_or(PART)
}

#[cfg(not(test))]
fn part_size() -> usize {
    PART
}

/// A point between two writes, where the tests stop a write as a kill would.
#[cfg(test)]
fn step(point: &str) {
    testing::stop_at(point);
}

#[cfg(not(test))]
fn step(_: &str) {}

fn waiting_save(save: &Entry) -> WaitingSave {
    WaitingSave {
        id: save.id.clone(),
        intent: save.intent.clone(),
        read_at: save.read_at.clone(),
        saved: save.saved.seconds,
        committed: save.commit.is_some(),
        in_question: save.in_question,
        depends_on: save.depends_on.clone(),
    }
}

/// Whether a commit is `from` or behind it.
fn reaches(repo: &Repository, from: ObjectId, commit: ObjectId) -> Result<bool> {
    Ok(!reached(repo, from, &BTreeSet::from([commit]), None)?.is_empty())
}

/// Of these commits, those that are `from` or behind it. What is behind
/// `stop` is not looked at, and nothing more once all are found.
fn reached(
    repo: &Repository,
    from: ObjectId,
    commits: &BTreeSet<ObjectId>,
    stop: Option<ObjectId>,
) -> Result<BTreeSet<ObjectId>> {
    let wanted: BTreeSet<_> = commits.iter().filter(|id| repo.has(**id)).collect();
    let mut found = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut next = vec![from];
    while found.len() < wanted.len() {
        let Some(at) = next.pop() else { break };
        if !seen.insert(at) {
            continue;
        }
        if wanted.contains(&at) {
            found.insert(at);
        }
        if Some(at) != stop {
            next.extend(repo.commit(at)?.1);
        }
    }
    Ok(found)
}
fn moved_on() -> Error {
    Error::MovedOn("the repository has changed elsewhere since it was fetched".to_string())
}

/// Ask something of the server at `url`, with this token, which is in no error
/// that comes of it.
fn reach<T>(url: &str, token: &str, ask: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
    Connection::new(url, token)
        .and_then(|mut connection| ask(&mut connection))
        .map_err(|error| error.without(token))
}

/// What git itself refused, of a request that is no push.
fn not_a_push(error: Error) -> Error {
    match error {
        Error::NotTaken(why) => Error::Other(why),
        error => error,
    }
}

/// Where the server's branch is now, or None if it has none by that name.
fn remote_branch(url: &str, token: &str, branch: &str) -> Result<Option<ObjectId>> {
    Ok(remote_refs(url, token)?.at(branch))
}

/// The server's refs, as it says them now.
fn remote_refs(url: &str, token: &str) -> Result<Refs> {
    let refs = reach(url, token, |connection| {
        Refs::ask(connection, Service::Fetch)
    });
    refs.map_err(not_a_push)
}

/// Fetch a branch's commits, or without one the server's own branch's, unless
/// they are here already, and change nothing that shows. Answers which branch
/// and where it is, or None if the server has none.
fn fetch(
    repo: &Repository,
    url: &str,
    token: &str,
    branch: Option<&str>,
    on_progress: Progress,
) -> Result<Option<(String, ObjectId)>> {
    let fetched = reach(url, token, |connection| {
        let refs = Refs::ask(connection, Service::Fetch)?;
        let branch = match branch {
            Some(branch) => Some(branch),
            None => refs.default_branch()?,
        };
        let Some(branch) = branch else {
            return Ok(None);
        };
        let Some(there) = refs.at(branch) else {
            return Ok(None);
        };
        repo.note_ends(&refs.ends)?;
        if !repo.has(there) {
            let here = repo
                .at(branch)?
                .map_or(Ok(Vec::new()), |at| behind(repo, at))?;
            protocol::fetch(connection, &refs, repo, there, &here, on_progress)?;
            repo.note_ends(&refs.ends)?;
        }
        Ok(Some((branch.to_string(), there)))
    });
    fetched.map_err(not_a_push)
}

/// A commit, and fewer and fewer of those behind it, for the server to find one
/// that it has: the first will do, unless its branch was put back or rewritten.
fn behind(repo: &Repository, commit: ObjectId) -> Result<Vec<ObjectId>> {
    const FARTHEST: usize = 1024;
    let mut found = Vec::new();
    let mut next = Some(commit);
    for distance in 0..=FARTHEST {
        let Some(commit) = next else { break };
        if distance == 0 || distance.is_power_of_two() {
            found.push(commit);
        }
        let (_, parents, _) = repo.commit(commit)?;
        next = parents.first().copied();
    }
    Ok(found)
}

/// A push that failed, and whether the server may have taken it all the same.
enum Failed {
    /// It is known not to have been: it failed before the pack's request was
    /// begun, or the server refused it (git-data-store#31).
    NotTaken(Error),
    /// The pack's request was begun, and the server did not say what became of it.
    InDoubt(Error),
}

impl Failed {
    fn error(self) -> Error {
        match self {
            Failed::NotTaken(error) | Failed::InDoubt(error) => error,
        }
    }
}

/// Push a commit as the branch, if the server's is still at `base`, or with
/// none, if the server has no branch by that name.
fn push(
    url: &str,
    token: &str,
    branch: &str,
    base: Option<ObjectId>,
    commit: ObjectId,
    made: &[pack::Made],
) -> std::result::Result<(), Failed> {
    let answer = reach(url, token, |connection| {
        protocol::push(connection, branch, base, commit, made)
    });
    let (refused, failed): (_, fn(Error) -> Failed) = match answer {
        Ok(Answer::Taken) => return Ok(()),
        Ok(Answer::MovedOn) => return Err(Failed::NotTaken(moved_on())),
        Ok(Answer::Refused(why)) => (Error::NotTaken(why).without(token), Failed::NotTaken),
        Ok(Answer::Unsaid(why)) => (Error::NotTaken(why).without(token), Failed::InDoubt),
        Ok(Answer::InDoubt(error)) => return Err(Failed::InDoubt(error.without(token))),
        // A token that may not write, or no longer may.
        Err(Error::TokenRefused(why)) => return Err(Failed::NotTaken(Error::NotTaken(why))),
        Err(error) => return Err(Failed::NotTaken(error)),
    };
    // The server refuses an update for many reasons, one of them that the branch
    // moved while the push was under way. Not known to have moved (it could not
    // be asked), it is taken as refused.
    match remote_branch(url, token, branch) {
        Ok(now) if now == Some(commit) => Ok(()),
        Ok(now) if now != base => Err(failed(moved_on())),
        _ => Err(failed(refused)),
    }
}

/// Have the copy read as a commit of the server's, once all its files are known
/// to be readable here. It is noted as where the server's is, then moving the
/// branch is the one step that shows (`update`).
fn show(repo: &Repository, branch: &str, commit: ObjectId) -> Result<()> {
    files::read(repo, commit, "**")?;
    repo.set_ref(&server_ref(branch), commit)?;
    repo.set_branch(branch, commit)
}

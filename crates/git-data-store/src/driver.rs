// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Replaying the saves waiting apart, and moving the branch once (ADR 0001,
//! section 3; git-data-store#12). Each save is replayed as a pure function of
//! what it asked (its intent), the files it was read at, and the files as they
//! are now, on a tip built on no ref; the branch is then moved to it in one
//! journaled write, and the saves on it sent in one push.
//!
//! A save is put on the tip the same way as it arrives, and as an answer to
//! one in question (git-data-store#13): replayed over the branch with its
//! `read_at`, kept as a commit here if it fits, and, if it is asked about,
//! not kept at all, the question answered then and there. Neither fetches.
//!
//! It took the place of 0.3.0's driver (`GitStore::replay`) in 0.5.0
//! (git-data-store#15). Its names are the crate's, at its top.

use crate::files::file_at;
use crate::save;
use crate::undoes::{record_at, settles, undoes};
use crate::unseen::{fields_over, Answered, NOT_KNOWN};
use crate::waiting::{self, Answer, AskedField, Entry, Writer};
use crate::{
    commit_id, journal, move_refs, reached, show_here, started_at, step, Changeset, Comparison,
    Error, FieldClash, Files, GitStore, Result, Saves,
};

use std::cell::RefCell;
use std::collections::BTreeSet;

use gix_hash::ObjectId;
use serde::Serialize;

use crate::repository::Repository;

/// How many rounds to give `GitStore::replay_apart`, unless there is a reason
/// for another number.
pub const REPLAY_ROUNDS: u32 = 3;

/// The application's part in a replay: its use cases, as functions of what
/// they are given, with no state of their own.
pub trait Replay {
    /// Run a save's use case, from its `intent`, over the files as they are
    /// `now`, given the files it was read at: `None` where that commit can't
    /// be read, so that what it was read at is not known (`Base::Unknown`).
    ///
    /// It is asked again for the same save in every replay, and answers alike
    /// for the same files. For one that waited when an answer was given, or
    /// another save made, and would change what that wrote, it may be asked more
    /// with `was` none, for a question that names the fields; and so for an
    /// answer that would replace what was changed since the save it answers
    /// was read (`GitStore::in_place_of`), with `now` the files as they are, and,
    /// where that does not settle it, as they were, and as that answer, or a
    /// part of it, would leave them. So name
    /// in it every field that the save would change: what it leaves out of a
    /// record that it is about, the person is not told of. The last it is asked
    /// then is of the save over the files as they are; an application that keeps
    /// what it answered goes by the last for that intent, and forgets an earlier
    /// refusal, or failure to read the files, as those may be older ones.
    ///
    /// Everything else asked of the store's directory waits until this answers,
    /// so it must ask nothing of a store itself.
    fn replay(&self, intent: &str, was: Option<&Files>, now: &Files) -> Replayed;
}

/// What became of a save's use case, run again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replayed {
    /// It fits: what to write, and the commit's message. A changeset that
    /// changes nothing is `Nothing`; one the store refuses puts the save in
    /// question, as `QuestionKind::Refused`.
    ///
    /// `compared` is that the use case compared what it writes three ways
    /// (the `Comparison` that `three_way` gave it). Without it, a changeset
    /// that writes or deletes a file changed since the save was read puts the
    /// save in question, as a `QuestionKind::Clash` naming that file: the
    /// safety net of ADR 0001, section 2. Where what the save was read at
    /// can't be read, every file it writes or deletes that is there from
    /// elsewhere (in the server's commit the saves here are built on) counts
    /// as changed, so a new record, or one an earlier save here wrote, is not
    /// put in question for it. With it, no file the changeset writes or
    /// deletes is looked at: a use case whose save writes several files
    /// compares each, or does not hand it back.
    Keep {
        changeset: Changeset,
        message: String,
        compared: Option<Comparison>,
    },
    /// What it asked is there already, or it changes nothing. It is dropped
    /// once the push is taken, as that may be so only because of saves before
    /// it not yet sent, and only while no save in question that it was read
    /// over is waiting, as that one, kept, may put there what it would change
    /// (a deletion of the record it makes): until then it is to be tried.
    /// Arriving, it is kept to be tried for the same reason (`Saved::Held`).
    Nothing,
    /// The person is to be asked: the save is in question.
    Ask(Question),
    /// It could not be told, with why, in the application's words: the
    /// records as they are now could not be read, or the intent is of a
    /// version this application does not read. Not a question, as no answer
    /// of the person's changes it, nor a sign that the save is wrong. The
    /// call stops with `Error::ReplayFailed`, naming the save, and nothing
    /// more changes: the try that failed writes nothing, so no save is kept,
    /// dropped, put in question or sent by it, those tried before it
    /// included, and an answer is not made. What an earlier round of
    /// `replay_apart` wrote stands. The next replay tries them all again
    /// (git-data-store#26).
    Failed(String),
}

/// What the person is asked about a save, in one outline wherever it is
/// raised (ADR 0001, section 4), and spelled so for a host: `kind` in lower
/// case, each field as `FieldClash` says, and `path`, `read_at` and
/// `depends_on` null where there are none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub kind: QuestionKind,
    /// Why, in the application's words.
    pub why: String,
    /// The path of the record it is about, if it is about one: the
    /// application's. A save in question is said to depend on an earlier one
    /// only by it.
    pub path: Option<String>,
    /// The fields where the save and what is there now differ, each with its
    /// three values, as `three_way` gave them. None for a question that is not
    /// of fields. Where an answer raised it, and the application names none
    /// (`GitStore::in_place_of`), or not all, those keys are the stored files',
    /// of which there may be several: `why` then names each.
    pub fields: Vec<FieldClash>,
    /// The commit this was worked out at. The store's: set by the driver,
    /// whatever the application gives.
    pub read_at: Option<String>,
    /// The earlier save in question whose first commit wrote the record at
    /// `path`, by its id, if there is one: the nearest before it. None where
    /// that commit is not here, as after a `replace`. The store's: set by the
    /// driver, whatever the application gives.
    pub depends_on: Option<String>,
}

/// What kind of question it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionKind {
    /// Fields that the save and someone else changed differently; or that the
    /// save would change, and an answer or another save made while it waited
    /// wrote; or that an answer would replace, and no question showed
    /// (`GitStore::in_place_of`).
    Clash,
    /// Cautions for the person to confirm.
    Cautions,
    /// The rules refuse it, or the store its changeset. Not a failure of the
    /// disk or the copy, which stops what was asked, and leaves the save as
    /// it was.
    Refused,
    /// The record it changes is gone.
    Gone,
}

/// What a replay came to.
#[derive(Debug, Default)]
pub struct ReplayedApart {
    /// Each save in question, in the order they are replayed, with what
    /// the application asks about it. Nothing keeps why: a later replay asks
    /// the application again.
    pub in_question: Vec<InQuestion>,
    /// Why the saves on the branch were not sent, if they were not: they wait,
    /// shown, and any that changed nothing wait to be tried again. `MovedOn`
    /// where the rounds ran out.
    pub not_sent: Option<Error>,
}

/// A save in question, and what the person is to be asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InQuestion {
    /// The store's name for it (`WaitingSave::id`).
    pub save: String,
    pub question: Question,
}

/// What became of a save put on the tip: as it arrived (`GitStore::put`), or
/// in place of one in question (`GitStore::in_place_of`). Spelled so for a
/// host: `{"kept": {"save": …, "commit": …}}`, `"nothing"`, or
/// `{"asked": <the question>}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Saved {
    /// A commit here, shown, and waiting to be sent: the store's name for the
    /// save (`WaitingSave::id`), its own and not its commit's, and its commit.
    /// With no repository in the settings nothing waits, so the name names
    /// no save kept anywhere: only the commit is there.
    Kept { save: String, commit: String },
    /// What it asked is there already, or it changes nothing, but it was read
    /// over a save in question (through any commit that has carried that
    /// one), which, kept, may put there what it would change, as a deletion
    /// of the record that one makes: so it is kept to be tried (no commit,
    /// not in question, and not shown), by the store's name for it, and tried
    /// again at the next replay or answer in another's place
    /// (git-data-store#29). With that save kept it is made, or asked about
    /// (`GitStore::in_place_of`); with it dropped, it goes at the next
    /// replay, as a drop removes no other save (`Dropped`).
    Held { save: String },
    /// What it asked is there already, or it changes nothing, and no save in
    /// question it was read over waits: nothing is kept.
    Nothing,
    /// The person is to be asked, then and there: nothing is kept, and a save
    /// it was to take the place of stays in question. **Show them each of its
    /// fields** before that save can be answered again: what it names is noted
    /// as shown, and the same answer is then taken (`GitStore::in_place_of`).
    Asked(Question),
}

/// What putting a save on the tip came to.
#[derive(Debug)]
pub struct Put {
    pub saved: Saved,
    /// After an answer in another's place, each save still in question,
    /// every one tried again, in order. None for a save as it arrives, which tries no other, nor for
    /// an answer asked about.
    pub in_question: Vec<InQuestion>,
    /// Why the saves kept were not sent, if any were kept and were not: no
    /// token, the server out of reach, or `MovedOn`. They wait, shown.
    pub not_sent: Option<Error>,
}

/// What a drop came to (`GitStore::drop_save`): the ids of the saves still
/// in question, in order, and no question, as a drop asks the application
/// nothing; and the ids of the saves still to be tried (no commit, and not
/// in question), in order, which the application replays (`replay_apart`) as
/// soon as it can, as after a `start_again`. Among them may be a save that
/// came to nothing and was held behind the one dropped, as it was read over
/// it (git-data-store#27, narrowed by #29), or held as it arrived
/// (`Saved::Held`): left untried, it is tried by the next replay over
/// whatever is there then, and could undo what the person saved meanwhile at
/// the same path (known, git-data-store#26). The drop does not remove it
/// itself: that was tried for #29 (in #34), and taken out after three reviews
/// each found a save it could lose (#29's answers of 19 December 2026, the
/// second review of part 2). Spelled so for a host: `{"in_question": [<id>,
/// …], "to_be_tried": [<id>, …]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dropped {
    pub in_question: Vec<String>,
    pub to_be_tried: Vec<String>,
}

/// What became of a save tried on a tip.
enum Tried {
    Kept(ObjectId),
    Nothing,
    /// With what the question shows the person, to be noted on the save.
    Asked(Question, Vec<AskedField>),
}

impl GitStore {
    /// Put a new save on the tip, as it arrives: `app` replays `intent` over
    /// the files as they are, given the files at `read_at`, the full id of
    /// the commit the person was shown (`commit`); with none, the commit the
    /// branch is at now. If it fits, it is a commit here, kept with its
    /// intent and `read_at`, sent with every save waiting before it, as far as it can be: nothing is
    /// fetched. If it is asked about, nothing is kept, and the question is
    /// for the person then and there. If it comes to nothing, nothing is
    /// kept, unless it was read over a save in question: it is then kept to
    /// be tried (`Saved::Held`). No other save is tried. Kept, it is the
    /// person's later word: a save in question, or to be tried, that would
    /// change a field it wrote is asked about, at every later replay, as for
    /// an answer (`in_place_of`, git-data-store#89).
    ///
    /// An error is a save not made, and leaves the copy as it was: a failure
    /// of the disk or the copy is one, and not a question, and so is a replay
    /// that failed (`Error::ReplayFailed`). Refused while the
    /// saves and the copy disagree. Where the settings name no repository, a
    /// save that fits is a commit and no more: nothing is kept beside it.
    pub fn put(
        &self,
        token: Option<&str>,
        intent: &str,
        read_at: Option<&str>,
        app: &impl Replay,
    ) -> Result<Put> {
        let read_at = read_at.map(read_at_id).transpose()?;
        let _held = self.place.enter();
        self.is_ours()?;
        if self.settings.repo_url.is_none() {
            return self.noting_damage(self.save_here(intent, read_at, app));
        }
        let new = (intent.to_string(), read_at);
        self.answering(token, None, new, app)
    }

    /// Answer a save in question by saving again in its place: the same as
    /// `put`, but `intent` is given the intent of the save it replaces, so
    /// that the application can keep the ids that one made, and answers the
    /// new one's. If the new
    /// save fits, or there is nothing to do, the one in question is dropped,
    /// and every save in question, or to be tried, is tried again, on the
    /// tip, in order: those that fit are kept after it. But the answer is the
    /// person's last word (git-data-store#69): a save that waited when it was
    /// given, and would change a field it wrote, is put in question, as a
    /// `QuestionKind::Clash`, now and at every later replay. Not so for a
    /// deletion of a record the save answered had made, nor for a correction
    /// of one, made over that save, in a field the answer left as that save
    /// had it, unless the record was there already when the answer was given
    /// (git-data-store#77). One on the branch
    /// then, which the answer was given over, is so only where it would come
    /// after the answer.
    ///
    /// If it is asked about, nothing is kept or tried, and the save in
    /// question stays in question. The application's comparison may ask; and
    /// the store does itself, as a `QuestionKind::Clash`, where the answer would
    /// replace anything that was changed since the save in question was read,
    /// and that no question named with the value it has now, whether the
    /// answer's is older or new (git-data-store#80). In the ordinary clash the
    /// question named it, and the answer is taken at once. Where the save's own
    /// `read_at` is not here, the store can't tell, and asks, saying so in `why`.
    ///
    /// **An application must show every field of the question that an answer
    /// raised** (`Saved::Asked`), with its value now, before the answer can be
    /// given again. The question of the save itself need not name them, and the
    /// store asks once, though the application's comparison may ask before it: given again, the same answer is taken as confirmed,
    /// unless one of them was changed once more.
    ///
    /// `read_at` is the commit whose record the answer was made over. By what
    /// is in hand:
    ///
    /// - **The replaced save's values, to send again as they are** (cautions
    ///   confirmed): its own `read_at` (`WaitingSave::read_at`), which never
    ///   moves. A field also changed since is asked about each time, so this is
    ///   no way to settle a clash.
    /// - **A clash to settle, or a form to change:** the commit whose record the
    ///   person was shown as they chose or typed, and no later one: the
    ///   question's `read_at`, or a later one only if the form was filled from
    ///   the record there (`files_at`). The answer is that record with what the
    ///   older save changed put over it (where what it asked differs from the
    ///   record at its own `read_at`), and then what the person typed. A field
    ///   it changed that was also changed since, or that the question names, is
    ///   as they choose. No other value of the older save goes in, or is
    ///   offered as theirs: it would replace a newer one, which the person is
    ///   then asked about, once. Where its own
    ///   `read_at` can't be read, what it changed isn't known: every field that
    ///   differs is shown and chosen.
    /// - **No record at that commit** (deleted elsewhere, or a new one whose
    ///   form is changed): the whole record as the person was shown and
    ///   confirmed, or typed, it. For a key the save did not make itself, the
    ///   application decides what its absence means, and asks where a record is
    ///   there by now.
    /// - **No `read_at`** (a save kept by a store before 0.5.0), or its commit
    ///   not here (after a `replace`): its values are not sent again as they
    ///   are, and the answer is made as for a clash, or the save is dropped. A
    ///   new record is sent again, though, read at the question's `read_at`,
    ///   where it is not there at that commit (`Base::Absent`, for a key the
    ///   save itself made). Never give none, which reads at the branch's
    ///   commit.
    /// - **A deletion to confirm** has no values: the commit of the record that
    ///   the person was shown as they confirmed it, and no later one. Read at
    ///   the save's own, it would be asked about each time where the record has
    ///   changed since.
    ///
    /// Older values sent as they are over a record are not read at the
    /// question's `read_at`: every replay sets it anew to the commit it was
    /// worked out at, which may hold a later correction of the person's own.
    ///
    /// Nothing is fetched: the saves kept are sent as far as they can be.
    /// `intent` is called while the copy is held, so it asks nothing of the
    /// store, as `Replay::replay` does not.
    ///
    /// Where the replay of the new save, or of any save tried again after it,
    /// fails (`Error::ReplayFailed`, naming that save, or none for the new
    /// one), the answer is not made: nothing is written or sent, and the save
    /// in question stays as it was.
    pub fn in_place_of(
        &self,
        token: Option<&str>,
        save: &str,
        read_at: Option<&str>,
        intent: impl FnOnce(&str) -> String,
        app: &impl Replay,
    ) -> Result<Put> {
        let read_at = read_at.map(read_at_id).transpose()?;
        let _held = self.place.enter();
        self.is_ours()?;
        let replaced = self.in_question(save)?;
        let new = (intent(&replaced), read_at);
        self.answering(token, Some(save), new, app)
    }

    /// Drop a save in question, or one to be tried (no commit, and not in
    /// question), by its id: it is removed from the saves waiting, and the
    /// file is written alone. No save is tried, so a drop can't fail on one
    /// the application can't replay (git-data-store#26): it is the way out
    /// when a save can't be replayed, the person's choice, offered when a
    /// send fails on that save (by the id `Error::ReplayFailed` names). A save
    /// on the branch (one with a commit) is refused: it is first made to be
    /// tried by `start_again`, which keeps every save. Nothing is fetched or
    /// sent.
    ///
    /// Answers the ids of the saves still in question, and no question, as
    /// none is asked, and the ids of the saves still to be tried, which the
    /// application replays (`replay_apart`) as soon as it can, as after a
    /// `start_again`: a save held to be tried behind the one dropped
    /// (git-data-store#27, #29) is among them, and left untried it could undo
    /// what the person saves meanwhile at the same path (see `Dropped`: known,
    /// git-data-store#26, as removing it was tried for #29 and taken out). The
    /// rest are tried at the next replay or answer in another's place: until
    /// then a save that depended on the one dropped is as it was, its
    /// `depends_on` naming a save no longer waiting (read as none).
    pub fn drop_save(&self, save: &str) -> Result<Dropped> {
        let _held = self.place.enter();
        self.is_ours()?;
        self.noting_damage(self.dropping(save))
    }

    /// The intent of a save in question, refused if there is none of that
    /// name.
    fn in_question(&self, save: &str) -> Result<String> {
        match self.without_commit(save)? {
            Some(entry) if entry.in_question => Ok(entry.intent),
            _ => Err(Error::Other(format!("no save {save} is in question"))),
        }
    }

    /// The save of that name with no commit, in question or to be tried, if
    /// there is one.
    fn without_commit(&self, save: &str) -> Result<Option<Entry>> {
        if self.settings.repo_url.is_none() {
            return Ok(None);
        }
        let repo = Repository::open(&self.place.copy)?;
        let mut found = self
            .noting_damage(self.saves(&repo))?
            .record
            .saves
            .into_iter();
        Ok(found.find(|entry| entry.id == save && entry.commit.is_none()))
    }

    /// Drop a save with no commit, writing the file alone, and trying no
    /// save. Refused if there is none of that name.
    fn dropping(&self, save: &str) -> Result<Dropped> {
        let none = || Error::Other(format!("no save {save} is in question or to be tried"));
        if self.settings.repo_url.is_none() {
            return Err(none());
        }
        let repo = Repository::open(&self.place.copy)?;
        let mut saves = self.saves(&repo)?;
        saves.settled()?;
        let record = &mut saves.record;
        if record
            .saves
            .iter()
            .any(|entry| entry.id == save && entry.commit.is_some())
        {
            return Err(Error::Other(format!(
                "save {save} is on the branch: start again to make it to be tried"
            )));
        }
        let dropped = |entry: &Entry| entry.id == save && entry.commit.is_none();
        if !record.saves.iter().any(dropped) {
            return Err(none());
        }
        // An answer dropped is no longer one to stand (git-data-store#69).
        let gone = record.saves.iter().filter(|entry| dropped(entry));
        let gone: Vec<_> = gone.flat_map(Entry::carried).collect();
        record.saves.retain(|entry| !dropped(entry));
        for entry in &mut record.saves {
            entry.forget(&gone);
        }
        if record.saves.is_empty() {
            record.backed_up = record.backed_up.max(record.fetched);
        }
        record.write(&self.place.waiting)?;
        let ids = |in_question: bool| {
            let waiting = record.saves.iter().filter(|entry| entry.commit.is_none());
            let these = waiting.filter(|entry| entry.in_question == in_question);
            these.map(|entry| entry.id.clone()).collect()
        };
        Ok(Dropped {
            in_question: ids(true),
            to_be_tried: ids(false),
        })
    }

    /// A save to a copy started on the device: a commit, and the branch moved
    /// to it, if it fits.
    fn save_here(&self, intent: &str, read_at: Option<ObjectId>, app: &impl Replay) -> Result<Put> {
        let repo = Repository::open(&self.place.copy)?;
        let (branch, tip) = started_at(&repo)?;
        let now = gix_date::Time::now_local_or_utc();
        let read_at = read_at.unwrap_or(tip);
        let tried = self.try_on(
            &repo,
            None,
            None,
            &[],
            intent,
            Some(read_at),
            tip,
            tip,
            now,
            app,
        );
        let saved = match tried? {
            Tried::Kept(commit) => {
                show_here(&repo, &branch, commit)?;
                Saved::Kept {
                    save: waiting::new_id(&[]),
                    commit: commit.to_string(),
                }
            }
            Tried::Nothing => Saved::Nothing,
            Tried::Asked(mut question, _) => {
                (question.read_at, question.depends_on) = (Some(tip.to_string()), None);
                Saved::Asked(question)
            }
        };
        drop(repo);
        self.pack_loose();
        Ok(Put {
            saved,
            in_question: Vec::new(),
            not_sent: None,
        })
    }

    /// Put a new save on the tip, in place of the one `answering` if any,
    /// with what it says; then, for an answer, try every save in question or
    /// to be tried again; then, with any kept, send. Those tried again that
    /// changed nothing are dropped once nothing waits to be sent: not before,
    /// as they may be there only because of saves ahead of them not yet sent;
    /// nor while a save in question they were read over waits
    /// (`drop_nothing`). A new save held as it arrived is not among them.
    fn answering(
        &self,
        token: Option<&str>,
        answering: Option<&str>,
        new: (String, Option<ObjectId>),
        app: &impl Replay,
    ) -> Result<Put> {
        let put = (|| {
            let repo = Repository::open(&self.place.copy)?;
            let mut saves = self.saves(&repo)?;
            let (put, kept, nothing) = self.put_on_tip(&repo, &mut saves, answering, new, app)?;
            let not_sent = match (kept, token) {
                (false, _) => None,
                (true, None) => Some(Error::Other(
                    "there was no token to send it with".to_string(),
                )),
                (true, Some(token)) => {
                    let sent = self.send_waiting(&repo, token, &mut saves);
                    self.noting_damage(sent).err()
                }
            };
            // The answer is made: a failure here is logged, not answered, so
            // that its questions are still shown. The next replay sent drops
            // them.
            if not_sent.is_none() && saves.chain.is_empty() && !nothing.is_empty() {
                drop(repo);
                let held_at = kept.then(waiting::now);
                if let Err(error) = self.drop_nothing(&nothing, held_at) {
                    log::warn!(
                        "could not drop the saves that changed nothing; the next will: {error}"
                    );
                }
            }
            Ok(Put { not_sent, ..put })
        })();
        let put = self.noting_damage(put)?;
        self.pack_loose();
        Ok(put)
    }

    /// The write of `answering`: answers what it came to, whether any save was
    /// kept, and the names of those tried again that changed nothing.
    fn put_on_tip(
        &self,
        repo: &Repository,
        saves: &mut Saves,
        answering: Option<&str>,
        new: (String, Option<ObjectId>),
        app: &impl Replay,
    ) -> Result<(Put, bool, Vec<String>)> {
        let origin = saves.settled()?;
        let before = saves.record.saves.clone();
        let now = gix_date::Time::now_local_or_utc();
        let mut tip = saves.tip;
        let mut saved = Saved::Nothing;
        let mut kept = None;
        let mut tried = Vec::new();
        let mut made = Vec::new();
        let mut arrived = None;
        let (intent, read_at) = new;
        let read_at = read_at.unwrap_or(tip);
        // Kept in place of a save in question, it notes the commits that
        // carried that one apart from its own, and whether they were all
        // noted.
        let replaced = before
            .iter()
            .find(|save| Some(save.id.as_str()) == answering);
        let answered = replaced.map_or_else(Vec::new, Entry::carried);
        let not_all_noted = replaced.is_some_and(|save| save.not_all_noted);
        let mut entry = Entry {
            id: waiting::new_id(&before),
            saved: now.into(),
            commit: None,
            commits: Vec::new(),
            answered: answered.clone(),
            read_at: Some(read_at.to_string()),
            intent,
            in_question: false,
            depends_on: None,
            not_all_noted,
            answers: Vec::new(),
            asked: Vec::new(),
            asked_of_answers: Vec::new(),
            not_known_at: None,
        };
        let came = self.try_on(
            repo,
            None,
            replaced,
            &[],
            &entry.intent,
            Some(read_at),
            origin,
            tip,
            now,
            app,
        )?;
        match came {
            Tried::Kept(commit) => {
                tip = commit;
                saved = Saved::Kept {
                    save: entry.id.clone(),
                    commit: commit.to_string(),
                };
                entry.commit = Some(commit.to_string());
                entry.commits.push(commit.to_string());
                made.push(commit);
                kept = Some(entry);
            }
            Tried::Nothing => {
                // Read over a save in question, other than the one it
                // answers, it is kept to be tried: not among those that
                // changed nothing, so that this call does not drop it, as a
                // save tried again after it may yet be kept under it.
                let others = before
                    .iter()
                    .filter(|save| Some(save.id.as_str()) != answering);
                let questions: Vec<_> = others.filter(|save| save.in_question).cloned().collect();
                if held(repo, &entry, &questions)? {
                    saved = Saved::Held {
                        save: entry.id.clone(),
                    };
                    arrived = Some(entry);
                }
            }
            Tried::Asked(question, shown) => {
                // Asked on arrival, it comes after every save in question.
                let earlier = before.iter().filter(|save| save.in_question);
                let earlier = earlier.filter(|save| Some(save.id.as_str()) != answering);
                let earlier: Vec<_> = earlier.map(Earlier::of).collect();
                let question = asked(repo, question, tip, &earlier)?;
                // Noted on the save answered, so that the same answer is taken
                // the next time (git-data-store#80): last, as nobody is asked
                // where this fails, and taken out again then, as the file may
                // have it all the same.
                let mut waiting = saves.record.saves.iter_mut();
                let replaced = waiting.find(|save| Some(save.id.as_str()) == answering);
                if let (Some(save), false) = (replaced, shown.is_empty()) {
                    save.note_asked_of_answer(shown);
                    if NOT_KNOWN.iter().any(|it| question.why.starts_with(it)) {
                        save.not_known_at = question.read_at.clone();
                    }
                    if let Err(error) = saves.record.write(&self.place.waiting) {
                        saves.record.saves = before;
                        saves.record.write(&self.place.waiting).ok();
                        return Err(error);
                    }
                }
                let put = Put {
                    saved: Saved::Asked(question),
                    in_question: Vec::new(),
                    not_sent: None,
                };
                return Ok((put, false, Vec::new()));
            }
        }
        let mut in_question = Vec::new();
        let mut nothing = Vec::new();
        let record = &mut saves.record;
        let commit = kept.as_ref().and_then(|new| new.commit.as_ref());
        if let (None, Some(commit)) = (answering, commit) {
            note_arrival(&mut record.saves, commit);
        }
        if let Some(id) = answering {
            record.saves.retain(|save| save.id != id);
            // After an answer in its place, every save in question is tried
            // again, and those to be tried with them, on the tip, after
            // those on the branch and the answer. A drop tries none
            // (`drop_save`). They stay in the order they were tried, the tip's,
            // whatever they came to, so that the next replay tries each over
            // what it was tried over here (git-data-store#29).
            let mut earlier = Vec::new();
            self.note_answer(repo, &mut record.saves, &answered, kept.as_ref(), tip)?;
            let (stay, again): (Vec<_>, Vec<_>) = std::mem::take(&mut record.saves)
                .into_iter()
                .partition(|save| save.commit.is_some());
            let order: Vec<_> = again.iter().map(|save| save.id.clone()).collect();
            for (n, mut save) in again.into_iter().enumerate() {
                let read_at = save.read_at.as_deref().and_then(commit_id);
                let authored = save.saved.into();
                let answers = save.standing(&order[n + 1..]);
                let (id, intent) = (Some(save.id.as_str()), save.intent.as_str());
                let came = self.try_on(
                    repo, id, None, &answers, intent, read_at, origin, tip, authored, app,
                );
                match came? {
                    Tried::Kept(commit) => {
                        tip = commit;
                        save.commit = Some(commit.to_string());
                        save.commits.push(commit.to_string());
                        save.not_in_question();
                        made.push(commit);
                        tried.push(save);
                    }
                    Tried::Nothing => {
                        save.not_in_question();
                        nothing.push(save.id.clone());
                        tried.push(save);
                    }
                    Tried::Asked(question, shown) => {
                        let question = asked(repo, question, tip, &earlier)?;
                        save.asked = shown;
                        save.in_question = true;
                        save.depends_on = question.depends_on.clone();
                        earlier.push(Earlier::of(&save));
                        in_question.push(InQuestion {
                            save: save.id.clone(),
                            question,
                        });
                        tried.push(save);
                    }
                }
            }
            record.saves = stay;
            note_later(&mut tried);
        }
        record.saves.extend(kept);
        record.saves.extend(tried);
        record.saves.extend(arrived);
        let put = Put {
            saved,
            in_question,
            not_sent: None,
        };
        if tip != saves.tip {
            step("put: built");
            self.show_kept(repo, saves, origin, before, tip)?;
            saves.chain.extend(made);
            return Ok((put, true, nothing));
        }
        if record.saves != before {
            // The file alone: a save dropped, or one marked otherwise.
            if record.saves.is_empty() {
                record.backed_up = record.backed_up.max(record.fetched);
            }
            record.write(&self.place.waiting)?;
        }
        Ok((put, false, nothing))
    }

    /// Note an answer on the saves waiting (git-data-store#69), given in place
    /// of a save that the commits `answered` carried, and `kept` as a commit
    /// or not, with the branch then at `tip`. One already noted that it takes
    /// the place of goes.
    ///
    /// A save on the branch was shown to the person, and the answer given over
    /// it: it comes before the saves after it that put there what the answer
    /// settled (`Answer::after`). Where there is none, what is there is what
    /// it put there itself, or none of its own, and nothing is noted on it.
    fn note_answer(
        &self,
        repo: &Repository,
        saves: &mut [Entry],
        answered: &[String],
        kept: Option<&Entry>,
        tip: ObjectId,
    ) -> Result<()> {
        let mut wrote = answered.to_vec();
        wrote.extend(kept.and_then(|answer| answer.commit.clone()));
        let mut after: Vec<_> = kept.iter().map(|answer| answer.id.clone()).collect();
        for save in saves.iter_mut().rev() {
            save.forget(answered);
            let commit = save.commit.clone();
            if commit.is_none() || !after.is_empty() {
                save.answers.push(Answer {
                    wrote: wrote.clone(),
                    at: tip.to_string(),
                    after: commit.iter().flat_map(|_| after.clone()).collect(),
                });
            }
            if let Some(commit) = commit {
                if settles(repo, &commit, &wrote)? {
                    after.push(save.id.clone());
                }
            }
        }
        Ok(())
    }

    /// Have `app` replay a save on `tip`, built on the server's commit
    /// `there`, given what it was read at, and make its commit there, on no
    /// ref, if it fits; authored `authored`. A failure of the disk or the
    /// copy is an error, and not a question; so is a replay the application
    /// could not make (`Error::ReplayFailed`, naming `save`, if it is one
    /// waiting). One that would change what the `answers` wrote is asked
    /// about (`undoes`), and so is an answer in place of the save `replaced`
    /// that would replace what was changed since that was read, and was not
    /// shown (`unseen`). A failure is met before the call
    /// writes anything, so the try it stops writes nothing.
    #[allow(clippy::too_many_arguments)]
    fn try_on(
        &self,
        repo: &Repository,
        save: Option<&str>,
        replaced: Option<&Entry>,
        answers: &[&Answer],
        intent: &str,
        read_at: Option<ObjectId>,
        there: ObjectId,
        tip: ObjectId,
        authored: gix_date::Time,
        app: &impl Replay,
    ) -> Result<Tried> {
        let files = self.files();
        let read_at = match read_at {
            Some(id) if repo.has_commit(id)? => Some(id),
            _ => None,
        };
        let was = read_at.map(|id| files.at(id));
        let now = files.at(tip);
        // What would be asked with no base (`unseen`), where a question showed
        // something: before what comes of the answer, which is to be the last,
        // so that an ordinary clash is asked about but once more.
        let was_asked = replaced.is_some_and(|save| save.was_asked());
        let over_now = was_asked.then(|| ((tip, Vec::new()), app.replay(intent, None, &now)));
        let shown_by = |question: &Question| {
            let path = question.path.as_ref();
            let record = path.map(|path| record_at(repo, path, &[Some(tip), read_at]));
            Ok::<_, Error>(AskedField::of(question, record.transpose()?))
        };
        let (changeset, message, compared) = match app.replay(intent, was.as_ref(), &now) {
            Replayed::Keep {
                changeset,
                message,
                compared,
            } if !changeset.is_empty() => (changeset, message, compared),
            Replayed::Keep { .. } | Replayed::Nothing => return Ok(Tried::Nothing),
            Replayed::Ask(question) => {
                let shown = shown_by(&question)?;
                return Ok(Tried::Asked(question, shown));
            }
            Replayed::Failed(why) => {
                let save = save.map(str::to_string);
                return Err(Error::ReplayFailed { save, why });
            }
        };
        if compared.is_none() {
            if let Some(path) = changed_since(repo, &changeset, read_at, there, tip)? {
                let why = format!(
                    "{path} was changed since the save was read, and the save did not \
                     compare it"
                );
                let question = own_question(QuestionKind::Clash, why, Some(path));
                return Ok(Tried::Asked(question, Vec::new()));
            }
        }
        if let Some(save) = replaced {
            let answered = Answered {
                app,
                save,
                intent,
                read_at,
                was: was.as_ref(),
                now: &now,
                tip,
                changeset: &changeset,
                replayed: RefCell::new(over_now.into_iter().collect()),
            };
            if let Some((question, shown)) = answered.unseen(repo)? {
                return Ok(Tried::Asked(question, shown));
            }
        }
        let undone = undoes(repo, answers, &changeset, read_at, tip)?;
        if let Some(path) = undone.first().cloned() {
            let of_it = |question: &Question| {
                let path = question.path.as_ref();
                question.kind == QuestionKind::Clash
                    && path.is_some_and(|path| undone.contains(path))
            };
            // Asked of the application with no base, as it is `was` that lets
            // it fit: every field where it differs, in the application's terms.
            // One about another record's file doesn't say what is asked here.
            // Of those, a page need show only what the save changed as it was
            // read, as the rest would stay as they are.
            let read = was.as_ref().map(|was| fields_over(app, intent, was));
            app.replay(intent, was.as_ref(), &now);
            return Ok(match app.replay(intent, None, &now) {
                Replayed::Ask(question) if of_it(&question) => {
                    let mut shown = shown_by(&question)?;
                    if let Some(read) = read {
                        let read = read.unwrap_or_default();
                        shown.retain(|one| read.iter().any(|had| one.is_within(&had.field)));
                    }
                    Tried::Asked(question, shown)
                }
                _ => {
                    let why = format!("it would replace a newer value in {path}");
                    let question = own_question(QuestionKind::Clash, why, Some(path));
                    Tried::Asked(question, Vec::new())
                }
            });
        }
        let times = (authored, gix_date::Time::now_local_or_utc());
        let made =
            save::commit_or_refused(repo, Some(tip), &changeset, &message, &self.settings, times)?;
        Ok(match made {
            Ok((id, _)) => Tried::Kept(id),
            Err(why) => {
                let question = own_question(QuestionKind::Refused, why, None);
                Tried::Asked(question, Vec::new())
            }
        })
    }

    /// Replay the saves waiting here over the server's newest files, apart,
    /// and send them: refresh; from the server's commit, have `app` replay
    /// each save in order, keeping those that fit as commits on no ref, and
    /// putting in question those it asks about, while the next is still
    /// tried; then move the branch once, and push. If the server's branch
    /// moved on meanwhile, do it all again, for up to `rounds` rounds (at
    /// least one).
    ///
    /// A save whose commit is on what is being built already (nothing changed
    /// under it) stands as it is, and `app` is not asked about it: so with the
    /// server's branch where it was, and none in question or to be tried, it
    /// is a push of the commits waiting.
    ///
    /// A push in doubt (`Waiting::in_doubt`) is settled first, by sending
    /// again: if that is `MovedOn`, the replay goes on. An error is a replay
    /// that stopped: the server could not be asked, the disk failed, or the
    /// saves and the copy disagree (`Waiting::disagreement`), which is the
    /// person's to decide, or the application could not replay a save
    /// (`Error::ReplayFailed`, naming the save). What is shown is then what
    /// was shown before it, or what it built, whole: the next replay goes on
    /// from either. A round whose replay failed builds nothing: no save is
    /// kept, dropped, put in question or sent by it, those before it
    /// included. What its refresh fetched is noted, as any refresh notes it,
    /// and what an earlier round of the call wrote stands: the error is
    /// answered alone, and `waiting` says what those left, each save in
    /// question among them.
    pub fn replay_apart(
        &self,
        token: &str,
        rounds: u32,
        app: &impl Replay,
    ) -> Result<ReplayedApart> {
        self.url()?;
        if self.waiting()?.in_doubt {
            match self.send(token) {
                Ok(()) | Err(Error::MovedOn(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let mut round = 1;
        loop {
            let replayed = self.replay_apart_once(token, app)?;
            if !matches!(replayed.not_sent, Some(Error::MovedOn(_))) || round >= rounds {
                return Ok(replayed);
            }
            round += 1;
        }
    }

    fn replay_apart_once(&self, token: &str, app: &impl Replay) -> Result<ReplayedApart> {
        self.refresh(token, &mut |_| {})?;
        let waiting = self.waiting()?;
        if let Some(why) = waiting.disagreement {
            return Err(Error::Disagreement(format!(
                "{why}: start again from the server's records first"
            )));
        }
        // A repository with no commit has nothing to build on.
        if waiting.saves.is_empty() {
            return Ok(ReplayedApart::default());
        }
        let (in_question, nothing) = {
            let _held = self.place.enter();
            self.is_ours()?;
            let repo = Repository::open(&self.place.copy)?;
            let mut saves = self.saves(&repo)?;
            let there = saves.settled()?;
            // A push that may still land, as the server's branch is where it
            // would move it from: built again, its saves could be sent twice.
            // Unless none of its commits is here (the chain is empty, as after
            // a `replace`): `send` could never settle it, and what is built is
            // pushed from the same commit, so the server takes one of the two
            // at most; if the old one lands, the next round finds each save
            // there already. It stays noted until a push is noted over it.
            if saves.record.unconfirmed.is_some() && !saves.chain.is_empty() {
                return Err(Error::InDoubt(
                    "saves sent from here may still reach the server: send them again first"
                        .to_string(),
                ));
            }
            let built = self.noting_damage(self.build(&repo, &mut saves, there, app))?;
            drop(repo);
            self.pack_loose();
            built
        };
        let not_sent = self.send(token).err();
        // Not before: they may be there only because of saves sent with it.
        // Nor those with a save in question before them (`drop_nothing`).
        // The push was taken: a failure here is logged, not answered, so that
        // the questions of the round are still shown. The saves that changed
        // nothing wait, to be tried, and are dropped by the next replay sent.
        if not_sent.is_none() && !nothing.is_empty() {
            step("replay apart: sent");
            let dropped = {
                let _held = self.place.enter();
                self.drop_nothing(&nothing, None)
            };
            if let Err(error) = dropped {
                log::warn!("could not drop the saves that changed nothing; the next will: {error}");
            }
        }
        Ok(ReplayedApart {
            in_question,
            not_sent,
        })
    }

    /// Drop the saves named in `nothing` that are still to be tried (no
    /// commit, and not in question), once nothing waits to be sent ahead of
    /// them, with the copy held: but not one held by a save in question it
    /// was read over (`held`), which may yet put there what it would change
    /// (git-data-store#27, narrowed by #29). That one stays to be tried, and
    /// is tried again at the next answer or replay. The cost, known: tried
    /// later, a held deletion deletes a record deleted and made again with
    /// the same content meanwhile, with no one asked. With none left waiting,
    /// the server held everything at `held_at`, or else when it was last
    /// fetched.
    fn drop_nothing(&self, nothing: &[String], held_at: Option<i64>) -> Result<()> {
        let repo = Repository::open(&self.place.copy)?;
        let mut saves = self.saves(&repo)?;
        saves.settled()?;
        let record = &mut saves.record;
        let questions: Vec<_> = record
            .saves
            .iter()
            .filter(|s| s.in_question)
            .cloned()
            .collect();
        let mut stay = Vec::new();
        for save in std::mem::take(&mut record.saves) {
            let tried = save.commit.is_none() && !save.in_question;
            let goes = tried && nothing.contains(&save.id) && !held(&repo, &save, &questions)?;
            if !goes {
                stay.push(save);
            }
        }
        record.saves = stay;
        if record.saves.is_empty() {
            record.backed_up = record.backed_up.max(held_at.or(record.fetched));
        }
        record.write(&self.place.waiting)
    }

    /// From `there`, the server's commit, replay each save in order on a tip
    /// built on no ref, then, in one journaled write, note the saves as they
    /// stand and move the branch to the tip. Answers the saves in question,
    /// and the names of those that changed nothing.
    fn build(
        &self,
        repo: &Repository,
        saves: &mut Saves,
        there: ObjectId,
        app: &impl Replay,
    ) -> Result<(Vec<InQuestion>, Vec<String>)> {
        let before = saves.record.saves.clone();
        let mut tip = there;
        let mut in_question = Vec::new();
        let mut nothing = Vec::new();
        let mut earlier = Vec::new();
        let order: Vec<_> = before.iter().map(|save| save.id.clone()).collect();
        for (n, save) in saves.record.saves.iter_mut().enumerate() {
            let commit = save.commit.as_deref().and_then(commit_id);
            let commit = commit.filter(|id| repo.has(*id));
            if let Some(id) = commit {
                if repo.commit(id)?.1.first() == Some(&tip) {
                    tip = id;
                    continue;
                }
            }
            let read_at = save.read_at.as_deref().and_then(commit_id);
            let authored = save.saved.into();
            let answers = save.standing(&order[n + 1..]);
            let (id, intent) = (Some(save.id.as_str()), save.intent.as_str());
            let tried = self.try_on(
                repo, id, None, &answers, intent, read_at, there, tip, authored, app,
            );
            match tried? {
                Tried::Kept(id) => {
                    tip = id;
                    save.commit = Some(id.to_string());
                    save.commits.push(id.to_string());
                    save.not_in_question();
                }
                Tried::Nothing => {
                    save.commit = None;
                    save.not_in_question();
                    nothing.push(save.id.clone());
                }
                Tried::Asked(question, shown) => {
                    let question = asked(repo, question, tip, &earlier)?;
                    save.asked = shown;
                    save.commit = None;
                    save.in_question = true;
                    save.depends_on = question.depends_on.clone();
                    earlier.push(Earlier::of(save));
                    in_question.push(InQuestion {
                        save: save.id.clone(),
                        question,
                    });
                }
            }
        }
        note_later(&mut saves.record.saves);
        if tip == saves.tip && saves.record.saves == before {
            return Ok((in_question, nothing));
        }
        step("replay apart: built");
        // The saves as they stand, with the journal, then the server's ref
        // and the branch, then the saves without it. Stopped before the
        // journal, nothing shows; after it, the next use finishes it.
        let record = &mut saves.record;
        record.journal = Some(journal(Writer::Replay, tip, there, None));
        record.write(&self.place.waiting)?;
        step("replay apart: journal written");
        if let Err(error) = move_refs(repo, &saves.branch, there, tip) {
            log::warn!("could not show the saves replayed; the next use will: {error}");
            return Ok((in_question, nothing));
        }
        step("replay apart: branch moved");
        record.journal = None;
        if let Err(error) = record.write(&self.place.waiting) {
            log::warn!("could not note that the saves were replayed; the next use will: {error}");
        }
        Ok((in_question, nothing))
    }
}

/// The store's own question, which names no field.
pub(crate) fn own_question(kind: QuestionKind, why: String, path: Option<String>) -> Question {
    Question {
        kind,
        why,
        path,
        fields: Vec::new(),
        read_at: None,
        depends_on: None,
    }
}

/// Note a new save, kept as `commit` as it arrived, on those waiting with no
/// commit, as an answer is (`GitStore::note_answer`, git-data-store#89): the
/// person made it later. On each, whatever it changed: a save may ask for more
/// than its own commit had to change, and `undoes` asks only over what it wrote.
fn note_arrival(saves: &mut [Entry], commit: &str) {
    for save in saves.iter_mut().filter(|save| save.commit.is_none()) {
        save.note_arrival(commit);
    }
}

/// The same, of each save kept while one made before it, tried with it, was
/// not: noted once. While it is still to be tried after that one, it is
/// written over it (`Answer::after`), and does not hold it back.
fn note_later(saves: &mut [Entry]) {
    for n in 1..saves.len() {
        let (before, later) = saves.split_at_mut(n);
        let Some(commit) = &later[0].commit else {
            continue;
        };
        let its = |commit: &String| later[0].commits.contains(commit);
        for save in before.iter_mut().filter(|save| save.commit.is_none()) {
            if !save.answers.iter().any(|noted| noted.wrote.iter().any(its)) {
                save.answers.push(Answer {
                    wrote: vec![commit.clone()],
                    at: commit.clone(),
                    after: vec![later[0].id.clone()],
                });
            }
        }
    }
}

/// Whether a save that came to nothing is held by any of these saves in
/// question (git-data-store#29): one it was read over, its `read_at` having
/// any commit that has carried that save behind it, its own (`commits`) or
/// those of the save it answered (`answered`). Where that can't be told, it
/// is held, as losing a save is worse than trying it late: it has no
/// `read_at` (kept by version 1), or that commit is not here (after a
/// `replace`), or the commits that carried the save in question were not
/// all noted (`not_all_noted`), as it, or a save it answered, was kept
/// before 0.6.0.
fn held(repo: &Repository, save: &Entry, questions: &[Entry]) -> Result<bool> {
    let read_at = save.read_at.as_deref().and_then(commit_id);
    let read_at = match read_at {
        Some(id) if repo.has_commit(id)? => id,
        _ => return Ok(!questions.is_empty()),
    };
    for question in questions {
        if question.not_all_noted {
            return Ok(true);
        }
        let carried = question.carried();
        let carried: BTreeSet<_> = carried.iter().filter_map(|id| commit_id(id)).collect();
        if !reached(repo, read_at, &carried, None)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A save in question before the one being asked about: its id, and its
/// first commit, the first of its own `commits` (for an answer, its own and
/// not the answered save's, as in 0.5).
struct Earlier {
    id: String,
    first: Option<String>,
}

impl Earlier {
    fn of(save: &Entry) -> Earlier {
        Earlier {
            id: save.id.clone(),
            first: save.commits.first().cloned(),
        }
    }
}

/// A question as the store gives it: worked out at `tip`, and depending on
/// the nearest of the saves in question before it (`earlier`, in order) whose
/// first commit wrote the record it is about.
fn asked(
    repo: &Repository,
    mut question: Question,
    tip: ObjectId,
    earlier: &[Earlier],
) -> Result<Question> {
    question.read_at = Some(tip.to_string());
    question.depends_on = None;
    if let Some(path) = question.path.as_deref() {
        for save in earlier.iter().rev() {
            if let Some(first) = save.first.as_deref() {
                if wrote(repo, first, path)? {
                    question.depends_on = Some(save.id.clone());
                    break;
                }
            }
        }
    }
    Ok(question)
}

/// Whether a save's first commit wrote or deleted the file at `path`: false
/// where that commit is not here, as after a `replace`.
fn wrote(repo: &Repository, first: &str, path: &str) -> Result<bool> {
    let Some(id) = commit_id(first).filter(|id| repo.has(*id)) else {
        return Ok(false);
    };
    let (_, parents, _) = repo.commit(id)?;
    let before = match parents.first() {
        Some(parent) => file_at(repo, *parent, path)?,
        None => None,
    };
    Ok(file_at(repo, id, path)? != before)
}

/// The first file a changeset writes or deletes that changed between
/// `read_at` and `tip`. Where `read_at` can't be read (none), each that is
/// there from elsewhere, in the server's commit `there` that `tip` was built
/// on, counts as changed: one only an earlier save on `tip` wrote is the
/// person's own.
fn changed_since(
    repo: &Repository,
    changeset: &Changeset,
    read_at: Option<ObjectId>,
    there: ObjectId,
    tip: ObjectId,
) -> Result<Option<String>> {
    let writes = changeset.writes.iter().map(|file| &file.path);
    for path in writes.chain(&changeset.deletes) {
        let changed = match read_at {
            Some(read_at) => file_at(repo, read_at, path)? != file_at(repo, tip, path)?,
            None => file_at(repo, there, path)?.is_some(),
        };
        if changed {
            return Ok(Some(path.clone()));
        }
    }
    Ok(None)
}

/// A commit's id that a save was read at, refused if it is not one.
fn read_at_id(hex: &str) -> Result<ObjectId> {
    commit_id(hex).ok_or_else(|| {
        Error::Other(format!(
            "{hex:?}, which the save was read at, is not a commit's id"
        ))
    })
}

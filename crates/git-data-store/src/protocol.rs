// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What is said to the server, in git's protocol, version 0: which refs it has,
//! a fetch of one commit, and a push of one branch. `transport` carries it.
//!
//! The push is all ours, as gitoxide has none. The rest is here too, for it is
//! little when one commit alone is wanted, and the push needs half of it:
//! gitoxide's own fetch (`gix-protocol`) would bring its transports with it,
//! which can start programs.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use gix_hash::ObjectId;
use gix_pack::index::write::ProgressId;
use gix_pack::Bundle;
use gix_utils::progress::prodash::messages::MessageLevel;
use gix_utils::progress::{Count, Id, NestedProgress, Progress as Told, Step, StepShared, Unit};

use crate::pack::{self, Made};
use crate::repository::{Repository, SHA1};
use crate::transport::{Connection, Exchange, Service};
use crate::{head, Error, Progress, Result};

/// As much as a line of git's can hold, after its length.
const LONGEST: usize = 65_516;

/// The next of git's lines: its length in four hexadecimal digits, itself
/// counted, and then what it holds. None is a flush, which ends a part of what
/// is said.
fn read_line(from: &mut impl Read) -> Result<Option<Vec<u8>>> {
    let mut fill = |into: &mut [u8]| match from.read_exact(into) {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Err(Error::Unreachable(
            "the server's answer ended before it was whole".to_string(),
        )),
        read => Ok(read?),
    };
    let mut length = [0; 4];
    fill(&mut length)?;
    let length = std::str::from_utf8(&length)
        .ok()
        .and_then(|digits| usize::from_str_radix(digits, 16).ok())
        .ok_or_else(|| not_gits("a line has no length"))?;
    if length == 0 {
        return Ok(None);
    }
    let length = length
        .checked_sub(4)
        .filter(|length| *length <= LONGEST)
        .ok_or_else(|| not_gits("a line's length can't be"))?;
    let mut line = vec![0; length];
    fill(&mut line)?;
    match line.strip_prefix(b"ERR ") {
        Some(why) => Err(refused(why)),
        None => Ok(Some(line)),
    }
}

fn write_line(to: &mut impl Write, line: &str) -> Result<()> {
    Ok(write!(to, "{:04x}{line}", line.len() + 4)?)
}

fn not_gits(why: &str) -> Error {
    Error::Other(format!("the server's answer is not git's: {why}"))
}

/// What git on the server says of something that it could not do, inside an
/// answer that is otherwise good.
fn refused(why: &[u8]) -> Error {
    let why = String::from_utf8_lossy(why);
    Error::NotTaken(format!("remote error: {}", why.trim()))
}

/// The refs a service said the server has, and what it said it can do.
pub(crate) struct Refs {
    refs: Vec<(String, ObjectId)>,
    /// Where the server's own history ends, if it has not all of it: commits
    /// whose parents it lacks (a shallow repository).
    pub ends: Vec<ObjectId>,
    can: Vec<String>,
}

impl Refs {
    pub fn ask(connection: &mut Connection, service: Service) -> Result<Refs> {
        let mut answer = BufReader::new(connection.ask(service)?);
        let announced = read_line(&mut answer)?.unwrap_or_default();
        if announced.trim_ascii_end() != format!("# service={}", service.name()).as_bytes()
            || read_line(&mut answer)?.is_some()
        {
            return Err(not_gits("it does not say which service it is"));
        }
        let mut found = Refs {
            refs: Vec::new(),
            ends: Vec::new(),
            can: Vec::new(),
        };
        while let Some(line) = read_line(&mut answer)? {
            let line = String::from_utf8_lossy(&line);
            let (line, can) = line.split_once('\0').unwrap_or((&line, ""));
            found.can.extend(can.split_whitespace().map(str::to_string));
            let (id, name) = line
                .trim_end()
                .split_once(' ')
                .ok_or_else(|| not_gits("a ref has no name"))?;
            let read = |id: &str| {
                ObjectId::from_hex(id.as_bytes())
                    .map_err(|_| not_gits("a ref is at no commit's id"))
            };
            if id == "shallow" {
                found.ends.push(read(name)?);
                continue;
            }
            let id = read(id)?;
            // With no refs, what the server can do is still said, beside this.
            if name != "capabilities^{}" {
                found.refs.push((name.to_string(), id));
            }
        }
        match found.said("object-format") {
            None | Some("sha1") => Ok(found),
            Some(other) => Err(Error::Other(format!(
                "the repository names its objects by {other}, which is not supported"
            ))),
        }
    }

    /// Whether the server has any branch.
    pub fn has_branches(&self) -> bool {
        self.refs
            .iter()
            .any(|(name, _)| name.starts_with("refs/heads/"))
    }

    /// Where a branch is.
    pub fn at(&self, branch: &str) -> Option<ObjectId> {
        let name = head(branch);
        let found = self.refs.iter().find(|(there, _)| *there == name);
        found.map(|(_, id)| *id)
    }

    /// The server's own branch: None with no commit on it. A server may not say
    /// which it is, only where it is: then it is one that is there too, and
    /// `main` before others.
    pub fn default_branch(&self) -> Result<Option<&str>> {
        let said = self
            .can
            .iter()
            .filter_map(|can| can.strip_prefix("symref=HEAD:refs/heads/"))
            .find(|branch| self.at(branch).is_some());
        let Some((_, own)) = self.refs.iter().find(|(name, _)| name == "HEAD") else {
            return Ok(said);
        };
        let there = self.refs.iter().filter(|(_, id)| id == own);
        let there = there.filter_map(|(name, _)| name.strip_prefix("refs/heads/"));
        said.or(there.min_by_key(|branch| *branch != "main"))
            .map(Some)
            .ok_or_else(|| {
                Error::Other("the server does not say which branch is its own".to_string())
            })
    }

    fn can(&self, what: &str) -> bool {
        self.can.iter().any(|can| can == what)
    }

    fn said(&self, of: &str) -> Option<&str> {
        self.can
            .iter()
            .find_map(|can| can.strip_prefix(of)?.strip_prefix('='))
    }
}

/// An answer's bands, each line's first byte saying which: what was asked for,
/// which this reads as; what the server says besides; and why it gave up.
struct Bands<R> {
    from: R,
    line: std::io::Cursor<Vec<u8>>,
    words: Vec<u8>,
}

impl<R: Read> Bands<R> {
    fn new(from: R) -> Self {
        Bands {
            from,
            line: Default::default(),
            words: Vec::new(),
        }
    }
}

impl<R: Read> Read for Bands<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let read = self.line.read(into)?;
            if read > 0 || into.is_empty() {
                return Ok(read);
            }
            let Some(line) = read_line(&mut self.from)? else {
                return Ok(0);
            };
            match line.split_first() {
                Some((1, _)) => {
                    self.line = std::io::Cursor::new(line);
                    self.line.set_position(1);
                }
                Some((2, words)) => self.words.extend_from_slice(words),
                Some((3, why)) => return Err(refused(why).into()),
                // Before a pack: which commits it knows, or that it knows none.
                _ if line.starts_with(b"ACK ") || line.starts_with(b"NAK") => {}
                _ => return Err(not_gits("a line is of no band").into()),
            }
        }
    }
}

/// Fetch a commit, and all behind it that is not behind those that are `here`,
/// into the copy's storage, where nothing shows it. All is asked for at once:
/// a server is told of a few commits here, and says which it knows by what it
/// sends.
pub(crate) fn fetch(
    connection: &Connection,
    refs: &Refs,
    repo: &Repository,
    commit: ObjectId,
    here: &[ObjectId],
    on_progress: Progress,
) -> Result<()> {
    if !refs.can("side-band-64k") {
        return Err(not_gits("it can't send what it says apart"));
    }
    let mut request = connection.send(Service::Fetch);
    let wants = ["side-band-64k", "thin-pack", "ofs-delta"];
    let wants: Vec<_> = wants.into_iter().filter(|want| refs.can(want)).collect();
    write_line(
        &mut request,
        &format!("want {commit} {}\n", wants.join(" ")),
    )?;
    request.write_all(b"0000")?;
    for id in here {
        write_line(&mut request, &format!("have {id}\n"))?;
    }
    write_line(&mut request, "done\n")?;

    let counts = Counts::default();
    let mut pack = Telling {
        from: BufReader::new(Bands::new(BufReader::new(request))),
        counts: counts.clone(),
        percent: 0,
        on_progress,
    };
    let written = Bundle::write_to_directory(
        &mut pack,
        Some(&repo.packs()),
        &mut Counting(counts, *b"LOGB"),
        &AtomicBool::new(false),
        Some(repo.objects.clone()),
        SHA1,
        Default::default(),
    )?;
    pack.tell();
    // It keeps a pack from git's tidying until a ref is at it.
    if let Some(keep) = written.keep_path {
        std::fs::remove_file(keep)?;
    }
    Ok(())
}

/// How many objects of a pack have been received, and of how many.
#[derive(Clone, Default)]
struct Counts {
    received: StepShared,
    total: Arc<AtomicUsize>,
}

/// A pack, telling how much of it has been received as it is read.
struct Telling<'a, R> {
    from: R,
    counts: Counts,
    percent: usize,
    on_progress: Progress<'a>,
}

impl<R> Telling<'_, R> {
    fn tell(&mut self) {
        let received = self.counts.received.load(Ordering::Relaxed);
        let total = self.counts.total.load(Ordering::Relaxed);
        let now = received * 100 / total.max(1);
        if now != self.percent {
            self.percent = now;
            (self.on_progress)(&format!("Receiving objects: {received} of {total}"));
        }
    }
}

impl<R: Read> Read for Telling<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.tell();
        self.from.read(into)
    }
}

impl<R: BufRead> BufRead for Telling<'_, R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.tell();
        self.from.fill_buf()
    }
    fn consume(&mut self, amount: usize) {
        self.from.consume(amount)
    }
}

/// gitoxide's way of saying how far it has come, of which the objects received
/// alone are noted.
struct Counting(Counts, Id);

impl Counting {
    fn is_objects(&self) -> bool {
        self.1 == Id::from(ProgressId::IndexObjects)
    }
}

impl Count for Counting {
    fn set(&self, step: Step) {
        if self.is_objects() {
            self.0.received.store(step, Ordering::Relaxed);
        }
    }
    fn step(&self) -> Step {
        self.0.received.load(Ordering::Relaxed)
    }
    fn inc_by(&self, step: Step) {
        if self.is_objects() {
            self.0.received.fetch_add(step, Ordering::Relaxed);
        }
    }
    fn counter(&self) -> StepShared {
        match self.is_objects() {
            true => self.0.received.clone(),
            false => StepShared::default(),
        }
    }
}

impl Told for Counting {
    fn init(&mut self, max: Option<Step>, _: Option<Unit>) {
        if self.is_objects() {
            self.0.total.store(max.unwrap_or(0), Ordering::Relaxed);
        }
    }
    fn set_name(&mut self, _: String) {}
    fn name(&self) -> Option<String> {
        None
    }
    fn id(&self) -> Id {
        self.1
    }
    fn message(&self, _: MessageLevel, _: String) {}
}

impl NestedProgress for Counting {
    type SubProgress = Counting;
    fn add_child(&mut self, _: impl Into<String>) -> Counting {
        Counting(self.0.clone(), *b"LOGB")
    }
    fn add_child_with_id(&mut self, _: impl Into<String>, id: Id) -> Counting {
        Counting(self.0.clone(), id)
    }
}

/// What the server answered to a push.
pub(crate) enum Answer {
    Taken,
    /// Its branch is not where the save was made, so nothing was sent.
    MovedOn,
    /// It did not move its branch: why, in its words. A branch that moved
    /// while the push was under way is one reason.
    Refused(String),
    /// It answered, and did not say whether it moved its branch.
    Unsaid(String),
    /// The pack's request was begun, and no answer of the server's own came:
    /// it may have taken the push, or may yet (git-data-store#31).
    InDoubt(Error),
}

/// Push a commit as the branch, if the server's is still at `base`: the server
/// is told where it must be, and moves it from there alone. With no `base`,
/// the branch is made, if the server has no branch at all
/// (`GitStore::connect`): with only another, it is `HasOtherHistory`. An error is a push
/// known not to have been taken: one that failed before the pack's request
/// was begun, or before it had a connection, or that the server answered with
/// 401 or 403. A report that failed part-way is read as far as it came: it
/// stands where it had said `ok` or `ng` for the branch. Where it had not, a
/// report the server gave up on (git's `ERR`, or band 3) is `Refused`, and
/// anything else that failed after the pack's request was begun is `InDoubt`
/// (git-data-store#31).
pub(crate) fn push(
    connection: &mut Connection,
    branch: &str,
    base: Option<ObjectId>,
    commit: ObjectId,
    objects: &[Made],
) -> Result<Answer> {
    let refs = Refs::ask(connection, Service::Push)?;
    if refs.at(branch) != base {
        return Ok(Answer::MovedOn);
    }
    // A branch made where the server has another is beside a history that is
    // not this one's: refused, as `connect` refuses it from the refs it asked
    // first, which may have been before that branch was made.
    if base.is_none() && refs.has_branches() {
        return Err(crate::other_history(&format!(
            "it has other branches, and no {branch}"
        )));
    }
    if !refs.can("report-status") {
        return Err(not_gits("it would not say whether it took the save"));
    }
    let request = connection.send(Service::Push);
    let never_connected = request.never_connected();
    match post(request, &refs, branch, base, commit, objects) {
        Ok(answer) => Ok(answer),
        Err(error) if never_connected.load(Ordering::Relaxed) => Err(error),
        Err(error @ Error::TokenRefused(_)) => Err(error),
        Err(error) => Ok(Answer::InDoubt(error)),
    }
}

/// The pack's request, and the server's report of it.
fn post(
    mut request: Exchange,
    refs: &Refs,
    branch: &str,
    base: Option<ObjectId>,
    commit: ObjectId,
    objects: &[Made],
) -> Result<Answer> {
    let name = head(branch);
    // A branch that is not there yet is at git's id of nothing.
    let base = base.unwrap_or_else(|| ObjectId::null(SHA1));
    let banded = refs.can("side-band-64k");
    let bands = if banded { " side-band-64k" } else { "" };
    write_line(
        &mut request,
        &format!("{base} {commit} {name}\0report-status{bands}"),
    )?;
    request.write_all(b"0000")?;
    // A server can say that it does not take an object as how it differs from
    // one that it has.
    pack::write(objects, !refs.can("no-thin"), &mut request)?;

    let mut report = Vec::new();
    let mut words = Vec::new();
    let mut answer = BufReader::new(request);
    let read = if banded {
        let mut bands = Bands::new(answer);
        let read = bands.read_to_end(&mut report);
        words = bands.words;
        read
    } else {
        answer.read_to_end(&mut report)
    };
    let words = String::from_utf8_lossy(&words);
    // However the reading ended, what the report had said of the branch by
    // then stands: a cut connection, a timeout or a fatal error after `ok` or
    // `ng` changes nothing of it (git-data-store#31).
    let said = status(&report, &name);
    Ok(match (read, said) {
        (_, Ok(Some(Ok(())))) => Answer::Taken,
        (_, Ok(Some(Err(status)))) => Answer::Refused(with_words(status, &words)),
        (Ok(_), Ok(None)) => Answer::Unsaid(with_words(
            "the server did not say whether it took the save".to_string(),
            &words,
        )),
        (Ok(_), Err(error)) => return Err(error),
        // It gave up before it said (git's `ERR`, or band 3): where its branch
        // is then says (`Refused`).
        (Err(error), _) => match Error::from(error) {
            Error::NotTaken(why) => Answer::Refused(with_words(why, &words)),
            error => return Err(error),
        },
    })
}

/// What the server's report says of the branch: that it was moved, or why not,
/// or nothing.
fn status(mut report: &[u8], name: &str) -> Result<Option<std::result::Result<(), String>>> {
    let mut unpacked = String::new();
    while !report.is_empty() {
        let Some(line) = read_line(&mut report)? else {
            break;
        };
        let line = String::from_utf8_lossy(&line).trim_end().to_string();
        if let Some(how) = line.strip_prefix("unpack ") {
            unpacked = how.to_string();
        } else if line.strip_prefix("ok ") == Some(name) {
            return Ok(Some(Ok(())));
        } else if let Some(why) = line
            .strip_prefix("ng ")
            .and_then(|rest| rest.strip_prefix(name))
        {
            return Ok(Some(Err(match unpacked.as_str() {
                "ok" => why.trim().to_string(),
                unpacked => format!("{}; {unpacked}", why.trim()),
            })));
        }
    }
    Ok(None)
}

/// A refusal with what the server said besides (a hook's reasons), but not how
/// far it had come.
fn with_words(status: String, words: &str) -> String {
    let said = words
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains('%'));
    std::iter::once(status.as_str())
        .chain(said)
        .collect::<Vec<_>>()
        .join("; ")
}

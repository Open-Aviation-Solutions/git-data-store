// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The copy's git repository on the disk, through gitoxide: its one branch, and
//! its objects. Nothing of git's configuration is read but the copy's own, and
//! that only for whose copy it is.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::{io, vec};

use gix_hash::ObjectId;
use gix_lock::acquire::Fail;
use gix_object::{CommitRef, Exists, Find, Kind, TreeRef, Write};
use gix_pack::cache::lru::MemoryCappedHashmap;
use gix_ref::store::WriteReflog;
use gix_ref::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
use gix_ref::{FullName, Target};

use crate::waiting::same_repository;
use crate::{head, Error, Result};

pub(crate) const SHA1: gix_hash::Kind = gix_hash::Kind::Sha1;

/// How many bytes of a pack's objects are held while others are read.
const CACHED: usize = 16 << 20;

pub(crate) struct Repository {
    directory: PathBuf,
    pub objects: gix_odb::Handle,
    refs: gix_ref::file::Store,
    /// The commits whose parents are not here, as the server had only a part
    /// of its history (`note_ends`).
    ends: RefCell<BTreeSet<ObjectId>>,
}

/// Where git notes the same, one commit to a line.
const ENDS: &str = "shallow";

impl Repository {
    pub fn open(directory: &Path) -> Result<Repository> {
        let mut refs = gix_ref::file::Store::at(directory.to_path_buf(), SHA1);
        // There is no log of where the branch was, which nothing reads.
        refs.write_reflog = WriteReflog::Disable;
        // Given, or it asks for the process's own, which can be gone.
        let options = gix_odb::store::init::Options {
            current_dir: Some(directory.to_path_buf()),
            ..Default::default()
        };
        let mut objects = gix_odb::at_opts(directory.join("objects"), SHA1, None, options)
            .map_err(Error::over_the_copy)?;
        // In a pack most objects are kept as how they differ from another.
        // Reading them all takes several times as long without this.
        objects.set_pack_cache(|| Box::new(MemoryCappedHashmap::new(CACHED)));
        let ends = match fs::read_to_string(directory.join(ENDS)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            read => read.map_err(Error::over_the_copy)?,
        };
        let ends = ends.lines().filter_map(crate::commit_id).collect();
        Ok(Repository {
            directory: directory.to_path_buf(),
            objects,
            refs,
            ends: RefCell::new(ends),
        })
    }

    /// Make one that is bare, with no commit, and note whose copy it is: a
    /// repository's, or with none, one started on the device.
    pub fn init(directory: &Path, url: Option<&str>) -> Result<Repository> {
        for part in ["objects/info", "objects/pack", "refs/heads"] {
            fs::create_dir_all(directory.join(part))?;
        }
        let mut origin = gix_config::File::default();
        if let Some(url) = url {
            origin
                .set_raw_value_by("remote", "origin", "url", url)
                .map_err(|error| Error::Other(error.to_string()))?;
        }
        let core = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n";
        fs::write(directory.join("config"), format!("{core}{origin}"))?;
        let repo = Repository::open(directory)?;
        repo.set_head("main")?;
        Ok(repo)
    }

    pub fn set_head(&self, branch: &str) -> Result<()> {
        let head = format!("ref: {}\n", head(branch));
        Ok(fs::write(self.directory.join("HEAD"), head)?)
    }

    /// Whether this is a copy of the repository at an address (`.git` or not,
    /// `same_repository`), and git would
    /// have it so: the copy's own configuration can have git take one address
    /// for another (`insteadOf`).
    pub fn is_of(&self, url: &str) -> bool {
        self.config().is_ok_and(|config| {
            let origin = config.raw_value_by("remote", "origin", "url");
            origin.is_ok_and(|origin| {
                std::str::from_utf8(&origin).is_ok_and(|origin| same_repository(origin, url))
            }) && !rewritten(&config, url, "insteadOf")
        })
    }

    /// The address the copy's configuration names, or none; damaged where it
    /// can't be read, or was cut off: git and this store end the file with a
    /// whole line, so an address at the end of one that does not may be a
    /// part of the copy's own.
    pub fn address(&self) -> Result<Option<String>> {
        let config = self.config()?;
        if !fs::read(self.directory.join("config"))?.ends_with(b"\n") {
            return Err(Error::damaged("the copy's configuration is cut off"));
        }
        let address = config.raw_value_by("remote", "origin", "url").ok();
        Ok(address.and_then(|address| String::from_utf8(address.to_vec()).ok()))
    }

    /// `is_of`, of where git would push. Nothing here goes anywhere but to the
    /// settings' address, but a copy that says otherwise was not left so by us.
    pub fn pushes_to(&self, url: &str) -> Result<bool> {
        Ok(!rewritten(&self.config()?, url, "pushInsteadOf"))
    }

    /// Whether the copy's own configuration can be read and names no
    /// address: as `start` left it.
    pub fn has_no_address(&self) -> bool {
        self.config()
            .is_ok_and(|config| config.raw_value_by("remote", "origin", "url").is_err())
    }

    /// The copy's configuration with this address in it, as `set_address`
    /// writes it, or why it can't be: a configuration that can't be read, or
    /// already names an address, or has git take this one for another
    /// (`insteadOf`, `pushInsteadOf`), with which the copy would not be the
    /// repository's (`is_of`) or would push elsewhere (`GitStore::connect`).
    pub fn with_address(&self, url: &str) -> Result<gix_config::File> {
        let refused = |why: &str| Err(Error::Other(format!("the copy can't be connected: {why}")));
        let mut config = self.config()?;
        if config.raw_value_by("remote", "origin", "url").is_ok() {
            return refused("its configuration names an address already");
        }
        if rewritten(&config, url, "insteadOf") || rewritten(&config, url, "pushInsteadOf") {
            return refused("its configuration has git take the settings' address for another");
        }
        config
            .set_raw_value_by("remote", "origin", "url", url)
            .map_err(|error| Error::Other(error.to_string()))?;
        // As it will be read again once written.
        let again = config.to_string().parse::<gix_config::File>();
        let origin = again
            .ok()
            .and_then(|again| again.raw_value_by("remote", "origin", "url").ok());
        match origin.is_some_and(|origin| origin == url.as_bytes()) {
            true => Ok(config),
            false => refused("the settings' address can't be written in its configuration"),
        }
    }

    /// Note in the copy's configuration that it is the repository's at this
    /// address, as a clone would (`GitStore::connect`), where `with_address`
    /// allows it. The file is replaced whole, and synced: written beside as
    /// git's lock on it, which a kill leaves to be cleared up (`Place::enter`).
    pub fn set_address(&self, url: &str) -> Result<()> {
        self.write_config(&self.with_address(url)?)
    }

    /// Take the address out of the copy's configuration, as `start` left it
    /// (`GitStore::disconnect`): written as `set_address` writes it, and not
    /// at all where it names none.
    pub fn remove_address(&self) -> Result<()> {
        let mut config = self.config()?;
        let mut removed = false;
        while config
            .remove_section("remote", Some("origin".into()))
            .is_some()
        {
            removed = true;
        }
        match removed {
            true => self.write_config(&config),
            false => Ok(()),
        }
    }

    /// Replace the copy's configuration whole, and sync it.
    fn write_config(&self, config: &gix_config::File) -> Result<()> {
        let (path, new) = (
            self.directory.join("config"),
            self.directory.join("config.lock"),
        );
        let mut file = File::create(&new)?;
        io::Write::write_all(&mut file, config.to_string().as_bytes())?;
        file.sync_all()?;
        fs::rename(&new, &path)?;
        sync(&self.directory)
    }

    fn config(&self) -> Result<gix_config::File> {
        let path = self.directory.join("config");
        Ok(gix_config::File::from_path_no_includes(
            path,
            gix_config::Source::Local,
        )?)
    }

    /// The branch the copy is on.
    pub fn branch(&self) -> Result<String> {
        let head = self.refs.try_find("HEAD")?.map(|head| head.target);
        let branch = match &head {
            Some(Target::Symbolic(name)) => name.as_bstr().strip_prefix(b"refs/heads/"),
            _ => None,
        };
        branch
            .and_then(|name| std::str::from_utf8(name).ok())
            .map(str::to_string)
            .ok_or_else(|| Error::damaged("the copy here is not on a branch"))
    }

    /// The commit a branch is at.
    pub fn at(&self, branch: &str) -> Result<Option<ObjectId>> {
        self.at_ref(&head(branch))
    }

    /// The commit a ref is at, by its full name.
    pub fn at_ref(&self, name: &str) -> Result<Option<ObjectId>> {
        let found = self.refs.try_find(name)?;
        match found.map(|found| found.target) {
            Some(Target::Object(id)) => Ok(Some(id)),
            None => Ok(None),
            Some(Target::Symbolic(_)) => {
                Err(Error::damaged(format!("the copy's {name} is at no commit")))
            }
        }
    }

    /// Move the branch, or make it: in one step, and synced to the disk, as
    /// gitoxide syncs nothing itself.
    pub fn set_branch(&self, branch: &str, commit: ObjectId) -> Result<()> {
        self.set_ref(&head(branch), commit)
    }

    /// The same, of a ref by its full name.
    pub fn set_ref(&self, name: &str, commit: ObjectId) -> Result<()> {
        let edit = RefEdit {
            change: Change::Update {
                log: LogChange {
                    mode: RefLog::AndReference,
                    ..Default::default()
                },
                expected: PreviousValue::Any,
                new: Target::Object(commit),
            },
            name: FullName::try_from(name).map_err(|error| Error::Other(error.to_string()))?,
            deref: false,
        };
        let prepared =
            self.refs
                .transaction()
                .prepare([edit], Fail::Immediately, Fail::Immediately)?;
        // What the ref is to hold is in git's lock on it, which takes its
        // place. There is none if it is there already.
        match File::open(self.directory.join(format!("{name}.lock"))) {
            Ok(lock) => lock.sync_all()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        prepared.commit(None)?;
        // The directories it is in, which it may have made.
        let mut directory = self.directory.join(name);
        while directory.pop() && directory != self.directory {
            sync(&directory)?;
        }
        Ok(())
    }

    pub fn packs(&self) -> PathBuf {
        self.directory.join("objects/pack")
    }

    pub fn has(&self, id: ObjectId) -> bool {
        self.objects.exists(&id)
    }

    /// Whether an object is here, and a commit. What it holds is not checked.
    pub fn has_commit(&self, id: ObjectId) -> Result<bool> {
        let mut data = Vec::new();
        let found = self.objects.try_find(&id, &mut data)?;
        Ok(found.is_some_and(|found| found.kind == Kind::Commit))
    }

    /// An object's contents, known to be what its id says: git reads what is
    /// damaged in some ways as something else.
    pub fn read<'a>(&self, id: ObjectId, kind: Kind, into: &'a mut Vec<u8>) -> Result<&'a [u8]> {
        let found = self
            .objects
            .try_find(&id, into)?
            .ok_or_else(|| self.missing(id))?;
        if found.kind != kind {
            return Err(Error::damaged(format!("git's object {id} is no {kind}")));
        }
        found.verify_checksum(&id)?;
        Ok(found.data)
    }

    /// Why an object is not found. gitoxide passes over a pack that it can't
    /// open, and says so only in its log: that can be the system's fault.
    pub(crate) fn missing(&self, id: ObjectId) -> Error {
        let opened = fs::read_dir(self.packs())
            .and_then(|mut files| files.try_for_each(|file| File::open(file?.path()).map(drop)));
        match opened {
            Ok(()) => Error::damaged(format!("git's object {id} is missing")),
            Err(error) => Error::over_the_copy(error),
        }
    }

    /// Note which of the commits where the server's history ends are here, so
    /// that a parent of theirs that is not is not taken for damage: the server
    /// had none to send. One missing anywhere else is.
    pub fn note_ends(&self, ends: &[ObjectId]) -> Result<()> {
        let mut noted = self.ends.borrow().clone();
        for id in ends {
            if self.has(*id) && !self.commit(*id)?.1.iter().all(|parent| self.has(*parent)) {
                noted.insert(*id);
            }
        }
        if noted == *self.ends.borrow() {
            return Ok(());
        }
        let lines: String = noted.iter().map(|id| format!("{id}\n")).collect();
        let new = self.directory.join(format!("{ENDS}.lock"));
        fs::write(&new, lines)?;
        fs::rename(new, self.directory.join(ENDS))?;
        self.ends.replace(noted);
        Ok(())
    }

    /// The tree of a commit's files, the commits it was made on (none where
    /// the server's history ended, `note_ends`), and its message.
    pub fn commit(&self, id: ObjectId) -> Result<(ObjectId, Vec<ObjectId>, String)> {
        let mut data = Vec::new();
        let commit = CommitRef::from_bytes(self.read(id, Kind::Commit, &mut data)?, SHA1)?;
        let message = String::from_utf8_lossy(commit.message).into_owned();
        let parents = match self.ends.borrow().contains(&id) {
            true => Vec::new(),
            false => commit.parents().collect(),
        };
        Ok((commit.tree(), parents, message))
    }

    /// What a directory of a commit's holds.
    pub fn tree(&self, id: ObjectId) -> Result<vec::IntoIter<gix_object::tree::Entry>> {
        let mut data = Vec::new();
        let tree = TreeRef::from_bytes(self.read(id, Kind::Tree, &mut data)?, SHA1)?;
        Ok(tree.into_owned().entries.into_iter())
    }

    /// Put an object in git's storage, where nothing shows it. It is not synced
    /// to the disk until `sync`.
    pub fn write(&self, kind: Kind, data: &[u8]) -> Result<ObjectId> {
        Ok(self.loose().write_buf(kind, data)?)
    }

    /// Have the disk hold these objects, each in a file of its own as `write`
    /// left it, so that a power cut can't take them from under the branch.
    pub fn sync(&self, ids: impl Iterator<Item = ObjectId>) -> Result<()> {
        let objects = self.loose();
        let mut directories = BTreeSet::from([self.directory.join("objects")]);
        for id in ids {
            let path = objects.object_path(&id);
            File::open(&path)?.sync_all()?;
            directories.extend(path.parent().map(Path::to_path_buf));
        }
        directories.iter().try_for_each(|directory| sync(directory))
    }

    pub(crate) fn loose(&self) -> gix_odb::loose::Store {
        gix_odb::loose::Store::at(self.directory.join("objects"), SHA1)
    }
}

/// Remove every ref of where the server's branches were, its own file or among
/// the packed refs, synced (`GitStore::disconnect`). The packed refs go first,
/// so that one stopped part-way leaves a file of its own still, and is done
/// again whole.
pub(crate) fn forget_server(directory: &Path) -> Result<()> {
    let packed = directory.join("packed-refs");
    match fs::read_to_string(&packed) {
        Ok(refs) => {
            let mut kept = String::new();
            let mut server = false;
            for line in refs.lines() {
                // A line `^<id>` is of the ref before it.
                if !line.starts_with('^') {
                    server = line
                        .split(' ')
                        .nth(1)
                        .is_some_and(|name| name.starts_with(SERVER_REFS));
                }
                if !server {
                    kept.push_str(line);
                    kept.push('\n');
                }
            }
            if kept.len() != refs.len() {
                let new = directory.join("packed-refs.lock");
                let mut file = File::create(&new)?;
                io::Write::write_all(&mut file, kept.as_bytes())?;
                file.sync_all()?;
                fs::rename(&new, &packed)?;
                sync(directory)?;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let remotes = directory.join("refs/remotes");
    match fs::remove_dir_all(remotes.join("origin")) {
        Ok(()) => sync(&remotes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Whether anything in a copy says that it is a repository's: an address in
/// its configuration, or a ref of where the server's branch was, in a file of
/// its own or among the packed refs. Each is read alone, so that damage to
/// the rest of the copy hides neither.
pub(crate) fn shows_a_repository(directory: &Path) -> bool {
    let config = gix_config::File::from_path_no_includes(
        directory.join("config"),
        gix_config::Source::Local,
    );
    let addressed =
        config.is_ok_and(|config| config.raw_value_by("remote", "origin", "url").is_ok());
    // A ref that can't be read is taken for none, as an address is.
    let packed = fs::read(directory.join("packed-refs")).is_ok_and(|refs| {
        refs.windows(SERVER_REFS.len())
            .any(|name| name == SERVER_REFS.as_bytes())
    });
    addressed || packed || shows_a_file(&directory.join(SERVER_REFS))
}

/// Whether a directory, or one in it, shows a file: an entry that can't be
/// read is skipped, so that it hides none of the rest.
fn shows_a_file(directory: &Path) -> bool {
    fs::read_dir(directory).is_ok_and(|mut entries| {
        entries.any(|entry| {
            entry.is_ok_and(|entry| {
                let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
                !is_directory || shows_a_file(&entry.path())
            })
        })
    })
}

/// Whether anything shows that a copy, whose branch is at no commit, once had
/// one: a ref of any branch, packed refs, or an object. One fetched from a
/// repository with no commit yet has none of them. What is not there shows
/// nothing, and what is damaged (`refs` a file, `packed-refs` a directory) was
/// there; any other failure to read is the error (`Error::over_the_copy`).
pub(crate) fn had_a_commit(directory: &Path) -> Result<bool> {
    let shows = || {
        Ok(holds_a_file(&directory.join("refs"))?
            || directory.join("packed-refs").try_exists()?
            || holds_a_file(&directory.join("objects"))?)
    };
    match shows().map_err(Error::over_the_copy) {
        Err(Error::Damaged { .. }) => Ok(true),
        shown => shown,
    }
}

/// Where the refs of the server's branches are.
const SERVER_REFS: &str = "refs/remotes/origin/";

fn holds_a_file(directory: &Path) -> io::Result<bool> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || holds_a_file(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Have the disk hold which files a directory has.
pub(crate) fn sync(directory: &Path) -> Result<()> {
    Ok(File::open(directory)?.sync_all()?)
}

/// Whether a copy's configuration would have git take another address for this
/// one, by one of the keys it has for that.
fn rewritten(config: &gix_config::File, url: &str, key: &str) -> bool {
    let sections = config.sections_by_name("url").into_iter().flatten();
    let from = sections.flat_map(|section| section.values(key));
    from.into_iter()
        .any(|from| url.as_bytes().starts_with(&from))
}

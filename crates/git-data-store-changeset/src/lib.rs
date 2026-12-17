// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The files a save writes and deletes, and the patterns that name stored
//! files: the part of `git-data-store` that needs neither git nor the network,
//! for code that decides what a save changes without storing it (code
//! compiled to wasm, say).
//!
//! A [`Changeset`] is applied in order: every write (full text), then every
//! delete, then each directory in [`Changeset::prune`] that is empty by then,
//! so whoever applies it needs no knowledge of the data's layout. A write
//! before a delete means an interrupted apply leaves a duplicate, never a
//! loss.
//!
//! A pattern names stored files by their paths ([`pattern_matches`]): segments
//! separated by `/`; in a segment, `*` matches any run of characters; a whole
//! segment `**` matches any number of segments, none included. Whoever finds a
//! pattern's files walks [`pattern_prefix`] and keeps what [`pattern_matches`]
//! accepts. [`pattern_covers`] says whether the files found for one pattern
//! hold all of another's.

use serde::{Deserialize, Serialize};

mod pattern;

pub use pattern::{pattern_covers, pattern_matches, pattern_prefix};

/// A stored file: its path, relative to the data directory, and its text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct StoredFile {
    pub path: String,
    pub text: String,
}

/// The files to write (full text) and to delete, in the order to apply them:
/// every write, then every delete; then the directories to remove, in order,
/// each only if it is empty by then (a delete may have emptied it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Changeset {
    pub writes: Vec<StoredFile>,
    pub deletes: Vec<String>,
    /// Deepest first.
    pub prune: Vec<String>,
}

impl Changeset {
    /// Whether it writes and deletes nothing, so that applying it would
    /// change no file.
    pub fn is_empty(&self) -> bool {
        self.writes.is_empty() && self.deletes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON crosses to a host, so its spelling is part of the API.
    #[test]
    fn a_changeset_is_spelled_in_json_by_its_fields_names() {
        let changeset = Changeset {
            writes: vec![StoredFile {
                path: "a/b.json".into(),
                text: "{}".into(),
            }],
            deletes: vec!["a/c/d.json".into()],
            prune: vec!["a/c".into()],
        };
        let json = r#"{"writes":[{"path":"a/b.json","text":"{}"}],"deletes":["a/c/d.json"],"prune":["a/c"]}"#;
        assert_eq!(serde_json::to_string(&changeset).unwrap(), json);
        assert_eq!(serde_json::from_str::<Changeset>(json).unwrap(), changeset);
        assert!(serde_json::from_str::<Changeset>(
            r#"{"writes":[],"deletes":[],"prune":[],"extra":1}"#
        )
        .is_err());
    }

    #[test]
    fn a_changeset_that_only_prunes_is_empty() {
        let mut changeset = Changeset::default();
        assert!(changeset.is_empty());
        changeset.prune.push("a/c".into());
        assert!(changeset.is_empty());
        changeset.deletes.push("a/c/d.json".into());
        assert!(!changeset.is_empty());
    }
}

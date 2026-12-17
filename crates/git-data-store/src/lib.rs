// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An application's data kept in a git repository: a bare copy of the
//! repository in a directory, read and changed offline, and fetched and
//! pushed over HTTPS.
//!
//! Each save is a changeset of files to write and delete, committed to the
//! copy and kept waiting until it is sent. The files' types and patterns are
//! in `git-data-store-changeset`, which needs neither git nor the network.
//!
//! The store itself is still to come: it moves here from pilot-logbook's
//! `rust/git` (pilot-logbook#440).

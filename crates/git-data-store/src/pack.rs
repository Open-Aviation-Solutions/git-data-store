// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The pack a save is sent in: the objects it made, and nothing of what the
//! server has. And a pack of the copy's own, of what saves left loose
//! (`packing.rs`).

use std::io::{self, Write};

use gix_hash::ObjectId;
use gix_object::Kind;
use gix_pack::data::{entry, header, Version};
use gix_zlib::stream::deflate;

use crate::repository::SHA1;
use crate::Result;

/// An object a save made, and the one it takes the place of, if any.
pub(crate) struct Made {
    pub id: ObjectId,
    pub kind: Kind,
    pub data: Vec<u8>,
    pub replaces: Option<(ObjectId, Vec<u8>)>,
}

/// The most one step of a difference can take from the old object or the new.
const MOST_COPIED: usize = 0xffff;
const MOST_INSERTED: usize = 0x7f;

/// Write a pack of these. A `thin` one says how an object differs from the one
/// it replaces, where that is shorter, and leaves the server to find that one.
/// So that one is not among these: two files that were swapped would each be
/// told by the other, and a server that keeps the pack as it is refuses it.
pub(crate) fn write(objects: &[Made], thin: bool, to: impl Write) -> Result<()> {
    let mut to = gix_hash::io::Write::new(to, SHA1);
    to.write_all(&header::encode(Version::V2, objects.len() as u32))?;
    for object in objects {
        let replaces = object.replaces.as_ref();
        let replaces = replaces.filter(|(id, _)| thin && !objects.iter().any(|o| o.id == *id));
        let difference = replaces.map(|(id, old)| {
            let header = entry::Header::RefDelta { base_id: *id };
            (header, difference(old, &object.data))
        });
        let (header, data) = match &difference {
            Some((header, difference)) if difference.len() < object.data.len() => {
                (*header, difference)
            }
            _ => (whole(object.kind), &object.data),
        };
        header.write_to(data.len() as u64, &mut to)?;
        compressed(data, &mut to)?;
    }
    let pack = to.hash.try_finalize()?;
    Ok(to.inner.write_all(pack.as_slice())?)
}

/// An object for a pack of the copy's own, and the one before it in the pack
/// that it may be told as how it differs from.
pub(crate) struct Own<'a> {
    pub kind: Kind,
    pub data: &'a [u8],
    pub base: Option<usize>,
}

/// Write a pack of these that needs nothing outside it: one with a `base` is
/// told as how it differs from that one, where that is shorter.
pub(crate) fn write_own(objects: &[Own], to: impl Write) -> Result<()> {
    let mut to = gix_hash::io::Write::new(Counted { to, written: 0 }, SHA1);
    to.write_all(&header::encode(Version::V2, objects.len() as u32))?;
    let mut at = Vec::with_capacity(objects.len());
    for object in objects {
        let offset = to.inner.written;
        at.push(offset);
        let difference = object.base.map(|base| {
            (
                offset - at[base],
                difference(objects[base].data, object.data),
            )
        });
        let (header, data) = match &difference {
            Some((base_distance, difference)) if difference.len() < object.data.len() => {
                let base_distance = *base_distance;
                (
                    entry::Header::OfsDelta { base_distance },
                    difference.as_slice(),
                )
            }
            _ => (whole(object.kind), object.data),
        };
        header.write_to(data.len() as u64, &mut to)?;
        compressed(data, &mut to)?;
    }
    let pack = to.hash.try_finalize()?;
    Ok(to.inner.write_all(pack.as_slice())?)
}

/// What is written through it, and how much.
struct Counted<W> {
    to: W,
    written: u64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let written = self.to.write(data)?;
        self.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

fn whole(kind: Kind) -> entry::Header {
    match kind {
        Kind::Blob => entry::Header::Blob,
        Kind::Tree => entry::Header::Tree,
        Kind::Commit => entry::Header::Commit,
        Kind::Tag => entry::Header::Tag,
    }
}

fn compressed(data: &[u8], to: impl Write) -> io::Result<()> {
    let mut to = deflate::Write::new(to, gix_zlib::Compression::DEFAULT);
    to.write_all(data)?;
    to.flush()
}

/// How one object differs from another, as git writes it: the lengths of both,
/// then what to copy from the old one and what to insert. What is alike at
/// either end is copied, and what is between is inserted whole. That is short
/// for a directory with one entry added or changed, and not for one with a file
/// renamed from near one end to near the other.
fn difference(old: &[u8], new: &[u8]) -> Vec<u8> {
    let alike =
        |pairs: &mut dyn Iterator<Item = (&u8, &u8)>| pairs.take_while(|(a, b)| a == b).count();
    let start = alike(&mut old.iter().zip(new));
    let end = alike(&mut old[start..].iter().rev().zip(new[start..].iter().rev()));

    let mut steps = Vec::new();
    for mut length in [old.len(), new.len()] {
        while length > 0x7f {
            steps.push(length as u8 | 0x80);
            length >>= 7;
        }
        steps.push(length as u8);
    }
    copy(0, start, &mut steps);
    for part in new[start..new.len() - end].chunks(MOST_INSERTED) {
        steps.push(part.len() as u8);
        steps.extend_from_slice(part);
    }
    copy(old.len() - end, end, &mut steps);
    steps
}

/// Copy from the old object: a byte that says which of the four bytes of where
/// and the two of how much follow it, as those that are zero are left out.
fn copy(mut from: usize, mut count: usize, steps: &mut Vec<u8>) {
    while count > 0 {
        let part = count.min(MOST_COPIED);
        let first = steps.len();
        steps.push(0x80);
        let given = (0..4)
            .map(|byte| (from >> (8 * byte)) as u8)
            .chain((0..2).map(|byte| (part >> (8 * byte)) as u8));
        for (bit, byte) in given.enumerate().filter(|(_, byte)| *byte != 0) {
            steps[first] |= 1 << bit;
            steps.push(byte);
        }
        from += part;
        count -= part;
    }
}

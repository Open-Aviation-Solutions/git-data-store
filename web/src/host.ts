// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the package asks of the application it is in, its host, and how the
// answers are spelled (ADR 0002): so far, the part that the sync icon needs.
// The README says the same to an application's author, call by call.
// The states and the kinds of failure are the crate's, and
// `tests/spelling.test.ts` holds them to it.

/**
 * The one state of the copy on this device and of what waits to be sent: the
 * crate's `SyncState`, as it spells it, to be shown and never worked out again.
 * Beside the state: how many saves are to be sent (`waiting`), how many are in
 * question or to be tried again (`in_question`), how many of those need the
 * person's answer (`asks`), and when the repository was last fetched, and last
 * held every save made here, in seconds since 1970.
 */
export type SyncState = {
  waiting: number;
  in_question: number;
  asks: number;
  fetched: number | null;
  backed_up: number | null;
} & ({ state: "disagreement"; why: string } | { state: "damaged" | "none" | "on_this_device" | "in_doubt" | "in_question" | "waiting" | "synced" });

/** A failure: its kind, a word of the crate's (`Error::kind`), of signing in's or of the host's own, which is worded; and why, for logs. */
export type Failure = { kind: string; why: string };

/** Why the changes waiting were not sent, and why one could not be replayed, as this version of the application can't read it; null for each that is not so. */
export type Unsent = { not_sent: Failure | null; failed: string | null };

/**
 * What a sync came to: that, and whether it `fetched`. It did where this very
 * sync reached the server, was let in, found the place on GitHub to be as it
 * should, and brought the records here up to date from it, whatever then became
 * of the changes. That is what ends a warning of the sign-in, of the place or of
 * a damaged copy, so false where it isn't known. One that rejects is taken not
 * to have.
 */
export type Sent = Unsent & { fetched: boolean };

/** What a person was told of before they start again: the ids of the saves waiting, and the commit the records are at, null where the copy can't say. */
export type Warned = { saves: string[]; at: string | null };

/**
 * What waits, beside the state: how many of the saves need the person's answer
 * (`asks`); whether an earlier send may still arrive (`in_doubt`); whether
 * there is a repository to sync with; and whether the copy is known to be
 * `damaged` where the state doesn't say so: as a save met it, which the crate's
 * `may_disconnect` answers, or as a fetch did that the host kept from
 * replacing it.
 */
export type Waiting = Warned & { asks: number; in_doubt: boolean; repository: boolean; damaged: boolean };

/** What the host's records are called where they are spoken of to the person: "your records", or "your logbook", which is not `many`. */
export type Called = {
  yours: string;
  many: boolean;
  /** The host's own kinds of failure, and any of the package's to be said otherwise: what is given of one takes the place of the package's, and the rest of it stands. `replay_failed` needs the person whatever is said here. */
  kinds?: Record<string, KindWords>;
};

export type KindWords = {
  says: string;
  /** Whether only the person can put it right, so that the icon warns of it whoever asked for the sync, until one has fetched. */
  needsYou?: boolean;
  /** Whether nothing can be synced until the person signs in again: it needs them too, is said before anything else, with a link to Profile and no button. */
  signIn?: boolean;
};

/**
 * The application, as the sync icon needs it. A call that comes to nothing
 * rejects, with an error whose `failure` is a `Failure` where the crate, or the
 * host, said why.
 */
export interface SyncHost {
  readonly called: Called;
  /** The crate's `sync_state`, unchanged. */
  syncState(): Promise<SyncState>;
  waiting(): Promise<Waiting>;
  /** Which records the page shows now, in a word of the host's own, as the repository's address; null while it shows none. Asked each time the icon is drawn. What is learnt of records is kept with this word, and is said while they are shown. */
  whichRecords(): string | null;
  /**
   * Which copy is here, in a word of the host's own that is **never used twice**, whatever the copy's state: another
   * for each lot of records, and another for each copy that comes to be here. The README has how to make one. It is
   * what a person who agrees to replace a damaged copy was asked of. The copy of `records` (`whichRecords`), or, with
   * none given, of those that the other calls answer of.
   */
  whichCopy(records?: string | null): Promise<string>;
  /** Whether the records have changed on the server since they were fetched, with nothing fetched. Where they have, the server took the sign-in, and a warning that it has ended goes. That they haven't shows nothing, as the crate says so of a copy it doesn't ask about. */
  changedElsewhere(): Promise<boolean>;
  /**
   * Sync now, and Refresh: fetch, send what waits, and show the records as they
   * then are. With no copy here, one is taken. **A copy found damaged must be
   * left as it is, and `damaged` answered as why nothing was sent**: the
   * crate's `refresh` and `replay_apart` would put a new one in its place,
   * which is only to be once the person was asked. So too of `startAgain`.
   */
  sync(): Promise<Sent>;
  /**
   * The same, but the damaged `copy` is replaced by a new one from the server,
   * and what waits is tried over that. Called only as the person has just agreed
   * to it, for that once: never remember it for a later sync. **Under the lock
   * that the replacing is made under**, it is refused, as `copy_changed` with
   * nothing changed, where the copy here is no longer the one they were asked
   * about, which is `copy` (`whichCopy`); and where that is no longer damaged,
   * and can be read, it is only synced, as `sync` does. The README has the steps.
   */
  replaceDamaged(copy: string): Promise<Sent>;
  /** Start again from the records as last synced; refused, as `records_changed` with nothing changed, where the saves waiting and the commit the records are at are no longer those the person was `warned` of. */
  startAgain(warned: Warned): Promise<Sent>;
  /** Whether what was read is of the records that the page shows now, and not of others, as while one logbook is changed for another. Asked each time the icon is drawn; no icon is shown where it isn't. Once others are shown, tell the icon so (`SyncIcons.otherRecords`). */
  isShown(read: SyncRead): boolean;
  /** Where the popover's links lead, once it has closed: to Profile, and to the changes that need an answer. */
  toProfile(): unknown;
  toAnswers(): unknown;
  /** Whether why the icon needs the person is before them already, as in a toast, so that a screen reader is told only its name. `leads` is `SyncIcon.leads`, and `came` what the last sync came to, `damaged` included, with a warning that still stands in the place of its own reason. */
  isSaid?(leads: string, came: Unsent | null): boolean;
}

/** What is read of the host for the icon: part of its `SyncFacts`. Null is not known, and never none. */
export interface SyncRead {
  sync: SyncState | null;
  /** The state last read, where it can't be now. */
  before: SyncState | null;
  /** A connect or disconnect stopped part-way, which is why the state can't be read. */
  stopped: "connecting" | "disconnecting" | null;
  /** How many saves need the person's answer. */
  asks: number | null;
  /** What the saves and the copy disagree over, where they do; null where they don't too. */
  warns: Warned | null;
  /** Whether there is a repository to sync with. */
  repository: boolean | null;
  /** Whether Start again would be refused, as an earlier send may still arrive; the page adds that it was, since a sync last answered. */
  refused: boolean | null;
  /** Whether the copy is damaged or can't be read, as the host says it (`Waiting.damaged`), or as why it couldn't be asked. The state may say so too. */
  damaged: boolean | null;
  /** Which copy is here (`SyncHost.whichCopy`), as it was just before the rest was read. */
  copy: string | null;
}

/** Read how things are, given what was `last` read. */
export async function readSync(host: SyncHost, last: SyncRead | null = null): Promise<SyncRead> {
  const kinds: (string | undefined)[] = [];
  const read = async <T>(ask: () => Promise<T>, unread: (kind?: string) => unknown = () => {}): Promise<T | null> => {
    try {
      return (await ask()) ?? null;
    } catch (error) {
      console.error(error);
      unread((error as { failure?: Failure | null } | null)?.failure?.kind);
      return null;
    }
  };
  // First: a copy put here meanwhile is then never agreed to as the one that the rest is of.
  const copy = await read(() => host.whichCopy());
  const waiting = await read(() => host.waiting(), (kind) => kinds.push(kind));
  const sync = await read(() => host.syncState(), (kind) => kinds.push(kind));
  return {
    sync,
    before: sync ? null : (last?.sync ?? last?.before ?? null),
    stopped: sync ? null : (kinds.find((kind) => kind === "connecting" || kind === "disconnecting") ?? null),
    asks: sync?.asks ?? waiting?.asks ?? null,
    warns: waiting && sync?.state === "disagreement" ? { saves: waiting.saves, at: waiting.at } : null,
    repository: waiting?.repository ?? null,
    refused: waiting?.in_doubt ?? null,
    // Over a copy that the disk won't read, the crate's `refresh` puts a new one in its place too.
    damaged: kinds.some((kind) => kind === "damaged" || (kind === "disk" && !sync)) || (waiting?.damaged ?? null),
    copy,
  };
}

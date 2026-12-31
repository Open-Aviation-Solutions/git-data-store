// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the package asks of the application it is in, its host, and how the
// answers are spelled (ADR 0002): so far, the part that the sync icon needs.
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

/** What a sync came to: why the changes waiting were not sent, and why one could not be replayed, as this version of the application can't read it; null for each that is not so. */
export type Sent = { not_sent: Failure | null; failed: string | null };

/** What a person was told of before they start again: the ids of the saves waiting, and the commit the records are at, null where the copy can't say. */
export type Warned = { saves: string[]; at: string | null };

/** What waits, beside the state: `in_doubt`, whether an earlier send may still arrive; `repository`, whether there is one to sync with. */
export type Waiting = Warned & { in_doubt: boolean; repository: boolean };

/** What the host's records are called where they are spoken of to the person: "your records", or "your logbook", which is not `many`. */
export type Called = {
  yours: string;
  many: boolean;
  /** The words of the host's own kinds of failure, which come before the package's. */
  kinds?: Record<string, KindWords>;
};

export type KindWords = {
  says: string;
  /** Whether only the person can put it right, so that the icon warns of it whoever asked for the sync. */
  needsYou?: boolean;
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
  /** Whether the records have changed on the server since they were fetched, with nothing fetched. */
  changedElsewhere(): Promise<boolean>;
  /** Fetch, and send what waits. */
  sync(): Promise<Sent>;
  /** Start again from the records as last synced; refused, as `records_changed`, where what is there is no longer what the person was `warned` of. */
  startAgain(warned: Warned): Promise<Sent>;
}

/** What is read of the host for the icon: part of its `SyncFacts`. */
export interface SyncRead {
  /** Null where it can't be read. */
  sync: SyncState | null;
  /** A connect or disconnect stopped part-way, which is why the state can't be read. */
  stopped: "connecting" | "disconnecting" | null;
  /** What the saves and the copy disagree over, where they do; null where that can't be read. */
  warns: Warned | null;
  /** Whether there is a repository to sync with, as far as is known. */
  repository: boolean;
  /** Whether Start again would be refused, as an earlier send may still arrive; the page adds that it was, since a sync last answered. */
  refused: boolean;
}

/** Read how things are. What can't be read is null, and is said so by the icon. */
export async function readSync(host: SyncHost): Promise<SyncRead> {
  const unread = (error: unknown) => (console.error(error), null);
  const waiting = await host.waiting().catch(unread);
  let stopped: SyncRead["stopped"] = null;
  const sync = await host.syncState().catch((error: unknown) => ((stopped = stoppedBy(error)), unread(error)));
  const warns = waiting && sync?.state === "disagreement" ? { saves: waiting.saves, at: waiting.at } : null;
  return { sync, stopped, warns, repository: !!waiting?.repository, refused: !!waiting?.in_doubt };
}

function stoppedBy(error: unknown): SyncRead["stopped"] {
  const kind = (error as { failure?: Failure | null } | null)?.failure?.kind;
  return kind === "connecting" || kind === "disconnecting" ? kind : null;
}

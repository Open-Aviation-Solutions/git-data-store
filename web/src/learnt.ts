// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the page has learnt of one lot of records, beside what is read of the
// host: each thing is of something, and one or two things show it to be over.
// Until one of them does, it stays: too long is better than lost.
//
// A sync "fetched" where the host says so (`Sent.fetched`), and that is of this
// page's own syncs alone. What was asked of the server before a thing was
// learnt never shows it to be over.
//
// - **The sign-in has ended** is of the person's sign-in. Over once the page is
//   told that somebody signed in, or the server takes the sign-in: a sync
//   fetched, or the server said that the records changed elsewhere.
// - **The records aren't private**, or another thing that is the person's to put
//   right, is of the place on GitHub. Over once a sync fetched.
// - **The copy is damaged** is of that copy, by its word, asked for before the
//   sync that found it. Over once another copy is here, or a sync fetched. With
//   no word it is of no copy that can be named, so none may be replaced for it.
// - **Changes that can't be read** by this version are of the records. Over once a
//   sync gets through: it fetched, and nothing was kept back.
// - **Any other failure** is of the last sync. Over with the next, or once nothing
//   waits and the records were seen to sync since, as by another window.
// - **The records changed elsewhere** is of when they were last fetched. Over once
//   they are fetched again, by any window.
// - **Start again was refused**, as an earlier sync may still arrive. Over once a
//   sync fetched.
//
// `tests/learnt.test.ts` holds this to a second statement of the same.

import { failureNeedsYou, needsSignIn } from "./failures.ts";
import type { Called, Failure, Sent, SyncState, Unsent } from "./host.ts";

/** Why, of a call that answered nothing. */
const UNANSWERED: Failure = { kind: "unanswered", why: "" };

/** What stood as something was asked of the server, which alone its answer can end; and how often somebody had signed in. */
export type Known = Readonly<Pick<Learnt, "signIn" | "theirs" | "signedIn">>;

export class Learnt {
  private readonly called: Called;
  /** The button was pressed since all was synced: why a sync failed is said only then, but where it needs the person. */
  pressed = false;
  refused = false;
  /** The copy that a sync found damaged, by its word, null where that wasn't known. */
  damage: { why: Failure; copy: string | null } | null = null;
  signIn: Failure | null = null;
  signedIn = 0;
  /** What else only the person can put right. */
  theirs: Failure | null = null;
  private last: Failure | null = null;
  private failed: string | null = null;
  /** When the records had last synced, as first read after `last` was learnt; null until then. */
  private lastAt: string | null = null;
  /** When they were last fetched, as they were found changed elsewhere. */
  private changedAt: { fetched: number | null } | null = null;

  constructor(called: Called) {
    this.called = called;
  }

  get changed(): boolean {
    return this.changedAt !== null;
  }

  /** What is said of the syncs: the first that stands, in this order. */
  get came(): Unsent | null {
    const not_sent = this.signIn ?? this.theirs ?? this.last ?? this.damage?.why ?? null;
    return not_sent || this.failed ? { not_sent, failed: this.failed } : null;
  }

  /** To be asked for just before the server is asked anything. */
  known(): Known {
    return { signIn: this.signIn, theirs: this.theirs, signedIn: this.signedIn };
  }

  /** A sync over `copy` came to `sent`, null where it answered nothing. */
  answered(sent: Sent | null, copy: string | null, before: Known): void {
    [this.last, this.lastAt] = [null, null];
    if (sent?.fetched) {
      this.signInTaken(before);
      if (this.theirs === before.theirs) this.theirs = null;
      [this.damage, this.changedAt, this.refused] = [null, null, false];
      if (!sent.not_sent) this.failed = null;
    }
    this.failed = sent?.failed || this.failed;
    const why = sent ? sent.not_sent : UNANSWERED;
    // It may go through with the sign-in there is now.
    if (why) this.learn(needsSignIn(why, this.called) && before.signedIn !== this.signedIn ? UNANSWERED : why, copy);
  }

  /** Why nothing is synced; and over which `copy`, of a sync. */
  learn(why: Failure, copy?: string | null): void {
    // Each a new one, though it says the same: what was asked before it is told by that.
    if (needsSignIn(why, this.called)) this.signIn = { ...why };
    // Known with no sync, the host says it as it is read, with its word (`Waiting.damaged`).
    else if (why.kind === "damaged") this.damage = copy === undefined ? this.damage : { why, copy };
    else if (why.kind === "replay_failed") this.failed ??= why.why || why.kind;
    else if (failureNeedsYou(why, this.called)) this.theirs = { ...why };
    else this.last = why;
  }

  signInTaken(before: Known): void {
    if (this.signIn === before.signIn) this.signIn = null;
  }

  someoneSignedIn(): void {
    this.signIn = null;
    this.signedIn += 1;
  }

  /** Start again was refused, as an earlier sync may still arrive: said with why they disagree. */
  refusedInDoubt(): void {
    [this.refused, this.last] = [true, null];
  }

  /** The records were found changed elsewhere, when they had last been `fetched`. */
  changedElsewhere(fetched: number | null): void {
    this.changedAt = { fetched };
  }

  /** The records were read: which copy is here, and their state, each null where it can't be told. */
  noteRead(copy: string | null, sync: SyncState | null): void {
    if (copy !== null && this.damage?.copy != null && this.damage.copy !== copy) this.damage = null;
    if (!sync) return;
    if (this.changedAt && this.changedAt.fetched !== sync.fetched) this.changedAt = null;
    const at = JSON.stringify([sync.fetched, sync.backed_up]);
    this.lastAt ??= at;
    if (sync.state === "synced" && this.lastAt !== at) this.last = null;
  }
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the page has learnt of the records it shows, beside what is read of the
// host: why a sync came to nothing, that the sign-in has ended, that the copy
// is damaged, that the records changed elsewhere. One rule for all of it: **each
// is kept with what it was learnt of, and dropped by what shows that to be over.**
//
// - **Which records:** a `Learnt` is of one lot of records, and is let go, whole,
//   as others are shown (`SyncWatch.otherRecords`).
// - **Which fetch:** each is as of when the records had last synced (`Synced`),
//   and a later read says whether they have since (`noteRead`).
// - **Which sign-in:** what was asked before the page was told of the sign-in
//   (`heard`) says nothing of that.

import { failureNeedsYou, needsSignIn, reached, type Came } from "./failures.ts";
import type { Called, Failure, Sent, SyncState } from "./host.ts";

/** When the records were last fetched, and last held everything. */
type Synced = readonly [fetched: number | null, backed_up: number | null];

/**
 * Whether the records synced between the two: they were fetched, or everything
 * was sent. Each is compared with its own, as a clock may be put back. Dropping
 * the last change waiting is no sync: it brings the second up to the first.
 */
const syncedSince = (before: Synced, now: Synced): boolean => now[0] !== before[0] || (now[1] !== before[1] && now[1] !== before[0]);

/** Why, of a call that answered nothing. */
const UNANSWERED: Failure = { kind: "unanswered", why: "" };

export class Learnt {
  private readonly called: Called;
  /** The button was pressed since all was synced: why a sync failed is said only then, but where it needs the person. */
  pressed = false;
  /** Start again was refused, as an earlier sync may still arrive, and no sync has answered since. */
  refused = false;
  /** How often the page was told of the sign-in, so that what was asked before the last can be told. */
  told = 0;
  /** Why nothing syncs until somebody signs in; what else only the person can put right, as that the records are not private; and why else the last sync came to nothing. */
  private signIn: Failure | null = null;
  private theirs: Failure | null = null;
  private last: Failure | null = null;
  /** What this version can't read, by the last sync that answered. */
  private failed: string | null = null;
  /** When the records had last synced, as last read; and as those four were learnt, null until it is next read. */
  private at: Synced | null = null;
  private learntAt: Synced | null = null;
  /** A sync found the copy damaged, which the state may not say, as of then. */
  private damage: { at: Synced | null } | null = null;
  /** When the records had last synced as they were found changed elsewhere; null where they weren't. */
  private changedAt: Synced | null = null;

  constructor(called: Called) {
    this.called = called;
  }

  get damaged(): boolean {
    return this.damage !== null;
  }

  get changed(): boolean {
    return this.changedAt !== null;
  }

  /** What the last sync came to, but that a warning it didn't settle is in the place of its own reason. */
  get came(): Sent | null {
    // Mended since, that it was damaged is no longer so.
    const last = this.last?.kind === "damaged" && !this.damage ? null : this.last;
    const not_sent = this.signIn ?? this.theirs ?? last;
    return not_sent || this.failed ? { not_sent, failed: this.failed } : null;
  }

  /** A sync came to `now`, once how things are was read after it; `isOld` where the page was told of the sign-in meanwhile. */
  answered(now: Exclude<Came, null>, isOld: boolean): void {
    const sent = now === "unanswered" ? null : now;
    const isReached = reached(now, this.called);
    if (isReached) [this.theirs, this.damage] = [null, null];
    if (isReached && !isOld) this.signIn = null;
    if (sent) this.failed = sent.failed ?? null;
    this.learn(sent ? (sent.not_sent ?? null) : UNANSWERED, isOld);
  }

  /** The page was told of the sign-in, or of the place on GitHub: why nothing can be synced; or null, as somebody has signed in, which settles nothing else. */
  heard(why: Failure | null, isSyncing: boolean): void {
    this.told += 1;
    if (why) this.learn(why);
    else this.signIn = null;
    // Not of before the fetch of a sync under way, which the next read tells of.
    if (isSyncing) this.learntAt = null;
  }

  /** Start again was refused, as an earlier sync may still arrive: said with why they disagree. */
  refusedInDoubt(): void {
    [this.refused, this.last] = [true, null];
  }

  /** The server answered, so it took the sign-in. */
  signInTaken(): void {
    this.signIn = null;
  }

  /** The records were found changed elsewhere, just as they were last read. */
  changedElsewhere(): void {
    this.changedAt = this.at;
  }

  /** Why nothing was synced. A warning stays until another is in its place, or it is settled. */
  learn(why: Failure | null, isOld = false): void {
    this.learntAt = this.at;
    this.last = why;
    if (!why || !failureNeedsYou(why, this.called)) return;
    if (why.kind === "damaged") return void (this.damage = { at: this.at });
    this.last = null;
    const isSignIn = needsSignIn(why, this.called);
    if (!isSignIn) this.theirs = why;
    if (!isOld) this.signIn = isSignIn ? why : null;
    // Of the sign-in before: tried again, it may go through.
    else if (isSignIn) this.last = UNANSWERED;
  }

  /** The state was read: what is over by it is dropped, as by another window's sync, but that something can't be read here. */
  noteRead(sync: SyncState): void {
    const now: Synced = (this.at = [sync.fetched, sync.backed_up]);
    if (this.changedAt && syncedSince(this.changedAt, now)) this.changedAt = null;
    // Fetched since, whatever became of the changes: the copy was whole, or was replaced.
    if (this.damage?.at?.[0] !== now[0]) this.damage = null;
    this.learntAt ??= now;
    const isSynced = sync.state === "synced" && syncedSince(this.learntAt, now);
    // So too was the sign-in taken. A copy that can't be read says of no fetch.
    if (isSynced || (now[0] !== null && now[0] !== this.learntAt[0])) this.signIn = null;
    if (isSynced) [this.theirs, this.last, this.learntAt] = [null, null, now];
  }
}

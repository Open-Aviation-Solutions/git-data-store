// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the page knows of its own syncs, kept for as long as it is open, and
// the icon drawn again from that and from what is read of the host. It touches
// no element, so that a Node test can go through it all.
//
// It syncs nothing by itself: only the popover's button does (`press`), and the
// application (`during`).

import { cameNeedsYou, failureNeedsYou, following, reached, type Came } from "./failures.ts";
import { readSync, type Failure, type Sent, type SyncHost, type SyncRead, type SyncState } from "./host.ts";
import { syncIcon, type SyncIcon } from "./icon.ts";

/** What only the page knows, told as it changes. */
export interface PageFacts {
  /** Whether the page was loaded with the records unread, so that they are not shown. */
  unread: boolean;
  /** Whether it is busy with a save, which a sync waits for. */
  busy: boolean;
  /** Why no sync of changes is offered just now, as a sentence, or "" (`SyncFacts.notOffered`). */
  notOffered: string;
}

/** When the records were last fetched, and last held everything. */
type Synced = readonly [fetched: number | null, backed_up: number | null];

const syncedAt = (sync: SyncState): Synced => [sync.fetched, sync.backed_up];

/**
 * Whether the records synced between the two: they were fetched, or everything
 * was sent. Each is compared with its own, as a clock may be put back. Dropping
 * the last change waiting is no sync: it brings the second up to the first.
 */
const syncedSince = (before: Synced, now: Synced): boolean => now[0] !== before[0] || (now[1] !== before[1] && now[1] !== before[0]);

export class SyncWatch {
  private readonly host: SyncHost;
  private readonly draw: (icon: SyncIcon | null, isSaid: boolean) => void;
  private page: PageFacts = { unread: false, busy: false, notOffered: "" };
  /** What was last read; null until it first is, before which nothing is drawn. */
  private read: SyncRead | null = null;
  /** The reading asked for last: an earlier one that ends after it is let go. */
  private reading: Promise<void> = Promise.resolve();
  private icon: SyncIcon | null = null;
  /** What the last sync came to, and when the records had last synced as it was over; null until that is read. */
  private came: Came = null;
  private cameAt: Synced | null = null;
  /** The button was pressed since all was synced: why a sync failed is said only then, but where it needs the person. */
  private pressed = false;
  /** Start again was refused, as an earlier sync may still arrive, and no sync has answered since. */
  private refused = false;
  /** A sync found the copy damaged, and none has fetched since: the state may not say so. */
  private damaged = false;
  /** When the records had last synced as they were found changed elsewhere; null where they weren't. */
  private changedAt: Synced | null = null;
  /** The sync under way, and whether the button asked for it. */
  private syncing: { asked: boolean } | null = null;
  /** The last sync asked for, which the next one follows; and how many there were. */
  private last: Promise<void> = Promise.resolve();
  private syncs = 0;

  constructor(host: SyncHost, draw: (icon: SyncIcon | null, isSaid: boolean) => void) {
    [this.host, this.draw] = [host, draw];
  }

  /** The page's own facts, those that changed. */
  knows(facts: Partial<PageFacts>): void {
    this.page = { ...this.page, ...facts };
    this.drawn();
  }

  /** Read how things are, and draw it, once no later reading is under way. */
  async look(): Promise<void> {
    const mine: Promise<void> = (this.reading = readSync(this.host, this.read).then((read) => {
      if (this.reading !== mine) return;
      this.read = read;
      this.noteSynced(read.sync);
      this.drawn();
    }));
    let seen;
    do await (seen = this.reading);
    while (seen !== this.reading);
  }

  /** Make a sync of the application's own, after any under way: the icon turns meanwhile, and what it came to is kept. Never rejects. */
  during(run: () => Promise<Sent>): Promise<void> {
    return this.follow(run, false);
  }

  /** Do what the button of `icon` says, as it was drawn when pressed. Over a damaged copy, only once the person has `agreed` to what it asks. */
  press(icon: SyncIcon, agreed = false): Promise<void> {
    if (!icon.action || (icon.replaces && !agreed)) return Promise.resolve();
    const { action, warns } = icon;
    if (action === "again") return warns ? this.follow(() => this.host.startAgain(warns), true, true) : Promise.resolve();
    // Mended meanwhile, as by a sync that this one waited for, there is nothing to replace.
    return this.follow(() => (icon.replaces && this.now()?.replaces ? this.host.replaceDamaged() : this.host.sync()), true);
  }

  /** What was learnt of the sign-in, or of the place on GitHub, with no sync: why nothing can be synced; or null, as that is no longer so, once somebody has signed in, say. */
  heard(why: Failure | null): void {
    const had = this.came === "unanswered" ? null : this.came;
    if (!why && !(had?.not_sent && failureNeedsYou(had.not_sent, this.host.called))) return;
    this.came = { not_sent: why, failed: had?.failed ?? null };
    this.cameAt = this.read?.sync ? syncedAt(this.read.sync) : null;
    this.drawn();
  }

  /**
   * Ask the server whether the records have changed elsewhere, and draw that.
   * When to ask is the application's. An answer of before a sync, or a save, is
   * let go. Answered, the server took the sign-in, so a warning of that goes;
   * refused, it comes.
   */
  async askElsewhere(): Promise<void> {
    const [syncs, before] = [this.syncs, this.read?.sync];
    const isOld = () => syncs !== this.syncs || this.syncing !== null;
    try {
      const changed = await this.host.changedElsewhere();
      if (isOld()) return;
      // Over a damaged copy it says that nothing changed, with the server not asked.
      if (changed || (before && before.state !== "damaged" && !this.damaged)) this.heard(null);
      if (!changed) return;
      // This device's own work, as another window's, is never "elsewhere".
      await this.look();
      const now = this.read?.sync;
      if (isOld() || !now || JSON.stringify(now) !== JSON.stringify(before)) return;
      this.changedAt = syncedAt(now);
      this.drawn();
    } catch (error) {
      console.error(error);
      const why = failureOf(error);
      if (!isOld() && why && failureNeedsYou(why, this.host.called)) this.heard(why);
    }
  }

  private follow(run: () => Promise<Sent>, asked: boolean, isAgain = false): Promise<void> {
    return (this.last = this.last.then(() => this.sync(run, asked, isAgain)));
  }

  private async sync(run: () => Promise<Sent>, asked: boolean, isAgain: boolean): Promise<void> {
    this.syncs += 1;
    this.syncing = { asked };
    this.pressed ||= asked;
    this.drawn();
    let now: Came;
    try {
      now = await run();
      this.refused = false;
    } catch (error) {
      console.error(error);
      const why = failureOf(error);
      now = why ? { not_sent: why, failed: null } : "unanswered";
      // Said with why they disagree.
      if (isAgain && why?.kind === "in_doubt") [now, this.refused] = [null, true];
    }
    const came = following(this.came, now, this.host.called);
    if (now !== null && now !== "unanswered" && now.not_sent?.kind === "damaged") this.damaged = true;
    else if (reached(now)) this.damaged = false;
    // Kept apart, so that it is no longer said once it is mended.
    this.came = came !== null && came !== "unanswered" && came.not_sent?.kind === "damaged" ? { ...came, not_sent: null } : came;
    this.cameAt = null;
    await this.look();
    this.syncing = null;
    this.drawn();
  }

  /** The state was read: what was known of before a sync since, as another window's, is no longer so, but that something can't be read here. */
  private noteSynced(sync: SyncState | null): void {
    if (!sync) return;
    const at = syncedAt(sync);
    if (this.changedAt && syncedSince(this.changedAt, at)) this.changedAt = null;
    // Fetched since, whatever waits: the copy was whole, or was replaced.
    if (this.cameAt && this.cameAt[0] !== at[0]) this.damaged = false;
    if (!this.cameAt) this.cameAt = at;
    else if (sync.state === "synced" && syncedSince(this.cameAt, at)) {
      const failed = this.came === "unanswered" ? null : (this.came?.failed ?? null);
      [this.came, this.cameAt] = [failed ? { not_sent: null, failed } : null, at];
    }
  }

  private now(): SyncIcon | null {
    const { read, came, syncing } = this;
    if (!read) return null;
    const isTaken = came === null || (came !== "unanswered" && !came.not_sent && !came.failed);
    if (read.sync?.state === "on_this_device" || (read.sync?.state === "synced" && isTaken && !syncing)) this.pressed = false;
    return syncIcon(
      {
        ...read,
        ...this.page,
        refused: this.refused || read.refused,
        damaged: this.damaged || read.damaged,
        ofOthers: !this.host.isShown(read),
        changed: this.changedAt !== null,
        syncing: syncing !== null,
        asked: !!syncing?.asked,
        came: this.pressed || cameNeedsYou(came, this.host.called) ? came : null,
      },
      this.host.called,
    );
  }

  private drawn(): void {
    if (!this.read) return;
    this.icon = this.now();
    this.draw(this.icon, !!this.icon?.leads && !!this.host.isSaid?.(this.icon.leads, this.came));
  }
}

const failureOf = (error: unknown): Failure | null => (error as { failure?: Failure | null } | null)?.failure ?? null;

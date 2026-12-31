// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the page knows of its own syncs, kept for as long as it is open, and
// the icon drawn again from that and from what is read of the host. It touches
// no element, so that a Node test can go through it all.
//
// It syncs nothing by itself: only the popover's button does (`press`), and the
// application (`during`).

import { cameNeedsYou, failureNeedsYou, needsSignIn } from "./failures.ts";
import { readSync, type Failure, type Sent, type SyncHost, type SyncRead } from "./host.ts";
import { syncIcon, type SyncIcon } from "./icon.ts";
import { Learnt } from "./learnt.ts";

/** What only the page knows, told as it changes. */
export interface PageFacts {
  /** Whether the page was loaded with the records unread, so that they are not shown. */
  unread: boolean;
  /** Whether it is busy with a save, which a sync waits for. */
  busy: boolean;
  /** Why no sync of changes is offered just now, as a sentence, or "" (`SyncFacts.notOffered`). */
  notOffered: string;
}

export class SyncWatch {
  private readonly host: SyncHost;
  private readonly draw: (icon: SyncIcon | null, isSaid: boolean) => void;
  private page: PageFacts = { unread: false, busy: false, notOffered: "" };
  /** What was last read; null until it first is, before which nothing is drawn. */
  private read: SyncRead | null = null;
  /** The reading asked for last: an earlier one that ends after it is let go. */
  private reading: Promise<void> = Promise.resolve();
  /** What was learnt, by the records that it is of (`SyncHost.whichRecords`): kept while others are shown. */
  private readonly learntOf = new Map<string | null, Learnt>();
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

  /** Other records are shown now: read how these are. No icon is shown until then. */
  otherRecords(): Promise<void> {
    this.read = null;
    this.draw(null, false);
    return this.look();
  }

  /** Read how things are, and draw it, once no later reading is under way. Never rejects. */
  async look(): Promise<void> {
    // What was read of others says nothing of how these last were.
    const last = this.read && this.isShown(this.read) ? this.read : null;
    const records = this.records();
    const mine: Promise<void> = (this.reading = readSync(this.host, last).then((read) => {
      if (this.reading !== mine) return;
      this.read = read;
      if (records === this.records() && this.isShown(read)) this.learnt(records).noteRead(read.copy, read.sync);
      this.drawn();
    }));
    let seen;
    do await (seen = this.reading);
    while (seen !== this.reading);
  }

  /** Make a sync of the application's own, of `records`, after any under way: the icon turns meanwhile, and what it came to is kept with those records, shown or not. Never rejects. */
  during(run: () => Promise<Sent>, records: string): Promise<void> {
    return this.follow(run, records, false);
  }

  /** Do what the button of `icon` says, as it was drawn when pressed; nothing, where its records are no longer shown once it has its turn. Over a damaged copy, only once the person has `agreed` to what it asks. */
  press({ action, warns, replaces }: SyncIcon, agreed = false): Promise<void> {
    if (!action || (replaces && !agreed)) return Promise.resolve();
    const records = this.records();
    if (action === "again") return warns ? this.follow(() => this.host.startAgain(warns), records, true, true) : Promise.resolve();
    // Mended meanwhile, as by a sync that this one waited for, there is nothing to replace.
    return this.follow(() => (replaces && this.now()?.replaces ? this.host.replaceDamaged(replaces.copy) : this.host.sync()), records, true);
  }

  /** What was learnt of the records shown, with no sync, as that the sign-in has ended; or null, as somebody has signed in, which is so for all records. */
  heard(why: Failure | null): void {
    if (why) this.learnt().learn(why);
    else for (const learnt of this.learntOf.values()) learnt.someoneSignedIn();
    this.drawn();
  }

  /**
   * Ask the server whether the records have changed elsewhere, and draw that.
   * When to ask is the application's. An answer of before a sync, or a save, is
   * let go.
   */
  async askElsewhere(): Promise<void> {
    // First, as an answer is told to be of before a save, or a fetch, by what was read before it.
    await this.look();
    const { syncs, read } = this;
    // What it comes to goes with these, though others are shown by then.
    const learnt = this.learnt();
    const before = learnt.known();
    const isOld = () => syncs !== this.syncs || this.syncing !== null;
    try {
      if (!(await this.host.changedElsewhere()) || isOld()) return;
      learnt.signInTaken(before);
      this.drawn();
      // This device's own work, as another window's, is never "elsewhere".
      await this.look();
      const now = this.read?.sync;
      if (isOld() || !now || JSON.stringify(now) !== JSON.stringify(read?.sync)) return;
      learnt.changedElsewhere(now.fetched);
    } catch (error) {
      console.error(error);
      const [why, { called }] = [failureOf(error), this.host];
      // Refused for the sign-in before, it says nothing of the one there is now.
      if (isOld() || !why || !failureNeedsYou(why, called) || (needsSignIn(why, called) && before.signedIn !== learnt.signedIn)) return;
      learnt.learn(why);
    }
    this.drawn();
  }

  private follow(run: () => Promise<Sent>, records: string | null, asked: boolean, isAgain = false): Promise<void> {
    const turn = async () => {
      if (!asked || (records === this.records() && this.now())) await this.sync(run, asked, isAgain, records);
    };
    return (this.last = this.last.then(turn).catch((error) => console.error(error)));
  }

  /** Make a sync by `run`, and keep what it came to with what is learnt of its `records`. */
  private async sync(run: () => Promise<Sent>, asked: boolean, isAgain: boolean, records: string | null): Promise<void> {
    const learnt = this.learnt(records);
    this.syncs += 1;
    this.syncing = { asked };
    learnt.pressed ||= asked;
    this.drawn();
    try {
      const copy = await this.copyOf(records);
      const before = learnt.known();
      let sent: Sent | null;
      try {
        sent = (await run()) ?? null;
      } catch (error) {
        console.error(error);
        const why = failureOf(error);
        sent = why && { not_sent: why, failed: null, fetched: false };
      }
      learnt.answered(sent, copy, before);
      if (isAgain && sent?.not_sent?.kind === "in_doubt") learnt.refusedInDoubt();
      // What was learnt is of before this.
      await this.look();
    } finally {
      this.syncing = null;
      this.drawn();
    }
  }

  private async copyOf(records: string | null): Promise<string | null> {
    try {
      return (await this.host.whichCopy(records)) ?? null;
    } catch (error) {
      console.error(error);
      return null;
    }
  }

  /** Which records are shown, as the host says it now; null where it can't, as for none. */
  private records(): string | null {
    return hostSays(() => this.host.whichRecords()) ?? null;
  }

  private learnt(records = this.records()): Learnt {
    const learnt = this.learntOf.get(records) ?? new Learnt(this.host.called);
    this.learntOf.set(records, learnt);
    return learnt;
  }

  private now(): SyncIcon | null {
    const { read, syncing } = this;
    const records = this.records();
    if (!read || records === null) return null;
    const learnt = this.learnt(records);
    const { came, damage } = learnt;
    if (read.sync?.state === "on_this_device" || (read.sync?.state === "synced" && !came && !syncing)) learnt.pressed = false;
    return syncIcon(
      {
        ...read,
        ...this.page,
        refused: learnt.refused || read.refused,
        damaged: damage !== null || read.damaged,
        // The question is of the copy that the damage was found in.
        copy: damage ? damage.copy : read.copy,
        ofOthers: !this.isShown(read),
        changed: learnt.changed,
        syncing: syncing !== null,
        asked: !!syncing?.asked,
        came: learnt.pressed || cameNeedsYou(came, this.host.called) ? came : null,
      },
      this.host.called,
    );
  }

  /** Draw it, if it was ever read. What the host throws of it is logged, and stops nothing. */
  private drawn(): void {
    if (!this.read) return;
    try {
      const icon = this.now();
      this.draw(icon, !!icon?.leads && !!hostSays(() => this.host.isSaid?.(icon.leads, this.learnt().came)));
    } catch (error) {
      console.error(error);
    }
  }

  private isShown(read: SyncRead): boolean {
    return !!hostSays(() => this.host.isShown(read));
  }
}

const failureOf = (error: unknown): Failure | null => (error as { failure?: Failure | null } | null)?.failure ?? null;

/** What the host says; null where it throws, as it may while one logbook is changed for another. */
function hostSays<T>(ask: () => T): T | null {
  try {
    return ask();
  } catch (error) {
    console.error(error);
    return null;
  }
}

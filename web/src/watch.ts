// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the page knows of its own syncs, kept for as long as it is open, and
// the icon drawn again from that and from what is read of the host. It touches
// no element, so that a Node test can go through it all.
//
// It syncs nothing by itself: only the popover's button does (`press`), and the
// application (`during`).

import { cameNeedsYou, failureNeedsYou, type Came } from "./failures.ts";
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
  /** What was learnt of the records shown: another as others are. */
  private learnt: Learnt;
  /** The sync under way, and whether the button asked for it. */
  private syncing: { asked: boolean } | null = null;
  /** The last sync asked for, which the next one follows; and how many there were. */
  private last: Promise<void> = Promise.resolve();
  private syncs = 0;

  constructor(host: SyncHost, draw: (icon: SyncIcon | null, isSaid: boolean) => void) {
    [this.host, this.draw, this.learnt] = [host, draw, new Learnt(host.called)];
  }

  /** The page's own facts, those that changed. */
  knows(facts: Partial<PageFacts>): void {
    this.page = { ...this.page, ...facts };
    this.drawn();
  }

  /** Other records are shown now: forget what was learnt of the last, and read how these are. No icon is shown until then. */
  otherRecords(): Promise<void> {
    [this.learnt, this.read] = [new Learnt(this.host.called), null];
    this.draw(null, false);
    return this.look();
  }

  /** Read how things are, and draw it, once no later reading is under way. Never rejects. */
  async look(): Promise<void> {
    // What was read of others says nothing of how these last were.
    const last = this.read && this.isShown(this.read) ? this.read : null;
    const mine: Promise<void> = (this.reading = readSync(this.host, last).then((read) => {
      if (this.reading !== mine) return;
      this.read = read;
      if (read.sync && this.isShown(read)) this.learnt.noteRead(read.sync);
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

  /** Do what the button of `icon` says, as it was drawn when pressed; nothing, where its records are no longer shown once it has its turn. Over a damaged copy, only once the person has `agreed` to what it asks. */
  press({ action, warns, replaces }: SyncIcon, agreed = false): Promise<void> {
    if (!action || (replaces && !agreed)) return Promise.resolve();
    if (action === "again") return warns ? this.follow(() => this.host.startAgain(warns), true, true) : Promise.resolve();
    // Mended meanwhile, as by a sync that this one waited for, there is nothing to replace.
    return this.follow(() => (replaces && this.now()?.replaces ? this.host.replaceDamaged(replaces.copy) : this.host.sync()), true);
  }

  /** What was learnt of the sign-in, or of the place on GitHub, with no sync: why nothing can be synced; or null, as somebody has signed in. */
  heard(why: Failure | null): void {
    this.learnt.heard(why, this.syncing !== null);
    this.drawn();
  }

  /**
   * Ask the server whether the records have changed elsewhere, and draw that.
   * When to ask is the application's. An answer of before a sync, or a save, is
   * let go. Answered, the server took the sign-in, so a warning of that goes;
   * refused, it comes; but neither where the page was told of the sign-in since.
   */
  async askElsewhere(): Promise<void> {
    // What it comes to is of the records shown now, and let go with them.
    const { learnt, syncs, read } = this;
    const { told } = learnt;
    const isOld = () => syncs !== this.syncs || this.syncing !== null;
    // Over no copy, or one damaged, the crate says that nothing changed, with the server not asked.
    const isAsked = () => !!read?.sync && !["none", "on_this_device", "damaged"].includes(read.sync.state) && read.damaged === false && !learnt.damaged;
    try {
      const changed = await this.host.changedElsewhere();
      if (isOld()) return;
      if (told === learnt.told && (changed || isAsked())) learnt.signInTaken();
      this.drawn();
      if (!changed) return;
      // This device's own work, as another window's, is never "elsewhere".
      await this.look();
      const now = this.read?.sync;
      if (isOld() || !now || JSON.stringify(now) !== JSON.stringify(read?.sync)) return;
      learnt.changedElsewhere();
    } catch (error) {
      console.error(error);
      const why = failureOf(error);
      if (isOld() || told !== learnt.told || !why || !failureNeedsYou(why, this.host.called)) return;
      learnt.learn(why);
    }
    this.drawn();
  }

  private follow(run: () => Promise<Sent>, asked: boolean, isAgain = false): Promise<void> {
    const { learnt } = this;
    const turn = async () => {
      if (!asked || (learnt === this.learnt && this.now())) await this.sync(run, asked, isAgain, learnt);
    };
    return (this.last = this.last.then(turn).catch((error) => console.error(error)));
  }

  /** Make a sync by `run`, and keep what it came to with what is `learnt` of the records it was asked for. */
  private async sync(run: () => Promise<Sent>, asked: boolean, isAgain: boolean, learnt: Learnt): Promise<void> {
    const { told } = learnt;
    this.syncs += 1;
    this.syncing = { asked };
    learnt.pressed ||= asked;
    this.drawn();
    try {
      let now: Exclude<Came, null>;
      let isInDoubt = false;
      try {
        now = (await run()) ?? "unanswered";
        learnt.refused = false;
      } catch (error) {
        console.error(error);
        const why = failureOf(error);
        now = why ? { not_sent: why, failed: null } : "unanswered";
        isInDoubt = isAgain && why?.kind === "in_doubt";
      }
      // First, so that what it came to is kept as of the fetch it made.
      await this.look();
      if (isInDoubt) learnt.refusedInDoubt();
      else learnt.answered(now, told !== learnt.told);
    } finally {
      this.syncing = null;
      this.drawn();
    }
  }

  private now(): SyncIcon | null {
    const { read, learnt, syncing } = this;
    if (!read) return null;
    const { came } = learnt;
    if (read.sync?.state === "on_this_device" || (read.sync?.state === "synced" && !came && !syncing)) learnt.pressed = false;
    return syncIcon(
      {
        ...read,
        ...this.page,
        refused: learnt.refused || read.refused,
        damaged: learnt.damaged || read.damaged,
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
      this.draw(icon, !!icon?.leads && hostSays(() => this.host.isSaid?.(icon.leads, this.learnt.came)));
    } catch (error) {
      console.error(error);
    }
  }

  private isShown(read: SyncRead): boolean {
    return hostSays(() => this.host.isShown(read));
  }
}

const failureOf = (error: unknown): Failure | null => (error as { failure?: Failure | null } | null)?.failure ?? null;

/** Whether the host says so: not, where it throws, as it may while one logbook is changed for another. */
function hostSays(ask: () => boolean | undefined): boolean {
  try {
    return !!ask();
  } catch (error) {
    console.error(error);
    return false;
  }
}

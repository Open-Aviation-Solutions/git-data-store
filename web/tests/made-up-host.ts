// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// A made-up host, so that the package's tests need no application: a copy whose
// saves are only numbers, and a server that can be put out of reach. The made-up
// crate answers as the crate does, for what the tests ask of it, and the host does
// just what the README's steps say.

import type { Called, Failure, Replaced, Sent, SyncHost, SyncState, Waiting, Warned } from "../src/index.ts";

export const NOTES: Called = { yours: "your notes", many: true };
export const BOOK: Called = { yours: "your book", many: false };

/** 15 December 2025, in seconds since 1970. */
export const DAY = 1765800000;

/** What the crate does over a damaged copy, and what can be known of it beforehand: a row of `from-the-crate.json`, by the crate's own test. */
export type Damage = { damage: string; state: SyncState["state"] | null; unread: string | null; waiting_unread: string | null; saves: number; commit_read: boolean; may_disconnect: string | null; replaced_by: string[] };

/** The crate's reasons for a disagreement that a call of it goes by (`from-the-crate.json` has each whole). */
const CANT_BE_READ = "the copy here can't be read";
const LAST_FETCHED_NOT_KNOWN = "where the server's branch was last fetched is not known";

/** The crate, its calls by their names there: each answers, or throws, as the crate's own code does over a copy with these facts. */
class MadeUpCrate {
  /** The saves made here and not sent. */
  saves: string[] = [];
  /** Those of them that need an answer. */
  asked: string[] = [];
  at: string | null = "made-up-commit";
  /** What the copy here is. */
  here: "repository" | "none" | "started" = "repository";
  disagreement = "";
  inDoubt = false;
  changed = false;
  /** The copy is damaged, as a save or a sync noted, though its state doesn't say so. */
  damaged = false;
  /** A file of a save that waits is damaged, which only a send, or a read of every file, comes upon. */
  saveDamaged = false;
  /** The copy is damaged as in this row. */
  row: Damage | null = null;
  /** Why the server can't be asked, or null where it can. */
  fails: Failure | null = null;
  /** Why neither the state nor what waits can be read. */
  unread: Failure | null = null;
  /** The copy is damaged as only a fetch comes upon. */
  metByFetch = false;
  /** Why `start_again` fails, whatever the copy is, once where the server's branch is is known. */
  startAgainFails = "";
  /** How often a new copy was put in the place of the one here. */
  replaced = 0;
  /** Whether an earlier damaged copy is kept, so that a later one isn't. */
  keepsEarlier = false;
  private taken: Replaced | null = null;
  private backedUp = DAY;

  protected sync_state(): SyncState {
    const { row, here } = this;
    if (this.unread || row?.unread) throw refusal(this.unread?.kind ?? row!.unread!);
    const [asks, all] = [this.asked.length, this.saves.length];
    const beside = { waiting: all - asks, in_question: asks, asks, fetched: DAY, backed_up: this.backedUp };
    if (row) return { ...beside, state: row.state!, why: `${CANT_BE_READ}, as made up` };
    if (here !== "repository") return { ...beside, state: here === "none" ? "none" : "on_this_device" };
    if (this.disagreement) return { ...beside, state: "disagreement", why: this.disagreement };
    return { ...beside, state: this.inDoubt ? "in_doubt" : asks ? "in_question" : all ? "waiting" : "synced" };
  }

  /** The ids of the saves that its `waiting` answers. */
  protected saves_waiting(): string[] {
    if (this.unread || this.row?.waiting_unread) throw refusal(this.unread?.kind ?? this.row!.waiting_unread!);
    return [...this.saves];
  }

  protected commit(): string {
    if (this.at === null || this.here === "none" || this.row?.commit_read === false) throw refusal("other");
    return this.at;
  }

  protected may_disconnect(): void {
    if (this.row?.may_disconnect) throw refusal(this.row.may_disconnect);
    if (this.here === "none") throw refusal("no_copy");
    if (this.damaged) throw refusal("damaged");
  }

  protected read_all(): void {
    if (this.saveDamaged) throw refusal("damaged");
  }

  protected refresh(): void {
    if (this.here === "started") throw refusal("no_repository");
    if (this.fails) throw Object.assign(new Error("made up"), { failure: this.fails });
    const isUnusable = this.unread || this.metByFetch || this.damaged || this.disagreement.startsWith(CANT_BE_READ) || this.row?.replaced_by.includes("refresh");
    if (this.here === "none" || isUnusable) {
      if (isUnusable) [this.replaced, this.taken] = [this.replaced + 1, { kept: !this.keepsEarlier }];
      Object.assign(this, { here: "repository", at: "made-up-commit", unread: null, damaged: false, metByFetch: false, saveDamaged: false, disagreement: "", row: null });
    }
    // It notes where the server's branch is, and nothing else of a disagreement.
    if (this.disagreement === LAST_FETCHED_NOT_KNOWN) this.disagreement = "";
    if (!this.saves.length) this.backedUp = DAY + 86_400;
    this.changed = false;
  }

  /** Answered once. */
  protected take_replaced(): Replaced | null {
    const { taken } = this;
    this.taken = null;
    return taken;
  }

  protected replay_apart(): void {
    if (this.disagreement) throw Object.assign(new Error("made up"), { failure: { kind: "disagreement", why: this.disagreement } });
    if (this.saveDamaged) {
      this.damaged = true;
      throw refusal("damaged");
    }
    this.saves = [...this.asked];
    this.inDoubt = false;
    if (!this.saves.length) this.backedUp = DAY + 86_400;
  }

  protected start_again(): void {
    if (this.inDoubt) throw refusal("in_doubt");
    if (this.disagreement === LAST_FETCHED_NOT_KNOWN) throw refusal("other");
    if (this.startAgainFails) throw refusal(this.startAgainFails);
    this.disagreement = "";
  }
}

/** The application over it, which syncs by the README's steps, and by nothing else. */
export class MadeUpHost extends MadeUpCrate implements SyncHost {
  readonly called = NOTES;
  /** What was read is of the records shown; and which those are. */
  shown = true;
  records: string | null = "made-up-notes";
  /** Each call that syncs, or leads somewhere, as it was made. */
  readonly calls: string[] = [];

  async syncState(): Promise<SyncState> {
    return this.sync_state();
  }

  async waiting(): Promise<Waiting> {
    const saves = this.saves_waiting();
    return { saves, at: this.commitOrNull(), asks: this.asked.length, in_doubt: this.inDoubt, repository: this.here !== "started", damaged: this.isNotedDamaged() };
  }

  whichRecords(): string | null {
    return this.records;
  }

  async changedElsewhere(): Promise<boolean> {
    return this.changed;
  }

  async sync(): Promise<Sent> {
    this.calls.push("sync");
    return this.synced();
  }

  async replaceDamaged(): Promise<Sent> {
    this.calls.push("replaceDamaged");
    return ["damaged", "disk"].includes(this.leftFor()?.kind ?? "") ? this.fetchedAndSent() : this.synced();
  }

  async startAgain(warned: Warned): Promise<Sent> {
    this.calls.push("startAgain");
    const why = this.leftFor();
    if (why) return { not_sent: why, failed: null, fetched: false };
    const isAsWarned = JSON.stringify([warned.saves, warned.at]) === JSON.stringify([this.saves_waiting(), this.commitOrNull()]);
    if (this.sync_state().state !== "disagreement" || !isAsWarned) throw refusal("records_changed");
    const refused = failureOf(() => this.start_again());
    if (refused && refused.kind !== "other") throw refusal(refused.kind);
    if (refused) {
      // Once it may have fetched, nothing rejects: a copy that was replaced is to be told of.
      const unfetched = failureOf(() => this.refresh());
      const again = unfetched ?? failureOf(() => this.start_again());
      if (again) return { not_sent: again, failed: null, fetched: !unfetched, replaced: this.take_replaced() };
    }
    return this.fetchedAndSent();
  }

  /** A save of the application's own, which refreshes first, and is kept here whatever became of that: to be made by `during`. */
  async save(id: string): Promise<Sent> {
    this.calls.push("save");
    const not_sent = this.leftFor() ?? failureOf(() => this.refresh());
    this.saves.push(id);
    return { not_sent, failed: null, fetched: !not_sent, replaced: this.take_replaced() };
  }

  /** `sync`, from its step 1. */
  private synced(): Sent {
    const why = this.leftFor();
    return why ? { not_sent: why, failed: null, fetched: false } : this.fetchedAndSent();
  }

  /** `sync`, from its step 2. */
  private fetchedAndSent(): Sent {
    const why = failureOf(() => this.refresh());
    if (why) return { not_sent: why, failed: null, fetched: false, replaced: this.take_replaced() };
    const not_sent = this.saves.length || this.disagreement ? failureOf(() => this.replay_apart()) : null;
    return { not_sent, failed: null, fetched: true, replaced: this.take_replaced() };
  }

  /** Why the copy is to be left as it is, by `sync`'s step 1: its state can't be read, or it is known to be damaged. */
  private leftFor(): Failure | null {
    let sync: SyncState | null = null;
    const unread = failureOf(() => (sync = this.sync_state()));
    if (unread) return unread;
    const { state, why = "" } = sync! as { state: string; why?: string };
    const isDamaged = state === "damaged" || (state === "disagreement" && why.startsWith(CANT_BE_READ)) || this.isNotedDamaged();
    return isDamaged ? { kind: "damaged", why: "made up" } : null;
  }

  private isNotedDamaged(): boolean {
    return [() => this.may_disconnect(), () => this.read_all()].some((ask) => failureOf(ask)?.kind === "damaged");
  }

  private commitOrNull(): string | null {
    let at: string | null = null;
    failureOf(() => (at = this.commit()));
    return at;
  }

  isShown(): boolean {
    return this.shown;
  }

  toProfile(): void {
    this.calls.push("toProfile");
  }

  toAnswers(): void {
    this.calls.push("toAnswers");
  }
}

/** Why a call of the crate's failed; null where it didn't. */
function failureOf(call: () => unknown): Failure | null {
  try {
    call();
    return null;
  } catch (error) {
    return (error as { failure: Failure }).failure;
  }
}

export const refusal = (kind: string) => Object.assign(new Error("made up"), { failure: { kind, why: "made up" } });

/** One with these facts. */
export const hostWith = (facts: Partial<MadeUpHost & SyncHost>): MadeUpHost => Object.assign(new MadeUpHost(), facts);

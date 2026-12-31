// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// A made-up host, so that the package's tests need no application: a copy whose
// saves are only numbers, and a server that can be put out of reach. It answers
// as the crate does, for what the tests ask of it.

import type { Called, Failure, Sent, SyncHost, SyncState, Waiting, Warned } from "../src/index.ts";

export const NOTES: Called = { yours: "your notes", many: true };
export const BOOK: Called = { yours: "your book", many: false };

/** 15 December 2025, in seconds since 1970. */
export const DAY = 1765800000;

export class MadeUpHost implements SyncHost {
  readonly called = NOTES;
  /** The saves made here and not sent. */
  saves: string[] = [];
  /** Those of them that need an answer. */
  asked: string[] = [];
  at: string | null = "made-up-commit";
  disagreement = "";
  inDoubt = false;
  changed = false;
  /** The copy is damaged, though its state doesn't say so. */
  damaged = false;
  /** Which copy is here: another once one is put in its place. */
  copy = "made-up-copy";
  /** Why a sync fails, or null where it goes through. */
  fails: Failure | null = null;
  /** Why neither the state nor what waits can be read. */
  unread: Failure | null = null;
  /** What was read is of the records shown; and which those are. */
  shown = true;
  records: string | null = "made-up-notes";
  /** Each call that syncs, or leads somewhere, as it was made. */
  readonly calls: string[] = [];
  private backedUp = DAY;

  async syncState(): Promise<SyncState> {
    this.readable();
    const [asks, all] = [this.asked.length, this.saves.length];
    const beside = { waiting: all - asks, in_question: asks, asks, fetched: DAY, backed_up: this.backedUp };
    if (this.disagreement) return { ...beside, state: "disagreement", why: this.disagreement };
    return { ...beside, state: this.inDoubt ? "in_doubt" : asks ? "in_question" : all ? "waiting" : "synced" };
  }

  async waiting(): Promise<Waiting> {
    this.readable();
    return { saves: [...this.saves], at: this.at, asks: this.asked.length, in_doubt: this.inDoubt, repository: true, damaged: this.damaged };
  }

  whichRecords(): string | null {
    return this.records;
  }

  async whichCopy(): Promise<string> {
    return this.copy;
  }

  async changedElsewhere(): Promise<boolean> {
    return this.changed;
  }

  async sync(): Promise<Sent> {
    this.calls.push("sync");
    return this.synced();
  }

  async replaceDamaged(copy: string): Promise<Sent> {
    this.calls.push("replaceDamaged");
    if (copy !== this.copy) throw refusal("copy_changed");
    // Out of reach, the damaged one is left; and one that is whole is only synced.
    if (!this.fails && (this.damaged || this.unread || this.disagreement)) [this.damaged, this.unread, this.disagreement, this.copy] = [false, null, "", `${copy}, replaced`];
    return this.synced();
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

  private synced(): Sent {
    if (this.fails) return { not_sent: this.fails, failed: null, fetched: false };
    if (this.damaged) return { not_sent: { kind: "damaged", why: "made up" }, failed: null, fetched: false };
    if (this.disagreement) return { not_sent: { kind: "disagreement", why: this.disagreement }, failed: null, fetched: true };
    this.saves = [...this.asked];
    [this.changed, this.inDoubt, this.backedUp] = [false, false, this.saves.length ? this.backedUp : DAY + 86_400];
    return { not_sent: null, failed: null, fetched: true };
  }

  async startAgain(warned: Warned): Promise<Sent> {
    this.calls.push("startAgain");
    if (this.inDoubt) throw refusal("in_doubt");
    if (JSON.stringify([warned.saves, warned.at]) !== JSON.stringify([this.saves, this.at])) throw refusal("records_changed");
    this.disagreement = "";
    return this.synced();
  }

  private readable(): void {
    if (this.unread) throw refusal(this.unread.kind);
  }
}

export const refusal = (kind: string) => Object.assign(new Error("made up"), { failure: { kind, why: "made up" } });

/** One with these facts. */
export const hostWith = (facts: Partial<MadeUpHost & SyncHost>): MadeUpHost => Object.assign(new MadeUpHost(), facts);

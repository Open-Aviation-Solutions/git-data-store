// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The rules at the top of `src/learnt.ts`, held to a second statement of them:
// over every short run of what can come, the icon says of the records shown
// just what stands. A thing stands where it was learnt since the last that
// shows it to be over, so the world below only writes down, in order, what came
// to be known; and what the server is asked shows how things were as it was asked.

import assert from "node:assert/strict";
import { mock, test } from "node:test";

import { lineText, type Called, type Sent, type SyncHost, type SyncIcon, type SyncState, type Waiting } from "../src/index.ts";
import { SyncWatch } from "../src/watch.ts";
import { NOTES, refusal } from "./made-up-host.ts";

const ENDED = { kind: "sign_in_ended", why: "x" };
const came = (kind: string | null, fetched: boolean, failed: string | null = null): Sent => ({ not_sent: kind ? { kind, why: "x" } : null, failed, fetched });

/** What came to be known: of which records, null for all; and whether a sync of this page fetched them. */
type Fact = { of: string | null; what: string; fetched?: boolean; copy?: string };

/** Two lots of records, each with a copy whose damage only a sync comes upon, and all that came to be known. */
class World implements SyncHost {
  readonly called: Called = { ...NOTES, kinds: { no_author: { says: "Say who you are.", needsYou: true } } };
  readonly facts: Fact[] = [];
  shown = "one";
  readonly copies: Record<string, { word: string; fetched: number; damaged: boolean }> = { one: { word: "one, 1", fetched: 1, damaged: false }, two: { word: "two, 1", fetched: 1, damaged: false } };
  /** What a sync that the button asks for comes to; and a new time, or word, each time. */
  next = came(null, true);
  private count = 1;
  readonly watch: SyncWatch;
  icon: SyncIcon | null = null;
  question: SyncIcon | null = null;
  /** Each copy that was replaced by this page, and the question that was agreed to. */
  readonly replaced: { word: string; damaged: boolean; asked: string }[] = [];

  constructor() {
    this.watch = new SyncWatch(this, (icon) => (this.icon = icon));
  }

  get here() {
    return this.copies[this.shown];
  }

  /** The server is asked, and it came to `sent`; then, before that is told, `meanwhile`. */
  async asked(of: string, sent: Sent, meanwhile = () => {}): Promise<Sent> {
    const copy = this.copies[of];
    if (sent.fetched) [copy.fetched, copy.damaged] = [(this.count += 1), false];
    if (sent.not_sent?.kind === "damaged") copy.damaged = true;
    this.facts.push({ of, what: sent.failed ? "unreadable" : (sent.not_sent?.kind ?? "through"), fetched: sent.fetched, copy: copy.word });
    meanwhile();
    return sent;
  }

  /** Another window fetches the records shown, or puts a new copy in the place of theirs. */
  elsewhere(what: "fetched elsewhere" | "replaced"): void {
    this.here.fetched = this.count += 1;
    if (what === "replaced") [this.here.word, this.here.damaged] = [`${this.shown}, ${this.count}`, false];
    this.facts.push({ of: this.shown, what });
  }

  hears(why: typeof ENDED | null): void {
    this.facts.push(why ? { of: this.shown, what: why.kind } : { of: null, what: "signed in" });
    this.watch.heard(why);
  }

  during(sent: Sent, meanwhile?: () => void, of = this.shown): Promise<void> {
    return this.watch.during(() => this.asked(of, sent, meanwhile), of);
  }

  async asks(answer: () => boolean, what: string, meanwhile: () => unknown = () => {}): Promise<void> {
    this.changedElsewhere = async () => (what && this.facts.push({ of: this.shown, what }), meanwhile(), answer());
    await this.watch.askElsewhere();
  }

  whichRecords = () => this.shown;
  whichCopy = async (records: string | null = this.shown) => this.copies[records!].word;
  isShown = () => true;
  toProfile = () => {};
  toAnswers = () => {};
  changedElsewhere = async () => false;
  startAgain = async () => came(null, true);
  sync = () => this.asked(this.shown, this.next);
  syncState = async (): Promise<SyncState> => ({ state: "synced", waiting: 0, in_question: 0, asks: 0, fetched: this.here.fetched, backed_up: this.here.fetched });
  waiting = async (): Promise<Waiting> => ({ saves: [], at: "x", asks: 0, in_doubt: false, repository: true, damaged: false });

  // As the README has it: the same copy, and damaged still, or nothing is replaced.
  replaceDamaged = async (asked: string): Promise<Sent> => {
    const { word, damaged } = this.here;
    if (word !== asked) return this.asked(this.shown, came("copy_changed", false));
    if (!damaged) return this.sync();
    this.replaced.push({ word, damaged, asked });
    this.elsewhere("replaced");
    return this.asked(this.shown, came(null, true));
  };
}

const refuses = () => { throw refusal("sign_in_ended"); };
const signsIn = (world: World) => () => world.hears(null);
const ends = (world: World) => () => world.hears(ENDED);
const other = (world: World) => (world.shown === "one" ? "two" : "one");

/** All that can come. */
const EVENTS: Record<string, (world: World) => unknown> = {
  "a read": (world) => world.watch.look(),
  "a sync gets through": (world) => world.during(came(null, true)),
  "a sync fetches, and nothing is taken": (world) => world.during(came("not_taken", true)),
  "a sync fetches, and something can't be read": (world) => world.during(came(null, true, "x")),
  "a sync rejects, as something can't be read": (world) => world.watch.during(async () => (await world.asked(world.shown, came(null, false, "x")), Promise.reject(refusal("replay_failed"))), world.shown),
  "a sync finds the sign-in ended": (world) => world.during(came("sign_in_ended", false)),
  "a sync finds the records public": (world) => world.during(came("repository_public", false)),
  "a sync finds no author": (world) => world.during(came("no_author", false)),
  "a sync finds the copy damaged": (world) => world.during(came("damaged", false)),
  "a sync finds the copy damaged, and another window replaces it before that is told": (world) => world.during(came("damaged", false), () => world.elsewhere("replaced")),
  "a sync is offline": (world) => world.during(came("unreachable", false)),
  "the button is pressed, offline": async (world) => ((world.next = came("unreachable", false)), await world.watch.press(world.icon!), (world.next = came(null, true))),
  "another window fetches": (world) => world.elsewhere("fetched elsewhere"),
  "another window replaces the copy": (world) => world.elsewhere("replaced"),
  "somebody signs in": (world) => world.hears(null),
  "the page is told that the sign-in ended": (world) => world.hears(ENDED),
  "it is told so while a sync gets through": (world) => world.during(came(null, true), ends(world)),
  "it is told that the records are public while a sync gets through": (world) => world.during(came(null, true), () => world.hears({ kind: "repository_public", why: "x" })),
  "somebody signs in while a sync is refused": (world) => world.during(came("sign_in_ended", false), signsIn(world)),
  "changed elsewhere": (world) => world.asks(() => true, "changed"),
  "changed elsewhere, and the sign-in ends before that is told": (world) => world.asks(() => true, "changed", ends(world)),
  "not changed elsewhere": (world) => world.asks(() => false, ""),
  "asking that is refused": (world) => world.asks(refuses, "sign_in_ended"),
  "asking that is refused, and somebody signs in before that is told": (world) => world.asks(refuses, "sign_in_ended", signsIn(world)),
  "asking that is refused, once the other logbook is shown": async (world) => (await world.asks(refuses, "sign_in_ended", () => (world.shown = other(world))), await world.watch.otherRecords()),
  "the other logbook": (world) => ((world.shown = other(world)), world.watch.otherRecords()),
  "a sync of the other logbook, not shown yet, finds its copy damaged": (world) => world.during(came("damaged", false), undefined, other(world)),
  "a sync of the other logbook, shown before that is told, finds the sign-in ended": (world) =>
    world.during(came("sign_in_ended", false), () => ((world.shown = other(world)), void world.watch.otherRecords()), other(world)),
  "Refresh asks": (world) => (world.question = world.icon!.replaces ? world.icon : world.question),
  "that question is agreed to": (world) => world.question && world.watch.press(world.question, true),
};

/** What the icon should say of the records shown, by what came to be known. */
function standing({ facts, shown }: World) {
  const at = (is: (fact: Fact) => boolean) => facts.reduce((last, fact, n) => ((fact.of ?? shown) === shown && is(fact) ? n : last), -1);
  const stands = (is: (fact: Fact) => boolean, over: (fact: Fact) => boolean) => at(is) > at(over);
  const what = (...of: string[]) => (fact: Fact) => of.includes(fact.what);
  const fetched = (fact: Fact) => !!fact.fetched;
  const [theirs, damage] = [what("repository_public", "no_author"), what("damaged")];
  return {
    ended: stands(what("sign_in_ended"), (fact) => fetched(fact) || what("signed in", "changed")(fact)),
    theirs: stands(theirs, fetched) ? facts[at(theirs)].what : null,
    damaged: stands(damage, (fact) => fetched(fact) || what("replaced")(fact)) ? facts[at(damage)].copy! : null,
    unreadable: stands(what("unreadable"), what("through")),
    changed: stands(what("changed"), (fact) => fetched(fact) || what("replaced", "fetched elsewhere")(fact)),
    // Of a sync that somebody asked for alone: whether an earlier press still counts for one that nobody did is `watch.test.ts`'s.
    offline: stands(what("unreachable"), (fact) => fact.fetched !== undefined && fact.what !== "unreachable" || what("replaced", "fetched elsewhere")(fact)),
  };
}

function check(world: World, names: string[]): void {
  const [icon, should] = [world.icon!, standing(world)];
  const says = icon.says.map(lineText);
  const all = says.join(" ");
  const isPrivate = /not private/.test(all) ? "repository_public" : /Say who you are/.test(all) ? "no_author" : null;
  const is = {
    ended: /sign-in has ended/.test(says[0]) && icon.action === null && typeof icon.says[0] !== "string",
    theirs: isPrivate,
    damaged: /is damaged/.test(all) ? (icon.replaces?.copy ?? "asked of none") : null,
    unreadable: /can’t be read by this version/.test(all),
    changed: /have changed elsewhere/.test(all),
    offline: /^You are offline/.test(icon.outcome),
  };
  const said = {
    ...should,
    // The sign-in is said in the place of these, and takes the button away.
    theirs: should.ended ? null : should.theirs,
    damaged: should.ended && should.damaged ? "asked of none" : should.damaged,
    offline: should.offline && !should.ended && !should.theirs,
  };
  if (names.includes("a sync is offline")) said.offline = is.offline;
  assert.deepEqual(is, said, names.join("; "));
  for (const { word, damaged, asked } of world.replaced) assert.ok(damaged && word === asked, names.join("; "));
}

test("over every short run of what can come, the icon says what stands, no less and no longer, and only the copy asked about is ever replaced", async () => {
  mock.method(console, "error", () => {});
  const names = Object.keys(EVENTS);
  let [runs, replaced] = [0, 0];
  const run = async (run: string[]): Promise<void> => {
    const world = new World();
    await world.watch.look();
    for (const name of run) await EVENTS[name](world);
    // As when it is come back to: what is said is as of what was last read.
    await world.watch.look();
    check(world, run);
    [runs, replaced] = [runs + 1, replaced + world.replaced.length];
  };
  for (const one of names) for (const two of names) for (const three of names) await run([one, two, three]);
  // And whatever comes between the question and its answer.
  for (const one of names) for (const two of names) await run(["a sync finds the copy damaged", "Refresh asks", one, two, "that question is agreed to"]);
  assert.equal(runs, names.length ** 3 + names.length ** 2);
  assert.ok(replaced > 0 && replaced < names.length ** 2);
});

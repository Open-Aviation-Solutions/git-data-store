// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the sync icon and its popover show, worked out from the crate's one
// sync state and from what the page knows of its own syncs. Nothing is drawn
// here. It began as pilot-training's, with pilot-logbook's cases.

import { calledIn, cameNeedsYou, cameWords, COPY_UNREAD, disagreementWords, LAST_FETCHED_NOT_KNOWN, signInEnded, type Came } from "./failures.ts";
import type { Called, Replaced, SyncRead, Warned } from "./host.ts";

/** The words of the popover's button. */
export const SYNC_BUTTON = { sync: "Sync now", again: "Start again", refresh: "Refresh" } as const;

/** Said where Start again comes while the popover is open: it is offered only after its warning, once that is opened again. */
export const START_AGAIN_REOPEN = "To start again, close this and open it again.";

/** A line of the popover: words, or the words before a link, its own, and those after: to Profile, or to the changes that need an answer (`answers`). */
export type SaysLine = string | readonly [before: string, link: string, after: string, to?: "answers"];

/** Asked before Refresh puts a new copy in the place of one that is damaged. */
export interface Replaces {
  heading: string;
  /** What becomes of what is here, and what may not be kept. */
  words: string;
  /** What is said where the person chose not to. */
  declined: string;
}

/** What the sync icon shows. */
export interface SyncIcon {
  /** Its ionicon, by name. */
  icon: "cloud-outline" | "cloud-offline-outline" | "cloud-done-outline" | "cloud-upload-outline" | "cloud-download-outline" | "sync-outline";
  /** How many changes wait to be synced, but for those that need an answer; "" for none. */
  badge: string;
  /** Its name for a screen reader, and its tooltip: the state in words. */
  name: string;
  /** Whether it turns: a sync is under way. */
  turning: boolean;
  /** Whether it needs the person: to be drawn so, and not by colour alone. Why is the first of `says`. */
  needsYou: boolean;
  /** What its popover says, a paragraph each. */
  says: SaysLine[];
  /** Where it needs the person, what the first of `says` is of: "came", what the last sync came to; the state, where that says why; or "", anything else. */
  leads: string;
  /** Its popover's button, if any. Start again is only ever beside its warning, the first of `says`. */
  action: keyof typeof SYNC_BUTTON | null;
  disabled: boolean;
  /** What the warning before Start again is of, where that is the button. */
  warns: Warned | null;
  /** What is to be asked before Refresh does anything, where it would replace a damaged copy: never pressed through without it. */
  replaces: Replaces | null;
  /** Whether a sync under way was asked for by the button: any other is not announced. */
  asked: boolean;
  /** What is said once a sync asked for is over: why it failed, which `says` holds too; "" where it didn't, or where the state says why. */
  outcome: string;
  /** That a damaged copy was replaced, which `says` holds too: said whether or not a sync was asked for, as the person may not have been; null where none was. `of` is the very answer it is of, which tells it from another in the same words. */
  tells: { words: string; of: Replaced } | null;
}

/** What the icon is drawn from: what was read of the host (`readSync`), and what the page knows of its own syncs. */
export interface SyncFacts extends SyncRead {
  /** Whether what was read is of other records than those shown (`SyncHost.isShown`), of which nothing is said. */
  ofOthers: boolean;
  /** Whether the page was loaded with the records unread, which are then not shown, nor are the changes that need an answer. */
  unread?: boolean;
  /** Whether the records have changed elsewhere since they last synced here (`changedElsewhere`); null where that isn't known, of which nothing is said. */
  changed: boolean | null;
  /** Why the host offers no sync of changes just now, as a sentence of its own, such as that the records are to be updated first; "" where it does. Refresh stays, where nothing waits or the copy is damaged. */
  notOffered?: string;
  /** Whether a sync is under way. */
  syncing: boolean;
  /** Whether it was asked for by the button. */
  asked: boolean;
  /** Whether the page is busy with a save, which a sync waits for. */
  busy: boolean;
  /** What the last sync came to, once one was asked for by its button, or where it needs the person (`cameNeedsYou`); or what is known with none tried, as that the sign-in has ended. */
  came: Came;
  /** What became of a damaged copy that a sync replaced, until the person was told (`learnt.ts`). */
  replaced?: Replaced | null;
}

/** "15 December 2026 at 9:30 am", in the device's time zone. */
const moment = new Intl.DateTimeFormat("en-AU", { dateStyle: "long", timeStyle: "short" });

const NEEDS_YOU = "Sync needs you";

/** With no repository. Disconnected, one may still have the records, and nothing says so: never "only". */
function onThisDevice(called: Called): SaysLine {
  const { Yours, are, them } = calledIn(called);
  return [`${Yours} ${are} kept on this device, and ${are} not synced with GitHub. To use ${them} across devices, connect ${them} to GitHub in your `, "Profile", "."];
}

/**
 * Why the saves waiting and the copy disagree, and the way out, which is the
 * person's to choose: Start again, whose cost is said first; or, where that
 * would be refused, to sync first: `refused` for an earlier sync in doubt, or
 * `notFound` as how the records last synced isn't known, which is said below.
 * Neither is said where neither is `offered`.
 */
function disagreed(refused: boolean, notFound: boolean, offered: boolean, called: Called): string {
  const { yours, they, them, were } = calledIn(called);
  const why = `The changes waiting on this device no longer match its copy of ${yours}, so nothing can be saved or synced.`;
  if (!offered) return why;
  if (refused) return `${why} A sync from this device may have arrived without being noted, so it can’t start again yet. Choose Sync now once you are online, then Start again.`;
  return notFound
    ? `${why} It can’t start again until it has synced. Choose Sync now once you are online, then Start again if that is offered.`
    : `${why} Start again goes back to ${yours} as ${they} ${were} last synced, and tries each change waiting here over ${them} again once ${yours} can be synced. ${NOT_KEPT}`;
}

const FITS_NO_LONGER = "One that no longer fits is asked about.";
const NOT_KEPT = `${FITS_NO_LONGER} Anything else on this device that isn’t on GitHub will not be kept.`;

/**
 * What is asked before a new copy takes a damaged one's place, with so many
 * changes `waiting` over it, null where that isn't known. GitHub may have none
 * to take, and the damaged one is then kept: never that there will be one.
 */
function replacing(waiting: number | null, called: Called): Replaces {
  const { yours, are } = calledIn(called);
  const [tries, only] = waiting !== 0 ? [`, and try ${waiting ? "each" : "any"} change waiting here over it. ${FITS_NO_LONGER}`, "anything else"] : [".", "anything"];
  return {
    heading: `Replace the damaged copy of ${yours}?`,
    words: `If ${yours} ${are} on GitHub, Refresh can take a new copy from there in its place${tries} With a new copy, ${only} on this device that isn’t on GitHub will no longer be in ${yours}. The damaged copy is kept on this device, but can’t be opened here.`,
    declined: `Not refreshed: the copy of ${yours} on this device was left as it is.`,
  };
}

/** That a damaged copy was replaced, and that it is kept, where it is: never that anything can be got out of it, as there is no way here. */
function replacedWords({ kept }: Replaced, called: Called): string {
  const { yours } = calledIn(called);
  const it = kept ? " The damaged one is kept on this device, but can’t be opened here." : "";
  return `The copy of ${yours} on this device was damaged, and a new one from GitHub was put in its place.${it}`;
}

/** Words as a line, with a link to Profile where they name it; and where they are to have one (`isSignIn`), whatever a host says in them. */
function linked(words: string, isSignIn: boolean): SaysLine {
  const [before, ...after] = words.split("Profile");
  if (after.length) return [before, "Profile", after.join("Profile")];
  return isSignIn ? [`${words} Go to your `.trimStart(), "Profile", "."] : words;
}

/** A line's words, those of its link among them. */
export const lineText = (line: SaysLine): string => (typeof line === "string" ? line : line.slice(0, 3).join(""));

/**
 * What the sync icon shows: the first that holds of not connected, syncing,
 * needs the person, changes waiting, changed elsewhere, and synced. Of what
 * needs the person, a sign-in that has ended is said first, with no button, as
 * nothing can be synced until they sign in again. Whichever
 * leads, but while it syncs, the badge is the changes to be synced, or tried
 * again; those that need an answer are named beside them, and are led to
 * wherever an answer would be taken. Null, for no icon, with no copy of the
 * records here and no changes kept; and where what was read is of other
 * records than those shown. Where the state can't be read it says that,
 * and what is known all the same, and never that the records are synced; and
 * where what a button would do can't be told, there is none.
 */
export function syncIcon(facts: SyncFacts, called: Called): SyncIcon | null {
  const { sync, stopped, before, unread = false, changed, notOffered = "", warns, repository, syncing, asked, busy, refused, came } = facts;
  const { Yours, yours, they, are, have } = calledIn(called);
  const state = sync?.state ?? "unread";
  // Those last read only where they can't be now: where they are answered says if they no longer need it.
  const asks = sync?.asks ?? facts.asks ?? before?.asks ?? 0;
  const all = sync ? sync.waiting + sync.in_question : asks;
  const waiting = all - asks;
  if (facts.ofOthers || (state === "none" && !all)) return null;
  // The two read of different records, as between two reads of a connect or a disconnect. With no copy, or one damaged, the state says nothing of a repository.
  if (repository !== null && sync && state !== "none" && state !== "damaged" && (state === "on_this_device") === repository) return null;
  const plain = { badge: "", turning: false, needsYou: false, disabled: false, warns: null, replaces: null, asked: false, outcome: "", tells: null, leads: "" };
  const notShownHere = `${Yours} could not be read, so ${they} ${are} not shown.`;
  if (state === "on_this_device") return { ...plain, icon: "cloud-offline-outline", name: "Not synced with GitHub", says: [onThisDevice(called), ...(unread ? [notShownHere] : [])], action: null };
  if (stopped) {
    const what = stopped === "connecting" ? `Connecting ${yours} to` : `Disconnecting ${yours} from`;
    return { ...plain, icon: "cloud-outline", name: NEEDS_YOU, needsYou: true, says: [[`${what} GitHub was stopped before it finished, and nothing can be saved until it has. Finish it on your `, "Profile", "."]], action: null };
  }
  const copyUnread = (sync?.state === "disagreement" && (warns?.at === null || sync.why === COPY_UNREAD)) || (!sync && facts.damaged === true);
  // As the state, the host or the last sync says it. Only Refresh, once asked about, puts a new copy in its place.
  const cameDamaged = came !== null && came !== "unanswered" && came.not_sent?.kind === "damaged";
  const damaged = state === "damaged" || copyUnread || facts.damaged === true || cameDamaged;
  // Where that isn't known, a button might replace it unasked.
  const cantTell = !damaged && (facts.damaged === null || (state === "disagreement" && !warns));
  // With no copy, Refresh takes one and keeps the changes, so nothing is asked; Sync now would be refused while an earlier sync is in doubt.
  const takes = damaged || state === "none";
  const notFound = sync?.state === "disagreement" && sync.why === LAST_FETCHED_NOT_KNOWN;
  const signedOut = signInEnded(came, called);
  const nowhere = repository === false && (takes || !sync);
  const offered: SyncIcon["action"] = nowhere ? null : takes || state === "synced" ? "refresh" : state === "disagreement" && !refused && !notFound ? "again" : "sync";
  const action: SyncIcon["action"] = cantTell || signedOut || (notOffered && offered !== "refresh") ? null : offered;
  const replaces = damaged && action ? replacing(sync ? all : null, called) : null;
  const takesNew = replaces ? ` If ${yours} ${are} on GitHub, Refresh can take a new one from there in its place.` : "";
  const held = damaged
    ? `The copy of ${yours} on this device ${copyUnread ? "can’t be read, so nothing can be saved" : "is damaged"}.${takesNew}`
    : state === "none" ? `There is no copy of ${yours} on this device, only the changes waiting to be synced.${action ? " Refresh takes one from GitHub." : ""}`
    : state === "disagreement" ? disagreed(!!refused, notFound, !!action, called) : "";
  // Under these three, or with the records unread, none can be answered; nor during a save, which an answer waits for.
  const answerable = state !== "damaged" && state !== "none" && state !== "disagreement" && !copyUnread && !unread && !busy;
  const questions = asks ? `${asks === 1 ? "1 change needs" : `${asks} changes need`} your answer.` : "";
  const answers: SaysLine = questions && answerable ? [`${questions} `, asks === 1 ? "Answer it" : "Answer them", ".", "answers"] : questions;
  const warnsOf = action === "again" ? warns : null;
  if (syncing) {
    const says = [state === "unread" ? `Syncing ${yours}…` : all ? "Syncing your changes…" : `Refreshing ${yours}…`, answers].filter(Boolean);
    return { ...plain, icon: "sync-outline", name: "Syncing", turning: true, says, action, asked, disabled: true, warns: warnsOf, replaces };
  }
  // Where the state says why, it is not said twice.
  const said = cameDamaged || (came !== null && came !== "unanswered" && came.not_sent?.kind === state);
  const why = said ? { ...came, not_sent: null } : came;
  const failed = cameWords(why, action ? SYNC_BUTTON[action] : "", called);
  // With changes not synced, a fetch alone, which moves `fetched`, synced none of them.
  const at = Math.max(state === "synced" ? (sync?.fetched ?? 0) : 0, sync?.backed_up ?? 0);
  const last = at ? `Last synced ${moment.format(at * 1000)}.` : "";
  const notShown = unread ? notShownHere + (action === "sync" || action === "refresh" ? ` ${SYNC_BUTTON[action]} tries again.` : "") : "";
  const inDoubt = state === "in_doubt" ? `A sync from this device may have arrived without being noted.${action === "sync" ? " Sync now finds out." : ""}` : "";
  const were = !sync && before ? before.waiting + before.in_question - before.asks : 0;
  const lastRead = were > 0 ? `When last read, ${were === 1 ? "1 change was" : `${were} changes were`} not synced yet.` : "";
  const whyFailed = linked(failed, signedOut);
  const needs = [signedOut ? whyFailed : "", held, notShown, !signedOut && cameNeedsYou(why, called) ? whyFailed : "", answers, inDoubt].filter(Boolean);
  const leads = !needs.length ? "" : needs[0] === whyFailed ? "came" : held && damaged && !copyUnread ? "damaged" : (held && !copyUnread) || needs[0] === inDoubt ? state : "";
  const onlyHere = !sync && nowhere && !damaged;
  const count = onlyHere ? onThisDevice(called) : !sync ? !nowhere && `It can’t be told just now whether ${yours} ${are} synced.` : waiting ? `${waiting === 1 ? "1 change is" : `${waiting} changes are`} not synced yet.` : "";
  // To be tried, they are not in the copy.
  const toTry = sync && state !== "none" ? sync.in_question - sync.asks : 0;
  const notInCopy = toTry ? `${toTry} of them can’t be shown in ${yours} yet.` : "";
  const found = sync?.state === "disagreement" && !damaged ? disagreementWords(sync.why, called) : "";
  // Where the state can't be read either, that may well last, and reloading would not mend it.
  const noButton: SaysLine = !cantTell || nowhere || signedOut ? "" : sync ? "What can be done here can’t be read just now. Reload the page." : ["What can be done here can’t be read. Your ", "Profile", " says more."];
  const tells = facts.replaced ? { words: replacedWords(facts.replaced, called), of: facts.replaced } : null;
  const rest = [tells?.words, count, notInCopy, found, lastRead, changed ? `${Yours} ${have} changed elsewhere.` : "", last, notOffered, noButton, needs.includes(whyFailed) ? "" : whyFailed];
  const says = [...needs, ...rest].filter((line): line is SaysLine => !!line);
  const counted = [
    waiting ? `${waiting === 1 ? "1 change" : `${waiting} changes`} not synced yet` : "",
    asks ? `${asks} ${waiting ? "more" : asks === 1 ? "change" : "changes"} to settle` : "",
  ].filter(Boolean).join(", ");
  const drawn = { ...plain, action, disabled: busy, warns: warnsOf, replaces, outcome: lineText(whyFailed), tells, badge: waiting ? String(waiting) : "", says, leads };
  if (needs.length) return { ...drawn, icon: "cloud-outline", name: [NEEDS_YOU, counted].filter(Boolean).join(". "), needsYou: true };
  if (onlyHere) return { ...drawn, icon: "cloud-offline-outline", name: "Not synced with GitHub" };
  if (!sync) return { ...drawn, icon: "cloud-outline", name: "Sync can’t be checked" };
  if (state === "synced" && changed) return { ...drawn, icon: "cloud-download-outline", name: "Changed elsewhere" };
  if (state === "synced") return { ...drawn, icon: "cloud-done-outline", name: "Synced", says: last ? says : ["Synced.", ...says] };
  return { ...drawn, icon: "cloud-upload-outline", name: counted || "Not synced" };
}

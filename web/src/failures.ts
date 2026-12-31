// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Why a sync came to nothing, in words, by its kind, never by its `why`; and
// why the changes and the copy disagree, which the crate gives no kind.
// Nothing here says send, fetch, git or repository, which the person need not
// know; nor what the records are, which the host says.

import type { Called, Failure, KindWords, Sent } from "./host.ts";

/** What the last sync came to: null where nothing is to be said of it, "unanswered" where the call answered nothing. */
export type Came = Sent | "unanswered" | null;

/** The words that go with what the records are called. */
export function calledIn({ yours, many }: Called) {
  const [are, were, have, they, them] = many ? ["are", "were", "have", "they", "them"] : ["is", "was", "has", "it", "it"];
  return { yours, Yours: yours.charAt(0).toUpperCase() + yours.slice(1), are, were, have, they, them };
}

/** The package's own words for a kind: the crate's, then those that signing in answers. One not here is said as a sync that could not be made. */
export function kindsWorded(called: Called): Record<string, KindWords> {
  const { yours, Yours, are, were } = calledIn(called);
  const notPrivate = { says: `${Yours} on GitHub ${are} not private, so nothing is synced. Your Profile says what to do.`, needsYou: true };
  const notKnownPrivate = { says: `It can’t be told whether ${yours} on GitHub ${are} private, so nothing is synced. Your Profile says what to do.`, needsYou: true };
  return {
    moved_on: { says: `${Yours} ${were} changed on another device meanwhile. Try again.` },
    not_taken: { says: "Your changes were not taken. Try again." },
    token_refused: { says: "Your sign-in was refused. Sign in again on your Profile.", signIn: true },
    unreachable: { says: `You are offline, or ${yours} can’t be synced just now. Check your connection, then try again.` },
    certificate: { says: `The connection’s certificate could not be checked, so ${yours} can’t be synced.` },
    // Never "try again": that would put a new copy in its place unasked (`SyncIcon.replaces`).
    damaged: { says: `The copy of ${yours} on this device is damaged, so nothing was synced.`, needsYou: true },
    disk: { says: `This device could not read or keep what it has of ${yours}. If it is full, make room on it, then try again.` },
    no_repository: { says: `There is nowhere set up to sync ${yours} with.` },
    // Said where the state doesn't say them already (`syncIcon`).
    disagreement: { says: `The changes waiting on this device no longer match its copy of ${yours}, so nothing was synced.` },
    in_doubt: { says: "A sync from this device may have arrived without being noted. Try again." },
    // Start again, refused as what is here is no longer what the person was warned of (`SyncHost.startAgain`).
    records_changed: { says: "It did not start again, as what is on this device has changed since you were told of it. Nothing was changed." },
    no_token: { says: "You are not signed in. Sign in on your Profile.", signIn: true },
    sign_in_ended: { says: "Your sign-in has ended. Sign in on your Profile.", signIn: true },
    not_kept: { says: "This device could not keep your sign-in. Sign in again on your Profile.", signIn: true },
    not_for_repository: { says: `Your sign-in is not for ${yours}. Sign in again on your Profile.`, signIn: true },
    sign_in_refused: { says: "Your sign-in could not be renewed just now. Try again later." },
    not_now: { says: "Your sign-in could not be read just now. Try again." },
    repository_public: notPrivate,
    repository_internal: notPrivate,
    visibility_not_said: notKnownPrivate,
    repository_not_listed: notKnownPrivate,
    installation_suspended: notKnownPrivate,
    installation_unreadable: notKnownPrivate,
  };
}

/** The crate's reason for a disagreement where the copy can't be read: Refresh is its way out, as for any copy that can't be. */
export const COPY_UNREAD = "the copy here can't be read, so the saves waiting here can't be checked against it";

/** Why the changes and the copy disagree, by the crate's reason (`SyncState`'s `why`), which is never shown itself; "" for one not known here. */
export function disagreementWords(why: string, called: Called): string {
  const { yours, they, were } = calledIn(called);
  switch (why) {
    case "the copy does not show the saves waiting here as they were kept":
      return `Found on this device: its copy of ${yours} doesn’t show the changes waiting here as they were saved.`;
    case "where the server's branch was last fetched is not known":
      return `Found on this device: it isn’t known how ${yours} ${were} when ${they} last synced.`;
    case "the copy shows commits that no save waiting here names":
      return `Found on this device: its copy of ${yours} has changes that are not among those waiting here.`;
    default:
      return "";
  }
}

const worded = (kind: string, called: Called): KindWords | undefined => ({ ...kindsWorded(called), ...called.kinds })[kind];

/** Whether something can't be read by this version of the application: told beside why nothing was sent (`failed`), or as why (the crate's `replay_failed`). */
const cantRead = ({ not_sent, failed }: Sent): boolean => !!failed || not_sent?.kind === "replay_failed";

/**
 * What a sync came to, where only the person can put it right: a sign-in,
 * a place on GitHub not known to be private, a damaged copy, or what this
 * version of the application can't read. Being offline is none.
 */
export const cameNeedsYou = (came: Came, called: Called): boolean =>
  came !== null && came !== "unanswered" && (cantRead(came) || kindNeedsYou(came, called));

const kindNeedsYou = ({ not_sent }: Sent, called: Called): boolean => !!not_sent && failureNeedsYou(not_sent, called);

/** Whether only the person can put a failure right. */
export function failureNeedsYou({ kind }: Failure, called: Called): boolean {
  const words = worded(kind, called);
  return !!words?.needsYou || !!words?.signIn;
}

/** Whether nothing can be synced until the person signs in again: said before anything else, with no button. */
export const signInEnded = (came: Came, called: Called): boolean =>
  came !== null && came !== "unanswered" && !!came.not_sent && !!worded(came.not_sent.kind, called)?.signIn;

/** Whether a sync that came to this fetched from the server: with no reason, or with one found only after. */
export const reached = (came: Came): boolean =>
  came !== null && came !== "unanswered" && (!came.not_sent || ["moved_on", "not_taken"].includes(came.not_sent.kind));

/**
 * What there is to say once a sync has come to `now`: that, but for a warning
 * `before` it that it doesn't settle, which stays: one that only the person
 * can put right, until the server was reached, or refused with another such;
 * and that something here can't be read, where `now` answers nothing of it.
 * That the copy is damaged is kept apart (`SyncWatch`): it neither stays here,
 * nor settles anything.
 */
export function following(before: Came, now: Came, called: Called): Came {
  const had = before === "unanswered" ? null : before;
  const sent = now === "unanswered" ? null : now;
  const isWarning = (one: Sent | null) => !!one && one.not_sent?.kind !== "damaged" && kindNeedsYou(one, called);
  const stays = isWarning(had) && !isWarning(sent) && !reached(now);
  const failed = sent ? sent.failed : (had?.failed ?? null);
  if (!stays && !failed) return now;
  return { not_sent: stays ? had!.not_sent : sent ? sent.not_sent : now && { kind: "unanswered", why: "" }, failed };
}

/**
 * What a sync came to, beside the button there is to try it again by, or with
 * none ("") where only what needs the person is said, as nothing else could be
 * done about it.
 */
export function cameWords(came: Came, button: "Sync now" | "Start again" | "Refresh" | "", called: Called): string {
  const { Yours, yours, they, are } = calledIn(called);
  const otherwise = button === "Refresh" ? `${Yours} could not be refreshed. Try again.` : "Your changes could not be synced. Try again.";
  if (came === null) return "";
  if (came === "unanswered") return button && otherwise;
  const { not_sent } = came;
  const why = not_sent && not_sent.kind !== "replay_failed" && (button || kindNeedsYou(came, called)) ? (worded(not_sent.kind, called)?.says ?? otherwise) : "";
  // Whether they are of a later version, or damaged, is not told apart, so the way on from each is said.
  const unread = called.kinds?.replay_failed?.says ??
    `Some changes, or parts of ${yours}, can’t be read by this version of the app. They may be from a later version: update the app. ` +
    `If the app is up to date, a file of ${yours} may be damaged, or have been changed by hand. If ${they} ${are} on GitHub too, ` +
    (button ? `put it right there, then choose ${button}.` : "it is to be put right there.");
  return [why, cantRead(came) ? unread : ""].filter(Boolean).join(" ");
}

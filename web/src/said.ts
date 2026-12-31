// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the popover holds as it is drawn again while it is open, and what a
// screen reader is told of the icon, and when. It touches no element: it says
// to a `Face` what to show, so that a Node test can go through it all.
//
// - **A change of the icon's name is said once**, politely, and so is a change
//   of why it needs the person, with the name; neither the first drawing, but
//   where it needs them, nor the same state drawn again, nor a sync that nobody
//   asked for. What comes while the popover is open is said inside it, as
//   nothing outside a modal dialog is heard.
// - **That a damaged copy was replaced is said once too, whoever asked for the
//   sync**, as the person may not have been asked; after what a press came to, or
//   as that is over, where it did nothing or its question was closed.
// - **Start again is only ever pressed after its warning, and is for what that
//   was of alone.** Where the button comes to be Start again while the popover
//   is open, or the warning comes to be of something else, a press meant for
//   what was there before would start again unwarned. So the button is taken
//   away until the popover is opened again, with a line that says so.
// - **A new copy is put in the place of one known to be damaged only once that was
//   asked**, and the person agreed, each time.

import type { Replaced, Warned } from "./host.ts";
import { lineText, START_AGAIN_REOPEN, SYNC_BUTTON, type Replaces, type SaysLine, type SyncIcon } from "./icon.ts";

/** What the popover shows. */
export interface PopoverShown {
  /** What it is named: as the icon is. */
  name: string;
  says: SaysLine[];
  /** The words of its button; "" for none. */
  button: string;
  disabled: boolean;
}

/** What draws it. */
export interface Face {
  /** The icon in every toolbar, hidden for null. */
  icon(icon: SyncIcon | null): void;
  popover(shown: PopoverShown): void;
  /** Close the popover. */
  close(): void;
  /** Say `words` to a screen reader: from the page, or, where the popover is open, from inside it. */
  say(words: string): void;
  sayInside(words: string): void;
  /** Focus the popover itself, unless the focus is on a link in it. */
  focusPopover(): void;
  /** Give the focus back to the popover's button, or to the popover where that is gone, if it was lost. */
  refocus(): void;
  /** Ask it in a dialog over the popover: whether the person agreed; null where the page closed it, with nothing answered. */
  ask(question: Replaces): Promise<boolean | null>;
}

export class SyncSaid {
  private readonly face: Face;
  private shown: SyncIcon | null = null;
  /** Why it needs the person is before them already (`SyncHost.isSaid`). */
  private isSaid = false;
  /** The name last said, "" before the first; and why it needed the person, "" where it didn't. */
  private named = "";
  private why = "";
  /** Each damaged copy that was replaced and is said to have been (`SyncIcon.tells`). */
  private readonly told = new WeakSet<Replaced>();
  /** Of which of these the popover has told since it opened, though the icon has turned since, or is gone. */
  private toldHere: Replaced | null = null;
  /** The popover is open, from as it begins to open until it begins to close. */
  private open = false;
  /** What its button does is under way: what it came to is said as that is over. */
  private acting = false;
  /** What the warning it opened on is of, which alone Start again is for. */
  private warned: Warned | null = null;
  /** Start again was taken away, its warning unseen, until it is opened again. */
  private withheld = false;
  /** What was said inside it was of this. */
  private insideOf = "";

  constructor(face: Face) {
    this.face = face;
  }

  /** The icon as it was last drawn. */
  get icon(): SyncIcon | null {
    return this.shown;
  }

  get isOpen(): boolean {
    return this.open;
  }

  opens(): void {
    this.open = true;
    this.warned = this.shown?.turning ? null : (this.shown?.warns ?? null);
    this.drawPopover();
  }

  /** Answers what it told of a copy that was replaced (`SyncIcon.tells`), if it did. */
  closes(): Replaced | null {
    const told = this.toldHere;
    [this.open, this.withheld, this.warned, this.toldHere] = [false, false, null, null];
    return told;
  }

  show(icon: SyncIcon | null, isSaid = false): void {
    [this.shown, this.isSaid] = [icon, isSaid];
    this.face.icon(icon);
    if (!icon) return void (this.open && this.face.close());
    // Nor is what a save under way disables said, which comes back as it was.
    if (icon.turning ? icon.asked : !icon.disabled) this.sayChange(icon);
    if (!icon.turning) {
      if (this.insideOf !== soFar(icon)) this.face.sayInside("");
      // Another warning, and the one that was read is of what is no more.
      if (JSON.stringify(icon.warns) !== JSON.stringify(this.warned)) this.warned = null;
      if (!icon.warns) this.withheld = false;
    }
    const withhold = this.open && !this.warned && !this.withheld && !!icon.warns && !icon.turning;
    // By the press that is under way, once it is over.
    const tells = icon.turning || (this.acting && !withhold) ? "" : this.tellsOnce(icon);
    if (withhold) {
      this.withheld = true;
      this.sayInside([icon.outcome, tells, lineText(icon.says[0]), START_AGAIN_REOPEN].filter(Boolean).join(" "), icon);
    } else this.sayTells(icon, tells);
    if (this.open) this.drawPopover();
    if (withhold) this.face.focusPopover();
  }

  /** The popover's button is pressed: do what it says as it is pressed, by `act`, which answers whether it did anything. Where it didn't, as other records are shown, nothing is said of it. */
  async press(act: (icon: SyncIcon, agreed: boolean) => Promise<boolean>): Promise<void> {
    const pressed = this.shown;
    if (!pressed?.action || pressed.disabled || this.acting || (pressed.action === "again" && !this.warned)) return;
    this.acting = true;
    // Emptied first, so that the same words are said again.
    this.face.sayInside("");
    let [isClosed, isDeclined, isDone] = [false, false, true];
    try {
      const isAgreed = pressed.replaces ? await this.face.ask(pressed.replaces) : false;
      isClosed = isAgreed === null;
      isDeclined = !!pressed.replaces && !isClosed && !isAgreed;
      if (!isDeclined) isDone = !isClosed && (await act(pressed, !!isAgreed));
    } finally {
      this.acting = false;
    }
    const icon = this.shown;
    if (!icon) return;
    const outcome = isDeclined ? pressed.replaces!.declined : icon.outcome;
    // Its button taken away meanwhile, why is said there, and it has the focus.
    if (this.open && this.withheld) return;
    if (isDone) {
      const tells = this.tellsOnce(icon);
      if (this.open) this.sayInside(withTold(outcome || inFull(icon), tells), icon);
      else {
        // With its name, as this takes the place of that where it is read out.
        const why = this.isSaid ? "" : outcome;
        const words = tells ? withTold(why || icon.name, tells) : why;
        if (words) this.face.say(words);
      }
      // What it held back is said all the same.
    } else this.sayTells(icon, this.tellsOnce(icon));
    if (!this.open || isClosed) return;
    this.face.refocus();
  }

  /** That a damaged copy was replaced, the first time that it is asked for; else "". */
  private tellsOnce({ tells }: SyncIcon): string {
    if (!tells || this.told.has(tells.of)) return "";
    this.told.add(tells.of);
    return tells.words;
  }

  /** Say `tells`, if anything, with the icon's name. */
  private sayTells(icon: SyncIcon, tells: string): void {
    if (!tells) return;
    if (this.open) this.sayInside(withTold(inFull(icon), tells), icon);
    else this.face.say(withTold(this.isSaid ? icon.name : inFull(icon), tells));
  }

  private sayChange(icon: SyncIcon): void {
    const why = icon.needsYou ? lineText(icon.says[0]) : "";
    const [isRenamed, isNew] = [this.named !== icon.name, this.why !== why];
    if (this.named ? isRenamed || isNew : why) {
      if (this.open && !this.acting) this.sayInside(isNew ? inFull(icon) : icon.name, icon);
      else this.face.say(isNew && !this.isSaid && !(this.acting && icon.outcome) ? inFull(icon) : icon.name);
    }
    [this.named, this.why] = [icon.name, why];
  }

  private sayInside(words: string, icon: SyncIcon): void {
    this.insideOf = soFar(icon);
    this.face.sayInside(words);
  }

  private drawPopover(): void {
    const icon = this.shown;
    if (!icon) return;
    this.toldHere = icon.tells?.of ?? this.toldHere;
    const isHeld = this.withheld && icon.action === "again";
    // Why it was refused first, as the warning may fill a small screen.
    const isWhy = (line: SaysLine) => lineText(line) === icon.outcome;
    const heldSays = [...icon.says.filter(isWhy), ...icon.says.filter((line) => !isWhy(line)), START_AGAIN_REOPEN];
    this.face.popover({
      name: icon.name,
      says: isHeld ? heldSays : icon.says,
      button: icon.action && !isHeld ? SYNC_BUTTON[icon.action] : "",
      disabled: icon.disabled,
    });
  }
}

const soFar = ({ name, outcome }: SyncIcon): string => JSON.stringify([name, outcome]);

/** What is said, a sentence of its own, and then that a damaged copy was replaced. */
const withTold = (words: string, tells: string): string => (tells ? `${words.replace(/\.$/, "")}. ${tells}` : words);

/** Its name, with why it needs the person, where it does. */
const inFull = ({ name, needsYou, says }: SyncIcon): string => (needsYou ? `${name}. ${lineText(says[0])}` : name);

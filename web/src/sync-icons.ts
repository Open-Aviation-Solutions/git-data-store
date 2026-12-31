// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The sync icon as drawn: an icon-only button, the last in each toolbar it is
// put in, whose icon says the state, and one popover for them all, which says
// the rest. It began as pilot-training's. What it shows is `icon.ts`'s, from
// what `watch.ts` keeps; what is said to a screen reader, and when, `said.ts`'s.
//
// - **Ionic is the application's**, a peer dependency: its elements are used by
//   their names, and nothing of it is imported, so that the application
//   defines them, with the icons, as it does its own (README).
// - **The button's name says the state in words**: its own text, visually
//   hidden, not an `aria-label`, which Ionic copies into its native button once
//   and never again; and `title`, as its tooltip. The icon, the badge and the
//   mark are hidden from a screen reader.
// - **The popover's button is kept as it is drawn again**, so that it keeps the
//   focus, or is given it back once it is no longer disabled.

import type { Failure, Sent, SyncHost } from "./host.ts";
import type { Replaces, SaysLine, SyncIcon } from "./icon.ts";
import { SyncSaid, type PopoverShown } from "./said.ts";
import { SyncWatch, type PageFacts } from "./watch.ts";

type Popover = HTMLElement & { present(event?: Event): Promise<void>; dismiss(): Promise<boolean> };
type Alert = HTMLElement & { present(): Promise<void>; dismiss(): Promise<boolean>; onDidDismiss(): Promise<{ role?: string }> };
type Button = HTMLElement & { disabled: boolean };

/** Ionic's elements that this uses, which the application defines. */
const ELEMENTS = ["ion-alert", "ion-button", "ion-buttons", "ion-icon", "ion-popover"];

export class SyncIcons {
  private readonly watch: SyncWatch;
  private readonly said = new SyncSaid({
    icon: (icon) => this.drawBars(icon),
    popover: (shown) => this.drawPopover(shown),
    close: () => this.close(),
    say: (words) => void (this.outside.textContent = words),
    sayInside: (words) => void (this.inside.textContent = words),
    focusPopover: () => void (this.says.contains(document.activeElement) || this.dialog().focus()),
    refocus: () => this.isFocusLost() && this.refocus(),
    ask: (question) => this.ask(question),
  });
  private readonly popup: Popover;
  private readonly says = make("div");
  private readonly words = make("span");
  private readonly action = make("ion-button", { size: "small", fill: "outline", hidden: "" }, this.words) as Button;
  private readonly inside = make("p", { class: "gds-sync-hidden", role: "status" });
  private readonly outside = make("p", { class: "gds-sync-hidden", role: "status" });
  /** The buttons drawn, each for as long as anything holds it: one not on the page may yet be put there. */
  private bars: WeakRef<HTMLElement>[] = [];
  private shown: SyncIcon | null = null;
  private question: Alert | null = null;
  /** Its button had the focus as it was disabled. */
  private hasLostFocus = false;

  /** Put the icon in each of `toolbars`, which stay for as long as the page does. Hidden until `look` has first read how things are. */
  constructor(host: SyncHost, toolbars: Iterable<HTMLElement> = []) {
    const missing = ELEMENTS.filter((name) => !customElements.get(name));
    if (missing.length) throw new Error(`define ${missing.join(", ")} before the sync icon is made`);
    this.watch = new SyncWatch(host, (icon, isSaid) => this.said.show(icon, isSaid));
    // Before 9.1, Ionic gives a popover no role of its own.
    this.popup = make("ion-popover", { class: "gds-sync-popover", role: "dialog" }, make("div", { class: "gds-sync-says" }, this.says, this.action, this.inside)) as unknown as Popover;
    root().append(this.popup, this.outside);
    this.popup.addEventListener("ionPopoverWillPresent", () => {
      this.said.opens();
      // Another window may have saved or synced since.
      void this.watch.look();
    });
    this.popup.addEventListener("ionPopoverWillDismiss", () => {
      this.hasLostFocus = false;
      this.said.closes();
      this.watch.popoverClosed(this.said.icon);
    });
    this.popup.addEventListener("ionPopoverDidDismiss", () => {
      this.says.replaceChildren();
      this.inside.textContent = "";
    });
    this.action.addEventListener("click", () => void this.said.press(this.watch.pressed()));
    this.says.addEventListener("click", (event) => {
      if (!(event.target instanceof HTMLAnchorElement)) return;
      event.preventDefault();
      const isAnswers = event.target.dataset.to === "answers";
      // The popover, and the entry it may have in the history, go first.
      void this.popup.dismiss().then(() => (isAnswers ? host.toAnswers() : host.toProfile()));
    });
    for (const toolbar of toolbars) this.addTo(toolbar);
  }

  /** Put the icon last in `toolbar`, drawn as the others are, whether that is on the page yet or not. */
  addTo(toolbar: HTMLElement): HTMLElement {
    const button = make(
      "ion-button",
      { class: "gds-sync" },
      make("ion-icon", { slot: "icon-only", "aria-hidden": "true" }),
      make("span", { class: "gds-sync-badge", "aria-hidden": "true" }),
      make("ion-icon", { class: "gds-sync-mark", name: "alert-circle", "aria-hidden": "true" }),
      make("span", { class: "gds-sync-name gds-sync-hidden" }),
    );
    button.addEventListener("click", (event) => void this.popup.present(event));
    const bar = make("ion-buttons", { class: "gds-sync-bar", slot: "end" }, button);
    toolbar.append(bar);
    this.bars = [...this.bars.filter((each) => each.deref()), new WeakRef(bar)];
    drawBar(bar, this.shown);
    return bar;
  }

  /** Read how things are, and draw it: as the page starts, after each save, and as it is come back to. */
  look(): Promise<void> {
    return this.watch.look();
  }

  /** Other records are shown now, as one logbook is changed for another: read how these are, with no icon until then. What was learnt of the last is kept, for when they are shown again. */
  otherRecords(): Promise<void> {
    return this.watch.otherRecords();
  }

  /** Make a sync of the application's own (`run`), of `records` (the word that `SyncHost.whichRecords` has for them, shown yet or not), after any under way, with the icon turning meanwhile; and so too the taking of a copy, or a connect, which fetched. As `SyncHost.sync`, it must leave a copy known to be damaged as it is. */
  during(run: () => Promise<Sent>, records: string): Promise<void> {
    return this.watch.during(run, records);
  }

  /** What only the page knows, as it changes. */
  knows(facts: Partial<PageFacts>): void {
    this.watch.knows(facts);
  }

  /** What was learnt of the sign-in with no sync: a failure, as that it has ended; or null, after every sign-in, in every open window, however the icon came to know that the last had ended. */
  heard(why: Failure | null): void {
    this.watch.heard(why);
  }

  /** Ask the server whether the records have changed elsewhere, and draw that. */
  askElsewhere(): Promise<void> {
    return this.watch.askElsewhere();
  }

  /** Whether the popover is open. */
  get isOpen(): boolean {
    return this.said.isOpen;
  }

  /** Close the popover, and what is asked over it: as the records shown are gone, say. */
  close(): void {
    void this.question?.dismiss();
    // One not yet presented, which Ionic doesn't dismiss, is then not to be (`ask`).
    this.question = null;
    void this.popup.dismiss();
  }

  private drawBars(icon: SyncIcon | null): void {
    this.shown = icon;
    for (const each of this.bars) {
      const bar = each.deref();
      if (bar) drawBar(bar, icon);
    }
  }

  private drawPopover({ name, says, button, disabled }: PopoverShown): void {
    this.dialog().setAttribute("aria-label", name);
    const focused = document.activeElement;
    const [isOnButton, isOnLink] = [focused === this.action, this.says.contains(focused)];
    const lines = says.map((line) => make("p", {}, ...parts(line)));
    // Left alone where nothing has changed, for a link in it that has the focus.
    if (lines.map((line) => line.outerHTML).join("") !== this.says.innerHTML) this.says.replaceChildren(...lines);
    this.action.hidden = !button;
    // Its words are a span's: Stencil patches an Ionic element's own `textContent`.
    this.words.textContent = button;
    this.action.disabled = disabled;
    // The browser may say still that what is hidden now has it.
    const isGone = isOnButton ? !button : isOnLink && !focused!.isConnected;
    if (isOnButton && disabled) this.hasLostFocus = true;
    if (!isGone && (!this.hasLostFocus || (disabled && button))) return;
    this.hasLostFocus = false;
    if (isGone || this.isFocusLost()) this.refocus(isOnLink);
  }

  /** What is the dialog to a screen reader: from Ionic 9.1 on an element inside the popover, which takes a name the popover has only as it is first drawn; before, the popover itself, by the role it was made with. */
  private dialog(): HTMLElement {
    return this.popup.shadowRoot?.querySelector<HTMLElement>('[role="dialog"]') ?? this.popup;
  }

  private isFocusLost(): boolean {
    return [document.body, this.popup, null].includes(document.activeElement as HTMLElement | null);
  }

  /** Focus the popover's button; or, where that is gone or disabled, or for the focus that a link had (`toLink`), a link in it; or else the popover. */
  private refocus(toLink = false): void {
    const canPress = !this.action.hidden && !this.action.disabled;
    const link = this.says.querySelector("a");
    if (canPress && !(toLink && link)) void focusButton(this.action);
    else (link ?? this.dialog()).focus();
  }

  private async ask({ heading, words }: Replaces): Promise<boolean | null> {
    const buttons = [{ text: "Cancel", role: "cancel" }, { text: "Refresh", role: "destructive" }];
    // Ionic takes it out of the page again once it has closed.
    const alert = (this.question = Object.assign(document.createElement("ion-alert") as Alert, { header: heading, message: words, buttons }));
    root().append(alert);
    await frame();
    if (this.question !== alert) return alert.remove(), null;
    await alert.present();
    const { role } = await alert.onDidDismiss();
    // Closed by the page (`close`), nothing was answered.
    if (this.question !== alert) return null;
    this.question = null;
    return role === "destructive";
  }
}

const root = (): Element => document.querySelector("ion-app") ?? document.body;

const frame = (): Promise<unknown> => new Promise((done) => requestAnimationFrame(done));

function make(tag: string, attributes: Record<string, string> = {}, ...children: (Node | string)[]): HTMLElement {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) element.setAttribute(name, value);
  element.append(...children);
  return element;
}

function drawBar(bar: HTMLElement, icon: SyncIcon | null): void {
  bar.hidden = !icon;
  if (!icon) return;
  const find = (selector: string) => bar.querySelector<HTMLElement>(selector)!;
  const [button, badge] = [find(".gds-sync"), find(".gds-sync-badge")];
  button.title = icon.name;
  button.classList.toggle("gds-sync-turning", icon.turning);
  button.classList.toggle("gds-sync-needs-you", icon.needsYou);
  find("ion-icon").setAttribute("name", icon.icon);
  find(".gds-sync-mark").hidden = !icon.needsYou;
  find(".gds-sync-name").textContent = icon.name;
  [badge.textContent, badge.hidden] = [icon.badge, !icon.badge];
}

/** A line's parts: its words, or those around its link. */
const parts = (line: SaysLine): (string | Node)[] =>
  typeof line === "string" ? [line] : [line[0], make("a", { href: "#", "data-to": line[3] ?? "profile" }, line[1]), line[2]];

/** Focus an `ion-button`, by the button it draws in itself, which is disabled still for a frame or so after it was. */
async function focusButton(button: Button): Promise<void> {
  for (let frames = 0; frames < 10; frames += 1) {
    const inner = button.shadowRoot?.querySelector("button");
    if (inner && !inner.disabled) return inner.focus();
    await frame();
  }
}

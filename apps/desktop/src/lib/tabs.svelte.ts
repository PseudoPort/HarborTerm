import type { Host, Question, Size, Status, Step } from "./api";
import { vpns } from "./vpns.svelte";

let lastId = 0;

export function newTabId(): number {
  return ++lastId;
}

/** The VPN that leads to this host, as far as we know. */
export function vpnOf(host: Host | null, step: Step | null): number | null {
  if (step) return step.kind === "direct" ? null : step.vpn;
  return vpns.behind.get(host?.id ?? 0) ?? null;
}

/** What the rest of the app can ask of a terminal. */
export interface Controls {
  focus(): void;
  copy(): void;
  search(): void;
}

export class Pane {
  readonly id = ++lastId;
  /** Nothing for a terminal on this computer. */
  readonly host: Host | null;
  readonly name: string;
  status = $state<Status>({ kind: "connecting" });
  question = $state<Question | null>(null);
  /** The last one that the app has told us about. */
  step = $state<Step | null>(null);
  vpn = $derived.by(() => vpnOf(this.host, this.step));
  size = $state<Size | null>(null);
  /** When the status last changed. */
  since = $state(Date.now());
  controls: Controls | null = null;

  constructor(host: Host | null) {
    this.host = host;
    this.name = host?.name ?? "This computer";
  }
}

/** Two halves, side by side or one above the other. */
export class Split {
  readonly id = ++lastId;
  readonly direction: "right" | "down";
  first: Layout = $state()!;
  second: Layout = $state()!;
  /** How much the first one gets. */
  share = $state(0.5);

  constructor(direction: "right" | "down", first: Layout, second: Layout) {
    this.direction = direction;
    this.first = first;
    this.second = second;
  }
}

export type Layout = Pane | Split;

/** Parts of the whole, from 0 to 1. */
export interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface Places {
  panes: { pane: Pane; box: Box }[];
  splits: { split: Split; box: Box }[];
}

export class Tab {
  readonly id = ++lastId;
  layout: Layout = $state()!;
  active: Pane = $state()!;
  /**
   * A flat list, so that a terminal stays the same element when the layout
   * around it changes.
   */
  places = $derived(place(this.layout));

  constructor(host: Host | null) {
    const pane = new Pane(host);
    this.layout = pane;
    this.active = pane;
  }

  /** Opens the same host next to the active pane. */
  split(direction: "right" | "down") {
    const pane = new Pane(this.active.host);
    this.layout = replace(this.layout, this.active, (old) => new Split(direction, old, pane))!;
    this.active = pane;
  }

  /** Returns false when nothing is left. */
  close(pane: Pane): boolean {
    const rest = replace(this.layout, pane, () => null);
    if (!rest) return false;
    this.layout = rest;
    const [first] = this.places.panes;
    if (this.active === pane && first) this.active = first.pane;
    return true;
  }

  move(direction: "left" | "right" | "up" | "down") {
    const from = this.places.panes.find(({ pane }) => pane === this.active)!.box;
    const sideways = direction === "left" || direction === "right";
    const sign = direction === "left" || direction === "up" ? -1 : 1;
    const along = (box: Box) => (sideways ? box.left + box.width / 2 : box.top + box.height / 2);
    const across = (box: Box) => (sideways ? box.top + box.height / 2 : box.left + box.width / 2);
    const distance = (box: Box) =>
      Math.abs(along(box) - along(from)) + 2 * Math.abs(across(box) - across(from));
    const [next] = this.places.panes
      .filter(({ box }) => (along(box) - along(from)) * sign > 0.001)
      .sort((a, b) => distance(a.box) - distance(b.box));
    if (next) this.active = next.pane;
  }
}

function replace(
  layout: Layout,
  pane: Pane,
  change: (pane: Pane) => Layout | null,
): Layout | null {
  if (layout instanceof Pane) return layout === pane ? change(layout) : layout;
  const first = replace(layout.first, pane, change);
  const second = replace(layout.second, pane, change);
  if (!first || !second) return first ?? second;
  layout.first = first;
  layout.second = second;
  return layout;
}

function place(
  layout: Layout,
  box: Box = { left: 0, top: 0, width: 1, height: 1 },
): Places {
  if (layout instanceof Pane) return { panes: [{ pane: layout, box }], splits: [] };
  const { share } = layout;
  const [one, two] =
    layout.direction === "right"
      ? [
          { ...box, width: box.width * share },
          { ...box, left: box.left + box.width * share, width: box.width * (1 - share) },
        ]
      : [
          { ...box, height: box.height * share },
          { ...box, top: box.top + box.height * share, height: box.height * (1 - share) },
        ];
  const first = place(layout.first, one);
  const second = place(layout.second, two);
  return {
    panes: [...first.panes, ...second.panes],
    splits: [{ split: layout, box }, ...first.splits, ...second.splits],
  };
}
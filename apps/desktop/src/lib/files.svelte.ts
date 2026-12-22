import type { Host, Question, Step, Transfer } from "./api";
import { clock } from "./clock.svelte";
import { newTabId, vpnOf } from "./tabs.svelte";

/** The speed is an average of this many milliseconds. */
const WINDOW = 3000;

/** The files of one host, next to the ones on this computer. */
export class FilesTab {
  readonly id = newTabId();
  readonly host: Host;
  question = $state<Question | null>(null);
  step = $state<Step | null>(null);
  vpn = $derived.by(() => vpnOf(this.host, this.step));
  transfers = $state<Transfer[]>([]);
  /** Goes up when something new has arrived there. */
  arrived = $state({ upload: 0, download: 0 });
  private samples = new Map<number, { time: number; sent: number }[]>();

  constructor(host: Host) {
    this.host = host;
  }

  /** What is not on the other side yet. */
  unfinished = $derived(
    this.transfers.filter(({ state }) => state.kind !== "done" && state.kind !== "skipped"),
  );

  show(transfer: Transfer) {
    const index = this.transfers.findIndex(({ id }) => id === transfer.id);
    if (index < 0) this.transfers.push(transfer);
    else this.transfers[index] = transfer;
    if (transfer.state.kind === "running") {
      const now = Date.now();
      const samples = this.samples.get(transfer.id) ?? [];
      samples.push({ time: now, sent: transfer.sent });
      this.samples.set(
        transfer.id,
        samples.filter(({ time }) => now - time <= WINDOW),
      );
    } else {
      this.samples.delete(transfer.id);
    }
    if (transfer.state.kind === "done") this.arrived[transfer.direction]++;
  }

  remove(id: number) {
    this.samples.delete(id);
    this.transfers = this.transfers.filter((transfer) => transfer.id !== id);
  }

  /** Bytes per second, once there is something to compare. */
  speed(transfer: Transfer): number | null {
    if (transfer.state.kind !== "running") return null;
    const samples = this.samples.get(transfer.id);
    const [first, last] = [samples?.at(0), samples?.at(-1)];
    if (!first || !last || last.time - first.time < 500) return null;
    // Without news, it gets slower.
    const time = Math.max(clock.now, last.time) - first.time;
    return ((last.sent - first.sent) / time) * 1000;
  }
}

const units = ["B", "KB", "MB", "GB", "TB"];

export function size(bytes: number): string {
  let unit = 0;
  while (bytes >= 999.5 && unit < units.length - 1) {
    bytes /= 1000;
    unit++;
  }
  return `${unit > 0 && bytes < 9.95 ? bytes.toFixed(1) : Math.round(bytes)} ${units[unit]}`;
}

const day = new Intl.DateTimeFormat("en-GB", { day: "2-digit", month: "short" });
const time = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit" });

export function date(seconds: number | null): string {
  if (seconds === null) return "";
  const date = new Date(seconds * 1000);
  const year = date.getFullYear();
  const isRecent = year === new Date().getFullYear();
  return `${day.format(date)} ${isRecent ? time.format(date) : year}`;
}

import * as api from "./api";
import { clock } from "./clock.svelte";

export const protocols: Record<api.Protocol, string> = {
  anyConnect: "Cisco AnyConnect",
  globalProtect: "GlobalProtect",
  fortinet: "Fortinet",
  pulse: "Pulse Secure",
  juniper: "Juniper",
  f5: "F5",
  array: "Array",
};

/** In seconds, before the gateway ends a session. */
const WARN_BEFORE = 15 * 60;

const OFF: api.VpnReport = {
  state: "off",
  renewing: false,
  problem: null,
  steps: [],
  session: null,
  log: [],
};

/** What the app says about one VPN. */
type News = Omit<Extract<api.VpnEvent, { kind: "vpn" }>, "kind" | "vpn">;

class Vpns {
  list = $state.raw<api.VpnProfile[]>([]);
  /** The VPN of each saved host that is behind one. */
  behind = $state.raw(new Map<number, number>());
  problem = $state("");
  private news = $state<Record<number, News>>({});

  /** Starts to listen. The page does that once. */
  async start() {
    await this.load();
    try {
      await api.watchVpns((event) => {
        if (event.kind === "changed") void this.load();
        else this.news[event.vpn] = event;
      });
    } catch (error) {
      this.problem = String(error);
    }
  }

  async load() {
    try {
      this.list = await api.listVpns();
      this.behind = new Map(await api.hostsBehindVpns());
    } catch (error) {
      this.problem = String(error);
    }
  }

  async save(vpn: api.VpnProfile): Promise<api.VpnProfile> {
    const saved = await api.saveVpn(vpn);
    await this.load();
    return saved;
  }

  async delete(id: number) {
    await api.deleteVpn(id);
    delete this.news[id];
    await this.load();
  }

  find(id: number | null): api.VpnProfile | undefined {
    return this.list.find((vpn) => vpn.id === id);
  }

  name(id: number): string {
    return this.find(id)?.name ?? "deleted";
  }

  report(id: number): api.VpnReport {
    return this.news[id]?.report ?? OFF;
  }

  question(id: number): api.VpnQuestion | null {
    return this.news[id]?.question ?? null;
  }

  ports(id: number): News["ports"] {
    return this.news[id]?.ports ?? [];
  }

  answer(id: number, answer: api.Answer | null) {
    const question = this.question(id);
    if (question) void api.answerVpn(id, question.question, answer);
  }

  /** Also while the tunnel is down for a moment. */
  isOn(id: number): boolean {
    return this.report(id).session !== null;
  }

  /** Seconds until the gateway ends the session. */
  timeLeft(id: number): number | null {
    const until = this.report(id).session?.until;
    return until ? Math.max(0, until - clock.now / 1000) : null;
  }

  /** The ones that need a new sign-in soon. */
  endingSoon = $derived(
    this.list.filter(({ id, warn }) => {
      const left = id === null ? null : this.timeLeft(id);
      return warn && left !== null && left < WARN_BEFORE;
    }),
  );
}

export const vpns = new Vpns();

export function duration(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  if (minutes < 1) return "less than a minute";
  const hours = Math.floor(minutes / 60);
  return hours > 0 ? `${hours} h ${minutes % 60} min` : `${minutes} min`;
}

const clockTime = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit" });

export function time(seconds: number): string {
  return clockTime.format(seconds * 1000);
}

export function isToday(seconds: number): boolean {
  return new Date(seconds * 1000).toDateString() === new Date(clock.now).toDateString();
}

const count = (number: number, one: string, many: string) => `${number} ${number === 1 ? one : many}`;

/** One line of the log, as a sentence. */
export function explain(entry: api.VpnLogEntry): string {
  switch (entry.kind) {
    case "signedIn":
      return "Signed in.";
    case "disconnected":
      return "Disconnected.";
    case "ended":
      return `Ended, because ${entry.problem}.`;
    case "back": {
      const cause = {
        sleep: "The computer woke up.",
        network: "The network changed.",
        unknown: "The connection dropped.",
      }[entry.cause];
      const open = count(entry.streams, "connection", "connections");
      const seconds = Math.max(1, entry.seconds);
      return `${cause} Back in ${count(seconds, "second", "seconds")}, ${open} kept open.`;
    }
  }
}

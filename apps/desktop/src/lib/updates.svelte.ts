import * as api from "./api";
import { settings } from "./settings.svelte";

type State =
  | { kind: "unknown" }
  | { kind: "looking" }
  | { kind: "newest" }
  | { kind: "found"; version: string; notes: string }
  /** A number from 0 to 1. */
  | { kind: "installing"; version: string; done: number };

class Updates {
  app = $state.raw<api.About | null>(null);
  now = $state.raw<State>({ kind: "unknown" });
  problem = $state("");

  /** Without an internet connection, nobody has to hear about it at the start. */
  async start() {
    try {
      this.app = await api.about();
    } catch (error) {
      this.problem = String(error);
    }
    if (!this.app?.canUpdate || !settings.now.lookForUpdates) return;
    await this.look();
    this.problem = "";
  }

  async look() {
    this.problem = "";
    this.now = { kind: "looking" };
    try {
      const found = await api.lookForUpdate();
      this.now = found ? { kind: "found", ...found } : { kind: "newest" };
    } catch (error) {
      this.now = { kind: "unknown" };
      this.problem = String(error);
    }
  }

  /** The app starts again after that, so only a problem comes back. */
  async install() {
    const before = this.now;
    if (before.kind !== "found") return;
    const { version } = before;
    this.problem = "";
    this.now = { kind: "installing", version, done: 0 };
    try {
      await api.installUpdate((done) => (this.now = { kind: "installing", version, done }));
    } catch (error) {
      this.now = before;
      this.problem = String(error);
    }
  }
}

export const updates = new Updates();

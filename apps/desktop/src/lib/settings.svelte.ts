import * as api from "./api";

/** In pixels. The app has the same limits. */
export const textSizes = { smallest: 8, normal: 13, biggest: 32 };

class Settings {
  now = $state.raw<api.Settings>({
    theme: "system",
    textSize: textSizes.normal,
    keptLines: 10_000,
    lookForUpdates: true,
  });
  problem = $state("");
  private calls = 0;

  async load() {
    await this.keep(api.loadSettings());
  }

  /** Every change counts at once, so there is no button to save them. */
  async change(change: Partial<api.Settings>) {
    const next = { ...this.now, ...change };
    const { smallest, biggest } = textSizes;
    next.textSize = Math.min(biggest, Math.max(smallest, Math.round(next.textSize)));
    this.now = next;
    await this.keep(api.saveSettings(this.now));
  }

  private async keep(answer: Promise<api.Settings>) {
    const call = ++this.calls;
    try {
      const settings = await answer;
      // An older answer would take back what the person has changed since.
      if (call === this.calls) this.now = settings;
      this.problem = "";
    } catch (error) {
      this.problem = String(error);
    }
  }
}

export const settings = new Settings();

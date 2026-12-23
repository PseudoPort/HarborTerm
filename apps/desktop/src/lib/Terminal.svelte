<script lang="ts">
  import { FitAddon } from "@xterm/addon-fit";
  import { SearchAddon } from "@xterm/addon-search";
  import { Unicode11Addon } from "@xterm/addon-unicode11";
  import { Terminal } from "@xterm/xterm";
  import "@xterm/xterm/css/xterm.css";
  import { onMount } from "svelte";
  import * as api from "./api";
  import { clock } from "./clock.svelte";
  import Icon from "./Icon.svelte";
  import QuestionCard from "./QuestionCard.svelte";
  import { settings } from "./settings.svelte";
  import { actionOf, isMac } from "./shortcuts";
  import type { Pane } from "./tabs.svelte";
  import { vpns } from "./vpns.svelte";
  import WayCard from "./WayCard.svelte";

  let {
    pane,
    active,
    visible,
    onactivate,
    onclose,
  }: {
    pane: Pane;
    active: boolean;
    visible: boolean;
    onactivate: () => void;
    onclose: () => void;
  } = $props();

  /** Drawn bytes that we save up before we tell the host side. */
  const REPORT_AFTER = 64 * 1024;

  // A lost program may have left the terminal in a mode of its own: a second
  // screen, mouse reports, marked pastes, a hidden cursor. Leaving the second
  // screen moves the cursor to its saved place, so save it first. Without a
  // second screen it would jump to the top and cover the old text.
  const NORMAL_MODE =
    "\x1b7\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1006l\x1b[?2004l\x1b[!p\x1b[?25h\r\n";

  const theme = {
    background: "#161e28",
    foreground: "#dbe4ee",
    cursor: "#dbe4ee",
    cursorAccent: "#161e28",
    selectionBackground: "#3d5674",
    black: "#2b3847",
    red: "#f28b8b",
    green: "#93d6ad",
    yellow: "#f0bd6f",
    blue: "#93c9f2",
    magenta: "#d3a6ea",
    cyan: "#84d6d6",
    white: "#dbe4ee",
    brightBlack: "#8291a5",
    brightRed: "#ffa8a8",
    brightGreen: "#b1ebc7",
    brightYellow: "#ffd592",
    brightBlue: "#b3dcfb",
    brightMagenta: "#e6c4f7",
    brightCyan: "#a8ecec",
    brightWhite: "#ffffff",
  };

  let waitsForVpn = $derived(pane.status.kind === "connecting" && pane.step?.kind === "waitForVpn");
  let screen: HTMLDivElement;
  let searchInput = $state<HTMLInputElement>();
  let searching = $state(false);
  let searchText = $state("");
  let found = $state("");

  const terminal = new Terminal({
    allowProposedApi: true, // for the character widths
    cursorBlink: true,
    fontFamily: '"JetBrains Mono", "Cascadia Mono", Consolas, Menlo, monospace',
    fontSize: settings.now.textSize,
    macOptionIsMeta: true,
    scrollback: settings.now.keptLines,
    theme,
  });
  const fit = new FitAddon();
  const search = new SearchAddon();
  let shell: Promise<number> | null = null;

  onMount(() => {
    terminal.loadAddon(fit);
    terminal.loadAddon(search);
    terminal.loadAddon(new Unicode11Addon());
    terminal.unicode.activeVersion = "11";
    // Windows draws its local terminals once more after a change of their size.
    if (!pane.host && !isMac) terminal.options.windowsPty = { backend: "conpty" };
    terminal.open(screen);
    terminal.attachCustomKeyEventHandler(handleKey);
    terminal.onData((text) => type(new TextEncoder().encode(text)));
    // Some mouse reports are not valid text.
    terminal.onBinary((text) => type(Uint8Array.from(text, (c) => c.charCodeAt(0))));
    terminal.onResize(({ cols, rows }) => resize({ columns: cols, rows }));
    search.onDidChangeResults(({ resultIndex, resultCount }) => {
      found = resultCount === 0 ? "Not found" : `${resultIndex + 1} of ${resultCount}`;
    });
    pane.controls = { focus: () => terminal.focus(), copy, search: openSearch };

    const watcher = new ResizeObserver(() => {
      // A hidden tab has no size.
      if (screen.clientWidth > 0) fit.fit();
    });
    watcher.observe(screen);
    fit.fit();
    open();

    return () => {
      watcher.disconnect();
      pane.controls = null;
      void shell?.then(api.closeShell);
      terminal.dispose();
    };
  });

  $effect(() => {
    if (active && visible && !pane.question && !waitsForVpn) terminal.focus();
  });

  $effect(() => {
    terminal.options.fontSize = settings.now.textSize;
    terminal.options.scrollback = settings.now.keptLines;
    // A hidden terminal does this when it comes back.
    if (screen.clientWidth > 0) fit.fit();
  });

  function open() {
    const size = { columns: terminal.cols, rows: terminal.rows };
    pane.size = size;
    shell = api.openShell(pane.host, size, receive);
    shell.catch((problem) => {
      shell = null;
      setStatus({ kind: "failed", problem: String(problem) });
    });
  }

  let drawn = 0;
  let wasConnected = false;

  function receive(message: ArrayBuffer | api.ShellEvent) {
    if (message instanceof ArrayBuffer) {
      terminal.write(new Uint8Array(message), () => {
        drawn += message.byteLength;
        if (drawn < REPORT_AFTER) return;
        const bytes = drawn;
        drawn = 0;
        void shell?.then((id) => api.shellWasShown(id, bytes));
      });
    } else if (message.kind === "status") {
      setStatus(message.status);
    } else if (message.kind === "step") {
      pane.step = message.step;
    } else if (message.kind === "notice") {
      terminal.write(message.text.replaceAll("\n", "\r\n"));
    } else {
      pane.question = message;
    }
  }

  /** Clears the text, also above the screen, and every mode. */
  const RESET = "\x1bc";

  function setStatus(status: api.Status) {
    if (pane.status.kind === "ended" && status.kind === "connecting") {
      // Not terminal.reset(), because text may still wait to be drawn.
      terminal.write(RESET);
      wasConnected = false;
    }
    pane.status = status;
    pane.since = Date.now();
    pane.question = null;
    if (status.kind === "connecting") pane.step = null;
    if (status.kind !== "connected") return;
    if (wasConnected) terminal.write(NORMAL_MODE);
    wasConnected = true;
  }

  let outbox: Uint8Array[] = [];
  let sending = false;

  async function type(data: Uint8Array) {
    if (pane.status.kind !== "connected") {
      const key = String.fromCharCode(...data.subarray(0, 2));
      if (key === "\r") reconnect();
      // A second Ctrl+D closes what the first one has ended.
      if (key === "\x04" && pane.status.kind === "ended") onclose();
      return;
    }
    outbox.push(data);
    if (sending || !shell) return;
    sending = true;
    try {
      const id = await shell;
      while (outbox.length > 0) {
        const next = new Uint8Array(await new Blob(outbox.splice(0) as BlobPart[]).arrayBuffer());
        await api.writeShell(id, next);
      }
    } finally {
      sending = false;
    }
  }

  function resize(size: api.Size) {
    pane.size = size;
    void shell?.then((id) => api.resizeShell(id, size));
  }

  function reconnect() {
    if (pane.status.kind === "connecting") return;
    if (shell) void shell.then(api.reconnectShell);
    else open();
  }

  function answer(answer: api.Answer | null) {
    const question = pane.question?.question;
    pane.question = null;
    if (question) void shell?.then((id) => api.answerShell(id, question, answer));
  }

  /** Returns false for keys that must not go to the shell. */
  function handleKey(event: KeyboardEvent): boolean {
    if (actionOf(event)) return false;
    const isCopy =
      !isMac && event.ctrlKey && !event.shiftKey && !event.altKey && event.key === "c";
    if (isCopy && event.type === "keydown" && terminal.hasSelection()) {
      event.preventDefault();
      copy();
      return false;
    }
    return true;
  }

  function copy() {
    if (!terminal.hasSelection()) return;
    void navigator.clipboard.writeText(terminal.getSelection());
    // The next Ctrl+C then stops the program again.
    terminal.clearSelection();
  }

  function openSearch() {
    searching = true;
    // The field exists after the next drawing.
    requestAnimationFrame(() => searchInput?.select());
  }

  function closeSearch() {
    searching = false;
    found = "";
    search.clearDecorations();
    terminal.focus();
  }

  function find(forward: boolean, incremental = false) {
    const options = {
      incremental,
      decorations: {
        matchBackground: "#5d4a1f",
        activeMatchBackground: "#a3701d",
        matchOverviewRuler: "#f0bd6f",
        activeMatchColorOverviewRuler: "#f0bd6f",
      },
    };
    if (searchText) (forward ? search.findNext : search.findPrevious).call(search, searchText, options);
    else {
      found = "";
      search.clearDecorations();
    }
  }

  let secondsLeft = $derived(
    pane.status.kind === "waiting"
      ? Math.max(0, Math.ceil(pane.status.seconds - (clock.now - pane.since) / 1000))
      : 0,
  );
</script>

<!-- The keyboard reaches a pane with its shortcuts, or by tabbing into it. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class={["pane", { active }]} onpointerdown={onactivate} onfocusin={onactivate}>
  <div class="bar">
    <strong>{pane.name}</strong>
    {#if !pane.host}
      <span class="route">local terminal</span>
    {:else if pane.vpn !== null}
      <span class={["tag", { on: vpns.isOn(pane.vpn) }]}>VPN</span>
      <span class="route">through {vpns.name(pane.vpn)}</span>
    {:else}
      <span class="route">{pane.host.jumpHosts ? "through a jump host" : "direct"}</span>
    {/if}
    <button type="button" class="icon-button" title="Close" aria-label="Close" onclick={onclose}>
      <Icon name="close" size={16} />
    </button>
  </div>

  <div class="screen" bind:this={screen}></div>

  {#if searching}
    <form
      class="search"
      onsubmit={(event) => {
        event.preventDefault();
        find(true);
      }}
    >
      <input
        type="text"
        aria-label="Find in this terminal"
        placeholder="Find"
        spellcheck="false"
        bind:value={searchText}
        bind:this={searchInput}
        oninput={() => find(false, true)}
        onkeydown={(event) => {
          if (event.key === "Escape") closeSearch();
          if (event.key === "Enter" && !event.shiftKey) {
            event.preventDefault();
            find(false);
          }
        }}
      />
      <span aria-live="polite">{found}</span>
      <button
        type="button"
        class="icon-button"
        title="Up (Enter)"
        aria-label="Find above"
        onclick={() => find(false)}
      >
        <Icon name="up" size={16} />
      </button>
      <button
        type="submit"
        class="icon-button"
        title="Down (Shift+Enter)"
        aria-label="Find below"
      >
        <Icon name="down" size={16} />
      </button>
      <button
        type="button"
        class="icon-button"
        title="Close (Esc)"
        aria-label="Close the search"
        onclick={closeSearch}
      >
        <Icon name="close" size={16} />
      </button>
    </form>
  {/if}

  {#if pane.question}
    {#key pane.question.question}
      <QuestionCard question={pane.question} focus={active} onanswer={answer} />
    {/key}
  {:else if pane.host && waitsForVpn && pane.step?.kind === "waitForVpn"}
    <WayCard
      host={pane.host}
      vpn={pane.step.vpn}
      triedDirectly={pane.step.triedDirectly}
      goal="Open SSH to {pane.name}"
      focus={active}
    />
  {:else if pane.status.kind !== "connected"}
    <div class={["status", { bad: pane.status.kind === "failed" }]} role="status">
      {#if pane.status.kind === "connecting"}
        <span>
          {#if !pane.host}
            Starting the shell
          {:else}
            {pane.step?.kind === "tryDirectly" ? "Trying a direct connection" : "Connecting"}
          {/if}
        </span>
      {:else if pane.status.kind === "waiting"}
        <span>
          {pane.status.problem}
          {secondsLeft > 0 ? `Trying again in ${secondsLeft} s.` : "Trying again."}
        </span>
        <button type="button" class="button" onclick={reconnect}>Try now</button>
      {:else if pane.status.kind === "ended"}
        <span>
          {#if pane.status.early}
            The host ended the session before you typed anything{pane.status.code
              ? ` (code ${pane.status.code})`
              : ""}. The text above may say why. Gateways do this when your access has run out, or
            when you have too many open sessions.
          {:else}
            The shell has ended{pane.status.code ? ` with code ${pane.status.code}` : ""}.
          {/if}
        </span>
        <button type="button" class="button" onclick={reconnect}>Open again</button>
        <button type="button" class="button" onclick={onclose}>Close</button>
      {:else}
        <span>{pane.status.problem}</span>
        <button type="button" class="button" onclick={reconnect}>Try again</button>
      {/if}
    </div>
  {:else if pane.step?.kind === "through" && vpns.report(pane.step.vpn).state === "reconnecting"}
    <div class="status" role="status">
      <span>
        The {vpns.name(pane.step.vpn)} VPN connects again. This terminal waits and then goes on.
      </span>
    </div>
  {/if}
</div>

<style>
  .pane {
    position: relative;
    display: flex;
    flex-direction: column;
    height: 100%;
    overflow: hidden;
    border: 2px solid var(--screen);
    border-radius: 8px;
    background: var(--screen);
    color: var(--screen-ink);
  }

  .pane.active {
    border-color: var(--screen-accent);
  }

  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 4px 8px 4px 12px;
    background: var(--screen-bar);
  }

  .bar .tag {
    border-color: var(--screen-accent);
    color: var(--screen-accent);
  }

  .bar .tag.on {
    background: var(--screen-accent);
    color: var(--screen);
  }

  .bar .route {
    flex: 1;
    overflow: hidden;
    color: var(--screen-ink-soft);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .bar strong {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .screen {
    flex: 1;
    min-height: 0;
    margin: 8px 4px 4px 12px;
  }

  .search {
    position: absolute;
    top: 42px;
    right: 18px;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 6px;
    border: 1px solid #45566b;
    border-radius: 8px;
    background: var(--screen-bar);
  }

  .search input {
    width: 180px;
    padding: 4px 8px;
    border: 1px solid #45566b;
    border-radius: 6px;
    background: var(--screen);
  }

  .search span {
    min-width: 70px;
    color: var(--screen-ink-soft);
    text-align: center;
  }

  .status {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    background: var(--screen-bar);
  }

  .status span {
    flex: 1 1 200px;
    overflow-wrap: anywhere;
  }

  .status.bad {
    background: #4a2529;
  }
</style>
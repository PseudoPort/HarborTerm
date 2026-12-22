<script lang="ts">
  import { onMount, tick } from "svelte";
  import AddressCheck from "./AddressCheck.svelte";
  import { listHosts, previewAddress, type Host } from "./api";
  import { clock } from "./clock.svelte";
  import { FilesTab, size } from "./files.svelte";
  import FilesView from "./FilesView.svelte";
  import HostForm from "./HostForm.svelte";
  import HostList from "./HostList.svelte";
  import Icon, { type IconName } from "./Icon.svelte";
  import { actionOf, hint, type Action } from "./shortcuts";
  import { Tab, type Pane } from "./tabs.svelte";
  import TabView from "./TabView.svelte";

  type View = "terminal" | "files" | "hosts" | "vpn";
  type AnyTab = Tab | FilesTab;

  const views: { id: View; label: string; icon: IconName }[] = [
    { id: "terminal", label: "Terminal", icon: "terminal" },
    { id: "files", label: "Files", icon: "files" },
    { id: "hosts", label: "Hosts", icon: "hosts" },
    { id: "vpn", label: "VPN", icon: "vpn" },
  ];

  const newHost: Host = {
    id: null,
    name: "",
    group: "",
    address: "",
    keyFile: "",
    jumpHosts: "",
    command: "",
    keepAlive: 30,
  };

  let view = $state<View>("terminal");
  let hosts = $state.raw<Host[]>([]);
  let problem = $state("");
  let tabs = $state<AnyTab[]>([]);
  /** Without one, the page for a new connection is open. */
  let current = $state.raw<Tab | null>(null);
  /** The same for the files. */
  let currentFiles = $state.raw<FilesTab | null>(null);
  let edited = $state.raw<Host | null>(null);
  let adding = $state(false);
  let address = $state("");
  let addressInput = $state<HTMLInputElement>();
  let hostSearch = $state<HTMLInputElement>();
  let dialog: HTMLDialogElement;

  let shown = $derived(view === "terminal" ? current : view === "files" ? currentFiles : null);
  let terminals = $derived(tabs.filter((tab) => tab instanceof Tab));
  let browsers = $derived(tabs.filter((tab) => tab instanceof FilesTab));
  let pane = $derived(current?.active);
  let hasList = $derived(view === "hosts" || view === "terminal" || (view === "files" && !shown));
  let groups = $derived([...new Set(hosts.map((host) => host.group))].filter(Boolean));
  let connected = $derived(
    new Set(
      terminals
        .flatMap((tab) => tab.places.panes)
        .filter(({ pane }) => pane.status.kind === "connected")
        .map(({ pane }) => pane.host.id),
    ),
  );

  onMount(loadHosts);

  $effect(() => {
    if ((view === "terminal" || view === "files") && !shown) addressInput?.focus();
  });

  async function loadHosts() {
    try {
      hosts = await listHosts();
    } catch (error) {
      problem = String(error);
    }
  }

  function open(host: Host) {
    const tab = view === "files" ? new FilesTab(host) : new Tab(host);
    tabs.push(tab);
    show(tab);
  }

  /** The files of the host in the active terminal. */
  function openFiles(host: Host) {
    const isSame = (other: Host) =>
      host.id === null ? other.address === host.address : other.id === host.id;
    const opened = browsers.find((tab) => isSame(tab.host));
    view = "files";
    if (opened) show(opened);
    else open(host);
  }

  function show(tab: AnyTab) {
    if (tab instanceof Tab) {
      view = "terminal";
      current = tab;
    } else {
      view = "files";
      currentFiles = tab;
    }
  }

  /** Opens the page where a person chooses a host. */
  function choose() {
    if (view === "files") {
      currentFiles = null;
    } else {
      view = "terminal";
      current = null;
    }
  }

  async function findHost() {
    if (!hasList) choose();
    await tick();
    hostSearch?.select();
  }

  function closeTab(tab: AnyTab) {
    const wasShown = tab === shown;
    const index = tabs.indexOf(tab);
    tabs.splice(index, 1);
    const nearest = [...tabs.slice(index), ...tabs.slice(0, index).reverse()];
    if (tab === current) current = nearest.find((tab) => tab instanceof Tab) ?? null;
    if (tab === currentFiles) {
      currentFiles = nearest.find((tab) => tab instanceof FilesTab) ?? null;
    }
    if (wasShown && nearest[0]) show(nearest[0]);
  }

  function closePane(tab: Tab, pane: Pane) {
    if (!tab.close(pane)) closeTab(tab);
  }

  async function connect(event: SubmitEvent) {
    event.preventDefault();
    if (!address.trim()) return;
    const button = event.submitter as HTMLButtonElement | null;
    if (button?.value === "save") {
      add();
      return;
    }
    try {
      const { host } = (await previewAddress(address)).address;
      open({ ...newHost, name: host, address });
      address = "";
    } catch {
      // The field already says what is wrong.
    }
  }

  function add() {
    adding = true;
    dialog.showModal();
  }

  function pick(host: Host) {
    if (view === "hosts") edited = host;
    else open(host);
  }

  async function saved(host: Host, alsoOpen: boolean) {
    await loadHosts();
    if (adding) {
      dialog.close();
      address = "";
    }
    if (view === "hosts") edited = host;
    if (alsoOpen) open(host);
  }

  async function deleted() {
    edited = null;
    await loadHosts();
  }

  function step(by: number) {
    if (tabs.length === 0) return;
    const index = shown ? tabs.indexOf(shown) : by > 0 ? -1 : 0;
    const next = tabs.at((index + by) % tabs.length);
    if (next) show(next);
  }

  const forTerminals = new Set<Action>([
    "copy",
    "search",
    "splitRight",
    "splitDown",
    "left",
    "right",
    "up",
    "down",
  ]);

  const actions: Record<Action, () => void> = {
    copy: () => pane?.controls?.copy(),
    search: () => pane?.controls?.search(),
    findHost,
    newTab: choose,
    closePane: () => {
      if (shown instanceof FilesTab) closeTab(shown);
      else if (shown) closePane(shown, shown.active);
    },
    nextTab: () => step(1),
    previousTab: () => step(-1),
    splitRight: () => current?.split("right"),
    splitDown: () => current?.split("down"),
    left: () => current?.move("left"),
    right: () => current?.move("right"),
    up: () => current?.move("up"),
    down: () => current?.move("down"),
  };

  function handleKey(event: KeyboardEvent) {
    const action = actionOf(event);
    if (!action) return;
    if (dialog.open) {
      if (action !== "closePane") return;
      // On a Mac, the menu would close the whole window.
      event.preventDefault();
      dialog.close();
      return;
    }
    if (action === "copy") {
      const field = (event.target as Element).closest("input, textarea");
      // A field copies its own text. The terminal has one as well.
      if (view !== "terminal" || (field && !field.closest(".screen"))) return;
    }
    event.preventDefault();
    if (view === "terminal" || !forTerminals.has(action)) actions[action]();
  }

  /** Outside of texts, this menu only offers to load the page again. */
  function handleMenu(event: MouseEvent) {
    const target = event.target as Element;
    if (!target.closest("input, textarea, .screen")) event.preventDefault();
  }

  function duration(from: number) {
    const minutes = Math.floor(Math.max(0, clock.now - from) / 60_000);
    if (minutes === 0) return "less than a minute";
    const hours = Math.floor(minutes / 60);
    return hours > 0 ? `${hours} h ${minutes % 60} min` : `${minutes} min`;
  }

  interface TabTitle {
    name: string;
    address: string;
    icon: IconName;
    flag: { sign: string; meaning: string } | null;
  }

  function describe(tab: AnyTab): TabTitle {
    const question = { sign: "?", meaning: "Has a question" };
    if (tab instanceof Tab) {
      const { host, status } = tab.active;
      const isFine = status.kind === "connected" || status.kind === "connecting";
      const flag = isFine ? null : { sign: "!", meaning: "Not connected" };
      return {
        name: host.name,
        address: host.address,
        icon: "terminal",
        flag: tab.active.question ? question : flag,
      };
    }
    const has = (kind: string) => tab.transfers.some(({ state }) => state.kind === kind);
    const flag = has("failed") ? { sign: "!", meaning: "A transfer has failed" } : null;
    return {
      name: `${tab.host.name} files`,
      address: tab.host.address,
      icon: "files",
      flag: tab.question || has("exists") ? question : flag,
    };
  }

  const sum = (numbers: number[]) => numbers.reduce((total, number) => total + number, 0);

  function route(host: Host) {
    return host.jumpHosts ? `Through ${host.jumpHosts}` : "Direct connection";
  }
</script>

<svelte:window onkeydown={handleKey} oncontextmenu={handleMenu} />

{#snippet connectPage(title: string, label: string)}
  <div class="page">
    <h1>{title}</h1>
    <form onsubmit={connect}>
      <AddressCheck
        bind:value={address}
        bind:element={addressInput}
        hint="You can also paste a whole ssh command."
      />
      <div class="buttons">
        <button type="submit" class="button main" value="open">{label}</button>
        <button type="submit" class="button" value="save">Save as a host</button>
      </div>
    </form>
  </div>
{/snippet}

<div class="app">
  <header>
    <div class="brand">
      <Icon name="anchor" />
      <span>HarborTerm</span>
    </div>
    <div class="tabs">
      {#each tabs as tab (tab.id)}
        {const { name, address, icon, flag } = $derived(describe(tab))}
        <div class={["tab", { current: tab === shown }]}>
          <button
            type="button"
            aria-current={tab === shown || undefined}
            title={address}
            onclick={() => show(tab)}
            onauxclick={(event) => event.button === 1 && closeTab(tab)}
          >
            <Icon name={icon} size={16} />
            <span class="title">{name}</span>
            {#if flag}
              <span class="flag" role="img" aria-label={flag.meaning}>{flag.sign}</span>
            {/if}
          </button>
          <button
            type="button"
            class="icon-button"
            title="Close"
            aria-label="Close {name}"
            onclick={() => closeTab(tab)}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      {/each}
      <button
        type="button"
        class="icon-button"
        title="New tab ({hint('newTab')})"
        aria-label="New tab"
        onclick={choose}
      >
        <Icon name="plus" size={18} />
      </button>
    </div>
  </header>

  <nav aria-label="Main">
    {#each views as { id, label, icon } (id)}
      <button
        type="button"
        aria-current={view === id ? "page" : undefined}
        onclick={() => (view = id)}
      >
        <Icon name={icon} />
        {label}
      </button>
    {/each}
  </nav>

  <div class={["body", { "with-list": hasList }]}>
    {#if hasList}
      <HostList
        {hosts}
        {connected}
        selected={(view === "hosts" ? edited?.id : view === "terminal" ? pane?.host.id : null) ??
          null}
        onpick={pick}
        onadd={add}
        bind:search={hostSearch}
      />
    {/if}

    <!-- The terminals stay here while another view is open, or they would close. -->
    <main hidden={view !== "terminal"}>
      {#if current && pane}
        <div class="toolbar">
          <h1>{pane.host.name}</h1>
          <span class="route">{route(pane.host)}</span>
          <button
            type="button"
            class="button"
            title="Files of this host"
            aria-label="Files of this host"
            onclick={() => openFiles(pane.host)}
          >
            <Icon name="files" size={16} /> <span>Files</span>
          </button>
          <button
            type="button"
            class="button"
            title="Split right ({hint('splitRight')})"
            aria-label="Split right"
            onclick={actions.splitRight}
          >
            <Icon name="splitRight" size={16} /> <span>Split right</span>
          </button>
          <button
            type="button"
            class="button"
            title="Split down ({hint('splitDown')})"
            aria-label="Split down"
            onclick={actions.splitDown}
          >
            <Icon name="splitDown" size={16} /> <span>Split down</span>
          </button>
          <button
            type="button"
            class="icon-button"
            title="Find ({hint('search')})"
            aria-label="Find in this terminal"
            onclick={actions.search}
          >
            <Icon name="search" />
          </button>
        </div>
      {:else if view === "terminal"}
        {@render connectPage("Connect to a host", "Connect")}
      {/if}
      <div class="tab-views" hidden={!current}>
        {#each terminals as tab (tab.id)}
          <TabView
            {tab}
            visible={tab === current && view === "terminal"}
            onclose={(pane) => closePane(tab, pane)}
          />
        {/each}
      </div>
    </main>

    <!-- Transfers go on while another view is open. -->
    <main hidden={view !== "files"}>
      {#if view === "files" && !currentFiles}
        {@render connectPage("Open the files of a host", "Open files")}
      {/if}
      <div class="tab-views" hidden={!currentFiles}>
        {#each browsers as tab (tab.id)}
          <FilesView {tab} visible={tab === currentFiles && view === "files"} />
        {/each}
      </div>
    </main>

    {#if view === "hosts"}
      <main>
        <div class="page">
          {#if edited}
            <h1>{edited.name}</h1>
            {#key edited.id}
              <HostForm host={edited} {groups} onsaved={saved} ondeleted={deleted} />
            {/key}
          {:else}
            <h1>{hosts.length > 0 ? "Choose a host to change it" : "No saved hosts"}</h1>
            <p>Add the hosts that you use often. They then open with one click.</p>
          {/if}
        </div>
      </main>
    {:else if view === "vpn"}
      <main>
        <div class="page">
          <h1>No VPN is set up</h1>
          <p>SSH works without one.</p>
        </div>
      </main>
    {/if}
  </div>

  <footer>
    {#if problem}
      <span class="bad" role="alert">{problem}</span>
    {:else if view === "terminal" && pane}
      {#if pane.status.kind === "connected"}
        <span>Connected for {duration(pane.since)}</span>
      {/if}
      <span>
        {pane.host.keepAlive ? `Keep-alive every ${pane.host.keepAlive} s` : "No keep-alive"}
      </span>
      {#if pane.size}<span>{pane.size.columns} × {pane.size.rows}</span>{/if}
      <span>UTF-8</span>
    {:else if view === "files" && currentFiles && currentFiles.transfers.length > 0}
      {const { unfinished, transfers } = $derived(currentFiles)}
      <span>
        {unfinished.length} of {transfers.length}
        {transfers.length === 1 ? "transfer" : "transfers"} left
      </span>
      {#if unfinished.length > 0}
        <span>
          {size(sum(unfinished.map(({ sent }) => sent)))} of
          {size(sum(unfinished.map(({ size }) => size)))} copied
        </span>
      {/if}
    {/if}
    <span class="end">No VPN in use</span>
  </footer>
</div>

<dialog bind:this={dialog} aria-labelledby="add-title" onclose={() => (adding = false)}>
  {#if adding}
    <div class="dialog-title">
      <h1 id="add-title">Add a host</h1>
      <button type="button" class="icon-button" aria-label="Close" onclick={() => dialog.close()}>
        <Icon name="close" />
      </button>
    </div>
    <HostForm
      host={{ ...newHost, address }}
      {groups}
      onsaved={saved}
      oncancel={() => dialog.close()}
    />
  {/if}
</dialog>

<style>
  .app {
    display: grid;
    grid-template: 48px minmax(0, 1fr) 30px / 80px minmax(0, 1fr);
    height: 100%;
  }

  [hidden] {
    display: none !important;
  }

  header {
    grid-column: 1 / -1;
    display: flex;
    align-items: flex-end;
    gap: 16px;
    padding: 0 16px;
    border-bottom: 1px solid var(--line);
    background: var(--bar);
  }

  .brand {
    align-self: center;
    display: flex;
    align-items: center;
    gap: 10px;
    font-weight: 700;
  }

  .tabs {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    height: 40px;
    margin-bottom: -1px;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .tab {
    display: flex;
    align-items: center;
    height: 100%;
    padding-right: 8px;
    border: 1px solid transparent;
    border-bottom: 0;
    border-radius: 10px 10px 0 0;
  }

  .tab.current {
    border-color: var(--line);
    background: var(--paper);
  }

  .tab button:first-child {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 100%;
    padding: 0 8px 0 12px;
    border: 0;
    background: none;
    font-weight: 600;
  }

  .tab button:first-child:focus-visible {
    outline-offset: -3px;
  }

  .title {
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .flag {
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: var(--danger);
    color: var(--paper);
    font-size: 11px;
  }

  nav {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 8px;
    border-right: 1px solid var(--line);
    background: var(--rail);
    overflow-y: auto;
  }

  nav button {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 9px 0;
    border: 1px solid transparent;
    border-radius: 10px;
    background: none;
    font-size: 12px;
    font-weight: 600;
  }

  nav button:hover {
    background: var(--side);
  }

  nav button[aria-current="page"] {
    border-color: var(--line);
    background: var(--paper);
  }

  .body {
    display: grid;
    min-height: 0;
  }

  .body.with-list {
    grid-template-columns: clamp(170px, 20vw, 250px) minmax(0, 1fr);
  }

  main {
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: auto;
  }

  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 10px 16px 6px;
  }

  .toolbar h1 {
    font-size: 16px;
  }

  @media (max-width: 800px) {
    .toolbar .button span {
      display: none;
    }
  }

  .route {
    flex: 1 1 100px;
    overflow: hidden;
    color: var(--ink-soft);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .tab-views {
    position: relative;
    flex: 1;
    min-height: 0;
  }

  .page {
    width: 100%;
    max-width: 608px;
    margin: 0 auto;
    padding: 6vh 24px 24px;
  }

  .page h1 {
    margin-bottom: 20px;
  }

  h1 {
    margin: 0;
    font-size: 22px;
  }

  p {
    margin: 0;
    color: var(--ink-soft);
  }

  .buttons {
    display: flex;
    gap: 8px;
    margin-top: 18px;
  }

  footer {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 20px;
    padding: 0 16px;
    border-top: 1px solid var(--line);
    background: var(--rail);
    color: var(--ink-soft);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
  }

  .bad {
    color: var(--danger);
  }

  .end {
    margin-left: auto;
  }

  dialog {
    width: min(600px, calc(100vw - 32px));
    padding: 24px;
    border: 1px solid var(--line);
    border-radius: 12px;
    color: var(--ink);
  }

  dialog::backdrop {
    background: rgb(24 32 43 / 50%);
  }

  .dialog-title {
    display: flex;
    justify-content: space-between;
    margin-bottom: 18px;
  }
</style>
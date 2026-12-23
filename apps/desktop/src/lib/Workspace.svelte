<script lang="ts">
  import { onMount, tick } from "svelte";
  import AddressCheck from "./AddressCheck.svelte";
  import {
    connectVpn,
    listHosts,
    previewAddress,
    watchMenu,
    type Host,
    type VpnProfile,
  } from "./api";
  import { clock } from "./clock.svelte";
  import { FilesTab, size } from "./files.svelte";
  import FilesView from "./FilesView.svelte";
  import HostForm from "./HostForm.svelte";
  import HostList from "./HostList.svelte";
  import Icon, { type IconName } from "./Icon.svelte";
  import { settings, textSizes } from "./settings.svelte";
  import SettingsView from "./SettingsView.svelte";
  import { actionOf, hint, type Action } from "./shortcuts";
  import { Tab, type Pane } from "./tabs.svelte";
  import TabView from "./TabView.svelte";
  import { updates } from "./updates.svelte";
  import VpnForm from "./VpnForm.svelte";
  import VpnList from "./VpnList.svelte";
  import VpnPanel from "./VpnPanel.svelte";
  import { duration, explain, time, vpns } from "./vpns.svelte";

  type View = "terminal" | "files" | "hosts" | "vpn" | "settings";
  type AnyTab = Tab | FilesTab;

  const views: { id: View; label: string; icon: IconName }[] = [
    { id: "terminal", label: "Terminal", icon: "terminal" },
    { id: "files", label: "Files", icon: "files" },
    { id: "hosts", label: "Hosts", icon: "hosts" },
    { id: "vpn", label: "VPN", icon: "vpn" },
    { id: "settings", label: "Settings", icon: "settings" },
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
    way: { kind: "automatic" },
  };

  const newVpn: VpnProfile = {
    id: null,
    name: "",
    gateway: "",
    protocol: "anyConnect",
    user: "",
    group: "",
    certificate: "",
    added: [],
    learned: { networks: [], excluded: [], domains: [] },
    reconnect: true,
    stayActive: true,
    warn: true,
    atStart: false,
    socks: false,
    socksPort: 1080,
    forwards: [],
  };

  /** How long the news about a drop stays on the screen. */
  const NEWS_TIME = 5 * 60_000;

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
  let editedVpn = $state.raw<VpnProfile | null>(null);
  let chosenVpn = $state<number | null>(null);
  /** The time of the last news that the person has closed. */
  let closedNews = $state(0);
  let address = $state("");
  let addressInput = $state<HTMLInputElement>();
  let hostSearch = $state<HTMLInputElement>();
  let dialog: HTMLDialogElement;
  let vpnDialog: HTMLDialogElement;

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
        .flatMap(({ pane }) => pane.host?.id ?? []),
    ),
  );
  let hasLocal = $derived(terminals.some((tab) => tab.places.panes.some(({ pane }) => !pane.host)));

  let vpn = $derived(vpns.find(chosenVpn) ?? vpns.list[0]);
  /** What the button at the top is about: a question first, then the one in use. */
  let topVpn = $derived.by(() => {
    const ids = vpns.list.flatMap(({ id }) => id ?? []);
    const busy = (id: number) => vpns.report(id).state !== "off";
    return ids.find((id) => vpns.question(id)) ?? ids.find(vpns.isOn, vpns) ?? ids.find(busy) ?? null;
  });
  /** A drop that the terminals on the screen have survived. */
  let news = $derived.by(() => {
    if (view !== "terminal" || !pane || pane.vpn === null) return null;
    const last = vpns.report(pane.vpn).log.at(-1);
    if (last?.kind !== "back" || last.time <= closedNews) return null;
    return clock.now - last.time * 1000 < NEWS_TIME ? last : null;
  });
  let vpnTabs = $derived(tabs.filter((tab) => usedVpn(tab) !== null).length);

  onMount(() => {
    void loadHosts();
    void vpns.start();
    void watchMenu((action) => run(action as Action));
    void settings.load().then(() => updates.start());
  });

  function usedVpn(tab: AnyTab): number | null {
    return tab instanceof Tab ? tab.active.vpn : tab.vpn;
  }

  function describeVpn(id: number): { text: string; kind: "on" | "asks" | "" } {
    const name = vpns.name(id);
    if (vpns.question(id)) return { text: `${name} VPN: waiting for you`, kind: "asks" };
    switch (vpns.report(id).state) {
      case "signingIn":
        return { text: `${name} VPN: connecting`, kind: "" };
      case "reconnecting":
        if (vpns.report(id).problem) return { text: `${name} VPN: needs a look`, kind: "asks" };
        return { text: `${name} VPN: connecting again`, kind: "asks" };
      case "needsSignIn":
        return { text: `${name} VPN: sign in again`, kind: "asks" };
      default: {
        const left = vpns.timeLeft(id);
        const end = left === null ? "" : `, ${duration(left)} left`;
        return { text: `${name} VPN on${end}`, kind: "on" };
      }
    }
  }

  function showVpn(id: number | null) {
    view = "vpn";
    if (id !== null) chosenVpn = id;
  }

  function editVpn(vpn: VpnProfile) {
    editedVpn = vpn;
    vpnDialog.showModal();
  }

  $effect(() => {
    if ((view === "terminal" || view === "files") && !shown) addressInput?.focus();
  });

  async function loadHosts() {
    try {
      hosts = await listHosts();
      await vpns.load();
    } catch (error) {
      problem = String(error);
    }
  }

  function open(host: Host) {
    const tab = view === "files" ? new FilesTab(host) : new Tab(host);
    tabs.push(tab);
    show(tab);
  }

  function openLocal() {
    const tab = new Tab(null);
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
    "biggerText",
    "smallerText",
    "normalText",
  ]);

  const actions: Record<Action, () => void> = {
    copy: () => pane?.controls?.copy(),
    search: () => pane?.controls?.search(),
    findHost,
    newTab: choose,
    newLocal: openLocal,
    closePane: () => {
      if (shown instanceof FilesTab) closeTab(shown);
      else if (shown) closePane(shown, shown.active);
    },
    nextTab: () => step(1),
    previousTab: () => step(-1),
    // With nothing to split, a terminal on this computer is a start.
    splitRight: () => (current ? current.split("right") : openLocal()),
    splitDown: () => (current ? current.split("down") : openLocal()),
    left: () => current?.move("left"),
    right: () => current?.move("right"),
    up: () => current?.move("up"),
    down: () => current?.move("down"),
    settings: () => (view = "settings"),
    biggerText: () => settings.change({ textSize: settings.now.textSize + 1 }),
    smallerText: () => settings.change({ textSize: settings.now.textSize - 1 }),
    normalText: () => settings.change({ textSize: textSizes.normal }),
  };

  const openDialog = () => [dialog, vpnDialog].find((dialog) => dialog.open);

  function run(action: Action) {
    const open = openDialog();
    if (open) {
      if (action === "closePane") open.close();
      return;
    }
    if (view === "terminal" || !forTerminals.has(action)) actions[action]();
  }

  function handleKey(event: KeyboardEvent) {
    const action = actionOf(event);
    if (!action) return;
    if (action === "copy") {
      const field = (event.target as Element).closest("input, textarea");
      // A field copies its own text. The terminal has one as well.
      const isTerminal = view === "terminal" && !openDialog();
      if (!isTerminal || (field && !field.closest(".screen"))) return;
    }
    // On a Mac, the menu would do the same once more.
    event.preventDefault();
    run(action);
  }

  /** Outside of texts, this menu only offers to load the page again. */
  function handleMenu(event: MouseEvent) {
    const target = event.target as Element;
    if (!target.closest("input, textarea, .screen")) event.preventDefault();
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
      const { host, name, status, step } = tab.active;
      const waits = step?.kind === "waitForVpn" && vpns.question(step.vpn) !== null;
      const isFine = status.kind === "connected" || status.kind === "connecting";
      const flag = isFine ? null : { sign: "!", meaning: host ? "Not connected" : "Has ended" };
      return {
        name,
        address: host?.address ?? "Local terminal",
        icon: host ? "terminal" : "computer",
        flag: tab.active.question || waits ? question : flag,
      };
    }
    const has = (kind: string) => tab.transfers.some(({ state }) => state.kind === kind);
    const waits = tab.step?.kind === "waitForVpn" && vpns.question(tab.step.vpn) !== null;
    const flag = has("failed") ? { sign: "!", meaning: "A transfer has failed" } : null;
    return {
      name: `${tab.host.name} files`,
      address: tab.host.address,
      icon: "files",
      flag: tab.question || waits || has("exists") ? question : flag,
    };
  }

  const sum = (numbers: number[]) => numbers.reduce((total, number) => total + number, 0);

  function route({ host, vpn }: Pane) {
    if (!host) return "Local terminal";
    const stops = [...(vpn === null ? [] : [`the ${vpns.name(vpn)} VPN`]), host.jumpHosts];
    const way = stops.filter(Boolean).join(", then ");
    return way ? `Through ${way}` : "Direct connection";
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
    {#if view === "terminal"}
      <p class="local">
        <button
          type="button"
          class="button"
          title="New local terminal ({hint('newLocal')})"
          onclick={openLocal}
        >
          <Icon name="computer" size={16} /> Open a terminal on this computer
        </button>
      </p>
    {/if}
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
            {#if usedVpn(tab) !== null}
              <span class={["tag", { on: vpns.isOn(usedVpn(tab)!) }]}>VPN</span>
            {/if}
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
    {#if vpns.list.length > 0}
      {const { text, kind } = $derived(
        topVpn === null ? { text: "VPN off", kind: "" } : describeVpn(topVpn),
      )}
      <button type="button" class="vpn-state {kind}" onclick={() => showVpn(topVpn)}>
        <Icon name={kind === "on" ? "vpnOn" : topVpn === null ? "vpnOff" : "vpn"} size={18} />
        <span>{text}</span>
      </button>
    {/if}
  </header>

  <!-- This row is there only when somebody has to act soon. -->
  <div class="warnings">
    {#each vpns.endingSoon as { id, name } (id)}
      {#if id !== null}
        <div class="banner warning" role="alert">
          <Icon name="vpn" size={18} />
          <span>
            The {name} VPN ends in {duration(vpns.timeLeft(id) ?? 0)}, because its gateway has a
            time limit. Sign in again before that, and your tabs open again by themselves.
          </span>
          {#if !vpns.report(id).renewing}
            <button
              type="button"
              class="button"
              onclick={() => {
                showVpn(id);
                void connectVpn(id, true);
              }}
            >
              Sign in again
            </button>
          {/if}
        </div>
      {/if}
    {/each}
  </div>

  <nav aria-label="Main">
    {#each views as { id, label, icon } (id)}
      <button
        type="button"
        aria-current={view === id ? "page" : undefined}
        onclick={() => (view = id)}
      >
        <Icon name={icon} />
        {label}
        {#if id === "settings" && updates.now.kind === "found"}
          <span class="flag news" role="img" aria-label="A new version is ready"></span>
        {/if}
      </button>
    {/each}
  </nav>

  <div class={["body", { "with-list": hasList || view === "vpn" }]}>
    {#if view === "vpn"}
      <VpnList selected={vpn?.id ?? null} onpick={showVpn} onadd={() => editVpn(newVpn)} />
    {/if}
    {#if hasList}
      <HostList
        {hosts}
        {connected}
        selected={(view === "hosts" ? edited?.id : view === "terminal" ? pane?.host?.id : null) ??
          null}
        local={view === "terminal"
          ? { isOpen: hasLocal, isSelected: pane?.host === null, onpick: openLocal }
          : null}
        onpick={pick}
        onadd={add}
        bind:search={hostSearch}
      />
    {/if}

    <!-- The terminals stay here while another view is open, or they would close. -->
    <main hidden={view !== "terminal"}>
      {#if current && pane}
        <div class="toolbar">
          <h1>{pane.name}</h1>
          {#if pane.vpn !== null}
            <span class={["tag", { on: vpns.isOn(pane.vpn) }]}>VPN</span>
          {/if}
          <span class="route">{route(pane)}</span>
          {#if pane.host}
            <button
              type="button"
              class="button"
              title="Files of this host"
              aria-label="Files of this host"
              onclick={() => pane?.host && openFiles(pane.host)}
            >
              <Icon name="files" size={16} /> <span>Files</span>
            </button>
          {/if}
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
        {#if news}
          <div class="banner" role="status">
            <Icon name="again" size={18} />
            <span>{time(news.time)}: {explain(news)}</span>
            <button
              type="button"
              class="icon-button"
              title="Close"
              aria-label="Close this message"
              onclick={() => (closedNews = news?.time ?? 0)}
            >
              <Icon name="close" size={16} />
            </button>
          </div>
        {/if}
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
        {#if vpn && vpn.id !== null}
          {#key vpn.id}
            <VpnPanel vpn={{ ...vpn, id: vpn.id }} {hosts} onedit={() => vpn && editVpn(vpn)} />
          {/key}
        {:else}
          <div class="page">
            <h1>No VPN is set up</h1>
            <p>
              SSH works without one. Add the VPN of your company to reach the hosts behind it. No
              other VPN program is needed.
            </p>
            <div class="buttons">
              <button type="button" class="button main" onclick={() => editVpn(newVpn)}>
                Add a VPN
              </button>
            </div>
          </div>
        {/if}
      </main>
    {:else if view === "settings"}
      <main>
        <SettingsView />
      </main>
    {/if}
  </div>

  <footer>
    {#if problem || vpns.problem || settings.problem}
      <span class="bad" role="alert">{problem || vpns.problem || settings.problem}</span>
    {:else if view === "terminal" && pane}
      {#if pane.status.kind === "connected"}
        <span>
          {pane.host ? "Connected" : "Open"} for
          {duration(Math.max(0, clock.now - pane.since) / 1000)}
        </span>
      {/if}
      {#if pane.host}
        <span>
          {pane.host.keepAlive ? `Keep-alive every ${pane.host.keepAlive} s` : "No keep-alive"}
        </span>
      {/if}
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
    {#if topVpn !== null && vpns.isOn(topVpn)}
      {const profile = $derived(vpns.find(topVpn))}
      <span class="end">
        {#if vpnTabs > 0}
          {vpnTabs}
          {vpnTabs === 1 ? "tab uses" : "tabs use"} a VPN.
        {/if}
        {profile?.name}:
        {vpns.report(topVpn).session?.addresses[0]}{profile?.socks
          ? `, SOCKS5 on 127.0.0.1:${profile.socksPort}`
          : ""}
      </span>
    {:else}
      <span class="end">No VPN in use</span>
    {/if}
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

<dialog bind:this={vpnDialog} aria-labelledby="vpn-title" onclose={() => (editedVpn = null)}>
  {#if editedVpn}
    <div class="dialog-title">
      <h1 id="vpn-title">{editedVpn.id === null ? "Add a VPN" : `Change ${editedVpn.name}`}</h1>
      <button
        type="button"
        class="icon-button"
        aria-label="Close"
        onclick={() => vpnDialog.close()}
      >
        <Icon name="close" />
      </button>
    </div>
    <VpnForm
      vpn={editedVpn}
      onsaved={({ id }) => {
        vpnDialog.close();
        showVpn(id);
      }}
      ondeleted={() => {
        vpnDialog.close();
        chosenVpn = null;
      }}
      oncancel={() => vpnDialog.close()}
    />
  {/if}
</dialog>

<style>
  .app {
    display: grid;
    grid-template: 48px auto minmax(0, 1fr) 30px / 80px minmax(0, 1fr);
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

  .flag.news {
    position: absolute;
    top: 6px;
    right: 14px;
    width: 10px;
    height: 10px;
    background: var(--accent);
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
    position: relative;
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

  nav button:last-child {
    margin-top: auto;
  }

  @media (max-height: 480px) {
    nav {
      gap: 2px;
    }

    nav button {
      gap: 2px;
      padding: 6px 0;
    }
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

  .vpn-state {
    flex: none;
    align-self: center;
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 40%;
    margin-left: auto;
    padding: 5px 14px;
    border: 1px solid var(--line);
    border-radius: 18px;
    background: var(--paper);
    font-weight: 600;
  }

  .vpn-state span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .vpn-state.on {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--paper);
  }

  .vpn-state.asks {
    border-color: var(--warn);
    background: var(--warn-tint);
    color: var(--warn);
  }

  .warnings {
    grid-column: 1 / -1;
    background: var(--paper);
  }

  .banner {
    display: flex;
    align-items: center;
    gap: 12px;
    margin: 4px 16px 6px;
    padding: 8px 12px;
    border: 1px solid var(--accent);
    border-radius: 8px;
    background: var(--accent-tint);
  }

  .banner.warning {
    margin-top: 8px;
    border-color: var(--warn);
    background: var(--warn-tint);
  }

  .banner span {
    flex: 1;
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

  .local {
    margin-top: 28px;
    padding-top: 28px;
    border-top: 1px solid var(--line);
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
    background: var(--paper);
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
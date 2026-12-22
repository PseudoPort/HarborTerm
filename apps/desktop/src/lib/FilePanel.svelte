<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { Entry, Folder } from "./api";
  import { date, size } from "./files.svelte";
  import Icon, { type IconName } from "./Icon.svelte";
  import { isMac } from "./shortcuts";

  let {
    title,
    subtitle,
    icon,
    withRights = false,
    list,
    create,
    arrived,
    path = $bindable(""),
    selected = $bindable([]),
  }: {
    title: string;
    subtitle: string;
    icon: IconName;
    withRights?: boolean;
    list: (path: string) => Promise<Folder>;
    create: (folder: string, name: string) => Promise<void>;
    /** Every change looks at the folder again. */
    arrived: number;
    /** The open folder. Empty until there is one. */
    path?: string;
    selected?: string[];
  } = $props();

  const id = $props.id();
  let folder = $state.raw<Folder | null>(null);
  let typed = $state("");
  let problem = $state("");
  let loading = $state(false);
  /** The name of a folder that does not exist yet. */
  let newName = $state<string | null>(null);
  let rows: HTMLDivElement;
  /** Where the keyboard is, and where a range of rows starts. */
  let at = $state(0);
  let anchor = 0;

  let entries = $derived(folder?.entries ?? []);
  let chosen = $derived(new Set(selected));

  onMount(() => void open(""));

  $effect(() => {
    if (arrived > 0) void untrack(refresh);
  });

  let last = 0;

  async function open(wanted: string, keep = false) {
    const mine = ++last;
    loading = true;
    try {
      const found = await list(wanted);
      // A slow answer must not cover a newer one.
      if (mine !== last) return;
      const names = new Set(found.entries.map(({ name }) => name));
      selected = keep ? selected.filter((name) => names.has(name)) : [];
      if (!keep) {
        at = anchor = 0;
        newName = null;
        rows?.scrollTo(0, 0);
      }
      at = Math.min(at, Math.max(0, found.entries.length - 1));
      folder = found;
      path = found.path;
      if (!keep || typed === "") typed = found.path;
      problem = "";
    } catch (error) {
      if (mine === last) problem = String(error);
    } finally {
      if (mine === last) loading = false;
    }
  }

  export function refresh() {
    return open(folder?.path ?? typed, folder !== null);
  }

  function enter(entry: Entry) {
    if (entry.kind !== "folder" || !folder) return;
    const slash = folder.path.includes("\\") ? "\\" : "/";
    const start = folder.path.endsWith(slash) ? folder.path : folder.path + slash;
    void open(start + entry.name);
  }

  function select(index: number, { range = false, toggle = false } = {}) {
    const name = entries[index]?.name;
    if (name === undefined) return;
    at = index;
    if (range) {
      const [from, to] = anchor < index ? [anchor, index] : [index, anchor];
      selected = entries.slice(from, to + 1).map((entry) => entry.name);
      return;
    }
    anchor = index;
    if (!toggle) selected = [name];
    else if (chosen.has(name)) selected = selected.filter((other) => other !== name);
    else selected = [...selected, name];
  }

  function click(event: MouseEvent, index: number) {
    select(index, { range: event.shiftKey, toggle: isMac ? event.metaKey : event.ctrlKey });
  }

  function handleKey(event: KeyboardEvent) {
    const command = isMac ? event.metaKey : event.ctrlKey;
    const move = (index: number) => {
      select(Math.max(0, Math.min(entries.length - 1, index)), { range: event.shiftKey });
      rows.children[at]?.scrollIntoView({ block: "nearest" });
    };
    const entry = entries[at];
    if (event.altKey) return;
    if (command && event.key.toLowerCase() === "a") selected = entries.map(({ name }) => name);
    else if (command) return;
    else if (event.key === "ArrowDown") move(at + (selected.length > 0 ? 1 : 0));
    else if (event.key === "ArrowUp") move(at - 1);
    else if (event.key === "Home") move(0);
    else if (event.key === "End") move(entries.length - 1);
    else if (event.key === "Enter" && entry) enter(entry);
    else if (event.key === "Backspace" && folder?.parent) void open(folder.parent);
    else return;
    event.preventDefault();
  }

  async function createFolder(event: SubmitEvent) {
    event.preventDefault();
    const name = newName?.trim();
    if (!folder || !name) return;
    try {
      await create(folder.path, name);
      newName = null;
      await refresh();
      const index = entries.findIndex((entry) => entry.name === name);
      if (index >= 0) select(index);
    } catch (error) {
      problem = String(error);
    }
  }
</script>

<section aria-labelledby="{id}-title">
  <header>
    <Icon name={icon} />
    <div class="titles">
      <h2 id="{id}-title">{title}</h2>
      <p>{subtitle}</p>
    </div>
    <button
      type="button"
      class="icon-button"
      title="Look again"
      aria-label="Look again at {title}"
      onclick={refresh}
    >
      <Icon name="again" size={18} />
    </button>
    <button
      type="button"
      class="icon-button"
      title="New folder"
      aria-label="New folder on {title}"
      disabled={!folder}
      onclick={() => (newName = "")}
    >
      <Icon name="newFolder" size={18} />
    </button>
  </header>

  <form
    class="path"
    onsubmit={(event) => {
      event.preventDefault();
      void open(typed.trim());
    }}
  >
    <button
      type="button"
      class="icon-button"
      title="Up"
      aria-label="Up one folder on {title}"
      disabled={!folder?.parent}
      onclick={() => folder?.parent && open(folder.parent)}
    >
      <Icon name="parent" size={18} />
    </button>
    <input
      type="text"
      class="mono"
      aria-label="Folder on {title}"
      spellcheck="false"
      autocapitalize="off"
      bind:value={typed}
    />
  </form>

  {#if newName !== null}
    <form class="path" onsubmit={createFolder}>
      <!-- svelte-ignore a11y_autofocus -->
      <input
        type="text"
        aria-label="Name of the new folder"
        placeholder="Name of the new folder"
        spellcheck="false"
        autocapitalize="off"
        autofocus
        bind:value={newName}
        onkeydown={(event) => event.key === "Escape" && (newName = null)}
      />
      <button type="submit" class="button">Create</button>
    </form>
  {/if}
  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}

  <div class={["columns", { rights: withRights }]} aria-hidden="true">
    <span>Name</span>
    <span class="size">Size</span>
    <span class="changed">Changed</span>
    {#if withRights}<span class="right">Rights</span>{/if}
  </div>
  <div
    class={["rows", { rights: withRights }]}
    bind:this={rows}
    role="listbox"
    tabindex="0"
    aria-multiselectable="true"
    aria-labelledby="{id}-title"
    aria-busy={loading}
    aria-activedescendant={entries.length > 0 ? `${id}-${at}` : undefined}
    onkeydown={handleKey}
  >
    {#each entries as entry, index (entry.name)}
      <!-- The list handles the keyboard for its rows. -->
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <div
        class={["row", { at: index === at }]}
        id="{id}-{index}"
        role="option"
        tabindex="-1"
        aria-selected={chosen.has(entry.name)}
        onclick={(event) => click(event, index)}
        ondblclick={() => enter(entry)}
      >
        <span class="name" title={entry.name}>
          <Icon name={entry.kind === "folder" ? "files" : "file"} size={16} />
          <span>{entry.name}</span>
        </span>
        <span class="size">{entry.kind === "file" ? size(entry.size) : ""}</span>
        <span class="changed">{date(entry.changed)}</span>
        {#if withRights}<span class="right mono">{entry.rights ?? ""}</span>{/if}
      </div>
    {:else}
      {#if folder}<p class="empty">This folder is empty.</p>
      {:else if loading}<p class="empty">Opening</p>{/if}
    {/each}
  </div>
</section>

<style>
  section {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    border: 1px solid var(--line);
    border-radius: 12px;
    overflow: hidden;
    container-type: inline-size;
  }

  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px 6px 14px;
  }

  .titles {
    flex: 1;
    min-width: 0;
  }

  h2,
  p {
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  h2 {
    font-size: 15px;
  }

  .titles p {
    color: var(--ink-soft);
    font-size: 12px;
  }

  @media (max-height: 560px) {
    header {
      padding-top: 6px;
    }

    .titles p {
      display: none;
    }
  }

  .path {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 10px 10px;
  }

  .path input {
    flex: 1;
    min-width: 0;
    padding: 6px 10px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--paper);
    font-size: 13px;
  }

  .icon-button:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .problem {
    padding: 0 14px 10px;
    white-space: normal;
    overflow-wrap: anywhere;
  }

  .columns,
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 70px 100px;
    align-items: center;
    column-gap: 14px;
    padding: 6px 14px;
    border-bottom: 1px solid var(--line);
  }

  .rights.columns,
  .rights .row {
    grid-template-columns: minmax(0, 1fr) 70px 100px 80px;
  }

  @container (max-width: 400px) {
    .rights.columns,
    .rights .row {
      grid-template-columns: minmax(0, 1fr) 70px 100px;
    }

    .right {
      display: none;
    }
  }

  @container (max-width: 280px) {
    .columns,
    .row,
    .rights.columns,
    .rights .row {
      grid-template-columns: minmax(0, 1fr) 60px;
    }

    .changed {
      display: none;
    }
  }

  .columns {
    background: var(--side);
    color: var(--ink-soft);
    font-size: 12px;
    font-weight: 600;
  }

  .rows {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    outline: none;
  }

  .row {
    font-size: 13px;
    cursor: default;
    user-select: none;
    -webkit-user-select: none;
    /* Thousands of rows stay quick. */
    content-visibility: auto;
    contain-intrinsic-height: 32px;
  }

  .row:hover {
    background: var(--side);
  }

  .row[aria-selected="true"] {
    background: var(--accent-tint);
  }

  .rows:focus-visible .row.at {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .row span {
    white-space: nowrap;
  }

  .name {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .name span {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .name :global(svg) {
    flex: none;
  }

  .size {
    text-align: right;
  }

  .right {
    font-size: 12px;
  }

  .empty {
    padding: 14px;
    color: var(--ink-soft);
  }
</style>

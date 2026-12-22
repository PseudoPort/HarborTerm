<script lang="ts">
  import { onMount } from "svelte";
  import AddressCheck from "./AddressCheck.svelte";
  import { deleteHost, saveHost, type Host, type Way } from "./api";
  import { vpns } from "./vpns.svelte";

  let {
    host,
    groups,
    onsaved,
    ondeleted,
    oncancel,
  }: {
    host: Host;
    /** Names to choose from. */
    groups: string[];
    onsaved: (host: Host, open: boolean) => void;
    ondeleted?: () => void;
    oncancel?: () => void;
  } = $props();

  const id = $props.id();
  // The form is made anew for each host.
  // svelte-ignore state_referenced_locally
  let draft = $state({ ...host });
  // svelte-ignore state_referenced_locally
  let more = $state(
    Boolean(host.keyFile || host.jumpHosts || host.command) || host.way.kind !== "automatic",
  );
  // svelte-ignore state_referenced_locally
  let way = $state(host.way.kind === "vpn" ? String(host.way.vpn) : host.way.kind);
  let problem = $state("");
  let saved = $state(false);
  let deleting = $state(false);
  let address = $state<HTMLInputElement>();

  onMount(() => {
    if (!host.id) address?.focus();
  });

  function chosenWay(): Way {
    if (way === "automatic" || way === "direct") return { kind: way };
    return { kind: "vpn", vpn: Number(way) };
  }

  async function save(open: boolean) {
    problem = "";
    saved = false;
    try {
      // An empty number field gives no number.
      const result = await saveHost({ ...draft, keepAlive: draft.keepAlive ?? 0, way: chosenWay() });
      draft = { ...result };
      saved = true;
      onsaved(result, open);
    } catch (error) {
      problem = String(error);
    }
  }

  async function remove() {
    try {
      if (draft.id) await deleteHost(draft.id);
      ondeleted?.();
    } catch (error) {
      problem = String(error);
    }
  }
</script>

<form
  onsubmit={(event) => {
    event.preventDefault();
    const button = event.submitter as HTMLButtonElement | null;
    void save(button?.value !== "save");
  }}
  oninput={() => (saved = false)}
>
  <AddressCheck
    bind:value={draft.address}
    bind:element={address}
    hint="This is all that you have to fill in. You can also paste a whole ssh command."
  />

  <div class="pair">
    <div class="field">
      <label for="{id}-name">Name</label>
      <input id="{id}-name" type="text" autocomplete="off" bind:value={draft.name} />
    </div>
    <div class="field">
      <label for="{id}-group">Group</label>
      <input
        id="{id}-group"
        type="text"
        autocomplete="off"
        list="{id}-groups"
        bind:value={draft.group}
      />
      <datalist id="{id}-groups">
        {#each groups as group (group)}<option value={group}></option>{/each}
      </datalist>
    </div>
  </div>

  <details bind:open={more}>
    <summary>More options</summary>
    <div class="field">
      <label for="{id}-way">Route</label>
      <select id="{id}-way" aria-describedby="{id}-way-hint" bind:value={way}>
        <option value="automatic">Automatic</option>
        <option value="direct">Always direct</option>
        {#each vpns.list as vpn (vpn.id)}
          <option value={String(vpn.id)}>Always through {vpn.name}</option>
        {/each}
      </select>
      <p id="{id}-way-hint" class="hint">
        The address decides. Change this only when two networks use the same addresses.
      </p>
    </div>
    <div class="field">
      <label for="{id}-key">Key file</label>
      <input
        id="{id}-key"
        class="mono"
        type="text"
        autocomplete="off"
        spellcheck="false"
        placeholder="~/.ssh/id_ed25519"
        aria-describedby="{id}-key-hint"
        bind:value={draft.keyFile}
      />
      <p id="{id}-key-hint" class="hint">
        Without one, HarborTerm tries the SSH agent and the usual keys, and then asks for a
        password.
      </p>
    </div>
    <div class="field">
      <label for="{id}-jump">Jump hosts</label>
      <input
        id="{id}-jump"
        class="mono"
        type="text"
        autocomplete="off"
        spellcheck="false"
        placeholder="user@bastion"
        aria-describedby="{id}-jump-hint"
        bind:value={draft.jumpHosts}
      />
      <p id="{id}-jump-hint" class="hint">In order, with a comma between two of them.</p>
    </div>
    <div class="field">
      <label for="{id}-command">Start command</label>
      <input
        id="{id}-command"
        class="mono"
        type="text"
        autocomplete="off"
        spellcheck="false"
        placeholder="tmux new -A -s main"
        bind:value={draft.command}
      />
    </div>
    <div class="field">
      <label for="{id}-alive">Keep-alive, in seconds</label>
      <input
        id="{id}-alive"
        type="number"
        min="0"
        max="3600"
        aria-describedby="{id}-alive-hint"
        bind:value={draft.keepAlive}
      />
      <p id="{id}-alive-hint" class="hint">
        A small sign of life, so that the connection is not closed while you do nothing. 0 turns it
        off.
      </p>
    </div>
  </details>

  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}

  <div class="buttons">
    {#if ondeleted}
      {#if deleting}
        <button type="button" class="button danger" onclick={remove}>
          Yes, delete {host.name}
        </button>
        <button type="button" class="button" onclick={() => (deleting = false)}>Keep it</button>
      {:else}
        <button type="button" class="button" onclick={() => (deleting = true)}>Delete</button>
      {/if}
    {/if}
    <span class="space" role="status">{saved ? "Saved" : ""}</span>
    {#if oncancel}
      <button type="button" class="button" onclick={oncancel}>Cancel</button>
    {/if}
    <button type="submit" class="button" value="save">Save</button>
    <button type="submit" class="button main" value="open">Save and open</button>
  </div>
</form>

<style>
  form {
    display: grid;
    gap: 18px;
  }

  .pair {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 14px;
  }

  summary {
    width: fit-content;
    font-weight: 600;
    cursor: pointer;
  }

  details .field {
    margin-top: 14px;
  }

  .problem {
    margin: 0;
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding-top: 16px;
    border-top: 1px solid var(--line);
  }

  .space {
    flex: 1;
    color: var(--good);
    text-align: right;
  }
</style>
<script lang="ts">
  import { onMount } from "svelte";
  import type { VpnProfile } from "./api";
  import { protocols, vpns } from "./vpns.svelte";

  let {
    vpn,
    onsaved,
    ondeleted,
    oncancel,
  }: {
    vpn: VpnProfile;
    onsaved: (vpn: VpnProfile) => void;
    ondeleted: () => void;
    oncancel: () => void;
  } = $props();

  const id = $props.id();
  // The form is made anew for each VPN.
  // svelte-ignore state_referenced_locally
  let draft = $state({ ...vpn });
  let problem = $state("");
  let deleting = $state(false);
  let gateway: HTMLInputElement;

  onMount(() => gateway.focus());

  async function save() {
    try {
      onsaved(await vpns.save($state.snapshot(draft)));
    } catch (error) {
      problem = String(error);
    }
  }

  async function remove() {
    try {
      if (vpn.id !== null) await vpns.delete(vpn.id);
      ondeleted();
    } catch (error) {
      problem = String(error);
    }
  }
</script>

<form
  onsubmit={(event) => {
    event.preventDefault();
    void save();
  }}
>
  <div class="field">
    <label for="{id}-gateway">Gateway</label>
    <input
      id="{id}-gateway"
      class="mono"
      type="text"
      placeholder="vpn.example.com"
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      aria-describedby="{id}-gateway-hint"
      bind:value={draft.gateway}
      bind:this={gateway}
    />
    <p id="{id}-gateway-hint" class="hint">
      The server address from your company's VPN program. The rest can stay as it is.
    </p>
  </div>
  <div class="pair">
    <div class="field">
      <label for="{id}-protocol">Type</label>
      <select id="{id}-protocol" bind:value={draft.protocol}>
        {#each Object.entries(protocols) as [protocol, name] (protocol)}
          <option value={protocol}>{name}</option>
        {/each}
      </select>
    </div>
    <div class="field">
      <label for="{id}-name">Name</label>
      <input
        id="{id}-name"
        type="text"
        placeholder="Office"
        autocomplete="off"
        bind:value={draft.name}
      />
    </div>
    <div class="field">
      <label for="{id}-user">User name</label>
      <input
        id="{id}-user"
        type="text"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        bind:value={draft.user}
      />
    </div>
    <div class="field">
      <label for="{id}-group">Group</label>
      <input
        id="{id}-group"
        type="text"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        bind:value={draft.group}
      />
    </div>
  </div>
  <p class="hint">
    The gateway asks for what you leave out, and HarborTerm then remembers it. It asks for the
    password when you connect.
  </p>

  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}

  <div class="buttons">
    {#if vpn.id !== null}
      {#if deleting}
        <button type="button" class="button danger" onclick={remove}>Yes, delete {vpn.name}</button>
        <button type="button" class="button" onclick={() => (deleting = false)}>Keep it</button>
      {:else}
        <button type="button" class="button" onclick={() => (deleting = true)}>Delete</button>
      {/if}
    {/if}
    <span class="space"></span>
    <button type="button" class="button" onclick={oncancel}>Cancel</button>
    <button type="submit" class="button main">Save</button>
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

  .hint,
  .problem {
    margin: 0;
  }

  .field .hint {
    margin-top: 6px;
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
  }
</style>

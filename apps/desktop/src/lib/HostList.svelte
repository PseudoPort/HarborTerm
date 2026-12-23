<script lang="ts">
  import type { Host } from "./api";
  import Icon from "./Icon.svelte";
  import { hint } from "./shortcuts";
  import { vpns } from "./vpns.svelte";

  let {
    hosts,
    connected,
    selected,
    local,
    onpick,
    onadd,
    search = $bindable(),
  }: {
    hosts: Host[];
    /** The numbers of the hosts with an open terminal. */
    connected: Set<number>;
    selected: number | null;
    /** Only where a terminal on this computer makes sense. */
    local: { isOpen: boolean; isSelected: boolean; onpick: () => void } | null;
    onpick: (host: Host) => void;
    onadd: () => void;
    search?: HTMLInputElement;
  } = $props();

  let wanted = $state("");

  let found = $derived.by(() => {
    const words = wanted.toLowerCase().split(/\s+/).filter(Boolean);
    return hosts.filter((host) => {
      const text = `${host.name} ${host.group} ${host.address}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
  });
  // The list is sorted by group, so each one is in a single piece.
  let groups = $derived(
    [...new Set(found.map((host) => host.group))].map((name) => ({
      name,
      members: found.filter((host) => host.group === name),
    })),
  );

  function pick(host: Host) {
    wanted = "";
    onpick(host);
  }
</script>

{#snippet dot(isOn: boolean, meaning: string)}
  <span class={["dot", { on: isOn }]} role="img" aria-label={meaning}></span>
{/snippet}

<aside>
  <form
    role="search"
    onsubmit={(event) => {
      event.preventDefault();
      if (wanted && found[0]) pick(found[0]);
    }}
  >
    <Icon name="search" size={16} />
    <input
      type="text"
      placeholder="Find a host"
      aria-label="Find a host"
      title={hint("findHost")}
      spellcheck="false"
      bind:value={wanted}
      bind:this={search}
      onkeydown={(event) => event.key === "Escape" && (wanted = "")}
    />
  </form>

  {#if local && !wanted}
    <button
      type="button"
      class="host"
      aria-current={local.isSelected || undefined}
      title="New local terminal ({hint('newLocal')})"
      onclick={local.onpick}
    >
      {@render dot(local.isOpen, local.isOpen ? "Open" : "Not open")}
      <span class="name">This computer</span>
      <span class="address">Local terminal</span>
    </button>
  {/if}

  {#each groups as { name, members } (name)}
    <section>
      {#if name || groups.length > 1}<h2>{name || "My servers"}</h2>{/if}
      <ul>
        {#each members as host (host.id)}
          {const vpn = $derived(vpns.behind.get(host.id ?? 0))}
          {const isOn = $derived(connected.has(host.id ?? 0))}
          <li>
            <button
              type="button"
              class="host"
              aria-current={host.id === selected || undefined}
              title={host.address}
              onclick={() => pick(host)}
            >
              {@render dot(isOn, isOn ? "Connected" : "Not connected")}
              <span class="name">{host.name}</span>
              {#if vpn !== undefined}
                <span class={["tag", { on: vpns.isOn(vpn) }]} title="Behind {vpns.name(vpn)}">
                  VPN
                </span>
              {/if}
              <span class="address mono">{host.address}</span>
            </button>
          </li>
        {/each}
      </ul>
    </section>
  {/each}
  {#if hosts.length > 0 && found.length === 0}<p>No host fits.</p>{/if}

  <button type="button" class="button" onclick={onadd}>
    <Icon name="plus" size={16} /> Add a host
  </button>
</aside>

<style>
  aside {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 12px;
    border-right: 1px solid var(--line);
    background: var(--side);
    overflow-y: auto;
  }

  form {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 10px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--paper);
    color: var(--ink-soft);
  }

  form:focus-within {
    border-color: var(--accent);
    outline: 1px solid var(--accent);
  }

  form input {
    flex: 1;
    min-width: 0;
    padding: 8px 0;
    border: 0;
    outline: 0;
    background: none;
    color: var(--ink);
  }

  h2 {
    margin: 0 0 4px 10px;
    color: var(--ink-soft);
    font-size: 13px;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .host {
    display: grid;
    grid-template-columns: 10px minmax(0, 1fr) auto;
    align-items: center;
    column-gap: 10px;
    width: 100%;
    padding: 6px 10px;
    border: 1px solid transparent;
    border-radius: 8px;
    background: none;
    text-align: left;
  }

  .host:hover {
    background: var(--rail);
  }

  .host[aria-current] {
    border-color: var(--line);
    background: var(--paper);
  }

  .dot,
  .tag {
    grid-row: 1 / span 2;
  }

  .tag {
    grid-column: 3;
  }

  .address {
    grid-area: 2 / 2;
  }

  .dot {
    width: 9px;
    height: 9px;
    border: 1.5px solid var(--ink-soft);
    border-radius: 50%;
  }

  .dot.on {
    border-color: var(--good);
    background: var(--good);
  }

  .name,
  .address {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .name {
    font-weight: 600;
  }

  .address {
    color: var(--ink-soft);
    font-size: 12px;
  }

  p {
    margin: 0 10px;
    color: var(--ink-soft);
  }
</style>
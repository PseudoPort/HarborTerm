<script lang="ts">
  import Icon from "./Icon.svelte";
  import { protocols, vpns } from "./vpns.svelte";

  let {
    selected,
    onpick,
    onadd,
  }: { selected: number | null; onpick: (id: number) => void; onadd: () => void } = $props();

  function state(id: number) {
    if (vpns.question(id)) return "Asks";
    const { state } = vpns.report(id);
    return {
      off: "Off",
      signingIn: "Starts",
      connected: "On",
      reconnecting: "Waits",
      needsSignIn: "Ended",
    }[state];
  }
</script>

<aside>
  <h2>VPN profiles</h2>
  <ul>
    {#each vpns.list as { id, name, protocol } (id)}
      {#if id !== null}
        <li>
          <button
            type="button"
            class="vpn"
            aria-current={id === selected || undefined}
            onclick={() => onpick(id)}
          >
            <Icon name={vpns.isOn(id) ? "vpnOn" : "vpn"} />
            <span class="name">{name}<small>{protocols[protocol]}</small></span>
            <span class={["state", { on: vpns.isOn(id) }]}>{state(id)}</span>
          </button>
        </li>
      {/if}
    {/each}
  </ul>
  <button type="button" class="button" onclick={onadd}>
    <Icon name="plus" size={16} /> Add a VPN
  </button>
  <p>A VPN is optional. Hosts that are not behind one work the same without it.</p>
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

  h2 {
    margin: 4px 10px 0;
    font-size: 15px;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .vpn {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    padding: 8px 10px;
    border: 1px solid transparent;
    border-radius: 8px;
    background: none;
    text-align: left;
  }

  .vpn:hover {
    background: var(--rail);
  }

  .vpn[aria-current] {
    border-color: var(--line);
    background: var(--paper);
  }

  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  small {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--ink-soft);
    font-size: 12px;
    font-weight: 400;
  }

  .state {
    color: var(--ink-soft);
    font-size: 13px;
    font-weight: 600;
  }

  .state.on {
    color: var(--accent);
  }

  p {
    margin: auto 0 0;
    color: var(--ink-soft);
    font-size: 13px;
  }
</style>

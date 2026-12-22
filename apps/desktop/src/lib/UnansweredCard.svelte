<!-- The only time that the app asks which VPN a host is behind. -->
<script lang="ts">
  import { onMount } from "svelte";
  import type { Answer } from "./api";
  import Icon from "./Icon.svelte";
  import { protocols, vpns } from "./vpns.svelte";

  let {
    host,
    problem,
    focus,
    onanswer,
  }: {
    host: string;
    problem: string;
    focus: boolean;
    onanswer: (answer: Answer | null) => void;
  } = $props();

  let card: HTMLElement;

  onMount(() => {
    if (focus) card.focus();
  });
</script>

<div class="cover">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <section
    bind:this={card}
    class="card"
    tabindex="-1"
    aria-label="{host} does not answer"
    onkeydown={(event) => event.key === "Escape" && onanswer(null)}
  >
    <h2>{host} does not answer</h2>
    <p>{problem} None of your VPNs lists it yet. Is it behind one of them?</p>
    <ul>
      {#each vpns.list as { id, name, protocol } (id)}
        <li>
          <button
            type="button"
            onclick={() => id !== null && onanswer({ way: { kind: "vpn", vpn: id } })}
          >
            <Icon name="vpn" />
            <span><strong>{name}</strong>{protocols[protocol]}</span>
          </button>
        </li>
      {/each}
      <li>
        <button type="button" onclick={() => onanswer({ way: { kind: "directlyAgain" } })}>
          <Icon name="again" />
          <span><strong>No, try directly again</strong>The host may only be restarting</span>
        </button>
      </li>
    </ul>
    <div class="end">
      <p>HarborTerm remembers the way that works, so it asks only once.</p>
      <button type="button" class="button" onclick={() => onanswer(null)}>Cancel</button>
    </div>
  </section>
</div>

<style>
  ul {
    display: grid;
    gap: 8px;
    margin: 16px 0;
    padding: 0;
    list-style: none;
  }

  li button {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    padding: 10px 14px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: none;
    text-align: left;
  }

  li button:hover {
    background: var(--side);
  }

  li span {
    color: var(--ink-soft);
  }

  li strong {
    display: block;
    color: var(--ink);
  }

  .end {
    display: flex;
    align-items: center;
    gap: 16px;
    padding-top: 14px;
    border-top: 1px solid var(--line);
  }

  .end p {
    flex: 1;
  }
</style>

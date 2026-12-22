<!-- Shows how far a host is that has to wait for its VPN. -->
<script lang="ts">
  import { disconnectVpn, type Host } from "./api";
  import Icon from "./Icon.svelte";
  import VpnQuestion from "./VpnQuestion.svelte";
  import { vpns } from "./vpns.svelte";

  let {
    host,
    vpn,
    triedDirectly,
    goal,
    focus,
  }: {
    host: Host;
    vpn: number;
    triedDirectly: boolean;
    /** The step after the VPN. */
    goal: string;
    focus: boolean;
  } = $props();

  let name = $derived(vpns.name(vpn));
  let gateway = $derived(vpns.find(vpn)?.gateway ?? "");
  let question = $derived(vpns.question(vpn));
  /** Only a gateway that has accepted the password asks for a code. */
  let wantsCode = $derived(
    question?.kind === "signIn" &&
      !question.canRemember &&
      question.fields.some(({ hidden }) => hidden),
  );
  let number = $derived(1 + Number(triedDirectly) + Number(wantsCode));
</script>

<div class="cover">
  <section class="card" aria-label="Opening {host.name}">
    <h2>Opening {host.name}</h2>
    <p>It is behind the {name} VPN, so that connects first.</p>
    <ol>
      {#if triedDirectly}
        <li>
          <span class="sign done"><Icon name="check" size={16} /></span>
          <div>
            <strong>Tried a direct connection</strong>
            <p>No answer, so this computer is not on that network.</p>
          </div>
        </li>
      {/if}
      {#if wantsCode}
        <li>
          <span class="sign done"><Icon name="check" size={16} /></span>
          <div>
            <strong>Password accepted</strong>
            <p>{gateway}</p>
          </div>
        </li>
      {/if}
      <li aria-current="step">
        <span class="sign now">{number}</span>
        <div>
          <strong>{wantsCode ? "One more code" : `Sign in to ${name}`}</strong>
          {#if question}
            {#key question.question}
              <VpnQuestion {question} {focus} onanswer={(answer) => vpns.answer(vpn, answer)} />
            {/key}
          {:else}
            <p role="status">Connecting to {gateway}</p>
          {/if}
        </div>
      </li>
      <li>
        <span class="sign">{number + 1}</span>
        <div><strong>{goal}</strong></div>
      </li>
    </ol>
    {#if !question}
      <div class="buttons">
        <button type="button" class="button" onclick={() => disconnectVpn(vpn)}>Cancel</button>
      </div>
    {/if}
  </section>
</div>

<style>
  ol {
    display: grid;
    gap: 16px;
    margin: 18px 0 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: grid;
    grid-template-columns: 26px minmax(0, 1fr);
    gap: 12px;
  }

  li > div {
    display: grid;
    gap: 6px;
    padding-top: 3px;
  }

  .sign {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border: 1.5px solid var(--ink-soft);
    border-radius: 50%;
    font-size: 13px;
    font-weight: 700;
  }

  .sign.done {
    border-color: var(--good);
    background: var(--good);
    color: var(--paper);
  }

  .sign.now {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--paper);
  }

  .buttons {
    display: flex;
    justify-content: flex-end;
    margin-top: 16px;
  }
</style>

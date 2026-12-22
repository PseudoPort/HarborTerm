<script lang="ts">
  import { onMount } from "svelte";
  import type { Answer, Question } from "./api";

  let {
    question,
    focus,
    onanswer,
  }: { question: Question; focus: boolean; onanswer: (answer: Answer | null) => void } = $props();

  const id = $props.id();
  let card: HTMLFormElement;
  // The card is made anew for each question.
  // svelte-ignore state_referenced_locally
  let values = $state(question.kind === "form" ? question.form.fields.map(() => "") : []);
  // svelte-ignore state_referenced_locally
  let remember = $state(question.kind === "form" && question.remembered);
  let sure = $state(false);

  onMount(() => {
    // A host key gets no button in focus: an Enter that was meant for the
    // terminal must not accept it.
    if (focus) (card.querySelector<HTMLElement>("input:not([type=checkbox])") ?? card).focus();
  });

  function submit(event: SubmitEvent) {
    event.preventDefault();
    onanswer({ values, remember });
  }
</script>

<div class="cover">
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form
    bind:this={card}
    tabindex="-1"
    aria-labelledby="{id}-title"
    onsubmit={submit}
    onkeydown={(event) => event.key === "Escape" && onanswer(null)}
  >
    {#if question.kind === "hostKey"}
      {const { host, port, algorithm, fingerprint, known } = $derived(question.key)}
      {#if known.length === 0}
        <h2 id="{id}-title">First time on {host}</h2>
        <p>
          Compare this fingerprint with the one from the person who runs the host. If it is the
          same, nobody sits in between.
        </p>
      {:else}
        <h2 id="{id}-title" class="danger">The key of {host} has changed</h2>
        <p>
          Either the host was installed again, or somebody else answers in its place. Your password
          would go to them. Ask the person who runs the host before you go on.
        </p>
      {/if}
      <dl>
        <dt>Host</dt>
        <dd>{host}, port {port}</dd>
        <dt>{known.length > 0 ? "New key" : "Fingerprint"}</dt>
        <dd>{fingerprint}<br />{algorithm}</dd>
        {#if known.length > 0}
          <dt>Known key</dt>
          <dd>
            {#each known as key (key)}{key}<br />{/each}
          </dd>
        {/if}
      </dl>
      {#if known.length > 0}
        <label class="check">
          <input type="checkbox" bind:checked={sure} />
          I know why the key has changed
        </label>
      {/if}
      <div class="buttons">
        <button type="button" class="button" onclick={() => onanswer(null)}>Cancel</button>
        {#if known.length > 0}
          <button type="submit" class="button danger" disabled={!sure}>Replace the old key</button>
        {:else}
          <button type="submit" class="button main">Trust this host</button>
        {/if}
      </div>
    {:else}
      {const { host, user, message, problem, fields, secret } = $derived(question.form)}
      <h2 id="{id}-title">Sign in to {host}</h2>
      {#if user}<p>User name: <span class="mono">{user}</span></p>{/if}
      {#if message}<p class="message">{message}</p>{/if}
      {#each fields as field, index (index)}
        <div class="field">
          <label for="{id}-{index}">{field.label}</label>
          <input
            id="{id}-{index}"
            type={field.hidden ? "password" : "text"}
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            bind:value={values[index]}
          />
        </div>
      {/each}
      {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
      {#if secret}
        <label class="check">
          <input type="checkbox" bind:checked={remember} />
          Remember it in the password store of this computer
        </label>
      {/if}
      <div class="buttons">
        <button type="button" class="button" onclick={() => onanswer(null)}>Cancel</button>
        <button type="submit" class="button main">Continue</button>
      </div>
    {/if}
  </form>
</div>

<style>
  .cover {
    position: absolute;
    inset: 32px 0 0;
    z-index: 2;
    display: grid;
    justify-items: center;
    align-items: safe center;
    padding: 12px;
    overflow: auto;
    background: rgb(22 30 40 / 80%);
  }

  form {
    display: grid;
    gap: 12px;
    width: 100%;
    max-width: 460px;
    padding: 20px;
    border-radius: 12px;
    outline: none;
    background: var(--paper);
    color: var(--ink);
  }

  h2,
  p,
  dl {
    margin: 0;
  }

  h2 {
    font-size: 18px;
    overflow-wrap: anywhere;
  }

  h2.danger {
    color: var(--danger);
  }

  p {
    color: var(--ink-soft);
    overflow-wrap: anywhere;
  }

  .message {
    white-space: pre-wrap;
  }

  .problem {
    color: var(--danger);
  }

  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px 14px;
    padding: 12px;
    border-radius: 8px;
    background: var(--side);
  }

  dt {
    color: var(--ink-soft);
  }

  dd {
    margin: 0;
    font-family: var(--mono);
    font-size: 13px;
    overflow-wrap: anywhere;
  }

  .check {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
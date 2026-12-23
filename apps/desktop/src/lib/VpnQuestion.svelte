<!-- What a VPN gateway wants to know. The same question can be on the screen in
     several tabs, and the first answer counts. -->
<script lang="ts">
  import { onMount } from "svelte";
  import type { Answer, VpnQuestion } from "./api";
  import SignInSteps from "./SignInSteps.svelte";

  let props: {
    question: VpnQuestion;
    focus: boolean;
    onanswer: (answer: Answer | null) => void;
  } = $props();

  const id = $props.id();
  let form: HTMLFormElement;
  // The form is made anew for each question, and the old one must not look at
  // the next question.
  // svelte-ignore state_referenced_locally
  const { question, focus, onanswer } = props;
  let values = $state(
    question.kind === "signIn"
      ? question.fields.map(({ value, choices }) => value || (choices[0]?.name ?? ""))
      : [],
  );
  let remember = $state(question.kind === "signIn" && question.remembered);
  let sure = $state(false);

  onMount(() => {
    if (!focus) return;
    const fields = [...form.querySelectorAll<HTMLInputElement>("input:not([type=checkbox])")];
    // A certificate gets no button in focus, because an Enter that was meant
    // for the terminal must not accept it.
    (fields.find((field) => !field.value) ?? form.querySelector("select") ?? form).focus();
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<form
  bind:this={form}
  tabindex="-1"
  aria-label="Question from the VPN gateway"
  onsubmit={(event) => {
    event.preventDefault();
    onanswer({ values, remember });
  }}
  onkeydown={(event) => event.key === "Escape" && onanswer(null)}
>
  {#if question.kind === "certificate"}
    {const { host, fingerprint, problem, hasChanged } = question}
    <p class={{ danger: hasChanged }}>
      {#if hasChanged}
        The certificate of {host} is not the one that you accepted before. Somebody else may answer
        in its place, and your password would go to them. Ask your IT team before you go on.
      {:else}
        This computer does not trust the certificate of {host}. Compare the fingerprint with the one
        from your IT team.
      {/if}
    </p>
    <p class="mono">{fingerprint}</p>
    <p>The system says: {problem}</p>
    <label class="check">
      <input type="checkbox" bind:checked={sure} />
      {hasChanged ? "I know why it has changed" : "I have compared it"}
    </label>
  {:else if question.kind === "web"}
    <p role="status">
      {#if question.inWindow}
        Sign in at {question.host} in the window that has just opened. The app goes on by itself
        after that. If the window stays empty, this computer cannot reach that page or does not trust
        its certificate.
      {:else}
        Sign in at {question.host} in your browser. The app goes on by itself after that.
      {/if}
    </p>
    {#if question.problem}<p class="danger" role="alert">{question.problem}</p>{/if}
  {:else}
    {#if question.message}<p class="message">{question.message}</p>{/if}
    {#each question.fields as field, index (index)}
      <div class="field">
        <label for="{id}-{index}">{field.label}</label>
        {#if field.choices.length > 0}
          <select id="{id}-{index}" bind:value={values[index]}>
            {#each field.choices as { name, label } (name)}
              <option value={name}>{label}</option>
            {/each}
          </select>
        {:else}
          <input
            id="{id}-{index}"
            type={field.hidden ? "password" : "text"}
            autocomplete={question.canRemember ? "off" : "one-time-code"}
            autocapitalize="off"
            spellcheck="false"
            bind:value={values[index]}
          />
        {/if}
      </div>
    {/each}
    {#if question.problem}
      <p class="danger" role="alert">The gateway says: {question.problem}</p>
      <p>
        {#if question.group}You are signing in to the group {question.group}.{/if}
        A few wrong tries can lock your account.
      </p>
      <SignInSteps steps={question.steps} />
    {/if}
    {#if question.canRemember}
      <label class="check">
        <input type="checkbox" bind:checked={remember} />
        Remember the password in the password store of this computer
      </label>
    {/if}
  {/if}
  <div class="buttons">
    <button type="button" class="button" onclick={() => onanswer(null)}>Cancel</button>
    {#if question.kind === "certificate"}
      <button type="submit" class="button danger" disabled={!sure}>Trust this gateway</button>
    {:else if question.kind === "web"}
      <button type="submit" class="button">
        {question.inWindow ? "Show the window" : "Open the page again"}
      </button>
    {:else}
      <button type="submit" class="button main">Continue</button>
    {/if}
  </div>
</form>

<style>
  form {
    display: grid;
    gap: 12px;
    outline: none;
  }

  p {
    margin: 0;
    color: var(--ink-soft);
    overflow-wrap: anywhere;
  }

  p.danger {
    color: var(--danger);
  }

  .message {
    white-space: pre-wrap;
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

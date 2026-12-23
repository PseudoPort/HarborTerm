<!-- What a VPN gateway did during a sign-in, for somebody who can help. -->
<script lang="ts">
  import { updates } from "./updates.svelte";

  let { steps }: { steps: string[] } = $props();

  let text = $derived([`HarborTerm ${updates.app?.version ?? ""}`, ...steps].join("\n"));
  let copied = $state("");
  let problem = $state("");

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      copied = text;
    } catch (error) {
      problem = String(error);
    }
  }
</script>

<div>
  <details>
    <summary>Steps of this sign-in</summary>
    <pre class="mono">{text}</pre>
    <p>
      They leave out the address, your user name and your password, so you can send them to somebody
      who helps you.
    </p>
  </details>
  <button type="button" class="button" onclick={copy}>
    {copied === text ? "Copied" : "Copy the steps"}
  </button>
  {#if problem}<p role="alert">{problem}</p>{/if}
</div>

<style>
  p {
    margin: 0;
  }

  summary {
    cursor: pointer;
  }

  pre {
    margin: 8px 0;
    font-size: 13px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .button {
    margin-top: 10px;
  }
</style>

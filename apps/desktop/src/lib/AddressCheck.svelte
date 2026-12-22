<script lang="ts">
  import { previewAddress, type AddressPreview, type Hop } from "./api";
  import Icon from "./Icon.svelte";

  let input = $state("");
  let preview = $state<AddressPreview | null>(null);
  let problem = $state("");
  let latest = 0;

  async function check() {
    // Answers can come back out of order, so only the newest one counts.
    const turn = ++latest;
    if (!input.trim()) {
      preview = null;
      problem = "";
      return;
    }
    try {
      const answer = await previewAddress(input);
      if (turn !== latest) return;
      preview = answer;
      problem = "";
    } catch (error) {
      if (turn !== latest) return;
      preview = null;
      problem = String(error);
    }
  }

  function show({ user, host, port }: Hop) {
    const name = host.includes(":") ? `[${host}]` : host;
    return `${user ? `${user}@` : ""}${name}:${port}`;
  }
</script>

<div class="field">
  <label for="address">Address</label>
  <input
    id="address"
    type="text"
    placeholder="user@host"
    autocomplete="off"
    autocapitalize="off"
    spellcheck="false"
    aria-describedby="address-hint address-answer"
    aria-invalid={problem !== ""}
    bind:value={input}
    oninput={check}
  />
  <p id="address-hint" class="hint">You can also paste a whole ssh command.</p>

  <div id="address-answer" aria-live="polite">
    {#if problem}
      <p class="problem">{problem}</p>
    {:else if preview}
      <div class="answer">
        <Icon name={preview.route.kind === "vpn" ? "vpn" : "direct"} />
        <div>
          {#if preview.route.kind === "vpn"}
            <strong>Goes through the {preview.route.name} VPN</strong>
            <span>{preview.route.reason.value} is behind it.</span>
          {:else if preview.address.jumpHosts.length > 0}
            <strong>Connects through a jump host</strong>
          {:else}
            <strong>Connects directly</strong>
          {/if}
          {#if preview.address.user?.includes("@")}
            <!-- Only the last @ sign separates the user name from the host. -->
            <span class="mono">{show({ ...preview.address, user: null })}</span>
            <span>User name: <span class="mono">{preview.address.user}</span></span>
          {:else}
            <span class="mono">{show(preview.address)}</span>
          {/if}
          {#if preview.address.jumpHosts.length > 0}
            <span>Through {preview.address.jumpHosts.map(show).join(", then ")}</span>
          {/if}
          {#if preview.address.identityFile}
            <span>With the key {preview.address.identityFile}</span>
          {/if}
        </div>
      </div>
    {/if}
  </div>
</div>

<style>
  .field {
    width: 100%;
    max-width: 480px;
  }

  label {
    display: block;
    margin-bottom: 6px;
    font-weight: 600;
  }

  input {
    width: 100%;
    padding: 10px 12px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--paper);
    font-family: var(--mono);
  }

  input[aria-invalid="true"] {
    border-color: var(--danger);
  }

  p {
    margin: 6px 0 0;
  }

  .hint {
    color: var(--ink-soft);
  }

  .problem {
    margin-top: 12px;
    color: var(--danger);
  }

  .answer {
    display: flex;
    gap: 12px;
    margin-top: 12px;
    padding: 12px;
    border: 1px solid var(--accent);
    border-radius: 8px;
    background: var(--accent-tint);
  }

  .answer div {
    min-width: 0;
  }

  .answer div > span {
    display: block;
    color: var(--ink-soft);
    overflow-wrap: anywhere;
  }

  .mono {
    font-family: var(--mono);
  }
</style>

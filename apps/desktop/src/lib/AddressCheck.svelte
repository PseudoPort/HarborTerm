<script lang="ts">
  import { previewAddress, type AddressPreview, type Hop } from "./api";
  import Icon from "./Icon.svelte";
  import { vpns } from "./vpns.svelte";

  let {
    value = $bindable(),
    hint,
    element = $bindable(),
  }: { value: string; hint: string; element?: HTMLInputElement } = $props();

  const id = $props.id();
  let preview = $state<AddressPreview | null>(null);
  let problem = $state("");
  let latest = 0;

  $effect(() => {
    // Another list of VPNs can change the way.
    void vpns.list;
    void check(value);
  });

  async function check(input: string) {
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
  <label for={id}>Address</label>
  <input
    {id}
    class="mono"
    type="text"
    placeholder="user@host"
    autocomplete="off"
    autocapitalize="off"
    spellcheck="false"
    aria-describedby="{id}-hint {id}-answer"
    aria-invalid={problem !== ""}
    bind:value
    bind:this={element}
  />
  <p id="{id}-hint" class="hint">{hint}</p>

  <div id="{id}-answer" aria-live="polite">
    {#if problem}
      <p class="problem">{problem}</p>
    {:else if preview}
      <div class="answer">
        <Icon name={preview.route.kind === "vpn" ? "vpn" : "direct"} />
        <div>
          {#if preview.route.kind === "vpn"}
            <strong>Goes through the {vpns.name(preview.route.id)} VPN</strong>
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
</style>
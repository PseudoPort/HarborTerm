<script lang="ts">
  import AddressCheck from "./lib/AddressCheck.svelte";
  import { inApp } from "./lib/api";
  import Icon, { type IconName } from "./lib/Icon.svelte";

  type View = "terminal" | "files" | "hosts" | "vpn";

  const views: { id: View; label: string; icon: IconName; empty: string }[] = [
    { id: "terminal", label: "Terminal", icon: "terminal", empty: "No open tabs" },
    { id: "files", label: "Files", icon: "files", empty: "File transfer is not built yet" },
    { id: "hosts", label: "Hosts", icon: "hosts", empty: "No saved hosts" },
    { id: "vpn", label: "VPN", icon: "vpn", empty: "No VPN is set up" },
  ];

  let current = $state<View>("terminal");
  let view = $derived(views.find((v) => v.id === current)!);
</script>

{#if !inApp}
  <main>
    <h1>This page only works in the HarborTerm window</h1>
    <p>
      A browser cannot reach the app. Close this tab and use the window that opened by itself after
      <code>npm run tauri dev</code>.
    </p>
  </main>
{:else}
  <div class="app">
    <header>
      <Icon name="anchor" />
      <span>HarborTerm</span>
    </header>

    <nav aria-label="Main">
      {#each views as { id, label, icon } (id)}
        <button
          type="button"
          aria-current={current === id ? "page" : undefined}
          onclick={() => (current = id)}
        >
          <Icon name={icon} />
          {label}
        </button>
      {/each}
    </nav>

    <main>
      <h1>{view.empty}</h1>
      {#if current === "terminal"}
        <p>Connecting is not built yet. You can already check how an address is read.</p>
        <AddressCheck />
      {:else if current === "vpn"}
        <p>SSH and SFTP work without one.</p>
      {/if}
    </main>

    <footer>No VPN in use</footer>
  </div>
{/if}

<style>
  .app {
    display: grid;
    grid-template: 48px 1fr 32px / 80px 1fr;
    height: 100%;
  }

  header {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 16px;
    border-bottom: 1px solid var(--line);
    background: var(--bar);
    font-weight: 700;
  }

  nav {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 8px;
    border-right: 1px solid var(--line);
    background: var(--rail);
    overflow-y: auto;
  }

  nav button {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 9px 0;
    border: 1px solid transparent;
    border-radius: 10px;
    background: none;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }

  nav button:hover {
    background: var(--side);
  }

  nav button[aria-current="page"] {
    border-color: var(--line);
    background: var(--paper);
  }

  main {
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: 10vh 24px 24px;
    overflow: auto;
  }

  h1 {
    margin: 0 0 6px;
    font-size: 22px;
  }

  p {
    margin: 0 0 24px;
    color: var(--ink-soft);
    text-align: center;
  }

  footer {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    padding: 0 16px;
    border-top: 1px solid var(--line);
    background: var(--rail);
    color: var(--ink-soft);
    font-size: 12px;
  }
</style>

<script lang="ts">
  import type { Transfer } from "./api";
  import * as api from "./api";
  import { size, type FilesTab } from "./files.svelte";
  import Icon from "./Icon.svelte";

  let { tab, files }: { tab: FilesTab; files: number } = $props();

  const canPause = ["waiting", "running", "checking", "retrying"];

  let isPaused = $derived(
    tab.transfers.some(({ state }) => state.kind === "paused") &&
      !tab.transfers.some(({ state }) => canPause.includes(state.kind)),
  );
  let canChange = $derived(
    isPaused || tab.transfers.some(({ state }) => canPause.includes(state.kind)),
  );
  let hasFinished = $derived(tab.unfinished.length < tab.transfers.length);

  function percent({ size, sent, state }: Transfer) {
    if (state.kind === "done") return 100;
    if (state.kind === "skipped") return 0;
    // It is only complete once it has been checked.
    return size === 0 ? 0 : Math.min(99, Math.floor((sent / size) * 100));
  }

  function status({ state, skipped }: Transfer): string {
    const leftOut = skipped > 0 ? `, ${skipped} left out` : "";
    switch (state.kind) {
      case "waiting":
        return "Waiting";
      case "running":
        return state.resumed ? "Resumed after a break" : "Copying";
      case "checking":
        return "Comparing checksums";
      case "paused":
        return "Paused";
      case "retrying":
        return `${state.problem} Trying again.`;
      case "exists":
        return `${state.name} is already there`;
      case "skipped":
        return "Not replaced";
      case "failed":
        return state.problem;
      case "done":
        return state.check === "same"
          ? `Done, checksum matches${leftOut}`
          : state.check === "size"
            ? `Done${leftOut}`
            : `Done, but the original has changed since${leftOut}`;
    }
  }
</script>

<section aria-labelledby="transfers-{tab.id}">
  <header>
    <h2 id="transfers-{tab.id}">Transfers</h2>
    <button
      type="button"
      class="button"
      disabled={!canChange}
      onclick={() => api.pauseTransfers(files, !isPaused)}
    >
      <Icon name={isPaused ? "play" : "pause"} size={16} />
      {isPaused ? "Go on" : "Pause all"}
    </button>
    <button
      type="button"
      class="button"
      disabled={!hasFinished}
      onclick={() => api.clearTransfers(files)}
    >
      Clear finished
    </button>
  </header>
  <ul>
    {#each tab.transfers as transfer (transfer.id)}
      {const { id, name, state } = $derived(transfer)}
      {const speed = $derived(tab.speed(transfer))}
      <li>
        <span class="name" title={name}>
          <Icon name={transfer.isFolder ? "files" : "file"} size={16} />
          <span>{name}{transfer.isFolder ? `, ${transfer.files} files` : ""}</span>
        </span>
        <span class="direction">
          {transfer.direction === "upload" ? `To ${tab.host.name}` : "To this computer"}
        </span>
        <progress
          class={state.kind}
          max="100"
          value={percent(transfer)}
          aria-label="Progress of {name}"
        ></progress>
        <span class="number">{percent(transfer)}%</span>
        <span class="number speed">{speed === null ? "" : `${size(speed)}/s`}</span>
        <span class={["status", { bad: state.kind === "failed" }]} title={status(transfer)}>
          {status(transfer)}
        </span>
        <span class="buttons">
          {#if state.kind === "exists"}
            <button type="button" class="button" onclick={() => api.answerTransfer(files, id, "replace")}>
              Replace
            </button>
            <button type="button" class="button" onclick={() => api.answerTransfer(files, id, "skip")}>
              Keep the old one
            </button>
          {:else if state.kind === "failed"}
            <button type="button" class="button" onclick={() => api.retryTransfer(files, id)}>
              Try again
            </button>
          {/if}
          <button
            type="button"
            class="icon-button"
            title={state.kind === "done" ? "Remove from the list" : "Cancel"}
            aria-label={state.kind === "done" ? `Remove ${name} from the list` : `Cancel ${name}`}
            onclick={() => api.cancelTransfer(files, id)}
          >
            <Icon name="close" size={14} />
          </button>
        </span>
      </li>
    {:else}
      <li class="empty">Select files above, then upload or download them.</li>
    {/each}
  </ul>
</section>

<style>
  section {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border: 1px solid var(--line);
    border-radius: 12px;
    overflow: hidden;
    container-type: inline-size;
  }

  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px 8px 14px;
    border-bottom: 1px solid var(--line);
  }

  h2 {
    flex: 1;
    margin: 0;
    font-size: 15px;
  }

  .button {
    padding: 4px 10px;
    font-size: 13px;
  }

  ul {
    flex: 1;
    display: grid;
    grid-template-columns:
      minmax(80px, 1.4fr) minmax(70px, 0.8fr) minmax(60px, 1fr) 40px 76px minmax(110px, 1.6fr)
      auto;
    column-gap: 12px;
    align-content: start;
    min-height: 0;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }

  li {
    grid-column: 1 / -1;
    display: grid;
    grid-template-columns: subgrid;
    align-items: center;
    min-height: 38px;
    padding: 4px 10px 4px 14px;
    border-bottom: 1px solid var(--line);
    font-size: 13px;
  }

  li > span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  li > .status {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    white-space: normal;
    overflow-wrap: anywhere;
  }

  .name {
    display: flex;
    align-items: center;
    gap: 10px;
    font-weight: 600;
  }

  .name span {
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .name :global(svg) {
    flex: none;
  }

  .number {
    text-align: right;
  }

  .bad {
    color: var(--danger);
  }

  .buttons {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
  }

  progress {
    width: 100%;
    height: 8px;
    border: 0;
    border-radius: 4px;
    overflow: hidden;
    appearance: none;
    -webkit-appearance: none;
    background: var(--rail);
  }

  progress::-webkit-progress-bar {
    background: var(--rail);
  }

  progress::-webkit-progress-value {
    background: var(--accent);
  }

  progress.done::-webkit-progress-value {
    background: var(--good);
  }

  progress.failed::-webkit-progress-value {
    background: var(--danger);
  }

  @container (max-width: 700px) {
    ul {
      grid-template-columns: minmax(80px, 1.4fr) minmax(50px, 1fr) 40px minmax(110px, 1.6fr) auto;
    }

    .direction,
    .speed {
      display: none;
    }
  }

  .empty {
    display: block;
    padding: 12px 14px;
    border: 0;
    color: var(--ink-soft);
  }
</style>

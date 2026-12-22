<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "./api";
  import FilePanel from "./FilePanel.svelte";
  import type { FilesTab } from "./files.svelte";
  import Icon from "./Icon.svelte";
  import QuestionCard from "./QuestionCard.svelte";
  import TransferList from "./TransferList.svelte";
  import WayCard from "./WayCard.svelte";

  let { tab, visible }: { tab: FilesTab; visible: boolean } = $props();

  let files = $state<number | null>(null);
  let problem = $state("");
  let here = $state("");
  let there = $state("");
  let selectedHere = $state<string[]>([]);
  let selectedThere = $state<string[]>([]);
  let isOpen = true;

  onMount(() => {
    void open();
    return () => {
      isOpen = false;
      if (files !== null) void api.closeFiles(files);
    };
  });

  async function open() {
    try {
      const id = await api.openFiles(tab.host, receive);
      if (isOpen) files = id;
      else void api.closeFiles(id);
    } catch (error) {
      problem = String(error);
    }
  }

  function receive(event: api.FilesEvent) {
    if (event.kind === "transfer") {
      tab.show(event.transfer);
      // It needs no sign-in any more, or has given up on it.
      if (["running", "retrying", "failed"].includes(event.transfer.state.kind)) {
        settle();
      }
    } else if (event.kind === "transferGone") tab.remove(event.id);
    else if (event.kind === "step") tab.step = event.step;
    else if (event.kind !== "notice") tab.question = event;
  }

  /** The sign-in is over, one way or the other. */
  function settle() {
    tab.question = null;
    if (tab.step?.kind === "waitForVpn") tab.step = null;
  }

  function answer(answer: api.Answer | null) {
    const question = tab.question?.question;
    tab.question = null;
    if (question !== undefined && files !== null) void api.answerFiles(files, question, answer);
  }

  async function listRemote(id: number, path: string) {
    try {
      return await api.listRemote(id, path);
    } finally {
      settle();
    }
  }

  async function copy(direction: api.Direction) {
    if (files === null) return;
    const isUpload = direction === "upload";
    const [names, fromFolder, toFolder] = isUpload
      ? [selectedHere, here, there]
      : [selectedThere, there, here];
    problem = "";
    try {
      await api.addTransfers(
        files,
        names.map((name) => ({ direction, fromFolder, name, toFolder })),
      );
    } catch (error) {
      problem = String(error);
    }
  }
</script>

<div class={["files", { visible }]}>
  {#if problem}<p class="problem" role="alert">{problem}</p>{/if}
  {#if files !== null}
    {const id = $derived(files)}
    <div class="panels">
      <FilePanel
        title="This computer"
        subtitle="Local files"
        icon="computer"
        list={api.listLocal}
        create={api.createLocalFolder}
        arrived={tab.arrived.download}
        bind:path={here}
        bind:selected={selectedHere}
      />
      <div class="copy">
        <button
          type="button"
          class="button main"
          title="Upload"
          aria-label="Upload"
          disabled={selectedHere.length === 0 || !there}
          onclick={() => copy("upload")}
        >
          <Icon name="toRight" size={16} /> <span>Upload</span>
        </button>
        <button
          type="button"
          class="button"
          title="Download"
          aria-label="Download"
          disabled={selectedThere.length === 0 || !here}
          onclick={() => copy("download")}
        >
          <Icon name="toLeft" size={16} /> <span>Download</span>
        </button>
      </div>
      <FilePanel
        title={tab.host.name}
        subtitle={tab.host.address}
        icon="hosts"
        withRights
        list={(path) => listRemote(id, path)}
        create={(folder, name) => api.createRemoteFolder(id, folder, name)}
        arrived={tab.arrived.upload}
        bind:path={there}
        bind:selected={selectedThere}
      />
    </div>
    <TransferList {tab} files={id} />
  {/if}
  {#if tab.question}
    {#key tab.question.question}
      <QuestionCard question={tab.question} focus={visible} onanswer={answer} />
    {/key}
  {:else if tab.step?.kind === "waitForVpn"}
    <WayCard
      host={tab.host}
      vpn={tab.step.vpn}
      triedDirectly={tab.step.triedDirectly}
      goal="Open the files"
      focus={visible}
    />
  {/if}
</div>

<style>
  .files {
    position: relative;
    display: none;
    flex-direction: column;
    gap: 12px;
    height: 100%;
    padding: 14px;
  }

  .files.visible {
    display: flex;
  }

  .problem {
    margin: 0;
  }

  .panels {
    flex: 1 1 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    gap: 12px;
    min-height: 120px;
  }

  .copy {
    align-self: center;
    display: grid;
    gap: 10px;
  }

  @media (max-width: 800px) {
    .copy .button {
      padding: 8px;
    }

    .copy span {
      display: none;
    }
  }

  .files > :global(section) {
    flex: 0 0 clamp(110px, 30%, 280px);
  }

  .files > :global(.cover) {
    inset: 0;
  }
</style>

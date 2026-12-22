<script lang="ts">
  import type { Box, Pane, Split, Tab } from "./tabs.svelte";
  import Terminal from "./Terminal.svelte";

  let {
    tab,
    visible,
    onclose,
  }: { tab: Tab; visible: boolean; onclose: (pane: Pane) => void } = $props();

  let area: HTMLDivElement;

  const percent = (part: number) => `${part * 100}%`;

  function handle(split: Split, box: Box): Box {
    return split.direction === "right"
      ? { ...box, left: box.left + box.width * split.share, width: 0 }
      : { ...box, top: box.top + box.height * split.share, height: 0 };
  }

  function drag(event: PointerEvent, split: Split, box: Box) {
    if (event.buttons !== 1) return;
    const whole = area.getBoundingClientRect();
    const share =
      split.direction === "right"
        ? ((event.clientX - whole.left) / whole.width - box.left) / box.width
        : ((event.clientY - whole.top) / whole.height - box.top) / box.height;
    setShare(split, share);
  }

  function step(event: KeyboardEvent, split: Split) {
    const [less, more] =
      split.direction === "right" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
    if (event.key !== less && event.key !== more) return;
    event.preventDefault();
    setShare(split, split.share + (event.key === less ? -0.05 : 0.05));
  }

  function setShare(split: Split, share: number) {
    split.share = Math.min(0.9, Math.max(0.1, share));
  }
</script>

<div class={["tab", { visible }]} bind:this={area}>
  {#each tab.places.panes as { pane, box } (pane.id)}
    <div
      class="place"
      style:left={percent(box.left)}
      style:top={percent(box.top)}
      style:width={percent(box.width)}
      style:height={percent(box.height)}
    >
      <Terminal
        {pane}
        {visible}
        active={tab.active === pane}
        onactivate={() => (tab.active = pane)}
        onclose={() => onclose(pane)}
      />
    </div>
  {/each}
  {#each tab.places.splits as { split, box } (split.id)}
    {const line = $derived(handle(split, box))}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class="handle {split.direction}"
      role="separator"
      tabindex="0"
      aria-label="Size of the two halves"
      aria-orientation={split.direction === "right" ? "vertical" : "horizontal"}
      aria-valuenow={Math.round(split.share * 100)}
      style:left={percent(line.left)}
      style:top={percent(line.top)}
      style:width={percent(line.width)}
      style:height={percent(line.height)}
      onpointerdown={(event) => event.currentTarget.setPointerCapture(event.pointerId)}
      onpointermove={(event) => drag(event, split, box)}
      onkeydown={(event) => step(event, split)}
    ></div>
  {/each}
</div>

<style>
  .tab {
    position: absolute;
    inset: 0 12px 12px;
    display: none;
  }

  .tab.visible {
    display: block;
  }

  .place {
    position: absolute;
    padding: 4px;
  }

  .handle {
    position: absolute;
    touch-action: none;
  }

  /* A line has no width, so this is the part that one can grab. */
  .handle::after {
    content: "";
    position: absolute;
    inset: -4px;
    border-radius: 4px;
  }

  .handle:hover::after,
  .handle:focus-visible::after {
    background: var(--screen-accent);
  }

  .handle:focus-visible {
    outline: none;
  }

  .handle.right {
    cursor: col-resize;
  }

  .handle.down {
    cursor: row-resize;
  }
</style>
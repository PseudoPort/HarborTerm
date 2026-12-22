<script lang="ts">
  import { openWebsite, type Theme } from "./api";
  import { settings, textSizes } from "./settings.svelte";
  import { isMac } from "./shortcuts";
  import Switch from "./Switch.svelte";
  import { updates } from "./updates.svelte";

  const id = $props.id();

  const themes: { value: Theme; label: string }[] = [
    { value: "system", label: "Same as this computer" },
    { value: "light", label: "Light" },
    { value: "dark", label: "Dark" },
  ];

  let app = $derived(updates.app);
  let now = $derived(updates.now);
  let problem = $state("");

  /** Also the number that an older version has saved. */
  let lines = $derived(
    [...new Set([1_000, 10_000, 50_000, 100_000, settings.now.keptLines])].sort((a, b) => a - b),
  );

  async function showWebsite() {
    try {
      await openWebsite();
    } catch (error) {
      problem = String(error);
    }
  }
</script>

<div class="settings">
  <h1>Settings</h1>
  {#if settings.problem || problem}
    <p class="bad" role="alert">{settings.problem || problem}</p>
  {/if}

  <section aria-labelledby="{id}-look">
    <h2 id="{id}-look">Look</h2>
    <fieldset>
      <legend>Theme</legend>
      <div class="choices">
        {#each themes as { value, label } (value)}
          <label>
            <input
              type="radio"
              name="{id}-theme"
              {value}
              checked={settings.now.theme === value}
              onchange={() => settings.change({ theme: value })}
            />
            {label}
          </label>
        {/each}
      </div>
    </fieldset>
    <p>The terminals stay dark in both.</p>
  </section>

  <section aria-labelledby="{id}-terminal">
    <h2 id="{id}-terminal">Terminal</h2>
    <div class="pair">
      <div class="field">
        <label for="{id}-size">Text size</label>
        <input
          id="{id}-size"
          type="number"
          min={textSizes.smallest}
          max={textSizes.biggest}
          required
          aria-describedby="{id}-size-hint"
          value={settings.now.textSize}
          onchange={(event) => {
            const size = event.currentTarget.valueAsNumber;
            if (size > 0) void settings.change({ textSize: size });
            // The number can be the same as before, and then nothing draws it.
            event.currentTarget.value = String(settings.now.textSize);
          }}
        />
        <p class="hint" id="{id}-size-hint">
          In a terminal, press {isMac ? "Cmd" : "Ctrl"} with + or − to change it.
        </p>
      </div>
      <div class="field">
        <label for="{id}-lines">Lines to keep</label>
        <select
          id="{id}-lines"
          aria-describedby="{id}-lines-hint"
          value={settings.now.keptLines}
          onchange={(event) => settings.change({ keptLines: Number(event.currentTarget.value) })}
        >
          {#each lines as count (count)}
            <option value={count}>{count.toLocaleString("en")}</option>
          {/each}
        </select>
        <p class="hint" id="{id}-lines-hint">
          You can scroll back this far. More lines need more memory in every terminal.
        </p>
      </div>
    </div>
  </section>

  {#if app}
    <section aria-labelledby="{id}-updates">
      <h2 id="{id}-updates">Updates</h2>
      {#if app.canUpdate}
        <div role="status">
          {#if now.kind === "found"}
            <p class="strong">HarborTerm {now.version} is ready.</p>
            {#if now.notes}<p class="notes">{now.notes}</p>{/if}
            <p>HarborTerm closes for it and opens again. Terminals and transfers end.</p>
          {:else if now.kind === "installing"}
            <p id="{id}-progress">Installing HarborTerm {now.version}</p>
            <progress aria-labelledby="{id}-progress" value={now.done}></progress>
          {:else if now.kind === "newest"}
            <p>You have the newest version.</p>
          {/if}
        </div>
        {#if updates.problem}<p class="bad" role="alert">{updates.problem}</p>{/if}
        {#if now.kind === "found"}
          <button type="button" class="button main" onclick={() => updates.install()}>
            Install and restart
          </button>
        {/if}
        {#if now.kind !== "installing" && (now.kind !== "found" || updates.problem)}
          <button
            type="button"
            class="button"
            disabled={now.kind === "looking"}
            onclick={() => updates.look()}
          >
            {now.kind === "looking" ? "Looking" : "Look for a new version"}
          </button>
        {/if}
        <div class="switch">
          <Switch
            label="Look for a new version at every start"
            hint="HarborTerm asks GitHub for it, and never installs it without you"
            on={settings.now.lookForUpdates}
            onchange={(lookForUpdates) => settings.change({ lookForUpdates })}
          />
        </div>
      {:else}
        <p>This HarborTerm was built from the source, so it does not update itself.</p>
      {/if}
    </section>
  {/if}

  <section aria-labelledby="{id}-about">
    <h2 id="{id}-about">About HarborTerm</h2>
    {#if app}
      <p>Version {app.version}. Free and open source, under the Apache 2.0 license.</p>
      <button type="button" class="button" title={app.website} onclick={showWebsite}>
        Open the website
      </button>
    {/if}
  </section>
</div>

<style>
  .settings {
    flex: 1 0 auto;
    display: grid;
    grid-template-columns: minmax(0, 640px);
    align-content: start;
    gap: 14px;
    padding: 20px;
    background: var(--side);
  }

  h1,
  h2,
  p:not(.hint) {
    margin: 0;
  }

  h1 {
    font-size: 22px;
  }

  h2 {
    margin-bottom: 12px;
    font-size: 15px;
  }

  p {
    color: var(--ink-soft);
  }

  .bad {
    color: var(--danger);
  }

  .strong {
    color: var(--ink);
    font-weight: 600;
  }

  .notes {
    max-height: 160px;
    overflow: auto;
    overflow-wrap: anywhere;
    white-space: pre-line;
  }

  .button + .button {
    margin-left: 4px;
  }

  progress {
    width: 100%;
    margin-top: 8px;
    accent-color: var(--accent);
  }

  .switch {
    margin: 14px 0 -10px;
  }

  section {
    padding: 16px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--paper);
  }

  fieldset {
    margin: 0 0 8px;
    padding: 0;
    border: 0;
  }

  legend {
    margin-bottom: 6px;
    padding: 0;
    font-weight: 600;
  }

  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .choices label {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 14px 8px 12px;
    border: 1px solid var(--line);
    border-radius: 8px;
    cursor: pointer;
  }

  .choices label:has(:checked) {
    border-color: var(--accent);
    background: var(--accent-tint);
  }

  .choices input {
    margin: 0;
    accent-color: var(--accent);
  }

  .pair {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: 14px;
  }

  .button {
    margin-top: 12px;
  }
</style>

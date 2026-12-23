<script lang="ts">
  import { connectVpn, disconnectVpn, type Host, type VpnProfile } from "./api";
  import { clock } from "./clock.svelte";
  import Icon from "./Icon.svelte";
  import Switch from "./Switch.svelte";
  import { updates } from "./updates.svelte";
  import VpnQuestion from "./VpnQuestion.svelte";
  import { duration, explain, isToday, protocols, time, vpns } from "./vpns.svelte";

  let {
    vpn,
    hosts,
    onedit,
  }: { vpn: VpnProfile & { id: number }; hosts: Host[]; onedit: () => void } = $props();

  const id = $props.id();
  let report = $derived(vpns.report(vpn.id));
  let session = $derived(report.session);
  let question = $derived(vpns.question(vpn.id));
  let ports = $derived(vpns.ports(vpn.id));
  let timeLeft = $derived(vpns.timeLeft(vpn.id));
  let today = $derived(report.log.filter((entry) => isToday(entry.time)));
  let healed = $derived(today.filter(({ kind }) => kind === "back").length);
  let behind = $derived(hosts.filter((host) => vpns.behind.get(host.id ?? 0) === vpn.id));
  let steps = $derived([`HarborTerm ${updates.app?.version ?? ""}`, ...report.steps].join("\n"));
  let known = $derived([...vpn.learned.domains, ...vpn.learned.networks]);

  let problem = $state("");
  let copied = $state("");
  let network = $state("");
  let port = $state<number | null>(null);
  let goal = $state("");

  /** The app keeps every change at once. */
  async function change(part: Partial<VpnProfile>): Promise<boolean> {
    problem = "";
    try {
      await vpns.save({ ...vpn, ...part });
      return true;
    } catch (error) {
      problem = String(error);
      return false;
    }
  }

  async function copySteps() {
    try {
      await navigator.clipboard.writeText(steps);
      copied = steps;
    } catch (error) {
      problem = String(error);
    }
  }

  async function addNetwork(event: SubmitEvent) {
    event.preventDefault();
    if (network.trim() && (await change({ added: [...vpn.added, network] }))) network = "";
  }

  async function addForward(event: SubmitEvent) {
    event.preventDefault();
    const [, host, hostPort] = /^\s*(.+):(\d+)\s*$/.exec(goal) ?? [];
    if (!host || port === null) {
      problem = "A port forward needs a port here, and a host with its port, such as db1:5432.";
      return;
    }
    const forward = { port, host: host.replace(/^\[(.*)\]$/, "$1"), hostPort: Number(hostPort) };
    if (forward.hostPort > 65535 || port > 65535) {
      problem = "The highest port is 65535.";
      return;
    }
    if (await change({ forwards: [...vpn.forwards, forward] })) {
      port = null;
      goal = "";
    }
  }

  const portProblem = (number: number) => ports.find(({ port }) => port === number)?.problem;

  let share = $derived.by(() => {
    if (!session?.until) return 0;
    const whole = session.until - session.since;
    return Math.min(1, Math.max(0, (clock.now / 1000 - session.since) / whole));
  });
</script>

<div class="panel">
  <div class="head">
    <div>
      <h1>{vpn.name}</h1>
      <p>{protocols[vpn.protocol]} at {vpn.gateway}</p>
    </div>
    <button type="button" class="button" onclick={onedit}>Edit profile</button>
    {#if session}
      <button type="button" class="button main" onclick={() => disconnectVpn(vpn.id)}>
        Disconnect
      </button>
    {:else if report.state === "signingIn"}
      <button type="button" class="button" onclick={() => disconnectVpn(vpn.id)}>Cancel</button>
    {:else}
      <button type="button" class="button main" onclick={() => connectVpn(vpn.id)}>Connect</button>
    {/if}
  </div>

  {#if question}
    <section class="wide">
      <h2>Sign in to {vpn.name}</h2>
      {#key question.question}
        <VpnQuestion {question} focus onanswer={(answer) => vpns.answer(vpn.id, answer)} />
      {/key}
    </section>
  {:else if report.state === "signingIn" || report.renewing}
    <p class="note" role="status">Connecting to {vpn.gateway}</p>
  {:else if report.state === "reconnecting"}
    <div class={["note", { bad: report.problem }]} role="status">
      {#if report.problem}
        The connection is lost, and {report.problem}. The Wi-Fi may want a sign-in on its own page
        first. If it is another reason, sign in to the VPN again.
        <button type="button" class="button" onclick={() => connectVpn(vpn.id, true)}>
          Sign in again
        </button>
      {:else}
        The connection is lost. It comes back by itself.
      {/if}
    </div>
  {:else if report.problem}
    <div class="note bad">
      <p role="alert">Not connected: {report.problem}.</p>
      {#if report.steps.length > 0}
        <details>
          <summary>Steps of this sign-in</summary>
          <pre class="mono">{steps}</pre>
          <p>
            They leave out the address, your user name and your password, so you can send them to
            somebody who helps you.
          </p>
        </details>
        <button type="button" class="button" onclick={copySteps}>
          {copied === steps ? "Copied" : "Copy the steps"}
        </button>
      {/if}
    </div>
  {/if}
  {#if problem}<p class="note bad" role="alert">{problem}</p>{/if}

  {#if session}
    <dl>
      <div>
        <dt>Connected since</dt>
        <dd>{time(session.since)}</dd>
      </div>
      <div>
        <dt>Internal address</dt>
        <dd>{session.addresses[0] ?? "None"}</dd>
      </div>
      <div>
        <dt>Time left in this session</dt>
        <dd>{timeLeft === null ? "No limit" : duration(timeLeft)}</dd>
        {#if timeLeft !== null}<progress value={share} aria-label="Used time"></progress>{/if}
      </div>
      <div>
        <dt>Drops healed today</dt>
        <dd>{healed}</dd>
      </div>
    </dl>
  {/if}

  <div class="columns">
    <section>
      <h2>Behind this VPN</h2>
      <p>
        {#if behind.length > 0}
          These hosts use {vpn.name} by themselves:
          {behind.map(({ name }) => name).join(", ")}. All others connect directly.
        {:else}
          Hosts in these networks use {vpn.name} by themselves. All others connect directly.
        {/if}
      </p>
      {#if known.length + vpn.added.length > 0}
        <table>
          <thead>
            <tr><th>Network or name</th><th>Added by</th><td></td></tr>
          </thead>
          <tbody>
            {#each known as entry (entry)}
              <tr><td class="mono">{entry}</td><td>The gateway</td><td></td></tr>
            {/each}
            {#each vpn.added as entry, index (index)}
              <tr>
                <td class="mono">{entry}</td>
                <td>You</td>
                <td>
                  <button
                    type="button"
                    class="icon-button"
                    title="Remove"
                    aria-label="Remove {entry}"
                    onclick={() => change({ added: vpn.added.filter((_, i) => i !== index) })}
                  >
                    <Icon name="close" size={14} />
                  </button>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p>The gateway fills this list when you sign in, and you can add to it.</p>
      {/if}
      <form onsubmit={addNetwork}>
        <input
          type="text"
          class="mono"
          aria-label="Network or name"
          placeholder="10.20.0.0/16 or corp.example"
          spellcheck="false"
          bind:value={network}
        />
        <button type="submit" class="button"><Icon name="plus" size={16} /> Add</button>
      </form>
    </section>

    <section>
      <h2>Keep connected</h2>
      <Switch
        label="Reconnect after sleep or a network change"
        hint="Open tabs wait until it is back"
        on={vpn.reconnect}
        onchange={(reconnect) => change({ reconnect })}
      />
      <Switch
        label="Stay active while tabs are idle"
        hint="Sends a small message every 30 seconds"
        on={vpn.stayActive}
        onchange={(stayActive) => change({ stayActive })}
      />
      <Switch
        label="Warn me before the time limit"
        hint="15 minutes early, with a button to sign in again"
        on={vpn.warn}
        onchange={(warn) => change({ warn })}
      />
      <Switch
        label="Connect when HarborTerm starts"
        hint={vpn.atStart ? "On: it is ready before you need it" : "Off: it connects when a host needs it"}
        on={vpn.atStart}
        onchange={(atStart) => change({ atStart })}
      />
    </section>

    <section>
      <h2>Share with other programs</h2>
      <p class="above">The ports are open on this computer only, and only while the VPN is on.</p>
      <Switch
        label="SOCKS5 proxy on 127.0.0.1:{vpn.socksPort}"
        hint="For a browser or a database tool"
        on={vpn.socks}
        onchange={(socks) => change({ socks })}
      />
      {#if vpn.socks && portProblem(vpn.socksPort)}
        <p class="bad" role="alert">The proxy is closed: {portProblem(vpn.socksPort)}.</p>
      {/if}
      <div class="port">
        <label for="{id}-socks">Port of the proxy</label>
        <input
          id="{id}-socks"
          type="number"
          min="1"
          max="65535"
          value={vpn.socksPort}
          onchange={(event) => change({ socksPort: event.currentTarget.valueAsNumber || 1080 })}
        />
      </div>
      {#if vpn.forwards.length > 0}
        <table>
          <thead>
            <tr><th>Port here</th><th>Goes to</th><td></td></tr>
          </thead>
          <tbody>
            {#each vpn.forwards as forward, index (forward.port)}
              <tr>
                <td class="mono">{forward.port}</td>
                <td class="mono">
                  {forward.host}:{forward.hostPort}
                  {#if portProblem(forward.port)}
                    <span class="bad" role="alert">Closed: {portProblem(forward.port)}</span>
                  {/if}
                </td>
                <td>
                  <button
                    type="button"
                    class="icon-button"
                    title="Remove"
                    aria-label="Remove port {forward.port}"
                    onclick={() => change({ forwards: vpn.forwards.filter((_, i) => i !== index) })}
                  >
                    <Icon name="close" size={14} />
                  </button>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
      <form onsubmit={addForward}>
        <input
          type="number"
          class="short"
          min="1"
          max="65535"
          aria-label="Port on this computer"
          placeholder="15432"
          bind:value={port}
        />
        <input
          type="text"
          class="mono"
          aria-label="Goes to"
          placeholder="db1.corp.example:5432"
          spellcheck="false"
          bind:value={goal}
        />
        <button type="submit" class="button"><Icon name="plus" size={16} /> Add</button>
      </form>
    </section>

    <section>
      <h2>Today</h2>
      {#if today.length > 0}
        <ol>
          {#each [...today].reverse() as entry, index (today.length - index)}
            <li><span class="mono">{time(entry.time)}</span> <span>{explain(entry)}</span></li>
          {/each}
        </ol>
      {:else}
        <p>Nothing has happened yet.</p>
      {/if}
    </section>
  </div>
</div>

<style>
  .panel {
    flex: 1 0 auto;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-content: start;
    gap: 14px;
    padding: 20px;
    background: var(--side);
  }

  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
  }

  .head div {
    flex: 1 1 200px;
    min-width: 0;
  }

  h1,
  h2,
  p,
  dl,
  dd {
    margin: 0;
  }

  h1 {
    font-size: 22px;
    overflow-wrap: anywhere;
  }

  h2 {
    margin-bottom: 8px;
    font-size: 15px;
  }

  p {
    color: var(--ink-soft);
    overflow-wrap: anywhere;
  }

  .above {
    margin-bottom: 10px;
  }

  .bad {
    color: var(--danger);
  }

  .note {
    padding: 12px 16px;
    border: 1px solid var(--accent);
    border-radius: 8px;
    background: var(--accent-tint);
    color: var(--ink);
  }

  .note .button {
    display: block;
    margin-top: 10px;
  }

  .note.bad {
    border-color: var(--danger);
    background: var(--danger-tint);
  }

  .note p {
    color: inherit;
  }

  details {
    margin-top: 10px;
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

  dl {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
    gap: 14px;
  }

  dl div,
  section {
    padding: 16px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--paper);
  }

  .wide {
    max-width: 560px;
  }

  dt {
    color: var(--ink-soft);
    font-size: 13px;
  }

  dd {
    font-size: 18px;
    font-weight: 700;
  }

  progress {
    display: block;
    width: 100%;
    height: 6px;
    margin-top: 8px;
    border: 0;
    border-radius: 3px;
    background: var(--bar);
    appearance: none;
  }

  progress::-webkit-progress-bar {
    border-radius: 3px;
    background: var(--bar);
  }

  progress::-webkit-progress-value {
    border-radius: 3px;
    background: var(--accent);
  }

  .columns {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(340px, 100%), 1fr));
    gap: 14px;
  }

  table {
    width: 100%;
    margin-top: 12px;
    border-collapse: collapse;
  }

  thead {
    background: var(--side);
    color: var(--ink-soft);
    font-size: 13px;
  }

  th,
  td {
    padding: 7px 10px;
    border-bottom: 1px solid var(--line);
    font-weight: 400;
    text-align: left;
    overflow-wrap: anywhere;
  }

  th {
    font-weight: 600;
  }

  td:last-child {
    width: 24px;
    padding: 0 4px;
  }

  td .bad {
    display: block;
    font-family: var(--font);
  }

  form {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }

  input:not([type="checkbox"]) {
    min-width: 0;
    padding: 7px 10px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--paper);
  }

  form input {
    flex: 1;
  }

  form .short {
    flex: 0 0 90px;
  }

  .port {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 0 10px;
    color: var(--ink-soft);
  }

  .port input {
    width: 90px;
    color: var(--ink);
  }

  ol {
    max-height: 300px;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }

  li {
    display: flex;
    gap: 14px;
    padding: 8px 0;
    border-top: 1px solid var(--line);
  }

  li .mono {
    color: var(--ink-soft);
  }
</style>

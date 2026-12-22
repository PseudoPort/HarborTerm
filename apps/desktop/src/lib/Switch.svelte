<script lang="ts">
  let {
    label,
    hint,
    on,
    onchange,
  }: { label: string; hint: string; on: boolean; onchange: (on: boolean) => void } = $props();

  const id = $props.id();
</script>

<div class="row">
  <label for={id}>{label}</label>
  <p id="{id}-hint">{hint}</p>
  <input
    {id}
    type="checkbox"
    role="switch"
    aria-describedby="{id}-hint"
    checked={on}
    onchange={(event) => onchange(event.currentTarget.checked)}
  />
</div>

<style>
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    column-gap: 16px;
    padding: 10px 0;
    border-top: 1px solid var(--line);
  }

  label {
    font-weight: 600;
  }

  p {
    grid-row: 2;
    margin: 0;
    color: var(--ink-soft);
  }

  input {
    grid-area: 1 / 2 / span 2;
    width: 42px;
    height: 24px;
    margin: 0;
    border: 1.5px solid var(--ink-soft);
    border-radius: 12px;
    background: radial-gradient(circle at 10px, var(--ink-soft) 7px, transparent 7.5px);
    appearance: none;
    cursor: pointer;
  }

  input:checked {
    border-color: var(--accent);
    background: radial-gradient(circle at 29px, var(--paper) 7.5px, var(--accent) 8px);
  }
</style>

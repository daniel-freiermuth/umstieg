<!--
  A fallback of a change in the selection's timeline (cards.ts `FallbackRow`):
  a thin bar of its rides, waits and walks on the time the change's fallbacks
  share, faded from where it is back on the plan; its arrival, delay and
  the chance that its changes work on the right; its change stations (or trains) under it. The whole fallback as
  text is the row's tooltip and accessible name, and shows under it once the
  row is clicked (again: hidden). `onhover` follows the mouse over the row;
  a row going away under the mouse (its change collapsed from the keyboard)
  gets no pointerleave, so it ends its hover itself.
-->
<script lang="ts">
  import { onDestroy } from "svelte";
  import type { FallbackRow } from "./cards";

  const { row, onhover }: { row: FallbackRow; onhover: (hovered: boolean) => void } = $props();

  const id = $props.id();
  let open = $state(false);
  let width = $state(0);
  let hovered = false;
  const hover = (on: boolean): void => {
    hovered = on;
    onhover(on);
  };
  onDestroy(() => {
    if (hovered) onhover(false);
  });
  const pct = (share: number): string => `${String(share * 100)}%`;
</script>

<button
  type="button"
  class="row"
  title={row.text}
  aria-expanded={open}
  aria-controls={id}
  onclick={() => {
    open = !open;
  }}
  onpointerenter={(e) => {
    if (e.pointerType !== "touch") hover(true);
  }}
  onpointerleave={(e) => {
    if (e.pointerType !== "touch") hover(false);
  }}
>
  <span class="sr">{row.text}</span>
  <span class="bar" aria-hidden="true" bind:clientWidth={width}>
    {#each row.bar as s, j (j)}
      {#if s.kind === "ride"}
        <span class="block {s.service}" class:plan={s.plan} style:left={pct(s.left)} style:width={pct(s.width)}></span>
      {:else if s.kind === "walk"}
        <span class="walk" class:plan={s.plan} style:left={pct(s.left)} style:width={pct(s.width)}></span>
      {:else}
        <span
          class="wait {s.level}"
          class:plan={s.plan}
          class:tick={s.width * width < 3}
          style:left={pct(s.left)}
          style:width={pct(s.width)}
        ></span>
      {/if}
    {/each}
  </span>
  <span class="arrival" aria-hidden="true">
    <span class="time">{row.arrival}</span>
    <span class="delay {row.delay.level}">{row.delay.text}</span>
    {#if row.odds}<span class="odds" title="The chance that its changes work">{row.odds}</span>{/if}
  </span>
  <span class="foot" aria-hidden="true">{row.foot}</span>
  {#if row.back}<span class="back" aria-hidden="true">back on plan</span>{/if}
</button>
<div class="full" {id} hidden={!open}>{row.text}</div>

<style>
  .row {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 2px 10px;
    align-items: center;
    width: 100%;
    padding: 4px 6px;
    margin: 0 -6px;
    box-sizing: content-box;
    border: 0;
    border-radius: 6px;
    font: inherit;
    color: inherit;
    text-align: left;
    background: none;
    cursor: pointer;
  }
  .row:hover,
  .row[aria-expanded="true"] {
    background: color-mix(in srgb, var(--accent) 8%, transparent);
  }
  /* Read by screen readers instead of the bar: the fallback as text. */
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .bar {
    position: relative;
    display: block;
    height: 14px;
  }
  .bar > span {
    position: absolute;
    top: 0;
    height: 100%;
  }
  .block {
    min-width: 3px;
    border-radius: 4px;
    /* The gap between two blocks that touch, in the change's background. */
    box-shadow: 0 0 0 1px var(--change-bg, var(--bg));
  }
  .long {
    background: var(--long);
  }
  .regional {
    background: var(--regional);
  }
  .metro {
    background: var(--metro);
  }
  .local {
    background: var(--local);
  }
  .walk {
    background: radial-gradient(circle, var(--muted) 1px, transparent 1.4px) 0 50% / 4px 4px repeat-x;
  }
  /* A wait: a thin line across the middle, a change's coloured by its buffer. */
  .bar > .wait {
    top: calc(50% - 1px);
    height: 2px;
    background: var(--wait);
  }
  .bar > .wait.tick {
    top: 2px;
    height: calc(100% - 4px);
    min-width: 2px;
    transform: translateX(-1px);
    border-radius: 1px;
  }
  .wait.tight {
    background: var(--accent);
  }
  .wait.missed {
    background: var(--warn);
  }
  /* From where it is back on the plan: the plan's own trains. */
  .plan {
    opacity: 0.4;
  }
  .arrival {
    display: flex;
    gap: 6px;
    align-items: baseline;
    justify-content: flex-end;
    white-space: nowrap;
  }
  .time {
    font-size: 13px;
    font-weight: 700;
    font-variant-numeric: tabular-nums;
    color: var(--fg);
  }
  .odds {
    font-size: 11px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .delay {
    min-width: 3.2em;
    font-size: 11px;
    font-variant-numeric: tabular-nums;
  }
  .delay.ok {
    color: var(--ok);
  }
  .delay.late {
    color: var(--accent);
  }
  .delay.very {
    color: var(--warn);
  }
  .foot,
  .back {
    font-size: 10.5px;
    color: var(--muted);
  }
  .foot {
    grid-column: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .back {
    grid-column: 2;
    text-align: right;
    white-space: nowrap;
  }
  .full {
    margin: 2px 0 6px;
    padding-left: 8px;
    border-left: 2px solid color-mix(in srgb, var(--accent) 45%, transparent);
    color: var(--fg);
    overflow-wrap: anywhere;
  }
</style>

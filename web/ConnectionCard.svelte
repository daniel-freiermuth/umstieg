<!--
  A connection's card (cards.ts `Card`): times, duration, changes, worst
  buffer and the chance that every change works on top; the bar of rides,
  waits and walks on the card's own time
  scale, each ride's train colour under its block and the waits' minutes
  under them; the change stations. Phrasing elements only: the list's cards
  are buttons. `width` is the bar's in px, which its labels are fitted to;
  `ontrip` follows the mouse over the rides (a train, or null when left).
  `strengths` tints, lightly green, what it is among the best for
  (raptor.ts `strengths`): its times, its changes, its worst buffer, its chance.
-->
<script lang="ts">
  import { type Card, fit, waitLabels } from "./cards";
  import type { Strengths } from "./raptor";
  import { trainColor } from "./color";

  const {
    card,
    width,
    note = null,
    strengths = null,
    ontrip,
  }: {
    card: Card;
    width: number;
    note?: string | null;
    strengths?: Strengths | null;
    ontrip: (trip: number | null) => void;
  } = $props();

  const placed = $derived(waitLabels(card.bar, width));
  const pct = (share: number): string => `${String(share * 100)}%`;
</script>

<span class="top">
  <span class="times">
    <span class="time" class:best={strengths?.times}>{card.departure.time}</span>
    {#if card.departure.zone !== card.arrival.zone}<span class="zone">{card.departure.zone}</span>{/if}
    <span class="arrow">→</span>
    <span class="time" class:best={strengths?.times}>{card.arrival.time}</span>
    <span class="zone">{card.arrival.zone}</span>
  </span>
  <span class="side">
    <span class="duration">{card.duration}</span>
    <span class="chips">
      <span class="chip" class:best={strengths?.changes}>{card.changes}</span>
      {#if card.worst}<span
          class="chip {card.worst.level}"
          class:best={strengths?.buffer && card.worst.level !== "missed"}
        >
          {card.worst.text}
        </span>{/if}
      {#if card.odds}<span
          class="chip odds"
          class:best={strengths?.odds}
          title="The chance that every change works, from typical delays and the time needed to change trains"
        >
          {card.odds}
        </span>{/if}
    </span>
  </span>
</span>
<span class="bar">
  {#each card.bar as s, j (j)}
    {#if s.kind === "ride"}
      {@const label = fit(s.labels, s.width * width - 2)}
      <span
        class="block {s.service}"
        style:left={pct(s.left)}
        style:width={pct(s.width)}
        title={s.title}
        role="presentation"
        onpointerenter={(e) => {
          if (e.pointerType !== "touch") ontrip(s.trip);
        }}
        onpointerleave={(e) => {
          if (e.pointerType !== "touch") ontrip(null);
        }}
      >
        {label ?? ""}
      </span>
    {:else if s.kind === "walk"}
      <span class="walk" style:left={pct(s.left)} style:width={pct(s.width)} title={s.title}>
        {#if s.width * width >= 14}
          <svg viewBox="0 0 12 16" aria-hidden="true">
            <circle cx="7" cy="2.2" r="1.8" />
            <path d="M6.5 5 4.6 9.2l2.4 1.6-.6 4.6M6.5 5l1.4 3.6 2.4.9M5.4 7.3 2.6 8.4M4.6 9.2 2.4 15" />
          </svg>
        {/if}
      </span>
    {:else}
      <span
        class="wait {s.level}"
        class:tightest={s.tightest}
        class:tick={s.width * width < 3}
        style:left={pct(s.left)}
        style:width={pct(s.width)}
      ></span>
    {/if}
  {/each}
</span>
<span class="colours">
  {#each card.bar as s, j (j)}
    {#if s.kind === "ride"}
      <span style:left={pct(s.left)} style:width={pct(s.width)} style:background={trainColor(s.trip)}></span>
    {/if}
  {/each}
</span>
<span class="minutes">
  {#each card.bar as s, j (j)}
    {@const x = placed[j]}
    {#if s.kind === "wait" && x !== null && x !== undefined}
      <span class="wait-label {s.level}" class:tightest={s.tightest} style:left="{x}px">{s.text}</span>
    {/if}
  {/each}
</span>
{#if card.via.length || note}
  <span class="foot">
    {#if card.via.length}<span class="via">via {card.via.join(" · ")}</span>{/if}
    {#if note}<span class="note">{note}</span>{/if}
  </span>
{/if}

<style>
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 4px 12px;
    flex-wrap: wrap;
  }
  .times {
    display: flex;
    align-items: baseline;
    gap: 6px;
    white-space: nowrap;
  }
  .time {
    font-size: 22px;
    font-weight: 700;
    letter-spacing: -0.01em;
    font-variant-numeric: tabular-nums;
  }
  .zone {
    font-size: 11px;
    color: var(--muted);
  }
  .arrow {
    font-size: 18px;
    color: var(--muted);
  }
  /* What it is among the best for: a light green under the text. */
  .time.best {
    margin: 0 -3px;
    padding: 0 3px;
    border-radius: 5px;
    background: color-mix(in srgb, var(--ok) 14%, transparent);
  }
  .chip.best {
    background: color-mix(in srgb, var(--ok) 14%, transparent);
  }
  .side {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 4px;
    margin-left: auto;
  }
  .duration {
    font-size: 15px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 6px;
  }
  .chip {
    font-size: 11px;
    line-height: 18px;
    padding: 0 8px;
    border-radius: 9px;
    border: 1px solid var(--grid);
    white-space: nowrap;
  }
  .chip.tight {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 16%, transparent);
  }
  .chip.missed {
    border-color: var(--warn);
    background: color-mix(in srgb, var(--warn) 14%, transparent);
    color: var(--warn);
  }
  /* A narrow card: the duration and chips on a line of their own under the times. */
  @container card (max-width: 340px) {
    .side {
      flex-direction: row;
      align-items: center;
      margin-left: 0;
      gap: 8px;
    }
  }
  .bar,
  .colours,
  .minutes {
    position: relative;
    display: block;
  }
  .bar {
    height: 24px;
    margin-top: 14px;
  }
  .bar > span {
    position: absolute;
    top: 0;
    height: 100%;
  }
  .block {
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 3px;
    border-radius: 6px;
    color: #fff;
    font-size: 11px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    /* The gap between two blocks that touch. */
    box-shadow: 0 0 0 1px var(--panel-bg, var(--bg));
  }
  .block:hover {
    filter: brightness(1.12);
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
    display: flex;
    align-items: center;
    justify-content: center;
    background: radial-gradient(circle, var(--muted) 1px, transparent 1.4px) 0 50% / 4px 4px repeat-x;
    color: var(--muted);
  }
  .walk svg {
    width: 10px;
    height: 14px;
    padding: 0 1px;
    background: var(--panel-bg, var(--bg));
    fill: currentColor;
    stroke: currentColor;
    stroke-width: 1.3;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .walk svg path {
    fill: none;
  }
  /* A wait: a thin line across the middle; a change's coloured by its buffer, the tightest thicker. */
  .bar > .wait {
    top: calc(50% - 1px);
    height: 2px;
    background: var(--wait);
  }
  .bar > .wait.tightest {
    top: calc(50% - 1.5px);
    height: 3px;
  }
  .bar > .wait.tick {
    top: 3px;
    height: calc(100% - 6px);
    min-width: 3px;
    transform: translateX(-1.5px);
    border-radius: 1px;
  }
  .wait.tight {
    background: var(--accent);
  }
  .wait.missed {
    background: var(--warn);
  }
  .colours {
    height: 3px;
    margin-top: 3px;
  }
  .colours > span {
    position: absolute;
    top: 0;
    height: 3px;
    min-width: 3px;
    border-radius: 1.5px;
  }
  .minutes {
    height: 14px;
    margin-top: 2px;
  }
  .wait-label {
    position: absolute;
    top: 0;
    transform: translateX(-50%);
    font-size: 10px;
    line-height: 14px;
    color: var(--muted);
    white-space: nowrap;
  }
  .wait-label.tight {
    color: var(--accent);
  }
  .wait-label.missed {
    color: var(--warn);
  }
  .wait-label.tightest {
    font-weight: 600;
  }
  .foot {
    display: flex;
    gap: 8px;
    align-items: baseline;
    margin-top: 8px;
    font-size: 11px;
    color: var(--muted);
  }
  .via {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .note {
    margin-left: auto;
    white-space: nowrap;
    font-style: italic;
  }
</style>

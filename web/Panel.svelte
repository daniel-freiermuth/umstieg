<!--
  The side panel: the picks (each removed by clicking it), the title, and the
  best connections as cards (hovering one previews it, hovering one of its
  trains emphasises that train, clicking selects it) or the selected one:
  its card and its timeline, with the fallbacks under each change. Written by
  plot.ts (`panel`).
-->
<script lang="ts">
  import ConnectionCard from "./ConnectionCard.svelte";
  import { trainColor } from "./color";
  import type { Panel, PanelActions } from "./ui.svelte";

  const { panel, actions }: { panel: Panel; actions: PanelActions } = $props();

  /** A card's padding and border in px: its bar is the list's width less these. */
  const CARD_INSET = 14 + 1;
  let listWidth = $state(0);
  const barWidth = $derived(Math.max(0, listWidth - 2 * CARD_INSET));
</script>

<div class="panel" aria-busy={panel.busy}>
  <h2 class="title" class:busy={panel.busy}>{panel.title}</h2>
  <label
    class="switch"
    title="Board and leave trains only where passengers may (some long-distance trains don't take local passengers). Off: anywhere they stop, as the drawn network has it."
  >
    <input
      type="checkbox"
      checked={panel.restricted}
      onchange={(e) => {
        actions.restrict(e.currentTarget.checked);
      }}
    /> Respect boarding/alighting restrictions
  </label>
  {#if panel.picks.length}
    <div class="picks">
      {#each panel.picks as p (p.id)}
        <button
          type="button"
          class="pick"
          title="Click to remove"
          onclick={() => {
            actions.unpick(p.id);
          }}
        >
          <span>{p.info}</span><span class="x">×</span>
        </button>
      {/each}
      <div class="hint">Click more lines or stations to narrow down, the background to clear.</div>
    </div>
  {/if}
  <div class="details" bind:clientWidth={listWidth} style:--inset="{CARD_INSET - 1}px">
    {#if panel.selection}
      {@const s = panel.selection}
      {#if s.all > 1}
        <button type="button" class="back" onclick={actions.back}>← all {s.all} connections</button>
      {/if}
      <div class="connection selected">
        <ConnectionCard
          card={s.card}
          width={barWidth}
          ontrip={(trip: number | null) => {
            actions.selectedTrip(trip);
          }}
        />
        {#if s.failed !== null}
          <div class="status failed">The search failed: {s.failed}</div>
        {:else if s.changes === null}
          <div class="status">Finding the fallbacks…</div>
        {/if}
        <ol class="timeline">
          {#each s.timeline as e, j (j)}
            {#if e.kind === "ride"}
              <li
                class="leg"
                style:--service="var(--{e.service})"
                onpointerenter={(ev) => {
                  if (ev.pointerType !== "touch") actions.selectedTrip(e.trip);
                }}
                onpointerleave={(ev) => {
                  if (ev.pointerType !== "touch") actions.selectedTrip(null);
                }}
              >
                <div class="stop">
                  <span class="at">
                    {e.board.time}{#if e.board.zone}<span class="zone"> {e.board.zone}</span>{/if}
                  </span> <span class="station">{e.board.station}</span>
                </div>
                <div class="train">
                  <span class="badge" title={e.full}>{e.name}</span>
                  {#if e.towards}<span class="dest">→ {e.towards}</span>{/if}
                  <span class="takes">{e.takes}</span>
                  <span class="colour" style:background={trainColor(e.trip)}></span>
                </div>
                <div class="stop">
                  <span class="at">
                    {e.alight.time}{#if e.alight.zone}<span class="zone"> {e.alight.zone}</span>{/if}
                  </span> <span class="station">{e.alight.station}</span>
                </div>
              </li>
            {:else if e.kind === "walk"}
              <li class="walking">{e.text}</li>
            {:else}
              <li class="change" class:tightest={e.tightest}>
                <div class="head">
                  <span class="chip {e.level}">{e.chip}</span>
                  <span>change{e.walk ? `, ${e.walk}` : ""}</span>
                </div>
                {#if s.changes}
                  {@const { fallbacks, missed } = s.changes[e.k] ?? { fallbacks: [], missed: [] }}
                  <div class="fallbacks">
                    <div class="if">If missed:</div>
                    {#each fallbacks as f, k (k)}
                      <div class="fallback"><span>{f.line}</span> <span class="arrive">arrive {f.arrive}</span></div>
                    {:else}
                      {#if missed.length === 0}<div class="fallback none">no other connection from there</div>{/if}
                    {/each}
                    <!-- Those missing a change come last, under their label, as the missed connections in the list. -->
                    {#if missed.length > 0}
                      <div class="waits">{panel.missedLabel}</div>
                      {#each missed as f, k (k)}
                        <div class="fallback missed">
                          <span>{f.line}</span> <span class="arrive">arrive {f.arrive}</span>
                        </div>
                      {/each}
                    {/if}
                  </div>
                {/if}
              </li>
            {/if}
          {/each}
        </ol>
      </div>
    {:else}
      {#each panel.rows as row, k (row.i)}
        {#if row.missed && !panel.rows[k - 1]?.missed}
          <div class="divider" role="separator" aria-label={panel.missedLabel}></div>
        {/if}
        <!-- Previews follow a mouse or pen; a tap selects. -->
        <button
          type="button"
          class="connection"
          onpointerenter={(e) => {
            if (e.pointerType !== "touch") actions.preview(row.i);
          }}
          onpointerleave={(e) => {
            if (e.pointerType !== "touch") actions.preview(null);
          }}
          onclick={() => {
            actions.select(row.i);
          }}
        >
          <span class="sr">{row.header}{row.beaten ? " · beaten overall" : ""} {row.route}</span>
          <span class="face" aria-hidden="true">
            <ConnectionCard
              card={row.card}
              width={barWidth}
              note={row.beaten ? "beaten overall" : null}
              ontrip={(trip: number | null) => {
                actions.preview(row.i, trip ?? undefined);
              }}
            />
          </span>
        </button>
      {/each}
      {#if panel.more > 0}
        <div class="hint">… and {panel.more} more: click lines or stations to narrow down.</div>
      {/if}
    {/if}
  </div>
</div>

<style>
  .panel {
    display: flex;
    flex-direction: column;
    font-size: 12px;
  }
  .title {
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--muted);
    margin: 4px 0 8px;
  }
  /* While the page's worker searches (the list, the picks' list, the
     selection's fallbacks): a light runs along under the title. */
  .title.busy::after {
    content: "";
    display: block;
    height: 2px;
    margin-top: 6px;
    border-radius: 1px;
    background: linear-gradient(90deg, transparent, var(--accent), transparent) no-repeat;
    background-size: 40% 100%;
    animation: searching 1.2s ease-in-out infinite;
  }
  @keyframes searching {
    from {
      background-position: -60% 0;
    }
    to {
      background-position: 160% 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .title.busy::after {
      animation: none;
      background-size: 100% 100%;
      opacity: 0.5;
    }
  }
  .switch {
    display: flex;
    gap: 6px;
    align-items: center;
    margin-bottom: 8px;
    cursor: pointer;
  }
  .picks {
    margin-bottom: 10px;
  }
  button {
    font: inherit;
    color: inherit;
    text-align: left;
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
  }
  .pick {
    display: flex;
    width: 100%;
    gap: 6px;
    align-items: baseline;
    padding: 4px 8px;
    margin-bottom: 4px;
    border-radius: 8px;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, var(--grid));
    background: color-mix(in srgb, var(--accent) 10%, var(--bg));
  }
  .pick .x {
    margin-left: auto;
    color: var(--muted);
  }
  .pick:hover .x {
    color: var(--warn);
  }
  .hint {
    color: var(--muted);
    font-size: 11px;
    margin: 2px 0 4px;
  }
  /* A connection: a raised card, its content (ConnectionCard) sized by the card. */
  .connection {
    display: block;
    width: 100%;
    padding: 12px var(--inset) 10px;
    margin-bottom: 10px;
    border-radius: 12px;
    border: 1px solid var(--grid);
    background: var(--bg);
    --panel-bg: var(--bg);
    box-shadow: 0 1px 2px rgb(0 0 0 / 5%);
    container: card / inline-size;
    transition:
      border-color 0.15s,
      box-shadow 0.15s;
  }
  button.connection:hover,
  button.connection:focus-visible {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--grid));
    box-shadow:
      0 1px 2px rgb(0 0 0 / 6%),
      0 6px 18px rgb(0 0 0 / 8%);
  }
  .face {
    display: block;
  }
  /* Read by screen readers instead of the card's pieces: the connection as text. */
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  /* Above the connections that miss a change: they work only if a train waits. */
  .divider {
    height: 0;
    margin: 6px 0 16px;
    border-top: 1px dashed color-mix(in srgb, var(--warn) 45%, var(--grid));
  }
  .back {
    color: var(--accent);
    display: block;
    margin-bottom: 8px;
  }
  .status {
    margin-top: 12px;
    color: var(--accent);
  }
  .status.failed {
    color: var(--warn);
  }
  /* The selection's timeline: stops on a rail, the trains between them, the changes with their fallbacks. */
  .timeline {
    list-style: none;
    margin: 14px 0 0;
    padding: 0;
  }
  .leg {
    position: relative;
    padding-left: 16px;
  }
  /* The rail: a line in the train's type of service from the boarding stop to the alighting one, a dot at each. */
  .leg::before {
    content: "";
    position: absolute;
    left: 4px;
    top: 9px;
    bottom: 9px;
    width: 2px;
    border-radius: 1px;
    background: var(--service);
  }
  .stop {
    position: relative;
    display: flex;
    gap: 8px;
    align-items: baseline;
  }
  .stop::before {
    content: "";
    position: absolute;
    left: -15px;
    top: 5px;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    border: 2px solid var(--fg);
    background: var(--bg);
  }
  .at {
    font-weight: 700;
    font-size: 13px;
    font-variant-numeric: tabular-nums;
  }
  /* A time's zone, where it isn't the arrival's: as small as the card's. */
  .at .zone {
    font-weight: 400;
    font-size: 11px;
    color: var(--muted);
  }
  .station {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .train {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px 8px;
    margin: 6px 0;
    color: var(--muted);
  }
  .badge {
    padding: 1px 7px;
    border-radius: 6px;
    color: #fff;
    font-weight: 600;
    font-size: 11px;
    background: var(--service);
  }
  .takes {
    margin-left: auto;
    font-size: 11px;
  }
  .colour {
    /* A line of its own under the train, however much room the train's line leaves: 120 px
       and a margin making up the rest. Capping a 100 % basis instead (max-width) let it sit
       beside a short train's duration ("ICE 203 → Basel SBB 1h26"): flex breaks lines by
       the capped size. */
    flex: 0 0 min(120px, 100%);
    margin-right: calc(100% - min(120px, 100%));
    height: 3px;
    border-radius: 1.5px;
  }
  .walking {
    padding: 6px 0 6px 16px;
    color: var(--muted);
    font-style: italic;
  }
  .change {
    margin: 8px 0 8px 16px;
    padding: 8px 10px;
    border-radius: 8px;
    background: color-mix(in srgb, var(--grid) 45%, transparent);
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 8px;
    color: var(--muted);
  }
  .chip {
    font-size: 11px;
    line-height: 18px;
    padding: 0 8px;
    border-radius: 9px;
    border: 1px solid var(--grid);
    background: var(--bg);
    color: var(--fg);
    white-space: nowrap;
  }
  .chip.tight {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 16%, var(--bg));
  }
  .chip.missed {
    border-color: var(--warn);
    background: color-mix(in srgb, var(--warn) 14%, var(--bg));
    color: var(--warn);
  }
  .change.tightest .chip {
    font-weight: 600;
  }
  .fallbacks {
    margin-top: 6px;
    font-size: 11px;
  }
  .if {
    color: var(--accent);
    font-weight: 600;
    margin-bottom: 2px;
  }
  .fallback {
    padding: 2px 0 2px 8px;
    border-left: 2px solid color-mix(in srgb, var(--accent) 45%, transparent);
    margin-top: 2px;
  }
  /* Those missing a change: under their label, a warning's colour where the others have the accent. */
  .waits {
    color: var(--warn);
    margin: 6px 0 2px;
  }
  .fallback.missed {
    border-left-color: color-mix(in srgb, var(--warn) 45%, transparent);
  }
  .arrive {
    color: var(--muted);
    white-space: nowrap;
  }
  .none {
    color: var(--muted);
  }
</style>

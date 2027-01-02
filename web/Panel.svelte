<!--
  The side panel: the picks (each removed by clicking it), the title, and the
  best connections as cards (hovering one previews it until another is hovered
  or the list is left, hovering one of its
  trains emphasises that train, clicking selects it; each a link, so a
  middle click opens it in a new tab) or the selected one:
  its card and its timeline, with the fallbacks behind each change as small
  bars (FallbackBar.svelte; hovering one emphasises it in the plot),
  collapsed until the change is clicked. The list's order is chosen above it.
  Written by plot.ts (`panel`).
-->
<script lang="ts">
  import ConnectionCard from "./ConnectionCard.svelte";
  import FallbackBar from "./FallbackBar.svelte";
  import { trainColor } from "./color";
  import { SvelteSet } from "svelte/reactivity";
  import { ORDERS, type Order } from "./connections";
  import { MAX_TRANSFER, transferIn } from "./transfer";
  import type { Panel, PanelActions } from "./ui.svelte";

  const { panel, actions }: { panel: Panel; actions: PanelActions } = $props();

  /** A card's padding and border in px: its bar is the list's width less these. */
  const CARD_INSET = 14 + 1;
  let listWidth = $state(0);
  const barWidth = $derived(Math.max(0, listWidth - 2 * CARD_INSET));

  const uid = $props.id();
  const selected = $derived(panel.selection?.i ?? null);
  /**
   * The changes whose fallbacks are open, by their place: none at first, again
   * for another connection selected; kept while the same one stays (its
   * fallbacks found anew after a flip of the switch too).
   */
  const expanded = $derived({ of: selected, open: new SvelteSet<number>() });
  const toggle = (k: number): void => {
    if (!expanded.open.delete(k)) expanded.open.add(k);
  };
  /** Each order as the menu names it. */
  const ORDER_NAMES: Record<Order, string> = {
    departure: "departure",
    arrival: "arrival",
    duration: "duration",
    changes: "fewest changes",
    buffer: "most buffer",
  };
</script>

<div class="panel" aria-busy={panel.busy}>
  <h2 class={["title", { busy: panel.busy, failed: panel.failed }]}><span>{panel.title}</span></h2>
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
  <label
    class="switch"
    title="How long you need to get from one train to the next at a station: shorter changes are flagged ⚠, and each change's chance of working counts from it. A walk taking longer counts in its place. Kept for every plot."
  >
    Time to change trains
    <input
      class="minutes"
      type="number"
      min="0"
      max={MAX_TRANSFER}
      step="1"
      value={panel.transfer}
      onchange={(e) => {
        const minutes = transferIn(e.currentTarget.value);
        if (minutes === null) e.currentTarget.value = String(panel.transfer);
        else actions.transfer(minutes);
      }}
    /> min
  </label>
  {#if panel.drawFailed !== null}
    <div class="status failed">The plot's fallbacks are left out, their search failed: {panel.drawFailed}</div>
  {/if}
  {#if !panel.selection}
    <label class="order">
      Order by
      <select
        value={panel.order}
        onchange={(e) => {
          const o = ORDERS.find((o) => o === e.currentTarget.value);
          if (o) actions.reorder(o);
        }}
      >
        {#each ORDERS as o (o)}<option value={o}>{ORDER_NAMES[o]}</option>{/each}
      </select>
    </label>
  {/if}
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
      {const s = $derived(panel.selection)}
      {#if s.all > 1}
        <button type="button" class="back" onclick={actions.back}>← all {s.all} connections</button>
      {/if}
      <div class="connection selected">
        <ConnectionCard
          card={s.card}
          strengths={s.strengths}
          width={barWidth}
          ontrip={(trip: number | null) => {
            actions.selectedTrip(trip);
          }}
        />
        {#if s.booking !== null}
          <a class="booking" href={s.booking} target="_blank" rel="noopener noreferrer">
            Prices and tickets on bahn.de ↗
          </a>
        {/if}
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
              {const ch = $derived(s.changes?.[e.k] ?? null)}
              {const any = $derived(ch !== null && ch.fallbacks.length + ch.missed.length > 0)}
              {const open = $derived(any && expanded.open.has(e.k))}
              {const change = $derived(e.walk ? `change, ${e.walk}` : "change")}
              {const hover = $derived((k: number) => (hovered: boolean) => {
                actions.selectedFallback(hovered ? { change: e.k, k } : null);
              })}
              <li class={["change", { tightest: e.tightest }]}>
                <!-- The change, and once its fallbacks are found what is behind it: how many, the first to land. -->
                {#snippet head()}
                  <span class="chip {e.level}">{e.chip}</span>
                  <span>{change}</span>
                  {#if ch}
                    <span class="summary">
                      {#if !any}
                        · no other connection from there
                      {:else}
                        · {ch.count} ·
                        {#if ch.best}
                          best <b>{ch.best.arrival}</b>
                          <span class="delay {ch.best.delay.level}">{ch.best.delay.text}</span>
                        {:else}
                          <span class="only">only if a train waits</span>
                        {/if}
                      {/if}
                    </span>
                  {/if}
                {/snippet}
                {#if ch && any}
                  <button
                    type="button"
                    class="head"
                    aria-expanded={open}
                    aria-controls="{uid}-{e.k}"
                    onclick={() => {
                      toggle(e.k);
                    }}
                  >
                    {@render head()}<span class="chevron" aria-hidden="true">›</span>
                  </button>
                  <div class="fallbacks" id="{uid}-{e.k}" hidden={!open}>
                    {#if open}
                      <div class="if">If missed:</div>
                      {#each ch.fallbacks as f (f.text)}
                        <FallbackBar row={f} onhover={hover(f.k)} />
                      {/each}
                      <!-- Those missing a change come last, under their label, as the missed connections in the list. -->
                      {#if ch.missed.length > 0}
                        <div class="waits">{panel.missedLabel}</div>
                        {#each ch.missed as f (f.text)}
                          <FallbackBar row={f} onhover={hover(f.k)} />
                        {/each}
                      {/if}
                    {/if}
                  </div>
                {:else}
                  <div class="head">{@render head()}</div>
                {/if}
              </li>
            {/if}
          {/each}
        </ol>
      </div>
    {:else}
      <!-- Previews follow a mouse or pen; a tap selects. Leaving a card keeps
           its preview until the next card is entered or the list is left, so
           crossing the gap between two cards doesn't redraw the plot unfocused. -->
      <div
        class="cards"
        role="presentation"
        onpointerleave={(e) => {
          if (e.pointerType !== "touch") actions.preview(null);
        }}
      >
        {#each panel.rows as row, k (row.i)}
          {#if row.missed && !panel.rows[k - 1]?.missed}
            <div class="divider" role="separator" aria-label={panel.missedLabel}></div>
          {/if}
          <a
            class="connection"
            href={row.href}
            onpointerenter={(e) => {
              if (e.pointerType !== "touch") actions.preview(row.i);
            }}
            onclick={(e) => {
              // The browser's own: a new tab, a new window, a download.
              if (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
              e.preventDefault();
              actions.select(row.i);
            }}
          >
            <span class="sr">{row.header}{row.beaten ? " · beaten overall" : ""} {row.route}</span>
            <span class="face" aria-hidden="true">
              <ConnectionCard
                card={row.card}
                strengths={row.strengths}
                width={barWidth}
                note={row.beaten ? "beaten overall" : null}
                ontrip={(trip: number | null) => {
                  actions.preview(row.i, trip ?? undefined);
                }}
              />
            </span>
          </a>
        {/each}
      </div>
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
    position: relative;
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--muted);
    margin: 4px 0 8px;
  }
  /* One line, however narrow the panel: the title changes for a search, and a line more or less would move what is
     below. A failure is read whole. */
  .title:not(.failed) > span {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* While the page's worker searches (the list, the picks' list, the
     selection's fallbacks): a light runs along under the title, in its
     margin, so nothing below moves as it comes and goes. */
  .title.busy::after {
    content: "";
    position: absolute;
    inset: calc(100% + 3px) 0 auto;
    height: 2px;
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
  .order {
    display: flex;
    gap: 6px;
    align-items: center;
    margin-bottom: 8px;
  }
  .minutes {
    width: 4em;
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
  a.connection {
    color: inherit;
    text-decoration: none;
  }
  a.connection:hover,
  a.connection:focus-visible {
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
  .booking {
    display: inline-block;
    margin-top: 10px;
    color: var(--accent);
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
    /* Opaque, so the fallbacks' blocks can part in it (FallbackBar.svelte). */
    --change-bg: color-mix(in srgb, var(--grid) 45%, var(--bg));
    background: var(--change-bg);
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 8px;
    width: 100%;
    color: var(--muted);
  }
  /* A change with fallbacks opens and closes them: a chevron on the right, turned down while open. */
  button.head:hover .summary,
  button.head:focus-visible .summary {
    color: var(--fg);
  }
  .chevron {
    margin-left: auto;
    font-size: 14px;
    line-height: 1;
    transition: transform 0.15s;
  }
  button.head[aria-expanded="true"] .chevron {
    transform: rotate(90deg);
  }
  .summary b {
    color: var(--fg);
    font-variant-numeric: tabular-nums;
  }
  /* The first to land's delay, as its row says it: green on time, amber, red from an hour. */
  .delay.ok {
    color: var(--ok);
  }
  .delay.late {
    color: var(--accent);
  }
  .delay.very {
    color: var(--warn);
  }
  .only {
    color: var(--warn);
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
  /* Those missing a change: under a dashed line and their label, in a warning's colour. */
  .waits {
    color: var(--warn);
    margin: 8px 0 2px;
    padding-top: 6px;
    border-top: 1px dashed color-mix(in srgb, var(--warn) 60%, transparent);
  }
  @media (prefers-reduced-motion: reduce) {
    .chevron {
      transition: none;
    }
  }
</style>

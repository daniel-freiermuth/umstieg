<!--
  The side panel: the picks (each removed by clicking it), the title, and the
  best connections (hovering one previews it, clicking selects it) or the
  selected one with its fallbacks per change. Written by plot.ts (`panel`).
-->
<script lang="ts">
  import type { Panel, PanelActions } from "./ui.svelte";

  const { panel, actions }: { panel: Panel; actions: PanelActions } = $props();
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
  <div class="details">
    {#if panel.selection}
      {@const s = panel.selection}
      {#if s.all > 1}
        <button type="button" class="back" onclick={actions.back}>← all {s.all} connections</button>
      {/if}
      <b class="text">{s.header}</b>
      <div class="text">{s.route}</div>
      {#if s.failed !== null}
        <div class="change fb">The search failed: {s.failed}</div>
      {:else if s.changes === null}
        <div class="change fb">Finding the fallbacks…</div>
      {:else}
        <!-- Every change, also one nothing goes from if missed: the riskiest. -->
        {#each s.changes as ch, k (k)}
          <div class="change">
            <div class="fb">If the change at {ch.at} is missed:</div>
            {#each ch.fallbacks as f, j (j)}
              {#if f.label}
                <div class="missed-label">{f.text}</div>
              {:else}
                <div class="fb text">{f.text}</div>
              {/if}
            {:else}
              <div class="fb">no other connection from there</div>
            {/each}
          </div>
        {/each}
      {/if}
    {:else}
      {#each panel.rows as row, k (row.i)}
        {#if row.missed && !panel.rows[k - 1]?.missed}
          <div class="missed-label">{panel.missedLabel}</div>
        {/if}
        <!-- Previews follow a mouse or pen; a tap selects. -->
        <button
          type="button"
          class="candidate"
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
          {#if row.beaten}<b class="text">{row.header}</b> <span class="unlisted">· beaten overall</span>{:else}<b
              class="text"
            >
              {row.header}
            </b>{/if}<span class="route text">
            {row.route}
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
  /* The texts keep their spacing ("09:21 CET → 12:41 CET  3h20") and line breaks. */
  .text {
    white-space: pre-wrap;
  }
  b.text {
    display: block;
  }
  .fb {
    color: var(--accent);
  }
  .change {
    margin-top: 1.4em;
  }
  .missed-label {
    color: var(--warn);
    font-size: 11px;
    margin: 10px 0 4px;
  }
  .candidate {
    display: block;
    width: 100%;
    padding: 4px 6px;
    border-radius: 4px;
  }
  /* "· beaten overall" follows the header on its line. */
  .candidate b.text {
    display: inline;
  }
  .candidate:hover,
  .candidate:focus-visible {
    background: var(--grid);
  }
  .unlisted {
    color: var(--muted);
    font-size: 11px;
  }
  .route {
    display: block;
    color: var(--muted);
    font-size: 11px;
  }
  .back {
    color: var(--accent);
    display: block;
    margin-bottom: 6px;
  }
</style>

<!--
  How to read and use the plot: a button in the plot's corner, opening on
  hover; a click (a tap) keeps it open until the next press elsewhere. Nothing
  pressed, scrolled or clicked in it reaches the plot: no panning, zooming or
  clearing from inside it.
-->
<script lang="ts">
  import { on } from "svelte/events";
  import { trainColor } from "./color";
  import { linkParts } from "./links";
  import type { Legend } from "./ui.svelte";

  const { tz, description, unit, about }: Legend = $props();
  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();

  $effect(() => {
    const card = root;
    if (!card) return;
    // `on`, not addEventListener: the button's own click (delegated) runs first.
    const offs = ["pointerdown", "wheel", "dblclick", "click"].map((type) =>
      on(card, type, (e) => {
        e.stopPropagation();
      }),
    );
    // Captured: the plot stops its clicks from bubbling.
    offs.push(
      on(
        document,
        "pointerdown",
        (e) => {
          if (!(e.target instanceof Node && card.contains(e.target))) open = false;
        },
        { capture: true },
      ),
    );
    return () => {
      for (const off of offs) off();
    };
  });
</script>

{#snippet swatch(stroke: string, width: number, dash = "")}
  <svg width="28" height="8" aria-hidden="true">
    <line
      x1="2"
      y1="4"
      x2="26"
      y2="4"
      {stroke}
      stroke-width={width}
      stroke-linecap="round"
      stroke-dasharray={dash || undefined}
    />
  </svg>
{/snippet}

<div class={["info", { open }]} bind:this={root}>
  <button
    class="info-btn"
    type="button"
    aria-label="How to read the plot"
    aria-expanded={open}
    onclick={() => {
      open = !open;
    }}
  >
    i
  </button>
  <div class="info-body">
    <h3>Reading the plot</h3>
    <p><b>x</b> time ({tz}) · <b>y</b> {description} ({unit}), goal at the bottom</p>
    <ul>
      <li>
        <svg width="28" height="8" aria-hidden="true">
          <line x1="2" y1="6" x2="14" y2="2" stroke={trainColor(1)} stroke-width="2" stroke-linecap="round" /><line
            x1="14"
            y1="6"
            x2="26"
            y2="2"
            stroke={trainColor(2)}
            stroke-width="2"
            stroke-linecap="round"
          />
        </svg><span>riding, one colour per train: steeper is faster, parallel is the same route later</span>
      </li>
      <li>{@render swatch("var(--wait)", 1.2)}<span>waiting</span></li>
      <li>
        {@render swatch("var(--warn)", 1.6)}<span>
          a change below the minimum transfer, or missed ✗: works only if a train waits
        </span>
      </li>
      <li>{@render swatch("var(--wait)", 1.2, "3 3")}<span>walking</span></li>
      <li>
        {@render swatch(trainColor(3), 2.2, "7 4")}<span>
          fallbacks of the selection, <span style="color:var(--accent)">orange dots</span> their waits
        </span>
      </li>
    </ul>
    <h3>Using it</h3>
    <ul class="muted">
      <li>
        Hover a line or station name (where names are crowded out, beside a row's tick): what is reachable through it.
      </li>
      <li>
        Click it: only the best connections passing it are listed; click more to narrow down, the background to clear.
      </li>
      <li>Wheel zooms (Shift: time only, Alt: height only), drag pans, two fingers zoom, double-click resets.</li>
    </ul>
    <h3>This search</h3>
    <ul class="muted">
      {#each about as line, i (i)}
        <li>
          <span>
            {#each linkParts(line) as part, k (k)}{#if part.url}<a href={part.url} target="_blank" rel="noopener">
                  {part.text}
                </a>{:else}{part.text}{/if}{/each}
          </span>
        </li>
      {/each}
    </ul>
  </div>
</div>

<style>
  /* It spans the plot's height so the card can scroll within it, but only the
     button and the open card take the pointer: closed, the plot is all the plot's. */
  .info {
    position: absolute;
    top: 10px;
    right: 12px;
    bottom: 10px;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    cursor: default;
    user-select: text;
    pointer-events: none;
  }
  .info-btn {
    position: relative;
    flex-shrink: 0;
    pointer-events: auto;
    width: 28px;
    height: 28px;
    padding: 0;
    border-radius: 50%;
    border: 1px solid var(--grid);
    background: var(--panel);
    color: var(--muted);
    font:
      italic 600 15px/1 Georgia,
      "Times New Roman",
      serif;
    box-shadow: var(--shadow);
    cursor: pointer;
    transition:
      color 0.15s,
      border-color 0.15s;
  }
  .info:hover .info-btn,
  .info.open .info-btn,
  .info-btn:focus-visible {
    color: var(--accent);
    border-color: color-mix(in srgb, var(--accent) 50%, var(--grid));
  }
  .info-body {
    width: min(380px, calc(100vw - 48px));
    min-height: 0;
    overflow: auto;
    margin-top: 6px;
    padding: 12px 14px;
    border: 1px solid var(--grid);
    border-radius: 12px;
    background: color-mix(in srgb, var(--panel) 92%, transparent);
    backdrop-filter: blur(6px);
    box-shadow: var(--shadow);
    font-size: 12px;
    line-height: 1.45;
    opacity: 0;
    visibility: hidden;
    transform: translateY(-4px);
    transition:
      opacity 0.15s,
      transform 0.15s,
      visibility 0.15s;
  }
  /* While open, across the gap below the button, so moving onto the card keeps it open. */
  .info:hover .info-btn::after,
  .info.open .info-btn::after {
    content: "";
    position: absolute;
    top: 100%;
    right: -1px;
    width: min(380px, calc(100vw - 48px));
    height: 8px;
  }
  /* Not on the button's focus: clicking it again must close the card. */
  .info:hover .info-body,
  .info-body:focus-within,
  .info.open .info-body {
    opacity: 1;
    visibility: visible;
    transform: none;
    pointer-events: auto;
  }
  h3 {
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--muted);
    margin: 12px 0 6px;
  }
  h3:first-child {
    margin-top: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    gap: 8px;
    align-items: baseline;
    margin: 3px 0;
  }
  li svg {
    flex-shrink: 0;
    align-self: center;
  }
  p {
    margin: 0 0 4px;
  }
  .muted {
    color: var(--muted);
  }
</style>

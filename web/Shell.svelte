<!--
  The plot page below its header: on a wide page (layout.ts, WIDE) the panel
  left and the plot right, a divider between them to drag (to an edge: that
  side closes) or to widen either side with its buttons, the split kept in
  localStorage; on a narrow one the plot on top and the panel as a sheet
  below it, its handle dragged or tapped to the title only, half or all of
  the height. One plot element in both, which plot.ts draws into.
-->
<script lang="ts">
  import { untrack } from "svelte";
  import InfoCard from "./InfoCard.svelte";
  import Panel from "./Panel.svelte";
  import Tooltip from "./Tooltip.svelte";
  import {
    type Sheet,
    type Split,
    dragTo,
    nextSheet,
    readSplit,
    sheetHeight,
    snapSheet,
    splitAt,
    stepTo,
    storedSplit,
    widenPanel,
    widenPlot,
    wideAt,
  } from "./layout";
  import { type PanelActions, legend, panel, tip } from "./ui.svelte";

  const { actions }: { actions: PanelActions } = $props();

  const KEY = "umstieg.split";
  /** The divider's width, px. */
  const DIVIDER = 10;
  /** The sheet's handle and title, its lowest height, px. */
  const TITLE = 56;

  let width = $state(window.innerWidth);
  let height = $state(window.innerHeight);
  const wide = $derived(wideAt(width));

  // Storage may be refused (private windows, policies): the split then lasts the visit.
  function stored(): string | null {
    try {
      return localStorage.getItem(KEY);
    } catch {
      return null;
    }
  }
  let split: Split = $state(readSplit(stored()));
  function keep(s: Split): void {
    split = s;
    try {
      localStorage.setItem(KEY, storedSplit(s));
    } catch {
      // Kept for the visit only.
    }
  }

  let shell: HTMLDivElement | undefined = $state();
  /** The panel's share while the divider is dragged. */
  let dragged = $state<number | null>(null);
  const share = $derived(dragged ?? split.panel);
  const shareAt = (x: number): number => {
    const r = shell?.getBoundingClientRect();
    return r && r.width > 0 ? dragTo((x - r.left) / r.width) : split.panel;
  };

  let sheet: Sheet = $state("half");
  /** The sheet's height while its handle is dragged, and where the drag began. */
  let pulled = $state<{ y: number; from: number; to: number } | null>(null);
  const sheetAt = $derived(sheetHeight(sheet, height, TITLE));
  const sheetShown = $derived(pulled?.to ?? sheetAt);
  /**
   * The list and a selection scroll in one element: a selection opens at its
   * top, and back on the same list it is scrolled as it was left. Another
   * list, of other picks or settings or behind a selection, starts at its top;
   * in another order, or while a setting changed is in view, it stays where it is.
   */
  let scroller: HTMLDivElement | undefined = $state();
  /** The list shown last, the picks and settings it was for, and how far it was scrolled when it went from the page. */
  let list = "";
  let listFor = "";
  let left: number | null = null;
  /** Whether a connection was selected since. */
  let opened = false;
  const selected = $derived(panel.selection?.i ?? null);
  const picks = $derived(JSON.stringify(panel.picks.map((p) => p.id)));
  const listing = $derived(selected === null && panel.rows.length > 0);
  // Before the list's cards go, for a selection or a search (which may end in one): without them
  // the browser scrolls up.
  $effect.pre(() => {
    if (!listing && list !== "") left = untrack(() => scroller)?.scrollTop ?? null;
  });
  /**
   * What scrolls, held as high as it reaches when a setting in view changes:
   * the cards gone while the list is searched, or fewer of them after, would
   * scroll the setting away from under the pointer.
   */
  let content: HTMLDivElement | undefined = $state();
  /** A setting in view changed, its list not shown yet. */
  let held = false;
  const settings = $derived(JSON.stringify([panel.restricted, panel.transfer]));
  let settingsBefore = untrack(() => settings);
  $effect.pre(() => {
    if (settings === settingsBefore) return;
    settingsBefore = settings;
    untrack(() => {
      if (!content || !scroller) return;
      const top = scroller.getBoundingClientRect().top;
      // The panel's inputs are its settings.
      held = [...content.querySelectorAll("input")].some((i) => i.getBoundingClientRect().bottom > top);
      const reach = scroller.scrollTop + scroller.clientHeight;
      content.style.minHeight = held && scroller.scrollTop > 0 ? `${String(reach)}px` : "";
    });
  });
  // The height is held until other picks or another connection are shown, or nothing is found, which the top says. What
  // the setting itself selects or drops, once its list is found, leaves it: gone back from meanwhile, a selection goes
  // before that.
  let heldFor = "";
  let heldSelection: number | null = null;
  const nothing = $derived(!panel.listing && selected === null && panel.rows.length === 0);
  $effect(() => {
    const now = JSON.stringify([picks, nothing]);
    const other = now !== heldFor || (selected !== heldSelection && (!held || panel.listing));
    heldFor = now;
    heldSelection = selected;
    if (!other || !content) return;
    held = false;
    content.style.minHeight = "";
  });
  // Each connection selected, also in another's place (the picks leaving only it).
  $effect(() => {
    if (selected === null || !scroller) return;
    opened = true;
    if (!held) scroller.scrollTop = 0;
  });
  $effect(() => {
    if (!listing || !scroller) return;
    const shown = panel.rows.map((r) => r.i).join();
    if (shown === list) {
      if (left !== null) scroller.scrollTop = left;
    } else if (!held && (opened || picks + settings !== listFor)) scroller.scrollTop = 0;
    left = null;
    opened = false;
    list = shown;
    listFor = picks + settings;
  });
  // The setting's list found and shown: what comes next is the user's.
  const settled = $derived(panel.listing ? null : settings);
  $effect(() => {
    if (settled !== null) held = false;
  });
  const SHEET_NAMES: Record<Sheet, string> = { title: "title only", half: "half the height", full: "the whole height" };
</script>

<div
  class={["shell", { wide, narrow: !wide }]}
  bind:this={shell}
  bind:clientWidth={width}
  bind:clientHeight={height}
  style:--panel-width="{Math.round(share * (width - DIVIDER))}px"
  style:--divider="{DIVIDER}px"
  style:--sheet="{sheetShown}px"
  style:--sheet-rest="{sheetAt}px"
>
  <section class={["pane", { closed: wide && share === 0 }]} aria-label="Connections">
    {#if !wide}
      <button
        type="button"
        class="handle"
        aria-label="Panel: {SHEET_NAMES[sheet]}; tap for more, drag to resize"
        onpointerdown={(e) => {
          if (e.pointerType === "mouse" && e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          pulled = { y: e.clientY, from: sheetShown, to: sheetShown };
        }}
        onpointermove={(e) => {
          if (!pulled) return;
          const to = Math.min(height, Math.max(Math.min(TITLE, height), pulled.from + pulled.y - e.clientY));
          // A tap that wobbles a little is still a tap.
          if (Math.abs(to - pulled.from) > 4 || pulled.to !== pulled.from) pulled = { ...pulled, to };
        }}
        onpointerup={() => {
          if (!pulled) return;
          // Not on the click: a browser sends none for a tap that stops a fling.
          sheet = pulled.to === pulled.from ? nextSheet(sheet) : snapSheet(pulled.to, height, TITLE);
          pulled = null;
        }}
        onpointercancel={() => {
          pulled = null;
        }}
        onclick={(e) => {
          // Enter or Space (a press of the pointer is handled above).
          if (e.detail === 0) sheet = nextSheet(sheet);
        }}
        onkeydown={(e) => {
          if (e.key === "ArrowUp" && sheet !== "full") sheet = sheet === "title" ? "half" : "full";
          else if (e.key === "ArrowDown" && sheet !== "title") sheet = sheet === "full" ? "half" : "title";
          else return;
          e.preventDefault();
        }}
      >
        <span class="grip"></span>
      </button>
    {/if}
    <div class="scroll" bind:this={scroller}>
      <div bind:this={content}><Panel {panel} {actions} /></div>
    </div>
  </section>
  {#if wide}
    <!-- A focusable separator is a control (WAI-ARIA window splitter). -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class={["divider", { dragging: dragged !== null, start: share === 0, end: share === 1 }]}
      role="separator"
      aria-orientation="vertical"
      aria-label="Panel width"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(share * 100)}
      tabindex="0"
      onpointerdown={(e) => {
        if (e.target !== e.currentTarget || e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        dragged = shareAt(e.clientX);
      }}
      onpointermove={(e) => {
        if (dragged !== null) dragged = shareAt(e.clientX);
      }}
      onpointerup={() => {
        if (dragged === null) return;
        keep(splitAt(split, dragged));
        dragged = null;
      }}
      onpointercancel={() => {
        dragged = null;
      }}
      onkeydown={(e) => {
        const to =
          e.key === "ArrowLeft"
            ? stepTo(split.panel, -1)
            : e.key === "ArrowRight"
              ? stepTo(split.panel, 1)
              : e.key === "Home"
                ? 0
                : e.key === "End"
                  ? 1
                  : null;
        if (to === null) return;
        e.preventDefault();
        keep(splitAt(split, to));
      }}
    >
      <button
        type="button"
        class="widen"
        disabled={split.panel === 0}
        title={split.panel === 1 ? "Show the plot" : "Plot over the whole width"}
        aria-label={split.panel === 1 ? "Show the plot" : "Plot over the whole width"}
        onclick={() => {
          keep(widenPlot(split));
        }}
      >
        ‹
      </button>
      <button
        type="button"
        class="widen"
        disabled={split.panel === 1}
        title={split.panel === 0 ? "Show the panel" : "Panel over the whole width"}
        aria-label={split.panel === 0 ? "Show the panel" : "Panel over the whole width"}
        onclick={() => {
          keep(widenPanel(split));
        }}
      >
        ›
      </button>
    </div>
  {/if}
  <div id="plot" class="plot">
    <Tooltip {tip} />
    <InfoCard {...legend} />
  </div>
</div>

<style>
  .shell {
    position: relative;
    height: 100%;
    min-height: 0;
    overflow: hidden;
  }
  .plot {
    position: relative;
    background: var(--bg);
    overflow: hidden;
    cursor: grab;
    user-select: none;
    /* Touch pans and pinches the plot, not the page. */
    touch-action: none;
  }
  .plot:active {
    cursor: grabbing;
  }
  .pane {
    background: var(--panel);
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
    /* Without the cards, as while a list is searched, a scrollbar going would widen the panel and wrap its text anew. */
    scrollbar-gutter: stable;
    padding: 12px 14px;
  }

  /* Wide: panel, divider, plot. */
  .wide {
    display: grid;
    grid-template-columns: var(--panel-width) var(--divider) 1fr;
  }
  .wide .pane.closed {
    visibility: hidden;
  }
  .wide .plot {
    min-width: 0;
  }
  .divider {
    position: relative;
    /* Its buttons are wider than it: above the plot, not under it. */
    z-index: 1;
    display: flex;
    flex-direction: column;
    justify-content: center;
    align-items: center;
    gap: 6px;
    cursor: col-resize;
    touch-action: none;
    background: var(--panel);
    border-left: 1px solid var(--grid);
    border-right: 1px solid var(--grid);
  }
  /* At an edge of the page, the buttons stay on it. */
  .divider.start .widen {
    transform: translateX(5px);
  }
  .divider.end .widen {
    transform: translateX(-5px);
  }
  .divider:hover,
  .divider:focus-visible,
  .divider.dragging {
    background: color-mix(in srgb, var(--accent) 18%, var(--panel));
    outline: none;
  }
  .widen {
    width: 18px;
    height: 28px;
    padding: 0;
    border: 1px solid var(--grid);
    border-radius: 6px;
    background: var(--panel);
    color: var(--muted);
    font-size: 14px;
    line-height: 1;
    cursor: pointer;
    box-shadow: var(--shadow);
  }
  .widen:hover:enabled,
  .widen:focus-visible {
    color: var(--accent);
    border-color: color-mix(in srgb, var(--accent) 50%, var(--grid));
  }
  .widen:disabled {
    opacity: 0.4;
    cursor: default;
  }

  /* Narrow: the plot above the sheet, which overlays it while dragged. */
  .narrow .plot {
    position: absolute;
    inset: 0 0 auto;
    height: calc(100% - var(--sheet-rest));
  }
  .narrow .pane {
    position: absolute;
    inset: auto 0 0;
    height: var(--sheet);
    border-top: 1px solid var(--grid);
    border-radius: 14px 14px 0 0;
    box-shadow: 0 -4px 16px color-mix(in srgb, var(--fg) 12%, transparent);
  }
  .narrow .scroll {
    padding-top: 0;
  }
  .handle {
    flex: none;
    display: flex;
    justify-content: center;
    align-items: center;
    width: 100%;
    height: 22px;
    padding: 0;
    border: 0;
    background: none;
    cursor: ns-resize;
    touch-action: none;
  }
  .grip {
    width: 40px;
    height: 4px;
    border-radius: 2px;
    background: var(--grid);
  }
  .handle:hover .grip,
  .handle:focus-visible .grip {
    background: var(--accent);
  }
</style>

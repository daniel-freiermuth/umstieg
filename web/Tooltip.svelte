<!--
  The tooltip over the plot: what is hovered (or tapped), and the listed
  connections or fallbacks there. plot.ts writes `tip` and places it.
-->
<script lang="ts">
  import type { Tip } from "./ui.svelte";

  const { tip }: { tip: Tip } = $props();
</script>

<div id="tip" class="tip" style:display={tip.shown ? "block" : "none"}>
  <b>
    {#if tip.swatch}<span style:color={tip.swatch}>■</span> {tip.name}{:else}{tip.name}{/if}
  </b>{#if tip.sub}{tip.sub}{/if}
  {#each tip.notes as note, k (k)}
    <span class="note" class:accent={note.tone === "accent"} class:warn={note.tone === "warn"}>{note.text}</span>
  {/each}
</div>

<style>
  .tip {
    position: absolute;
    pointer-events: none;
    background: var(--panel);
    border: 1px solid var(--grid);
    border-radius: 10px;
    padding: 8px 10px;
    max-width: min(560px, calc(100% - 16px));
    font-size: 12px;
    box-shadow: var(--shadow);
  }
  /* The name is a block, so a ride's stretch and each note get lines of their own. */
  b,
  .note {
    display: block;
  }
  .note {
    color: var(--muted);
  }
  .note.accent {
    color: var(--accent);
  }
  .note.warn {
    color: var(--warn);
  }
</style>

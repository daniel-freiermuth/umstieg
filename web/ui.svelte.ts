// What the plot page's components show, written by the page's script
// (plot.ts): Svelte state, so the components follow every change.

/** The ⓘ card's content: the zone, the chosen height's meaning, what the search did. */
export interface Legend {
  tz: string;
  description: string;
  unit: string;
  about: readonly string[];
}

export const legend: Legend = $state({ tz: "", description: "", unit: "", about: [] });

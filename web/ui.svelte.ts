// What the plot page's components show, written by the page's script
// (plot.ts): Svelte state, so the components follow every change. The
// components call back into the script through `PanelActions`.

/** The ⓘ card's content: the zone, the chosen height's meaning, what the search did. */
export interface Legend {
  tz: string;
  description: string;
  unit: string;
  about: readonly string[];
}

/** A pick, removed by clicking it. */
export interface PanelPick {
  id: string;
  info: string;
}
/** A listed connection: `i` is its index in the page's connections. */
export interface ListRow {
  i: number;
  header: string;
  route: string;
  /** Found through the picks, not among the best overall. */
  beaten: boolean;
  /** A change is missed (by up to the limit): it works only if a train waits. */
  missed: boolean;
}
/** The selected connection with its fallbacks per change. */
export interface Selected {
  header: string;
  /** One line per ride, the buffers on their own lines. */
  route: string;
  /** How many the list has, to go back to; none shown below two. */
  all: number;
  /**
   * Per change, where and what to do if missed ("• line · arrive …"), those
   * missing a change under their label; null while they are being found, or
   * if that failed.
   */
  changes: { at: string; fallbacks: { text: string; label: boolean }[] }[] | null;
  /** Why finding the fallbacks failed, if it did: selecting the connection again asks again. */
  failed: string | null;
}
/** The side panel: the picks, its title, and the list or the selection. */
export interface Panel {
  title: string;
  /** A search the panel waits for is running. */
  busy: boolean;
  picks: PanelPick[];
  rows: ListRow[];
  /** Above the first connection missing a change. */
  missedLabel: string;
  /** Listed connections beyond the rows shown. */
  more: number;
  selection: Selected | null;
  /** The switch: the searches keep to boarding and alighting restrictions (`restrictions=off` in the link: not). */
  restricted: boolean;
}
/** What the panel's clicks and hovers do. */
export interface PanelActions {
  unpick: (id: string) => void;
  preview: (i: number | null) => void;
  select: (i: number) => void;
  back: () => void;
  /** The switch flipped: the list, the picks' and the fallbacks found again as it says. */
  restrict: (on: boolean) => void;
}

/** A line of the tooltip under the name: muted, accented (a fallback's heading), or a warning (the missed ones' label). */
export interface Note {
  text: string;
  tone: "muted" | "accent" | "warn";
}
/** The tooltip over the plot: the hovered thing's name, then lines about it. */
export interface Tip {
  shown: boolean;
  /** A train's colour, shown before its name. */
  swatch: string | null;
  name: string;
  /** A ride's stretch, under the train's name. */
  sub: string | null;
  notes: Note[];
}

export const legend: Legend = $state({ tz: "", description: "", unit: "", about: [] });
export const panel: Panel = $state({
  title: "Finding connections…",
  busy: true,
  picks: [],
  rows: [],
  missedLabel: "",
  more: 0,
  selection: null,
  restricted: true,
});
export const tip: Tip = $state({ shown: false, swatch: null, name: "", sub: null, notes: [] });

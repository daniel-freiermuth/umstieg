// The plot page's layout (Shell.svelte): on a wide screen the panel left of
// the plot with a divider between them, on a narrow one the plot on top and
// the panel as a sheet below it.

import { item } from "./util";

/** From this width of the page on, panel and plot stand side by side: at 30 % the panel is 270 px, about the narrowest a connection's lines read well in. */
export const WIDE = 900;
/** Whether a shell `width` px wide puts panel and plot side by side. */
export const wideAt = (width: number): boolean => width >= WIDE;

/** Where the divider stands: the panel's share of the width (0: the plot takes it all, 1: the panel), and the last share between the edges, which the buttons go back to. */
export interface Split {
  panel: number;
  last: number;
}
export const DEFAULT_SPLIT: Split = { panel: 0.3, last: 0.3 };
/** Dragged this close to an edge, the side beyond it closes. */
const EDGE = 0.08;
/** Neither side is narrower than this, unless closed. */
const MIN = 0.15;
/** What an arrow key moves the divider by, in percent of the width. */
const STEP = 5;

/** `split` with the panel's share at `panel`, the last one between the edges remembered. */
export function splitAt(split: Split, panel: number): Split {
  return { panel, last: panel > 0 && panel < 1 ? panel : split.last };
}

/** Where a drag to the panel's share `f` leaves the divider: near an edge at it, else at least `MIN` from either. */
export function dragTo(f: number): number {
  if (f <= EDGE) return 0;
  if (f >= 1 - EDGE) return 1;
  return Math.min(1 - MIN, Math.max(MIN, f));
}

/** The divider moved a step left (-1) or right (1) by key, onto whole percents: past `MIN` from an edge onto it, from the edge back to `MIN`. */
export function stepTo(f: number, dir: -1 | 1): number {
  const g = (Math.round(f * 100) + dir * STEP) / 100;
  if (g < MIN) return dir === -1 ? 0 : MIN;
  if (g > 1 - MIN) return dir === 1 ? 1 : 1 - MIN;
  return g;
}

/** The plot's button: the plot over the whole width, or back from there where the panel had it all. */
export function widenPlot(split: Split): Split {
  return splitAt(split, split.panel === 1 ? split.last : 0);
}
/** The panel's button: the panel over the whole width, or back from there where the plot had it all. */
export function widenPanel(split: Split): Split {
  return splitAt(split, split.panel === 0 ? split.last : 1);
}

/** As stored: the two shares. */
export const storedSplit = (split: Split): string => `${String(split.panel)} ${String(split.last)}`;
/** A split as stored, the default where there is none or it doesn't read as one. */
export function readSplit(stored: string | null): Split {
  if (stored === null) return DEFAULT_SPLIT;
  const [panel = NaN, last = NaN] = stored.split(" ").map(Number);
  return panel >= 0 && panel <= 1 && last > 0 && last < 1 ? { panel, last } : DEFAULT_SPLIT;
}

/** The sheet's heights: its title only, half the page below the header, all of it. */
export type Sheet = "title" | "half" | "full";
const SHEETS: readonly Sheet[] = ["title", "half", "full"];

/** The sheet's height at `sheet`, of `total` available, `title` being what its handle and title take. */
export function sheetHeight(sheet: Sheet, total: number, title: number): number {
  switch (sheet) {
    case "title":
      return Math.min(title, total);
    case "half":
      return Math.max(Math.min(title, total), Math.round(total / 2));
    case "full":
      return total;
  }
}

/** Where a sheet dragged to height `h` snaps: the nearest of its heights (the lower on a tie). */
export function snapSheet(h: number, total: number, title: number): Sheet {
  let best: Sheet = "title";
  for (const s of SHEETS)
    if (Math.abs(sheetHeight(s, total, title) - h) < Math.abs(sheetHeight(best, total, title) - h)) best = s;
  return best;
}

/** The sheet after a tap on its handle: one height up, from the top back to the title. */
export function nextSheet(sheet: Sheet): Sheet {
  return item(SHEETS, (SHEETS.indexOf(sheet) + 1) % SHEETS.length);
}

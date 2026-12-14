// How much of the network the plot draws (the header's "Show"): the best
// connections (those the panel lists, through the picks too, and the
// selection), with up to so many of the fallbacks of each of their changes,
// or all of them, or the whole network the server sends (everything on some
// connection within the limits and on the fallbacks of each of their
// changes). The selection's fallbacks are drawn at every setting. Only the
// drawing keeps to it, and the hover and highlight over it: the page's
// searches (the list, the picks', the fallbacks) run over the whole network.

import { item } from "./util";

/** A setting: up to `fallbacks` of each change's fallbacks (the first the panel lists), or the whole network (null). */
export interface Show {
  id: string;
  label: string;
  fallbacks: number | null;
}

export const SHOWS: readonly Show[] = [
  { id: "best", label: "Best connections", fallbacks: 0 },
  { id: "fallbacks-1", label: "Best + 1 fallback per change", fallbacks: 1 },
  { id: "fallbacks-2", label: "Best + 2 fallbacks per change", fallbacks: 2 },
  { id: "fallbacks-3", label: "Best + 3 fallbacks per change", fallbacks: 3 },
  { id: "fallbacks", label: "Best + all fallbacks", fallbacks: Infinity },
  { id: "all", label: "Everything searched", fallbacks: null },
];

/** The link's parameter for the setting; without it, the default: one fallback per change. */
export const SHOW = "show";
const DEFAULT = item(SHOWS, 1);

/** The setting the link's query (`location.search`) names, else the default. */
export const showIn = (search: string): Show =>
  SHOWS.find((s) => s.id === new URLSearchParams(search).get(SHOW)) ?? DEFAULT;

/** The link `href` with `show`: without the parameter for the default. */
export function withShow(href: string, show: Show): string {
  const url = new URL(href);
  if (show.id === DEFAULT.id) url.searchParams.delete(SHOW);
  else url.searchParams.set(SHOW, show.id);
  return url.href;
}

/** A connection drawn: its pieces, its changes' fallbacks as far as found (in the panel's order), how many of each change's drawn. */
export interface Shown {
  pieces: readonly number[];
  changes: readonly { fallbacks: readonly { pieces: readonly number[] }[] }[];
  fallbacks: number;
}

/** The pieces drawn: each connection's, and those of the first fallbacks of each of its changes; each piece once. */
export function piecesShown(connections: Iterable<Shown>): number[] {
  const out = new Set<number>();
  for (const c of connections) {
    for (const pi of c.pieces) out.add(pi);
    for (const ch of c.changes)
      for (const f of ch.fallbacks.slice(0, c.fallbacks)) for (const pi of f.pieces) out.add(pi);
  }
  return [...out];
}

/** Of `rows`, those of the stations the pieces `shown` of `lines` pass, in order. */
export function rowsShown<R extends { i: number }>(
  rows: readonly R[],
  lines: readonly { raw: readonly (readonly [number, number])[] }[],
  shown: readonly number[],
): R[] {
  const at = new Set(shown.flatMap((pi) => item(lines, pi).raw.map(([, s]) => s)));
  return rows.filter((r) => at.has(r.i));
}

// Which stations get a name on the plot's left axis when not all names fit:
// a long trip or a phone has far more rows than room for readable names, and
// names squeezed to fit all of them pile up. As many as fit at a readable gap
// get one, the most important first; the others keep their row and a tick.

import type { Connection } from "./model";
import { entry, item } from "./util";

/** Names this far apart (px) at least, as long as the names that must show fit: at 11 px they stay readable. */
export const LABEL_GAP = 12;

/** What makes a station worth a name: from the best connections found on load and the drawn network. */
export interface Weight {
  /** Of those connections, how many change trains there. */
  changes: number;
  /** How many call there (not where a train only passes). */
  calls: number;
  /** How many drawn stretches (a train's between two stops, a walk) touch it. */
  stretches: number;
}

/**
 * Each station's weight: how many of `listed` change trains there (where a
 * step ends and the next starts; walking between trains changes at both
 * ends of the walk), how many call there, how many of `stretches` (each a
 * stretch's stations) touch it. Each counts once per connection or stretch.
 * A connection's first and last station count as changes too: they are the
 * origin and destination, named anyway, so nothing hangs on it.
 */
export function weigh(listed: readonly Connection[], stretches: Iterable<readonly number[]>): Map<number, Weight> {
  const weights = new Map<number, Weight>();
  const of = (s: number): Weight => entry(weights, s, () => ({ changes: 0, calls: 0, stretches: 0 }));
  for (const c of listed) {
    const changes = new Set<number>(),
      calls = new Set<number>();
    for (const step of c.steps) {
      // Where it is: a ride's calls (not where it only passes: never at its ends, boarded and left), a walk's ends.
      const at =
        step.kind === "walk"
          ? [step.from, step.to]
          : step.calls.filter((_, j) => !step.passes.includes(j)).map((call) => call.station);
      changes.add(item(at, 0));
      changes.add(item(at, at.length - 1));
      for (const s of at) calls.add(s);
    }
    for (const s of changes) of(s).changes++;
    for (const s of calls) of(s).calls++;
  }
  for (const stretch of stretches) for (const s of new Set(stretch)) of(s).stretches++;
  return weights;
}

/** The gap between `count` names spread over `height` px: `LABEL_GAP`, less only if more must show than fit. */
export function labelGap(count: number, height: number): number {
  return count > 1 ? Math.min(LABEL_GAP, height / (count - 1)) : LABEL_GAP;
}

/** What decides who gets a name beyond the room. */
export interface Importance {
  /** Origin and destination: always named. */
  ends: readonly number[];
  /**
   * Where what the user looks at goes: where the selected and previewed
   * connections board, change and alight, the picks' stations. Always named.
   */
  always: ReadonlySet<number>;
  /** The selected and previewed connections' other calls: next, as far as they fit, by weight. */
  passed: ReadonlySet<number>;
  /** The rest by weight: changes, then calls, then stretches. */
  weights: ReadonlyMap<number, Weight>;
}

/**
 * Of the visible rows (stations, top to bottom), those that get a name: as
 * many as fit `LABEL_GAP` apart into `height` px. The ends and `always`
 * always (even if they alone don't fit), then `passed`, then the rest, each
 * by weight; equal ones top to bottom. Stations not among the rows count for
 * nothing.
 */
export function chooseLabels(
  rows: readonly number[],
  height: number,
  { ends, always, passed, weights }: Importance,
): Set<number> {
  const named = (s: number): boolean => ends.includes(s) || always.has(s);
  const must = rows.filter(named);
  const none: Weight = { changes: 0, calls: 0, stretches: 0 };
  const rest = rows
    .filter((s) => !named(s))
    .map((s) => [s, Number(passed.has(s)), weights.get(s) ?? none] as const)
    // Stable: equal ones keep the rows' order.
    .sort(([, pa, a], [, pb, b]) => pb - pa || b.changes - a.changes || b.calls - a.calls || b.stretches - a.stretches)
    .map(([s]) => s);
  // Names from the first one's row to the last one's, `LABEL_GAP` apart.
  const fit = Math.floor(height / LABEL_GAP) + 1;
  return new Set([...must, ...rest.slice(0, Math.max(0, fit - must.length))]);
}

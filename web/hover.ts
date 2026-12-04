import type { Need } from "./model";
import type { XY } from "./geometry";
import type { Spot } from "./reach";

/** What hovering finds: enough to find it again in a rebuilt model. */
export interface Found {
  id: string;
  pts: readonly XY[];
  need?: Need;
  spot?: Spot;
}
export interface Hit<T> {
  pts: readonly XY[];
  at: (time: number) => T;
}

/**
 * The hovered target as `targets` (a rebuilt model's) have it: the same
 * station's row, the same stretch of a ride or walk, the same station at the
 * same moment of a stay. Null when the new model draws nothing there.
 */
export function againIn<T extends Found>(
  old: Found,
  targets: readonly Hit<T>[],
  stationTarget: (s: number) => T,
): T | null {
  if (old.need?.kind === "station") return stationTarget(old.need.station);
  const spot = old.spot;
  if (spot === undefined) return null;
  const [time, station] = "station" in spot ? [spot.t, spot.station] : [spot.from, old.pts[0]?.[2]];
  for (const h of targets) {
    const first = h.pts[0],
      last = h.pts[h.pts.length - 1];
    if (!first || !last || first[2] !== station || time < first[0] || time > last[0]) continue;
    const t = h.at(time);
    // A stay's run may start elsewhere now: the moment at the station is what was hovered.
    if (t.id === old.id || ("station" in spot && t.spot !== undefined && "station" in t.spot)) return t;
  }
  return null;
}

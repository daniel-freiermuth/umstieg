// The chance that a connection's changes all work, from how late trains run:
// one fixed distribution of how late a train arrives, and one of how late a
// train leaves the stop it starts at (both the user's, 15 Dec 2026). A train
// passing through the change station leaves as late as it arrives there
// (never early), plus the delay of leaving on top. A change works if the
// arriving train's delay, less the next train's, is no more than the time to
// spare: from the arrival plus the time needed to change trains, or from the
// end of a walk taking longer (`readyAfterRide`), to the next departure. The
// changes count as independent: the connection's chance is their product,
// kept as a sum of whole `RISK` units (−ln) so that the search compares it
// exactly.

import { type Connection, alightAt, boardAt } from "./model";

const MIN = 60e3;
/** The delays' grid: 6 s. */
const STEP = 6e3;

/** Shares of trains by delay: from, to (minutes late, early negative; equal for exactly that), share. */
export type Bins = readonly (readonly [from: number, to: number, share: number])[];

/** How late a train arrives. The 3 % missing: more than 100 minutes late, as good as never. */
export const ARRIVING: Bins = [
  [-5, 0, 0.03],
  [0, 3, 0.4],
  [3, 6, 0.2],
  [6, 10, 0.1],
  [10, 20, 0.06],
  [20, 35, 0.06],
  [35, 60, 0.06],
  [60, 100, 0.06],
];
/** How late a train leaves the stop it starts at. */
export const LEAVING: Bins = [
  [0, 0, 0.5],
  [0, 1, 0.3],
  [1, 5, 0.15],
  [5, 10, 0.05],
];

/** A delay distribution on the grid: `p[k]` the share `(lo + k) · STEP` late. Shares missing: never there. */
interface Dist {
  lo: number;
  p: Float64Array;
}

function distOf(bins: Bins): Dist {
  const at = (minutes: number): number => Math.round((minutes * MIN) / STEP);
  const lo = Math.min(...bins.map(([from]) => at(from)));
  const hi = Math.max(...bins.map(([, to]) => at(to)));
  const p = new Float64Array(hi - lo + 1);
  for (const [from, to, share] of bins) {
    const [a, b] = [at(from), at(to)];
    if (a === b) p[a - lo] = (p[a - lo] ?? 0) + share;
    else for (let k = a; k < b; k++) p[k - lo] = (p[k - lo] ?? 0) + share / (b - a);
  }
  return { lo, p };
}

/** The delay of two delays one after another. */
function plus(x: Dist, y: Dist): Dist {
  const p = new Float64Array(x.p.length + y.p.length - 1);
  x.p.forEach((a, i) => {
    if (a > 0) y.p.forEach((b, j) => (p[i + j] = (p[i + j] ?? 0) + a * b));
  });
  return { lo: x.lo + y.lo, p };
}

/** Early as on time: a train never leaves before its time. */
function notEarly(d: Dist): Dist {
  if (d.lo >= 0) return d;
  const p = d.p.slice(-d.lo);
  p[0] = d.p.slice(0, 1 - d.lo).reduce((s, v) => s + v, 0);
  return { lo: 0, p };
}

/** The chance that a change works, per grid step of the time to spare from `lo` on; beyond, `top`. */
interface Odds {
  lo: number;
  cdf: Float64Array;
  /** Below `lo`: the next train never there (the arriving one is), as likely as both are there. */
  bottom: number;
  top: number;
}

/** P(arriving delay − leaving delay ≤ spare): the arriving train there, the next one there or never. */
function oddsOf(arriving: Dist, leaving: Dist): Odds {
  // Arriving minus leaving: the leaving delays negated.
  const negated = { lo: -(leaving.lo + leaving.p.length - 1), p: leaving.p.slice().reverse() };
  const diff = plus(arriving, negated);
  const share = (d: Dist): number => d.p.reduce((s, v) => s + v, 0);
  // Shares adding up to 1 may come out a hair above it: none missing then.
  const bottom = share(arriving) * Math.max(0, 1 - share(leaving));
  const cdf = new Float64Array(diff.p.length);
  let sum = bottom;
  diff.p.forEach((v, k) => (cdf[k] = sum += v));
  return { lo: diff.lo, cdf, bottom, top: sum };
}

let tables: { starts: Odds; through: Odds } | null = null;
/** Worked out once, when first asked. */
function oddsTables(): { starts: Odds; through: Odds } {
  if (tables) return tables;
  const arriving = distOf(ARRIVING),
    leaving = distOf(LEAVING);
  tables = { starts: oddsOf(arriving, leaving), through: oddsOf(arriving, plus(notEarly(arriving), leaving)) };
  return tables;
}

/**
 * The chance that a change with `spare` ms to spare works, onto a train that starts there
 * (`starts`) or passes through.
 */
export function changeOdds(spare: number, starts: boolean): number {
  const t = oddsTables()[starts ? "starts" : "through"];
  const k = Math.floor(spare / STEP) - t.lo;
  return k < 0 ? t.bottom : (t.cdf[k] ?? t.top);
}

/** One unit of risk: −ln of a chance, in millionths, whole. */
const RISK = 1e6;
/** A change's risk: −ln of its chance in whole `RISK` units, never made: Infinity. */
export const riskOf = (spare: number, starts: boolean): number =>
  Math.round(-Math.log(changeOdds(spare, starts)) * RISK);
/** The chance that changes of `risk` together all work. */
export const oddsOfRisk = (risk: number): number => Math.exp(-risk / RISK);

/**
 * When a change's time to spare starts: after a train, `minTransfer` after its arrival, or
 * the latest time reached, if later (after a loop, as the buffer); after a walk, its end, if
 * later still. The search's and `connectionOdds`'s alike.
 */
export const readyAfterRide = (now: number, arrival: number, minTransfer: number): number =>
  Math.max(now, arrival + minTransfer);

/** The chance that all of `c`'s changes work, `minTransfer` needed to change trains: as the search found it. */
export function connectionOdds(c: Pick<Connection, "steps">, minTransfer: number): number {
  let risk = 0,
    rides = 0,
    now = -Infinity,
    ready = -Infinity;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      now = Math.max(now, s.end);
      ready = Math.max(ready, s.end);
      continue;
    }
    if (rides > 0) risk += riskOf(boardAt(s) - ready, s.starts);
    now = Math.max(now, alightAt(s));
    ready = readyAfterRide(now, alightAt(s), minTransfer);
    rides++;
  }
  return oddsOfRisk(risk);
}

/** "≈ 64 %", "< 1 %": a connection's chance as its card shows it. */
export function oddsText(odds: number): string {
  const percent = Math.round(odds * 100);
  return percent === 0 && odds > 0 ? "< 1 %" : `≈ ${String(percent)} %`;
}

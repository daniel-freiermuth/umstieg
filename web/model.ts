// What the page's search (raptor.ts) works on and finds: the pieces of the
// drawn network as it reads them, its limits, the picks a connection must
// pass, and the connections.

import { item } from "./util";

/** A stop of a train: arrival and departure in ms, either missing at its ends. */
export interface Call {
  station: number;
  arr: number | null;
  dep: number | null;
}

/** What the search needs of a piece: its kind, train, (ms, station) points, stops passed only and calls. */
export interface Stretch {
  kind: "ride" | "wait" | "walk";
  trip: number | null;
  raw: readonly (readonly [number, number])[];
  /** First points of stops a ride passes without stopping (cancelled): never boarded or left there. */
  skips: readonly number[];
  /** First points of stops a ride has no departure at (set-down only): left there, never boarded. */
  setdowns: readonly number[];
  /** A ride's first and last call, as positions in its train's calls (where runs of it meet). */
  span: readonly [number, number] | null;
}

/** The search's limits, times in ms. */
export interface Limits {
  origin: number;
  destination: number;
  /** Connections leave the origin from `from` until `until`. */
  from: number;
  until: number;
  maxDuration: number;
  maxChanges: number;
  /** Changes missed by up to this much count (delays may still shift). */
  missedBy: number;
  /** Changes shorter than this are flagged. */
  minTransfer: number;
  /**
   * With forward only, the least remaining travel time from each station in ms
   * (-Infinity where the destination is out of reach, as the server orders it):
   * a ride is left only where this is less than where it was boarded: the
   * server's bounds.
   */
  lowerBound: readonly number[] | null;
}

/** What a connection must pass: a picked stretch, stay, walk or station. */
export type Need =
  | { kind: "ride"; trip: number; from: number; at: number; to: number; until: number }
  | { kind: "stay"; station: number; at: number }
  | { kind: "walk"; from: number; to: number; at: number }
  | { kind: "station"; station: number };

export type Step =
  | {
      kind: "ride";
      trip: number;
      calls: Call[];
      /** Positions in `calls` it only passes (cancelled). */
      passes: readonly number[];
    }
  | { kind: "walk"; from: number; to: number; start: number; end: number };

export interface Connection {
  steps: Step[];
  departure: number;
  arrival: number;
  changes: number;
  /** Worst change buffer in ms (negative: missed); null without a change. */
  slack: number | null;
  /**
   * Searched with a plan (a fallback): back on it since `since`, going as it does from there
   * to the destination, its steps from `step` on (counted from 0) the plan's: from a train of
   * the plan, or from a walk of it, there by the time the plan sets off on it. Absent when
   * never back.
   */
  back?: { since: number; step: number };
}

export type Ride = Extract<Step, { kind: "ride" }>;
/** When a ride leaves its first stop and reaches its last: rides always do. */
export function boardAt(s: Ride): number {
  const t = item(s.calls, 0).dep;
  // Stryker disable next-line StringLiteral: unreachable, the search boards only where trains leave.
  if (t === null) throw new Error("a ride leaves where it is boarded");
  return t;
}
export function alightAt(s: Ride): number {
  const t = item(s.calls, s.calls.length - 1).arr;
  // Stryker disable next-line StringLiteral: unreachable, the search alights only where trains arrive.
  if (t === null) throw new Error("a ride arrives where it is left");
  return t;
}

/** A worst buffer this long is enough: longer ones don't count as better. */
export const ENOUGH_BUFFER = 90 * 60e3;

/** The calls of a train's run from its points: arrival and departure where it stands. */
export function callsOf(raw: readonly (readonly [number, number])[]): Call[] {
  const calls: Call[] = [];
  for (const [t, s] of raw) {
    const last = calls[calls.length - 1];
    if (last?.station === s) last.dep = t;
    else calls.push({ station: s, arr: t, dep: t });
  }
  const first = calls[0],
    end = calls[calls.length - 1];
  if (first) first.arr = null;
  if (end) end.dep = null;
  return calls;
}

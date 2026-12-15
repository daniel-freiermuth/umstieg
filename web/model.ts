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
  /**
   * First points of stops passengers may not board the train at, and those they may not leave
   * it at (the feeds' rules): kept to only while `Limits.restricted`.
   */
  noBoard: readonly number[];
  noAlight: readonly number[];
  /** A ride's first and last call, as positions in its train's calls (where runs of it meet). */
  span: readonly [number, number] | null;
  /** A ride's train starts its run at its first call, as a board says (the server's `Call::starts`). */
  starts: boolean;
}

/** The search's limits, times in ms. */
export interface Limits {
  origin: number;
  destination: number;
  /**
   * The time box: a connection counts if it leaves the origin at or after
   * `start` (a walk first: when the walk starts) and every arrival on the way
   * (at each call, at each walk's end) is no later than `end`.
   */
  start: number;
  end: number;
  /** The tolerance: fallbacks from a change arrive at most this much after the earliest from there. */
  extra: number;
  /** Changes missed by up to this much count (delays may still shift). */
  missedBy: number;
  /**
   * The time needed to change trains (the page's setting): changes shorter are flagged, and a
   * change's chance (odds.ts) counts from the arrival plus this.
   */
  minTransfer: number;
  /**
   * Trains are boarded and left only where passengers may (`Stretch.noBoard`, `noAlight`): the
   * page's switch, on by default. The server builds the box on connections keeping to them, and
   * draws in it whatever is within, keeping to them or not.
   */
  restricted: boolean;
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
      /**
       * Positions in `calls` it is never boarded at: it only sets down there, or, while the search
       * keeps to the restrictions (`Limits.restricted`), passengers may not board there.
       */
      setdowns: readonly number[];
      /** The train starts its run where it is boarded: it leaves there as late as trains leave their first stop. */
      starts: boolean;
    }
  | { kind: "walk"; from: number; to: number; start: number; end: number };

export interface Connection {
  steps: Step[];
  departure: number;
  arrival: number;
  changes: number;
  /** Worst change buffer in ms (negative: missed); null without a change. */
  slack: number | null;
  /** The chance that all its changes work (odds.ts), with `Limits.minTransfer` as searched: 1 without a change. */
  odds: number;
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

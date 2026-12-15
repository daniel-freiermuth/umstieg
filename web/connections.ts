// Connections the page found itself (raptor.ts), described the way the server
// describes its listed ones: header, route line, and pieces to draw.

import { type Connection, type Step, alightAt, boardAt } from "./model";
import { capped } from "./raptor";
import type { Kind } from "./data";
import { oddsText } from "./odds";
import { item } from "./util";

/** A piece to draw: points as (ms, station). */
export interface Drawn {
  kind: Kind;
  info: string;
  warn: boolean;
  trip: number | null;
  raw: [number, number][];
}

/** Times as the page shows them: "09:21 CET". */
export type Clock = (ms: number) => string;

/** "3h46", "14m": as the server writes durations (never negative here). */
export function duration(ms: number): string {
  const m = Math.round(ms / 60e3);
  return m >= 60 ? `${String(Math.floor(m / 60))}h${String(m % 60).padStart(2, "0")}` : `${String(m)}m`;
}

/** A buffer's look: enough, below the minimum change time, missed. */
export type Level = "ok" | "tight" | "missed";
export const levelOf = (ms: number, minTransfer: number): Level =>
  ms < 0 ? "missed" : ms < minTransfer ? "tight" : "ok";

/** "12m", "3m⚠" below the minimum change time, "missed 2m✗" for a missed change. */
export function buffer(ms: number, minTransfer: number): string {
  const level = levelOf(ms, minTransfer);
  if (level === "missed") return `missed ${duration(-ms)}✗`;
  return `${duration(ms)}${level === "tight" ? "⚠" : ""}`;
}

/** A train's name without where it goes: "ICE 593" of "ICE 593 → München Hbf". */
export const trainName = (trip: string): string => trip.split(" → ")[0] ?? trip;

/** One key per way of travelling: the same trains, stops, times and walks. */
export function signature(steps: readonly Step[]): string {
  return steps
    .map((s) => {
      if (s.kind === "walk") return `w${String(s.from)}>${String(s.to)}@${String(s.start)}`;
      const a = s.calls[0],
        b = s.calls[s.calls.length - 1];
      return `${String(s.trip)}:${String(a?.station)}@${String(a?.dep)}>${String(b?.station)}@${String(b?.arr)}`;
    })
    .join(" ");
}

/** The same key for a listed connection, from its pieces (waits don't count). */
export function signatureOfPieces(pieces: readonly Drawn[]): string {
  return pieces
    .flatMap((p) => {
      const a = p.raw[0],
        b = p.raw[p.raw.length - 1];
      if (!a || !b || p.kind === "wait") return [];
      if (p.kind === "walk") return [`w${String(a[1])}>${String(b[1])}@${String(a[0])}`];
      return [`${String(p.trip)}:${String(a[1])}@${String(a[0])}>${String(b[1])}@${String(b[0])}`];
    })
    .join(" ");
}

/** "09:21 CET → 12:41 CET  3h20  1×  min 14m  ≈ 83 %" (the chance that every change works). */
export function header(c: Connection, minTransfer: number, clock: Clock): string {
  const min = c.slack === null ? "direct" : `min ${buffer(c.slack, minTransfer)}  ${oddsText(c.odds)}`;
  return `${clock(c.departure)} → ${clock(c.arrival)}  ${duration(c.arrival - c.departure)}  ${String(c.changes)}×  ${min}`;
}

/**
 * What the list can be ordered by: when it leaves (the default), when it arrives, how long it
 * takes, how many changes, how much worst buffer (most first; more than enough counting as
 * enough, as the search counts it).
 */
export const ORDERS = ["departure", "arrival", "duration", "changes", "buffer"] as const;
export type Order = (typeof ORDERS)[number];

/** Where a connection stands in the list: whether it misses a change, its times, changes and worst buffer. */
export interface ListKey {
  missed: boolean;
  departure: number;
  arrival: number;
  changes: number;
  /** Worst buffer in ms, null without a change. */
  slack: number | null;
}

/** A key's value in `order`, smaller first. */
function rank(k: ListKey, order: Order): number {
  switch (order) {
    case "departure":
      return k.departure;
    case "arrival":
      return k.arrival;
    case "duration":
      return k.arrival - k.departure;
    case "changes":
      return k.changes;
    case "buffer":
      return -capped(k.slack);
  }
}

/**
 * Feasible connections first, then those missing a change, each by `order`, then departure,
 * then arrival: by departure, the server's order.
 */
export const inListOrder = (chains: readonly number[], keyOf: (i: number) => ListKey, order: Order): number[] =>
  chains
    .map((i) => [keyOf(i), i] as const)
    .sort(
      ([a, i], [b, j]) =>
        Number(a.missed) - Number(b.missed) ||
        rank(a, order) - rank(b, order) ||
        a.departure - b.departure ||
        a.arrival - b.arrival ||
        i - j,
    )
    .map(([, i]) => i);
/** A change between two trains: where the first arrives and the next leaves, the buffer, the walk between. */
export interface Change {
  arrived: number;
  leaves: number;
  /** From the latest time reached (a train's arrival, a walk's end), as McRAPTOR's slack. */
  buffer: number;
  walked: number;
}

/** A connection's changes, in order: what `route` writes and the panel's cards show. */
export function changesOf(c: Connection): Change[] {
  const out: Change[] = [];
  let arrived: number | null = null;
  // The latest time reached: after a loop a train's arrival is earlier, but the traveller isn't.
  let now = -Infinity;
  let walked = 0;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      walked += s.end - s.start;
      now = Math.max(now, s.end);
      continue;
    }
    if (arrived !== null) out.push({ arrived, leaves: item(s.calls, 0).station, buffer: boardAt(s) - now, walked });
    arrived = item(s.calls, s.calls.length - 1).station;
    now = Math.max(now, alightAt(s));
    walked = 0;
  }
  return out;
}

/**
 * Trains, change stations and buffers on one line, from a walk to the first
 * train to a walk to the destination: "09:21 CET ICE 1067 → 11:03 CET
 * Stuttgart Hbf ‖14m‖ 11:17 CET ICE 593 → 12:41 CET Augsburg Hbf". For a
 * traveller at `start`, a first train leaving elsewhere, not walked to, is
 * named with its station, as after a change. A fallback is written up to its
 * step `rejoin`, from which it is back on the plan: that train, or that walk
 * after the walks since the last train, marked "(back on plan)".
 */
export function route(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
  rejoin: number | null = null,
  start: number | null = null,
): string {
  const name = (s: number): string => item(names, s);
  const rides = c.steps.flatMap((s, i) => (s.kind === "ride" ? [i] : []));
  const [first, final] = [rides[0] ?? 0, rides[rides.length - 1] ?? 0];
  const walking = (s: Extract<Step, { kind: "walk" }>): string => `walk ${duration(s.end - s.start)} to ${name(s.to)}`;
  // Stryker disable next-line ArrayDeclaration: only walks come before the first train and after the last.
  const walks = (steps: readonly Step[]): string[] => steps.flatMap((s) => (s.kind === "walk" ? [walking(s)] : []));
  // Walks before the first train and after the last are listed; between trains they belong to the change.
  const parts: string[] = [];
  const changes = changesOf(c);
  let ride = 0;
  // The first step after the last train.
  let after = 0;
  for (const [i, s] of c.steps.entries()) {
    if (s.kind === "walk") {
      if (i === rejoin) {
        parts.push(...walks(c.steps.slice(after, i)), `${walking(s)} (back on plan)`);
        return parts.join(" ");
      }
      continue;
    }
    if (i === first) parts.push(...walks(c.steps.slice(0, i)));
    const a = item(s.calls, 0),
      b = item(s.calls, s.calls.length - 1);
    const change = changes[ride - 1];
    let from = "";
    if (change) {
      const walk = change.walked > 0 ? ` walk ${duration(change.walked)}` : "";
      parts.push(`‖${buffer(change.buffer, minTransfer)}${walk}‖`);
      if (name(a.station) !== name(change.arrived)) from = ` ${name(a.station)}`;
    } else if (start !== null && c.steps[0]?.kind === "ride" && name(a.station) !== name(start)) {
      from = ` ${name(a.station)}`;
    }
    if (i === rejoin) {
      parts.push(`${clock(boardAt(s))}${from} ${trainName(item(trips, s.trip))} (back on plan)`);
      return parts.join(" ");
    }
    parts.push(
      `${clock(boardAt(s))}${from} ${trainName(item(trips, s.trip))} → ${clock(alightAt(s))} ${name(b.station)}`,
    );
    ride++;
    after = i + 1;
  }
  parts.push(...walks(c.steps.slice(final + 1)));
  return parts.join(" ");
}

/**
 * Pieces drawing `c` as the server draws a connection: rides from boarding
 * to alighting, waits at changes (a missed one from departure to arrival,
 * red like other too short ones), walks. A fallback is drawn up to its step
 * `until`, from which it is back on the plan: the wait for that train, or up
 * to that walk.
 */
export function piecesOf(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
  fallback: { start: [station: number, since: number]; until: number | null } | null = null,
): Drawn[] {
  const name = (s: number): string => item(names, s);
  const out: Drawn[] = [];
  // Where and since when the connection is, once a train has been taken; a
  // fallback from where the change was missed, waiting from the missed train.
  let here: [station: number, since: number] | null = fallback?.start ?? null;
  // The latest time reached, which a change's buffer counts from (as McRAPTOR's).
  let now = here?.[1] ?? -Infinity;
  let ride = 0;
  for (const [i, s] of c.steps.entries()) {
    if (s.kind === "walk") {
      if (i === fallback?.until) break;
      const start: number = here === null ? s.start : here[1];
      const end = start + s.end - s.start;
      out.push({
        kind: "walk",
        info: `walk ${duration(s.end - s.start)} to ${name(s.to)}`,
        warn: false,
        trip: null,
        raw: [
          [start, s.from],
          [end, s.to],
        ],
      });
      if (here !== null) {
        here = [s.to, end];
        now = Math.max(now, end);
      }
      continue;
    }
    const a = s.calls[0],
      b = s.calls[s.calls.length - 1];
    if (!a || !b || a.dep === null || b.arr === null) continue;
    if (here !== null) {
      const wait = a.dep - now;
      // Before the first train only a fallback waits (after the missed train):
      // no change that could be too short.
      const missed = ride === 0;
      out.push({
        kind: "wait",
        info: missed
          ? `${duration(wait)} at ${name(a.station)} after the missed train`
          : `${buffer(wait, minTransfer)} at ${name(a.station)}`,
        warn: !missed && wait < minTransfer,
        trip: null,
        raw: [
          [Math.min(here[1], a.dep), a.station],
          [Math.max(here[1], a.dep), a.station],
        ],
      });
    }
    if (i === fallback?.until) break;
    const raw: [number, number][] = [];
    s.calls.forEach((call, k) => {
      if (k > 0 && call.arr !== null) raw.push([call.arr, call.station]);
      if (k < s.calls.length - 1 && call.dep !== null) raw.push([call.dep, call.station]);
    });
    out.push({
      kind: "ride",
      info: `${item(trips, s.trip)} · ${clock(a.dep)} ${name(a.station)} → ${clock(b.arr)} ${name(b.station)}`,
      warn: false,
      trip: s.trip,
      raw,
    });
    here = [b.station, b.arr];
    now = Math.max(now, b.arr);
    ride++;
  }
  return out;
}

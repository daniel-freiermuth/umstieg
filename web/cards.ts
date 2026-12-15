// The panel's connection cards (Panel.svelte, ConnectionCard.svelte): what a
// card shows of a connection, worked out here, without a DOM. A card has its
// times, duration, number of changes and worst buffer on top; under them a
// bar of the journey on the card's own time scale (departure to arrival):
// rides as blocks coloured by type of service, changes as thin lines with
// their buffers under them, walks dotted; then the change stations. A
// selected one adds its timeline: every leg with its times and stations,
// every change with its buffer and, under it, its fallbacks: each a thin bar
// of the same pieces on one time scale for all of the change's, its arrival
// and how late that is, its change stations under it.

import { type Change, type Clock, type Level, buffer, changesOf, duration, levelOf, trainName } from "./connections";
import { type Connection, alightAt, boardAt } from "./model";
import { oddsText } from "./odds";
import { item } from "./util";

/**
 * Types of service, a calm colour each (theme.css): long-distance trains,
 * regional trains, S-Bahn and U-Bahn, trams and buses. Walks are the fifth look.
 */
export type Service = "long" | "regional" | "metro" | "local";

/**
 * Long-distance categories, as the first word of a name up to its first
 * digit ("ICE" of "ICE 1273", "FLX" of "FLX30", "TGV" of "TGV INOUI
 * 2584"): all of the server's (src/timetable.rs, LONG_DISTANCE; one added
 * there belongs here too), so what it counts as long-distance isn't drawn
 * as regional, and others seen in real answers (cards.test.ts). EFA names DSB's trains in
 * Germany by their operator ("Dänische Staatsbahnen 27 (385)", the IC 385):
 * DSB runs only long-distance trains there.
 */
const LONG: Record<string, true> = {
  ICE: true,
  IC: true,
  EC: true,
  ECE: true,
  ICL: true,
  RJ: true,
  RJX: true,
  TGV: true,
  ICD: true,
  EN: true,
  EuroNight: true,
  NJ: true,
  FLX: true,
  FlixTrain: true,
  SJ: true,
  Dänische: true,
};
/** How EFA names DSB's trains in Germany. */
const DSB = "Dänische Staatsbahnen";
/**
 * Parts of names of trams and buses: FlixBus and city buses ("Bus München
 * 100"), RNV's trams and buses ("RNV 5"), rail replacement buses ("XEVS3":
 * the S3's), trams ("Straßenbahn München 17", "VAG - Stadtbahn 1") and city
 * operators' lines ("Stadtwerke Verkehrsgesellschaft Frankfurt 16",
 * "Berliner Verkehrsbetriebe 120").
 */
const LOCAL = ["Bus", "RNV", "XEV", "Straßenbahn", "Stadtbahn", "Verkehrsgesellschaft", "Verkehrsbetriebe"];

/**
 * The type of service of a train, by its name: S-Bahn and U-Bahn lines by
 * their letter and number ("S1 (38126)", "U5 (2100024)"), then trams and
 * buses, long-distance trains, and the rest regional ("RE60 (4659)",
 * "Öresundståg 1041", "Skånetrafiken 1055", "MEX18"): most names that say
 * nothing of it are regional trains'.
 */
export function serviceOf(name: string): Service {
  if (/^[SU]\d/.test(name)) return "metro";
  if (LOCAL.some((part) => name.includes(part))) return "local";
  if (LONG[name.replace(/[\s\d].*/, "")] === true) return "long";
  return "regional";
}

/** A train's name as a label: DSB's trains as EFA names them go by "DSB" ("DSB 27 (385)"). */
const shortName = (name: string): string => (name.startsWith(DSB) ? `DSB${name.slice(DSB.length)}` : name);

/**
 * What a ride's block may be labelled, longest first: its name, without a
 * coupled train ("ICE 1557 + ICE 2502"), the number in brackets ("RE60
 * (4659)") and the train number ("ICE 1273"), then its first word ("SJ" of
 * "SJ Snabbtåg 481"). DSB's trains as EFA names them go by "DSB" after
 * their full name: "DSB 27 (385)".
 */
export function labelsOf(name: string): string[] {
  const short = shortName(name);
  const coupled = short.split(" + ")[0] ?? short;
  const bracketless = coupled.replace(/ \(.*\)/, "");
  const numberless = bracketless.replace(/ \d+$/, "");
  const word = numberless.split(" ")[0] ?? numberless;
  return [...new Set([name, short, coupled, bracketless, numberless, word])];
}

/** About how wide a block's label is per character (11 px, semibold), and its padding. */
export const LABEL_CHAR = 6.6;
export const LABEL_PAD = 8;
/** About how wide a change's minutes are per character (10 px), with room to the next. */
export const WAIT_CHAR = 6.4;

/** The longest of `labels` that fits `room` px, by its characters; null if none does. */
export function fit(labels: readonly string[], room: number): string | null {
  return labels.find((l) => l.length * LABEL_CHAR + LABEL_PAD <= room) ?? null;
}

/** A buffer as a chip says it: "7m", "3m ⚠", "missed 3m ✗". */
export function chipOf(ms: number, minTransfer: number): string {
  const level = levelOf(ms, minTransfer);
  if (level === "missed") return `missed ${duration(-ms)} ✗`;
  return level === "tight" ? `${duration(ms)} ⚠` : duration(ms);
}

/** The change with the least buffer (the first of equals); -1 without a change. */
export function tightest(changes: readonly Change[]): number {
  let k = -1;
  changes.forEach((ch, j) => {
    if (k < 0 || ch.buffer < item(changes, k).buffer) k = j;
  });
  return k;
}

/**
 * A piece of the bar, its start and width as shares of the bar's time (a
 * card's: departure to arrival). `plan`: a fallback's piece from where it is
 * back on the plan on, going as the plan does (drawn faded).
 */
export type Segment =
  | {
      kind: "ride";
      left: number;
      width: number;
      plan: boolean;
      trip: number;
      service: Service;
      /** The block's possible labels, longest first. */
      labels: string[];
      /** Its tooltip: the train and where it goes, then the stretch. */
      title: string;
    }
  | { kind: "walk"; left: number; width: number; plan: boolean; title: string }
  | {
      /** A change: the wait for the next train, its buffer under it ("3m⚠", "missed 2m✗"). */
      kind: "wait";
      left: number;
      width: number;
      plan: boolean;
      text: string;
      level: Level;
      /** The connection's tightest change. */
      tightest: boolean;
    };

/**
 * The bar: each step where it lies on the bar's time (`axis`, the
 * connection's departure to arrival unless shared with others), and a wait
 * at every change, also one with no time to wait (or missed: the next train
 * then starts where the last one ended). Walks start where a train arrives
 * and end where one leaves, so the only waits are at changes. A fallback's
 * steps from where it is back on the plan are the plan's; the change onto
 * that train is still its own.
 */
export function barOf(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
  axis: readonly [from: number, to: number] = [c.departure, c.arrival],
): Segment[] {
  const [from0, to0] = axis;
  const at = (t: number): number => (t - from0) / (to0 - from0);
  const back = c.back?.step ?? Infinity;
  const changes = changesOf(c);
  const worst = tightest(changes);
  const name = (s: number): string => item(names, s);
  const out: Segment[] = [];
  let cursor = c.departure;
  let rides = 0;
  for (const [i, s] of c.steps.entries()) {
    const [start, end] = s.kind === "walk" ? [s.start, s.end] : [boardAt(s), alightAt(s)];
    // Not before where the connection got to: a missed train starts where the last one ended.
    const from = Math.max(start, cursor);
    // A train taken back after a loop can end before that: no width then.
    const block = { left: at(from), width: at(Math.max(end, from)) - at(from), plan: i >= back };
    if (s.kind === "walk") {
      out.push({
        kind: "walk",
        ...block,
        title: `walk ${duration(end - start)} from ${name(s.from)} to ${name(s.to)}\n${clock(start)} → ${clock(end)}`,
      });
    } else {
      const change = changes[rides - 1];
      if (change)
        out.push({
          kind: "wait",
          left: at(cursor),
          width: at(from) - at(cursor),
          plan: i > back,
          text: buffer(change.buffer, minTransfer),
          level: levelOf(change.buffer, minTransfer),
          tightest: rides - 1 === worst,
        });
      const trip = item(trips, s.trip);
      out.push({
        kind: "ride",
        ...block,
        trip: s.trip,
        service: serviceOf(trainName(trip)),
        labels: labelsOf(trainName(trip)),
        title: `${trip}\n${clock(start)} ${name(item(s.calls, 0).station)} → ${clock(end)} ${name(item(s.calls, s.calls.length - 1).station)}`,
      });
      rides++;
    }
    cursor = Math.max(cursor, end);
  }
  return out;
}

/**
 * Where the changes' minutes go under a bar `width` px wide: centred under
 * their waits, the last kept inside the bar's end (the first may reach into
 * the card's padding), none over another. The tightest change's first, then
 * the others from the left; those with no room left out (null).
 */
export function waitLabels(segments: readonly Segment[], width: number): (number | null)[] {
  const out: (number | null)[] = segments.map(() => null);
  const taken: [number, number][] = [];
  const waits = segments.flatMap((s, j) => (s.kind === "wait" ? [{ s, j }] : []));
  // A stable sort: the others stay in order.
  for (const { s, j } of waits.sort((a, b) => Number(b.s.tightest) - Number(a.s.tightest))) {
    const half = (s.text.length * WAIT_CHAR) / 2;
    const x = Math.min(width - half, (s.left + s.width / 2) * width);
    // Stryker disable next-line EqualityOperator: labels just touching may go either way.
    if (taken.some(([lo, hi]) => x - half < hi && lo < x + half)) continue;
    taken.push([x - half, x + half]);
    out[j] = x;
  }
  return out;
}

/** "09:21 CET" as the time and its zone, the time shown larger. */
export function clockParts(text: string): { time: string; zone: string } {
  const cut = text.indexOf(" ");
  return { time: text.slice(0, cut), zone: text.slice(cut + 1) };
}

/** A card's content. */
export interface Card {
  departure: { time: string; zone: string };
  arrival: { time: string; zone: string };
  duration: string;
  /** "direct", "1 change", "5 changes". */
  changes: string;
  /** The worst buffer's chip ("min 7m", "min 3m ⚠", "missed 3m ✗"); null without a change. */
  worst: { text: string; level: Level } | null;
  /** The chance that every change works ("≈ 64 %"); null without a change. */
  odds: string | null;
  bar: Segment[];
  /** The change stations, in order: where a train arrives, and where the next leaves if elsewhere. */
  via: string[];
}

/** The change stations, in order: where a train arrives, and where the next leaves if elsewhere. */
function viaOf(c: Connection, names: readonly string[]): string[] {
  const via: string[] = [];
  for (const ch of changesOf(c))
    for (const s of [ch.arrived, ch.leaves]) {
      const n = item(names, s);
      if (via[via.length - 1] !== n) via.push(n);
    }
  return via;
}

export function cardOf(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
): Card {
  let worst: Card["worst"] = null;
  if (c.slack !== null) {
    const level = levelOf(c.slack, minTransfer);
    const chip = chipOf(c.slack, minTransfer);
    worst = { text: level === "missed" ? chip : `min ${chip}`, level };
  }
  return {
    departure: clockParts(clock(c.departure)),
    arrival: clockParts(clock(c.arrival)),
    duration: duration(c.arrival - c.departure),
    changes: c.changes === 0 ? "direct" : `${String(c.changes)} change${c.changes === 1 ? "" : "s"}`,
    worst,
    odds: c.slack === null ? null : oddsText(c.odds),
    bar: barOf(c, names, trips, minTransfer, clock),
    via: viaOf(c, names),
  };
}

/** A selected connection's timeline: its legs, a change between two rides. */
export type Entry =
  | {
      kind: "ride";
      trip: number;
      /** "ICE 593", where it goes ("München Hbf"), and both ("ICE 593 → München Hbf"). */
      name: string;
      towards: string;
      full: string;
      service: Service;
      board: Stop;
      alight: Stop;
      /** How long it rides. */
      takes: string;
    }
  | { kind: "walk"; text: string }
  | {
      kind: "change";
      /** Which change: its fallbacks are the k-th change's. */
      k: number;
      chip: string;
      level: Level;
      tightest: boolean;
      /** "walk 5m to Frankfurt (Main) Otto-Hahn-Platz" between the trains; null without a walk. */
      walk: string | null;
    };

/**
 * A ride's stop in the timeline: its time, the time's zone where it isn't
 * the arrival's (as the card shows the departure's: a night train across a
 * clock change, "02:45 CEST" → "02:29"), else null; and the station.
 */
export interface Stop {
  time: string;
  zone: string | null;
  station: string;
}

/** The timeline: walks before the first train and after the last, the rides, a change between each two. */
export function timelineOf(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
): Entry[] {
  const changes = changesOf(c);
  const worst = tightest(changes);
  const name = (s: number): string => item(names, s);
  const arrivalZone = clockParts(clock(c.arrival)).zone;
  const stop = (at: number, station: number): Stop => {
    const { time, zone } = clockParts(clock(at));
    return { time, zone: zone === arrivalZone ? null : zone, station: name(station) };
  };
  const out: Entry[] = [];
  let rides = 0;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      // Walks between trains belong to their change.
      if (rides === 0 || rides === c.changes + 1)
        out.push({ kind: "walk", text: `walk ${duration(s.end - s.start)} to ${name(s.to)}` });
      continue;
    }
    const ch = changes[rides - 1];
    if (ch)
      out.push({
        kind: "change",
        k: rides - 1,
        chip: chipOf(ch.buffer, minTransfer),
        level: levelOf(ch.buffer, minTransfer),
        tightest: rides - 1 === worst,
        walk: ch.walked > 0 ? `walk ${duration(ch.walked)} to ${name(ch.leaves)}` : null,
      });
    const full = item(trips, s.trip);
    const train = trainName(full);
    out.push({
      kind: "ride",
      trip: s.trip,
      name: train,
      towards: full.slice(`${train} → `.length),
      full,
      service: serviceOf(train),
      board: stop(boardAt(s), item(s.calls, 0).station),
      alight: stop(alightAt(s), item(s.calls, s.calls.length - 1).station),
      takes: duration(alightAt(s) - boardAt(s)),
    });
    rides++;
  }
  return out;
}

/**
 * How late a fallback lands, against the plan's arrival: not at all (back on
 * the plan, or as early), later, or `VERY_LATE` or more.
 */
export type Lateness = "ok" | "late" | "very";
/** From an hour later than planned, a fallback's delay is red; amber below. */
export const VERY_LATE = 60 * 60e3;

/** A fallback of a change as plot.ts keeps it: the connection from the change, and its text. */
export interface Found {
  connection: Connection;
  /** "18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf" (fallback.ts's `Alternative`). */
  line: string;
  /** "20:25 CET (+48m)": when it lands, and how much later than planned. */
  arrive: string;
  /** A change of it is missed: it works only if a train waits. */
  missed: boolean;
}

/** A fallback in the timeline: a thin bar, its arrival and delay on the right, a line under it. */
export interface FallbackRow {
  /** Its place among the change's fallbacks (plot.ts's order: those missing a change last). */
  k: number;
  /** Its pieces on the time shared by the change's fallbacks, to its arrival. */
  bar: Segment[];
  /** When it lands ("22:47"; its text carries the zone). */
  arrival: string;
  /** Later than planned: "+0", "+30m", "+2h49". */
  delay: { text: string; level: Lateness };
  /** Back on the plan: from there it goes as planned. */
  back: boolean;
  /** The chance that its changes work ("≈ 64 %"), a criterion it may be kept for; null without a change. */
  odds: string | null;
  /**
   * Under the bar: back on the plan, its trains up to the plan's it catches
   * ("Öresundståg 1045 · DSB 27 (385)"); else its change stations ("via
   * Koebenhavn H · Hamburg Hbf"), or, without a change, its train.
   */
  foot: string;
  /** The whole fallback as text, its line and arrival: its tooltip, for screen readers, and shown when opened. */
  text: string;
}

/**
 * A change's fallbacks: those making every change, then those missing one
 * (only if a train waits); and what its change says of them while they are
 * collapsed behind it: how many ("7 fallbacks"), and the one making every
 * change that lands first (the first of equals), null if none does.
 */
export interface ChangeFallbacks {
  fallbacks: FallbackRow[];
  missed: FallbackRow[];
  count: string;
  best: FallbackRow | null;
}

/**
 * A change's fallbacks as rows, on one time for all of them, from the
 * earliest departure to the latest arrival: one leaving later starts further
 * right, one landing later ends further right. Each is drawn to its arrival,
 * from where it is back on the plan as the plan's (`Segment.plan`).
 */
export function fallbackRowsOf(
  found: readonly Found[],
  plan: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
): ChangeFallbacks {
  const axis = [
    Math.min(...found.map((f) => f.connection.departure)),
    Math.max(...found.map((f) => f.connection.arrival)),
  ] as const;
  const rows = found.map((f, k): FallbackRow => {
    const c = f.connection;
    const late = c.arrival - plan.arrival;
    const back = c.back?.step ?? null;
    const via = viaOf(c, names);
    // The trains of its first `to` steps (all without `to`), walks left out.
    const trains = (to?: number): string =>
      c.steps
        .slice(0, to)
        .flatMap((s) => (s.kind === "ride" ? [shortName(trainName(item(trips, s.trip)))] : []))
        .join(" · ");
    return {
      k,
      bar: barOf(c, names, trips, minTransfer, clock, axis),
      arrival: clockParts(clock(c.arrival)).time,
      // None landing before the plan does is later.
      delay:
        late <= 0
          ? { text: "+0", level: "ok" }
          : { text: `+${duration(late)}`, level: late < VERY_LATE ? "late" : "very" },
      back: back !== null,
      odds: c.changes === 0 ? null : oddsText(c.odds),
      // Back on the plan: its trains up to the plan's; else where it changes; without a change, its train.
      foot: back !== null ? trains(back + 1) : via.length > 0 ? `via ${via.join(" · ")}` : trains(),
      text: `${f.line} · arrive ${f.arrive}${c.changes === 0 ? "" : ` · ${oddsText(c.odds)}`}`,
    };
  });
  const missed = (k: number): boolean => item(found, k).missed;
  const made = rows.filter((r) => !missed(r.k));
  let best: FallbackRow | null = null;
  let lands = Infinity;
  for (const r of made) {
    const t = item(found, r.k).connection.arrival;
    if (t < lands) [best, lands] = [r, t];
  }
  return {
    fallbacks: made,
    missed: rows.filter((r) => missed(r.k)),
    count: `${String(rows.length)} fallback${rows.length === 1 ? "" : "s"}`,
    best,
  };
}

// The plot's data as serialized by src/plot.rs, decoded and linked up.

import type { Bahn, BahnTrain } from "./booking";
import type { Connection, Limits } from "./model";
import { type Decoder, array, boolean, field, nullable, number, object, oneOf, pair, quad, string } from "./decode";
import type { Domain, Pt } from "./geometry";
import { DEFAULT_TRANSFER } from "./transfer";
import { item } from "./util";

export interface Data {
  title: string;
  subtitle: string;
  /** What was searched and where the data comes from, line by line. */
  about: string[];
  back: string | null;
  tz: string; // the user's zone every time is shown in: "Europe/Berlin"
  metrics: Metric[]; // the plot's own, shown first, first
  stations: number[]; // station ids with a row
  names: string[]; // station names by id
  trips: string[]; // "ICE 378 → Berlin Hbf" by trip id
  pieces: PieceData[];
  /** The pieces on some connection within the limits, or on its fallbacks: what is drawn and searched. */
  network: number[];
  /** The search's limits: unix minutes, minutes. */
  limits: LimitsData;
  /** What bahn.de needs to show a connection for booking (booking.ts). */
  bahn: Bahn;
}
interface LimitsData {
  origin: number;
  destination: number;
  /** The time box. */
  start: number;
  end: number;
  extra: number;
  missed_by: number;
}
export interface Metric {
  id: string;
  unit: string;
  description: string;
  heights: (number | null)[];
}
interface PieceData {
  kind: Kind;
  info: string;
  trip: number | null;
  pts: [number, number][];
  skips: number[];
  setdowns: number[];
  no_board: number[];
  no_alight: number[];
  span: [number, number] | null;
  starts: boolean;
}
const kinds = ["ride", "wait", "walk"] as const;
export type Kind = (typeof kinds)[number];

const decodeMetric: Decoder<Metric> = (v, path) => {
  const o = object(v, path);
  return {
    id: field(o, "id", string, path),
    unit: field(o, "unit", string, path),
    description: field(o, "description", string, path),
    heights: field(o, "heights", array(nullable(number)), path),
  };
};
const decodePiece: Decoder<PieceData> = (v, path) => {
  const o = object(v, path);
  return {
    kind: field(o, "kind", oneOf(...kinds), path),
    info: field(o, "info", string, path),
    trip: field(o, "trip", nullable(number), path),
    pts: field(o, "pts", array(pair(number, number)), path),
    skips: field(o, "skips", array(number), path),
    setdowns: field(o, "setdowns", array(number), path),
    no_board: field(o, "no_board", array(number), path),
    no_alight: field(o, "no_alight", array(number), path),
    span: field(o, "span", nullable(pair(number, number)), path),
    // Plots made before the server sent it say nothing: no train counts as starting.
    starts: "starts" in o ? field(o, "starts", boolean, path) : false,
  };
};

const decodeTrain: Decoder<BahnTrain> = (v, path) => {
  const o = object(v, path);
  return {
    name: field(o, "name", nullable(string), path),
    calls: field(o, "calls", array(quad(number, nullable(number), nullable(number), nullable(string))), path),
  };
};

export const decodeData: Decoder<Data> = (v, path) => {
  const o = object(v, path);
  return {
    title: field(o, "title", string, path),
    subtitle: field(o, "subtitle", string, path),
    about: field(o, "about", array(string), path),
    back: field(o, "back", nullable(string), path),
    tz: field(o, "tz", string, path),
    metrics: field(o, "metrics", array(decodeMetric), path),
    stations: field(o, "stations", array(number), path),
    names: field(o, "names", array(string), path),
    trips: field(o, "trips", array(string), path),
    pieces: field(o, "pieces", array(decodePiece), path),
    network: field(o, "network", array(number), path),
    limits: field(
      o,
      "limits",
      (l, p): LimitsData => {
        const ol = object(l, p);
        const n = (name: string): number => field(ol, name, number, p);
        return {
          origin: n("origin"),
          destination: n("destination"),
          start: n("start"),
          end: n("end"),
          extra: n("extra"),
          missed_by: n("missed_by"),
        };
      },
      path,
    ),
    // Plots made before the server sent it say nothing: nothing to book.
    bahn:
      "bahn" in o
        ? field(
            o,
            "bahn",
            (b, p): Bahn => {
              const ob = object(b, p);
              return {
                stations: field(ob, "stations", array(nullable(string)), p),
                trains: field(ob, "trains", array(nullable(decodeTrain)), p),
              };
            },
            path,
          )
        : { stations: [], trains: [] },
  };
};

export interface Piece {
  kind: Kind;
  info: string;
  warn: boolean;
  trip: number | null;
  raw: [ms: number, s: number][];
  /** Stations the ride passes without stopping (cancelled stops). */
  skips: number[];
  /** First points of stops the ride has no departure at (set-down only). */
  setdowns: number[];
  /** First points of stops passengers may not board, and may not leave, the train at. */
  noBoard: number[];
  noAlight: number[];
  /** A ride's first and last call, as positions in its train's calls. */
  span: [number, number] | null;
  /** A ride's train starts its run at its first call, as a board says. */
  starts: boolean;
  pts: Pt[]; // per the chosen metric
}
export interface Fallback {
  at: string;
  /** The fallback from the change to the destination (the timeline draws it as a bar). */
  connection: Connection;
  line: string;
  /** Its pieces, by index (`addPiece`). */
  pieces: number[];
  arrive: string;
  /** A change is missed (by up to the limit): it works only if a train waits. */
  missed: boolean;
}
export interface Chain {
  header: string;
  /** A change is missed (by up to the limit): it works only if a train waits. */
  missed: boolean;
  pieces: number[];
}
export interface Detail {
  /** Per change, in order: its fallbacks (none if no other connection goes from there). */
  changes: { fallbacks: Fallback[] }[];
}
export interface Plot extends Omit<Data, "pieces" | "limits"> {
  /** The search's limits in ms, for searching through picks. */
  limits: Limits;
  pieces: Piece[];
  /** The connections the page found and drew, by index: the listed ones first. */
  chains: Chain[];
  /** Their routes and fallbacks, as far as worked out (when shown). */
  details: Map<number, Detail>;
}

/**
 * Points come as (unix minutes, station); pieces and fallbacks by index.
 * Fallback pieces are the plot's pieces themselves, so heights set on those
 * apply to both. `pts` is empty until heights are applied.
 */
export function load(data: Data): Plot {
  const { pieces: rawPieces, limits: l, ...rest } = data;
  const limits: Limits = {
    origin: l.origin,
    destination: l.destination,
    start: l.start * 60e3,
    end: l.end * 60e3,
    extra: l.extra * 60e3,
    missedBy: l.missed_by * 60e3,
    // The panel's settings, as plot.ts reads them: the defaults until then.
    minTransfer: DEFAULT_TRANSFER * 60e3,
    restricted: true,
  };
  const pieces = rawPieces.map(
    ({ kind, info, trip, pts, skips, setdowns, no_board, no_alight, span, starts }): Piece => ({
      kind,
      info,
      // A network piece is no tight change; the page marks its own chains' (connections.ts).
      warn: false,
      trip,
      raw: pts.map(([m, s]) => [m * 60e3, s]),
      skips,
      setdowns,
      noBoard: no_board,
      noAlight: no_alight,
      span,
      starts,
      pts: [],
    }),
  );
  return { ...rest, limits, pieces, chains: [], details: new Map() };
}

/** A station with a row in the plot, at its height. */
export interface Row {
  i: number;
  name: string;
  y: number;
}
/** `raw` as points at `heights`: (ms, height, station), stations without a height left out. */
const pointsAt = (raw: readonly (readonly [number, number])[], heights: readonly (number | null)[]): Pt[] =>
  raw.flatMap(([t, s]): Pt[] => {
    const h = heights[s] ?? null;
    return h === null ? [] : [[t, h, s]];
  });
/**
 * Heights per metric: piece points become (ms, height, station), stations
 * without a height in it are left out; rows are the stations with a height,
 * highest first, ties by name.
 */
export function applyHeights(plot: Plot, metric: number): Row[] {
  const heights = item(plot.metrics, metric).heights;
  for (const p of plot.pieces) p.pts = pointsAt(p.raw, heights);
  return plot.stations
    .flatMap((s) => {
      const h = heights[s] ?? null;
      return h === null ? [] : [{ i: s, name: item(plot.names, s), y: h }];
    })
    .sort((a, b) => b.y - a.y || a.name.localeCompare(b.name));
}

/**
 * A piece the page draws itself (a connection's, a fallback's), with its points at `metric`'s
 * heights at once: whatever finds it (the list, a pick, the switch, a selection) draws and
 * counts it. The search runs over `plot.network`, which these never join. Its index.
 */
export function addPiece(
  plot: Plot,
  p: Pick<Piece, "kind" | "info" | "warn" | "trip" | "raw">,
  metric: number,
): number {
  const pts = pointsAt(p.raw, item(plot.metrics, metric).heights);
  return (
    plot.pieces.push({ ...p, skips: [], setdowns: [], noBoard: [], noAlight: [], span: null, starts: false, pts }) - 1
  );
}

/**
 * Full extent of `pieces` (the network, or what is drawn of it): their
 * times padded by 10 minutes, heights from 0 (the goal) to the highest;
 * t0 above t1 for none.
 */
export function extent(plot: Plot, pieces: Iterable<number>): Domain {
  const full: Domain = { t0: Infinity, t1: -Infinity, y0: 0, y1: 0 };
  for (const i of pieces)
    for (const [t, v] of item(plot.pieces, i).pts) {
      full.t0 = Math.min(full.t0, t);
      full.t1 = Math.max(full.t1, t);
      full.y1 = Math.max(full.y1, v);
    }
  full.t0 -= 10 * 60e3;
  full.t1 += 10 * 60e3;
  return full;
}

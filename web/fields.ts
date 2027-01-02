// The search form's fields without the DOM: their description from the
// server, where they go, what they start with and what is sent.

import { ORDERS, type Order } from "./connections";
import { type Decoder, array, boolean, field, nullable, object, oneOf, record, string } from "./decode";

const kinds = ["text", "number", "flag", "choice", "time", "zone", "station"] as const;
export type Kind = (typeof kinds)[number];

export interface Field {
  name: string;
  help: string;
  kind: Kind;
  default: string;
  choices: string[];
  advanced: boolean;
}

export interface Spec {
  fields: Field[];
  /** The form's values from the URL (a repeated or changed search). */
  values: Record<string, string>;
  error: string | null;
}

const decodeField: Decoder<Field> = (v, path) => {
  const o = object(v, path);
  return {
    name: field(o, "name", string, path),
    help: field(o, "help", string, path),
    kind: field(o, "kind", oneOf(...kinds), path),
    default: field(o, "default", string, path),
    choices: field(o, "choices", array(string), path),
    advanced: field(o, "advanced", boolean, path),
  };
};

export const decodeSpec: Decoder<Spec> = (v, path) => {
  const o = object(v, path);
  return {
    fields: field(o, "fields", array(decodeField), path),
    values: field(o, "values", record(string), path),
    error: field(o, "error", nullable(string), path),
  };
};

/** Option name as a label: "missed_by" → "Missed by". */
// Stryker disable next-line Regex: without the g flag /./ replaces only the first character too.
export const label = (name: string): string => name.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());

/** The value given in the URL, if any (own keys only: "constructor" is no value). */
export const given = (values: Record<string, string>, name: string): string | undefined =>
  Object.hasOwn(values, name) ? values[name] : undefined;

/**
 * The search link's parameter for the plot's switch: `restrictions=off` lets the plot's search
 * board and leave trains wherever they stop; without it, only where passengers may. No search
 * value: the server keeps one search per link without it (src/serve.rs), so flipping the switch
 * never searches again.
 */
export const RESTRICTIONS = "restrictions";

/** Whether the link's query (`location.search`) keeps to boarding and alighting restrictions. */
export const restrictedIn = (search: string): boolean => new URLSearchParams(search).get(RESTRICTIONS) !== "off";

/** The link `href` with the switch: without the parameter when on (the default), `off` else. */
export function withRestrictions(href: string, restricted: boolean): string {
  const url = new URL(href);
  if (restricted) url.searchParams.delete(RESTRICTIONS);
  else url.searchParams.set(RESTRICTIONS, "off");
  return url.href;
}

/**
 * The search link's parameter for the list's order (`order=arrival`), none for the default (by
 * departure). As the switch, no search value (src/serve.rs).
 */
export const ORDER = "order";

/** The list's order the link's query (`location.search`) asks for: by departure unless it names another. */
export function orderIn(search: string): Order {
  const asked = new URLSearchParams(search).get(ORDER);
  return ORDERS.find((o) => o === asked) ?? "departure";
}

/** The link `href` with the list's order: without the parameter for the default. */
export function withOrder(href: string, order: Order): string {
  const url = new URL(href);
  if (order === "departure") url.searchParams.delete(ORDER);
  else url.searchParams.set(ORDER, order);
  return url.href;
}

/** `d`'s wall time in `zone` as a datetime-local input value: "2026-10-25T08:05". */
export function wallTime(d: Date, zone: string): string {
  // Swedish writes dates and times the ISO way: "2026-10-25 08:05".
  const format = new Intl.DateTimeFormat("sv-SE", {
    timeZone: zone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  return format.format(d).replace(" ", "T");
}

/** The zone the form's time is in: the one in the URL (a repeated search), else the user's. */
export const zoneOf = (values: Record<string, string>, userZone: string): string =>
  given(values, "time_zone") ?? userZone;

/**
 * What a field starts with: a flag is set only if given (its default is
 * irrelevant), the zone is the given one or the user's, a time not given is
 * `now` in that zone, one given with an offset (a link dated in the second of
 * a repeated hour: "2026-10-25T02:30+01:00", which a datetime-local input
 * would drop) is its wall time there, anything else is the given value or the
 * default. In a given zone the browser doesn't know (a typo in a link, under
 * the server's error) there is no wall time to show: a time not given is left
 * empty, which the server reads as now, and one with an offset is its wall
 * time as written (the link's zone's, if the server dated it).
 */
export function initial(f: Field, values: Record<string, string>, now: Date, userZone: string): string | boolean {
  const value = given(values, f.name);
  if (f.kind === "flag") return value !== undefined;
  if (f.kind === "zone") return zoneOf(values, userZone);
  if (f.kind === "time") {
    const zone = zoneOf(values, userZone);
    try {
      return value === undefined ? wallTime(now, zone) : shown(value, zone);
    } catch {
      // Intl throws for `zone`.
      // Stryker disable next-line Regex: an `at` the server takes has a `±hh:mm` only at its end; any other it rejects anyway.
      return value === undefined ? "" : value.replace(/[+-]\d\d:\d\d$/, "");
    }
  }
  return value ?? f.default;
}

/** A given time as a datetime-local value: one with an offset as its wall time in `zone`. */
function shown(value: string, zone: string): string {
  const moment = /[+-]\d\d:\d\d$/.test(value) ? new Date(value) : undefined;
  return moment && !Number.isNaN(moment.getTime()) ? wallTime(moment, zone) : value;
}

/** `zone`'s offset at `d` in minutes: 60 for "+01:00". */
function offsetAt(d: Date, zone: string): number {
  const minute = d.getTime() - (d.getTime() % 60_000);
  return (Date.parse(`${wallTime(d, zone)}Z`) - minute) / 60_000;
}

/** An offset in minutes the ISO way: "+01:00", "-05:00", "+10:30". */
function offsetName(minutes: number): string {
  const two = (n: number): string => String(n).padStart(2, "0");
  const abs = Math.abs(minutes);
  return `${minutes < 0 ? "-" : "+"}${two(Math.floor(abs / 60))}:${two(abs % 60)}`;
}

/**
 * `d` the way the server dates "now" (`dated_at`): its wall time in `zone`,
 * with the offset only in the second of a repeated hour, which the wall time
 * alone names the first of: "2026-10-25T02:30+01:00".
 */
function dated(d: Date, zone: string): string {
  const wall = wallTime(d, zone);
  const offset = offsetAt(d, zone);
  // Clocks put back since 3 hours ago, by `back` minutes: the same wall time then is the first.
  const back = offsetAt(new Date(d.getTime() - 3 * 3_600_000), zone) - offset;
  const repeated = back > 0 && wallTime(new Date(d.getTime() - back * 60_000), zone) === wall;
  return repeated ? `${wall}${offsetName(offset)}` : wall;
}

/**
 * The time a search is sent with: the given one, or else `now` (when the form
 * was loaded), with its offset (the exact moment, not the first of a repeated
 * hour) while the field still shows it in `zone`, else what the field shows.
 */
export function sentTime(field: string, value: string | undefined, now: Date, zone: string): string {
  try {
    const moment = value ?? dated(now, zone);
    return shown(moment, zone) === field ? moment : field;
  } catch {
    return field; // `zone` is none (yet): Intl throws.
  }
}

// Where fields go: the trip up front, the zone and whether the time is an
// arrival with the time, and every option folded away.
const TRIP = ["from", "to", "at"];
const PLACED = [...TRIP, "time_zone", "arrive_by"];
/** Fields by section: the trip in its fixed order, then options and advanced ones in spec order. */
export function sections(fields: readonly Field[]): {
  trip: Field[];
  zone: Field | undefined;
  arriveBy: Field | undefined;
  options: Field[];
  advanced: Field[];
} {
  const first = (name: string): Field | undefined => fields.find((f) => f.name === name);
  const trip = TRIP.flatMap((name) => fields.filter((f) => f.name === name).slice(0, 1));
  const rest = fields.filter((f) => !PLACED.includes(f.name));
  return {
    trip,
    zone: first("time_zone"),
    arriveBy: first("arrive_by"),
    options: rest.filter((f) => !f.advanced),
    advanced: rest.filter((f) => f.advanced),
  };
}

/** How many of `fields` the URL sets to something else than the default: their fold opens. */
export const changed = (fields: readonly Field[], values: Record<string, string>): number =>
  fields.filter((f) => {
    const value = given(values, f.name);
    return value !== undefined && value !== "" && value !== f.default;
  }).length;

/**
 * Whether a field's value is left out of the submitted search: only what
 * differs from the default is sent (shorter links, same search). Flags and
 * required stations are always sent as they are.
 */
export const omitted = (f: Field, value: string): boolean =>
  f.kind !== "flag" && f.kind !== "station" && value === f.default;

/** A station picked from the suggestions: its name and Transitous id. */
export interface Stop {
  name: string;
  id: string;
}

const decodeStop: Decoder<Stop> = (v, path) => {
  const o = object(v, path);
  return { name: field(o, "name", string, path), id: field(o, "id", string, path) };
};

/** A station the server suggests, with where it lies ("Ödeshögs kommun") if known. */
export interface Suggestion extends Stop {
  area: string | null;
}

const decodeSuggestion: Decoder<Suggestion> = (v, path) => {
  const o = object(v, path);
  return { ...decodeStop(v, path), area: field(o, "area", nullable(string), path) };
};

/** The server's suggestions for a station input. */
export const decodeSuggestions: Decoder<Suggestion[]> = array(decodeSuggestion);

/** Stations remembered: about ten to offer, besides the two in the form. */
const REMEMBERED = 12;

/** Upper case, which spells out ß, without accents: "Gießen" → "GIESSEN", "Dürkheim" → "DURKHEIM". */
const plain = (s: string): string => s.normalize("NFD").replace(/\p{M}/gu, "").toUpperCase();

/**
 * Whether two are one station to the user. Transitous may give it a new id, and
 * another spelling with it ("Mannheim Hbf", "MANNHEIM HBF"); one from a link
 * has no area to tell.
 */
const same = (a: Suggestion, b: Suggestion): boolean =>
  a.id === b.id || (plain(a.name) === plain(b.name) && (a.area === b.area || a.area === null || b.area === null));

/**
 * The stations to remember, last used first, after a search with `used`. One
 * from a link comes without its area: the remembered one is kept.
 */
export function remembered(recent: readonly Suggestion[], used: readonly Suggestion[]): Suggestion[] {
  const all = [
    ...used.map((s) => ({ ...s, area: s.area ?? recent.find((r) => r.id === s.id)?.area ?? null })),
    ...recent,
  ];
  return all.filter((s, i) => all.findIndex((other) => same(other, s)) === i).slice(0, REMEMBERED);
}

/**
 * The remembered stations to offer for `text`: those with each of its words
 * in the name, or for an empty field all but the ones in the form (`taken`, ids).
 */
export function recalled(recent: readonly Suggestion[], text: string, taken: readonly string[]): Suggestion[] {
  const words = plain(text).trim();
  if (words === "") return recent.filter((s) => !taken.includes(s.id));
  return recent.filter((s) => words.split(" ").every((w) => plain(s.name).includes(w)));
}

/**
 * The list under a station input: the remembered stations, then the other
 * suggested ones. A remembered one keeps its name (Transitous names Hamburg Hbf
 * "Hauptbahnhof Süd" when asked for "Mannheim Hbf") but takes the id and area
 * suggested now.
 */
export function offered(recent: readonly Suggestion[], suggested: readonly Suggestion[]): Suggestion[] {
  const first = recent.map((r) => {
    const now = suggested.find((s) => s.id === r.id) ?? suggested.find((s) => same(s, r));
    return { ...r, ...now, name: r.name };
  });
  return [...first, ...suggested.filter((s) => !first.some((r) => r.id === s.id))];
}

/**
 * The suggestion highlighted after moving `by` (±1) from `current` among
 * `count`, wrapping around; -1 (none) before the first move.
 */
export function nextIndex(current: number, count: number, by: 1 | -1): number {
  if (count === 0) return -1;
  if (current < 0) return by === 1 ? 0 : count - 1;
  return (current + by + count) % count;
}

/** What to look up for a station input: the trimmed text, null below 3 characters. */
export function stationSearch(text: string): string | null {
  const q = text.trim();
  return q.length < 3 ? null : q;
}

/**
 * The station already picked, from the URL (a repeated or changed search):
 * the name of `name` with its id from `name_id`. A name without an id (an
 * older link) isn't picked yet.
 */
export function picked(values: Record<string, string>, name: string): Stop | null {
  const stop = given(values, name)?.trim() ?? "";
  const id = given(values, `${name}_id`)?.trim() ?? "";
  return stop === "" || id === "" ? null : { name: stop, id };
}

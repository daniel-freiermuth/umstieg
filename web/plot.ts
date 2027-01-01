import { flushSync, mount } from "svelte";
import Shell from "./Shell.svelte";
import { trainColor } from "./color";
import { bahnLink } from "./booking";
import { cardOf, fallbackRowsOf, timelineOf } from "./cards";
import {
  type Detail,
  type Fallback,
  type Piece,
  type Row,
  addPiece,
  applyHeights,
  decodeData,
  extent,
  load,
} from "./data";
import { parseJson } from "./decode";
import { byId } from "./dom";
import {
  type Domain,
  type Finger,
  type Geom,
  type Pt,
  type XY,
  clipLine,
  distanceToLine,
  pan,
  pinch,
  reframe,
  spreadLabels,
  tickStep,
  zoom,
} from "./geometry";
import type { Connection, Need } from "./model";
import { type ListKey, type Order, duration, header, inListOrder, piecesOf, route, signature } from "./connections";
import { type Alternative, arrive, fallbackLines, transfers } from "./fallback";
import { orderIn, restrictedIn, withOrder, withRestrictions } from "./fields";
import { Lanes, type Reply } from "./lanes";
import { connectionOdds } from "./odds";
import { type Narrowed, type Picked, atHeights, narrow, pinAfter, reachedOver, toggle } from "./picks";
import { connectionKey, metricIn, pickKey, picksIn, placeOf, selectedIn, withView } from "./permalink";
import { beats, strengths } from "./raptor";
import { type Answer, type Ask, type ToWorker, clockIn } from "./search";
import SearchWorker from "./search.worker?worker&inline";
import {
  type Reach,
  type Ride,
  type Segment,
  type Source,
  type Spot,
  covers,
  network,
  onStretch,
  runsOf,
  stationsOf,
  stayAt,
} from "./reach";
import { againIn } from "./hover";
import {
  LABEL_GAP,
  type Weight,
  chooseLabels,
  labelGap,
  rowGap,
  rowRoom,
  rowStations,
  weigh,
  withRoom,
} from "./labels";
import { SHOWS, piecesShown, rowsShown, showIn, withShow } from "./show";
import { DEFAULT_TRANSFER, TRANSFER_KEY, transferIn } from "./transfer";
import { entry, item } from "./util";
import { type Note, type PanelActions, legend, panel, tip } from "./ui.svelte";

// What the mouse is over: a line, a station, a fallback.
interface Hover {
  info: string;
  /** A ride's tooltip: the train and where it goes, then the stretch on its own line. */
  lines?: [string, string];
  chains: number[];
  pts: XY[];
  trip?: number;
  reach?: Reach;
  fallbacks?: Fallback[];
}
interface Target extends Hover {
  id: string;
  /** What a connection passing it does there. */
  need?: Need;
  /** Where it lies, to tell whether the picks' highlight covers it; none for a station's row. */
  spot?: Spot;
}
interface Edge extends Ride {
  info: string;
  lines: [string, string];
}
interface HitTarget {
  pts: XY[];
  at: (time: number) => Target;
  /** A stay's station: drawn only where the station has a row. */
  stay?: number;
}
interface FbTarget {
  at: (time: number) => Hover;
}
interface Model {
  edges: Edge[];
  waits: number[];
  walks: number[];
  targets: HitTarget[];
  stationTarget: (s: number) => Target;
  /** What makes a station worth a name when not all fit (labels.ts). */
  weights: Map<number, Weight>;
  /** What it was built on (`shownKey`), null when built whole for the link's picks; the extent of what it draws. */
  key: string | null;
  extent: Domain;
}
interface View {
  svg: SVGSVGElement;
  /** The domain drawn: while the wheel turns or the plot is dragged, the drawing is moved from it to `dom` (follow). */
  dom: Domain;
  x: (t: number) => number;
  y: (v: number) => number;
  pts: (p: { pts: readonly XY[] }) => string;
  /** What moves with the plot area: the bands, the lines, the highlights, the fallbacks, the hit lines. */
  area: SVGGElement[];
  /** The plot area's clip, moved against `area`, so it stays in place. */
  clip: SVGRectElement;
  /** The rows' dashed lines, moving with the heights only; their clip, moved against them. */
  rowLines: SVGGElement;
  rowClip: SVGRectElement;
  axis: SVGGElement;
  overlay: SVGGElement;
  hoverLayer: SVGGElement;
  fbLayer: SVGGElement;
  labels: SVGGElement;
  /** The stations with a row in view, top to bottom, at their pixel heights. */
  rows: (Row & { py: number })[];
  /** The stations with a row (`rowStationsShown` and those zoomed into room); null: every station. */
  withRows: ReadonlySet<number> | null;
  geom: Geom;
  /** The names, their leaders, the other rows' ticks, every row's hover area (placeNames). */
  nameLayer: SVGGElement;
  /** Each station's name, leader and hover area, or tick and hover area, by station. */
  names: [station: number, els: SVGElement[]][];
  /** The stations named. */
  named: Set<number>;
  /** What was looked at when the names were placed: placed again when it changes. */
  lookKey: string | null;
  peek: SVGGElement;
  overlayKey: string | null;
  fbKey: number | null | undefined;
  fbTargets: FbTarget[];
}

const D = load(decodeData(parseJson(byId("data", HTMLScriptElement).text), "data"));
// The list, the picks' searches and highlight and the fallbacks keep to boarding and alighting
// restrictions while the panel's switch says so: as the link says, on unless it says off. They
// count changes with the time needed to change trains the panel holds (transfer.ts).
D.limits = {
  ...D.limits,
  restricted: restrictedIn(location.search),
  minTransfer: (transferIn(storedTransfer()) ?? DEFAULT_TRANSFER) * 60e3,
};
const clock = clockIn(D.tz);
/** When connection `i` leaves: the earliest point of its pieces. */
const departureOf = (i: number): number =>
  Math.min(...item(D.chains, i).pieces.map((pi) => item(D.pieces, pi).raw[0]?.[0] ?? Infinity));
/** When connection `i` arrives: the latest point of its pieces. */
const arrivalOf = (i: number): number =>
  Math.max(...item(D.chains, i).pieces.map((pi) => item(D.pieces, pi).raw.at(-1)?.[0] ?? -Infinity));
/** Connection `i`'s place in the list. */
const listKey = (i: number): ListKey => {
  const c = item(found, i);
  return {
    missed: item(D.chains, i).missed,
    departure: departureOf(i),
    arrival: arrivalOf(i),
    changes: c.changes,
    slack: c.slack,
  };
};
/** The list's order: as the link says, by departure unless it names another. */
let order: Order = orderIn(location.search);
/** The list last shown in `order`: sorted again only when either changes. */
let ordered: { of: readonly number[]; order: Order; list: number[] } | null = null;
function inOrder(list: readonly number[]): number[] {
  if (ordered?.of !== list || ordered.order !== order)
    ordered = { of: list, order, list: inListOrder(list, listKey, order) };
  return ordered.list;
}
/**
 * The searches (McRAPTOR for the list and the picks, the selection's
 * fallbacks) run in a worker (search.worker.ts), so the page stays
 * responsive while they do. Each lane takes only the answer to its latest
 * request: "list" (the best connections, again when the switch flips),
 * "picks" (the best through the picks), "detail" (the selection's
 * fallbacks). Each request says whether it keeps to the restrictions, as the
 * switch said when it was asked. A search that fails says so where its
 * answer would show, until asked again.
 */
const worker = new SearchWorker();
const lanes = new Lanes<Ask, Answer>((request) => {
  worker.postMessage({ kind: "ask", ...request } satisfies ToWorker);
});
worker.addEventListener("message", (e: MessageEvent<Reply<Answer>>) => {
  lanes.receive(e.data);
});
// The worker failing outside a search (it could not start, say): no answer
// awaited will come, nor any asked later. A script that fails to load gets a plain Event, no ErrorEvent, so no message.
worker.addEventListener("error", (e: Event) => {
  lanes.failAll(e instanceof ErrorEvent ? e.message : "the search worker could not start");
});
worker.postMessage({
  kind: "ground",
  ground: {
    pieces: D.pieces.map(({ kind, trip, raw, skips, setdowns, noBoard, noAlight, span, starts }) => ({
      kind,
      trip,
      raw,
      skips,
      setdowns,
      noBoard,
      noAlight,
      span,
      starts,
    })),
    network: D.network,
    limits: D.limits,
    names: D.names,
    trips: D.trips,
    tz: D.tz,
  },
} satisfies ToWorker);

/** Each connection as found, by its index in `D.chains`: its route and fallbacks are worked out when shown. */
const found: Connection[] = [];
const bySignature = new Map<string, number>();
/**
 * The best connections, feasible first, each by departure: what the panel
 * lists without picks, null until found, and found again when the switch
 * flips (kept per setting). `D.chains` keeps every connection found, through
 * picks too.
 */
let listed: number[] | null = null;
const lists = new Map<string, number[]>();
/** The panel's settings the searches run with, with the switch `restricted`, as a key. */
const settingsKey = (restricted: boolean): string => JSON.stringify([restricted, D.limits.minTransfer]);
/** Why the list's search failed, if it did. */
let listFailed: string | null = null;
/** The list shown before the time to change trains was set anew: drawn while that setting's is searched. */
let before: number[] | null = null;

/** Connections listed in the panel at most. */
const MAX_LISTED = 200;
/** The connection whose fallbacks were asked for last. */
let detailAsked: number | null = null;
/** The connection whose fallbacks' search failed, and why: asked again once it is selected again. */
let detailFailed: { i: number; why: string } | null = null;
/**
 * The connection's fallbacks per change (over the network, which
 * holds every fallback's stretches), asked of the worker when first shown:
 * null until they come, or if their search failed (`detailFailed`). Kept
 * until the switch flips.
 */
function detailOf(i: number): Detail | null {
  const known = D.details.get(i);
  if (known) return known;
  if (detailFailed?.i === i || (detailAsked === i && lanes.pending("detail"))) return null;
  detailAsked = i;
  detailFailed = null;
  lanes.ask(
    "detail",
    { kind: "fallbacks", plans: [item(found, i)], restricted: D.limits.restricted, minTransfer: D.limits.minTransfer },
    (answer) => {
      if (answer.kind !== "fallbacks") return;
      keepDetail(i, answer.fallbacks[0] ?? []);
      refresh();
    },
    (why) => {
      detailFailed = { i, why };
      refresh();
    },
  );
  return null;
}
/** Connection `i`'s fallbacks as found, per change: kept, their pieces drawn at the heights shown. */
function keepDetail(i: number, changes: readonly Alternative[][]): void {
  const c = item(found, i);
  D.details.set(i, {
    changes: transfers(c).map((_, change) => ({
      fallbacks: (changes[change] ?? []).map((a) => ({
        at: item(D.names, a.station),
        connection: a.connection,
        line: a.line,
        pieces: a.pieces.map((p) => addPiece(D, p, metricIndex)),
        arrive: arrive(a.lands, c.arrival, clock),
        missed: a.missed,
      })),
    })),
  });
}
/** The fallbacks asked for last to be drawn (`fill`), and why their search failed, if it did. */
let fillAsked: string | null = null;
let fillFailed: { key: string; why: string } | null = null;
/**
 * The fallbacks of the connections `chains` drawn (show.ts), those not known yet asked of
 * the worker in one go and kept as the selection's are. A failed search is asked again once
 * the connections drawn change.
 */
function fill(chains: readonly number[]): void {
  const missing = chains.filter((i) => !D.details.has(i));
  const key = JSON.stringify([D.limits.restricted, missing]);
  if (missing.length === 0) {
    // Every connection drawn has its fallbacks: none is left out.
    fillFailed = null;
    return;
  }
  if (fillFailed?.key === key || (fillAsked === key && lanes.pending("fill"))) return;
  fillAsked = key;
  fillFailed = null;
  lanes.ask(
    "fill",
    {
      kind: "fallbacks",
      plans: missing.map((i) => item(found, i)),
      restricted: D.limits.restricted,
      minTransfer: D.limits.minTransfer,
    },
    (answer) => {
      if (answer.kind !== "fallbacks") return;
      missing.forEach((i, k) => {
        if (!D.details.has(i)) keepDetail(i, answer.fallbacks[k] ?? []);
      });
      refresh();
    },
    (why) => {
      fillFailed = { key, why };
      refresh();
    },
  );
}

const NS = "http://www.w3.org/2000/svg";
// The page's shell (Shell.svelte): the panel, the divider or sheet, and the
// plot's element, drawn into here; mounted at once, so the plot is there.
const actions: PanelActions = {
  unpick: (id) => {
    const p = picks.find((q) => q.id === id);
    if (p) choose(p);
  },
  preview: (i, trip) => {
    preview = i;
    previewTrip = trip ?? null;
    refresh();
  },
  selectedTrip: (trip) => {
    previewTrip = trip;
    refresh();
  },
  selectedFallback: (at) => {
    previewFallback = at;
    refresh();
  },
  select: (i) => {
    endTap();
    preview = null;
    previewTrip = null;
    linked = null;
    pin(i);
    // Selected again after its fallbacks' search failed: asked again.
    if (detailFailed?.i === i) detailFailed = null;
    refresh();
  },
  back: () => {
    endTap();
    linked = null;
    pin(null);
    refresh();
  },
  restrict,
  reorder: (o) => {
    order = o;
    panel.order = o;
    history.replaceState(history.state, "", withOrder(location.href, o));
    refresh();
  },
  transfer: setTransfer,
};
panel.restricted = D.limits.restricted;
panel.order = order;
panel.transfer = D.limits.minTransfer / 60e3;
mount(Shell, { target: byId("shell", HTMLElement), props: { actions } });
flushSync();
const plotEl = byId("plot", HTMLDivElement);
const tipEl = byId("tip", HTMLDivElement);
// Axis ticks: the legend names the zone. Times in texts carry it themselves ("08:10 CET").
const tickFmt = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  timeZone: D.tz,
});
const timeFmt = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  timeZone: D.tz,
  timeZoneName: "short",
});
// Interaction state. Selection only changes on click; hovering only previews.
let pinned: number | null = null; // selected connection
let picks: Picked[] = []; // clicked lines/stations narrowing the list
let candidates: Candidates | null = null; // the picks and the best connections passing them all
let hoverTarget: Hover | null = null; // line under the mouse
// A row without a name the picks' highlight leaves grey, hovered or tapped:
// its name shows (peekAt), greyed, without tooltip or pick.
let peeked: number | null = null;
// The row whose name a touch tap shows (clicked): its box over the row's
// band at the axis and the name's background take the next tap. Not a mouse's
// hover, also after a tap: any other pointer's move, or the end of what the
// tap shows, clears it.
let tappedRow: number | null = null;
// The mouse is over a station's name or row in the margin: names placed anew
// under it go without a pointerleave.
let onNames = false;
let preview: number | null = null; // connection hovered in the candidate list
let previewTrip: number | null = null; // and the train of it hovered there
let previewFallback: { change: number; k: number } | null = null; // a fallback of the selection hovered in its timeline
/**
 * The connection the link selects (connectionKey), until the list it is in
 * is found (the picks' or the best overall): selected then if listed there,
 * else dropped. Selecting or going back in the panel drops it too.
 */
let linked = selectedIn(location.search);
/**
 * Selects connection `i`, or none: every change of the selection goes
 * through here, and into the link. A train or fallback hovered in the
 * former selection's timeline goes with it; the rows reused for the new
 * one's get no pointerleave.
 */
function pin(i: number | null): void {
  if (i !== pinned) {
    previewTrip = null;
    previewFallback = null;
  }
  pinned = i;
  writeLink();
}
/** The page's link naming the picks, the connection `selected` (connectionKey) and the metric unless the plot's own (the first). */
function linkTo(selected: string | null): string {
  const keys = picks.flatMap((p) => (p.need === null ? [] : [pickKey(p.need, D.names, D.trips)]));
  const metric = metricIndex === 0 ? null : item(D.metrics, metricIndex).id;
  return withView(location.href, keys, selected, metric);
}
/** Puts the picks, the selection (the link's own while its list is searched) and the metric into the link. */
function writeLink(): void {
  const href = linkTo(pinned === null ? linked : connectionKey(item(found, pinned), D.names, D.trips));
  if (href !== location.href) history.replaceState(history.state, "", href);
}
/** The connection of `chains` the link selects, if listed there; the link's selection is settled either way. */
function linkedIn(chains: readonly number[]): number | undefined {
  const key = linked;
  linked = null;
  return key === null ? undefined : chains.find((j) => connectionKey(item(found, j), D.names, D.trips) === key);
}

byId("title", HTMLHeadingElement).textContent = D.title;
byId("subtitle", HTMLParagraphElement).textContent = D.subtitle;
if (D.back) Object.assign(byId("new-search", HTMLAnchorElement), { href: D.back, hidden: false });
Object.assign(legend, { tz: D.tz, about: D.about });
function writeLegend(): void {
  const metric = item(D.metrics, metricIndex);
  Object.assign(legend, { description: metric.description, unit: metric.unit });
}
/** `text` in `t`, cut with "…" to at most `width` pixels; the whole name as its tooltip. */
function fitText(t: SVGTextElement, text: string, width: number): void {
  t.textContent = text;
  const whole = t.getComputedTextLength();
  if (whole <= width) return;
  // Measuring costs a layout: start from the proportional guess, then shorten.
  let keep = Math.max(1, Math.floor((text.length * width) / whole));
  t.textContent = text.slice(0, keep).trimEnd() + "…";
  while (keep > 1 && t.getComputedTextLength() > width) t.textContent = text.slice(0, --keep).trimEnd() + "…";
  el("title", {}, t).textContent = text;
}

function el<K extends keyof SVGElementTagNameMap>(
  name: K,
  attrs: Record<string, string | number>,
  parent?: Element,
): SVGElementTagNameMap[K] {
  const e = document.createElementNS(NS, name);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, String(v));
  if (parent) parent.appendChild(e);
  return e;
}

/** A station's colour: its band's, its leader's, its tick's. By station, not position, so it stays put when zooming. */
const bandColor = (s: number): string => `hsl(${String((s * 47) % 360)}, 60%, 50%)`;

let metricIndex = 0; // the plot's own
let allRows: Row[] = []; // stations with a row at the heights shown, top to bottom
let rows: Row[] = []; // those of what is drawn; of these, `rowStationsShown` get a row
let full: Domain = { t0: Infinity, t1: -Infinity, y0: 0, y1: 0 };
let dom: Domain = { ...full }; // visible part: zoomed and panned
/** The zoom's bounds are fitted to what is drawn once it is built next (`fit`). */
let refit = true;
let model: Model | null = null; // shared stretches of the visible connections
let view: View | null = null; // per-render drawing context
let geom: Geom | null = null; // plot area of the last render
/** How much the plot draws: as the link says, else the best connections with a fallback per change. */
let show = showIn(location.search);

/**
 * The connections the panel shows and the fallbacks drawn of them: the
 * selection and all its fallbacks, else the list (the picks' once found, else
 * the best overall; after a flip of the switch, the other setting's until
 * the new one is found, as drawn; after the time to change trains was set,
 * the list before), each with as many of its changes'
 * fallbacks as the setting draws (show.ts; none while everything is drawn).
 * Null without a list (not found yet, failed, none found): the whole network
 * is drawn then, every station has a row.
 */
function shownConnections(): Connection[] | null {
  const best = listed ?? lists.get(settingsKey(!D.limits.restricted)) ?? before ?? null;
  // No list (its search failed, or it found none), at every setting: as drawsAll.
  const none = listed === null ? listFailed !== null : listed.length === 0;
  if (best === null || none) return null;
  // The picks' list once found; failed or empty, the best, which stays drawn (shownChains).
  const picked = candidates && !candidates.pending && candidates.chains.length > 0 ? candidates.chains : null;
  const chains = pinned !== null ? [pinned] : (picked ?? best);
  const n = drawsAll() ? 0 : (show.fallbacks ?? 0);
  return chains.flatMap((i) => [
    item(found, i),
    ...(D.details.get(i)?.changes.flatMap((ch) => ch.fallbacks.slice(0, i === pinned ? Infinity : n)) ?? []).map(
      (f) => f.connection,
    ),
  ]);
}
/** What `rowStationsShown` depends on, so it is worked out (and the plot drawn anew) only when that changes. */
const rowsShownKey = (): string =>
  JSON.stringify([
    listed,
    pinned,
    pinned !== null && D.details.has(pinned),
    candidates && !candidates.pending ? candidates.chains : null,
    candidates?.failed ?? null,
    picks.map((p) => p.id),
    show.id,
    listFailed,
    shownKey(),
  ]);
/** The key the plot was last drawn for. */
let drawnRows: string | null = null;
let rowsMemo: { key: string; rows: Set<number> | null } | null = null;
/**
 * The stations given a row (labels.ts `rowStations`): origin, destination,
 * the picks' stations, and where the shown connections board, change and
 * alight, with stops between where those lie further apart than a quarter of
 * the fastest listed connection. Null (every station) until a list is found.
 */
function rowStationsShown(): Set<number> | null {
  const key = rowsShownKey();
  if (rowsMemo?.key === key) return rowsMemo.rows;
  const shown = shownConnections();
  // The fastest of the best overall; while only the picks' are found, theirs.
  const fastest = Math.min(...(listed?.map((i) => item(found, i)) ?? shown ?? []).map((c) => c.arrival - c.departure));
  const always = [D.limits.origin, D.limits.destination, ...picks.flatMap((p) => p.pts.flatMap((pt) => pt.slice(2)))];
  rowsMemo = { key, rows: shown && rowStations(shown, always, rowGap(fastest)) };
  return rowsMemo.rows;
}

// Height of station s per the chosen metric, null if it has none.
function heightOf(s: number): number | null {
  return item(D.metrics, metricIndex).heights[s] ?? null;
}
// Heights per the chosen metric, the picks' too; zoom resets to the network's
// extent, fitted to what is drawn once it is built.
function applyMetric(k: number): void {
  metricIndex = k;
  allRows = applyHeights(D, k);
  picks = atHeights(picks, D.pieces, item(D.metrics, k).heights);
  full = extent(D, D.network);
  dom = { ...full };
  refit = true;
  writeLegend();
}
const metricSelect = byId("metric", HTMLSelectElement);
D.metrics.forEach((m, k) => {
  const o = document.createElement("option");
  o.value = String(k);
  o.textContent = m.id;
  o.title = `${m.description} (${m.unit})`;
  metricSelect.appendChild(o);
});
// The link's metric, if the plot has it: the picks it names were made at its heights.
const linkedMetric = D.metrics.findIndex((m) => m.id === metricIn(location.search));
metricSelect.value = String(linkedMetric >= 0 ? linkedMetric : 0);
metricSelect.addEventListener("change", () => {
  applyMetric(+metricSelect.value);
  buildModel();
  // The highlight follows the picks' (buildModel).
  applyPicks();
  // Before the panel is written, whose cards link here.
  writeLink();
  render();
});
applyMetric(+metricSelect.value);
// How much is drawn, picked in the header, kept in the link.
const showSelect = byId("show", HTMLSelectElement);
for (const s of SHOWS) {
  const o = document.createElement("option");
  o.value = s.id;
  o.textContent = s.label;
  showSelect.appendChild(o);
}
showSelect.value = show.id;
showSelect.addEventListener("change", () => {
  show = SHOWS.find((s) => s.id === showSelect.value) ?? show;
  history.replaceState(history.state, "", withShow(location.href, show));
  refit = true;
  refresh();
});

/**
 * The panel's switch: the list, the picks' connections and the selection's
 * fallbacks found again over the same network (which holds the stretches
 * either way), the highlight with them, and the link says so (no new search
 * of the server's: its link ignores the switch).
 */
function restrict(on: boolean): void {
  D.limits = { ...D.limits, restricted: on };
  panel.restricted = on;
  history.replaceState(history.state, "", withRestrictions(location.href, on));
  // The selection's fallbacks are asked again when shown (one hovered goes with them), the drawn ones too.
  D.details.clear();
  previewFallback = null;
  detailAsked = null;
  detailFailed = null;
  lanes.drop("detail");
  fillAsked = null;
  fillFailed = null;
  lanes.drop("fill");
  askList();
  buildModel();
  applyPicks();
  render();
}

// Storage may be refused (private windows, policies): the setting then lasts the visit.
function storedTransfer(): string | null {
  try {
    return localStorage.getItem(TRANSFER_KEY);
  } catch {
    return null;
  }
}

/**
 * The time needed to change trains set in the panel, kept for every plot: the list, the picks'
 * connections and the fallbacks found again with it (each setting's kept), and those found
 * already count their changes' chances, flags and texts from it.
 */
function setTransfer(minutes: number): void {
  const minTransfer = minutes * 60e3;
  if (minTransfer === D.limits.minTransfer) return;
  D.limits = { ...D.limits, minTransfer };
  panel.transfer = minutes;
  try {
    localStorage.setItem(TRANSFER_KEY, String(minutes));
  } catch {
    // Kept for the visit only.
  }
  found.forEach((c, i) => {
    const now = { ...c, odds: connectionOdds(c, minTransfer) };
    found[i] = now;
    const chain = item(D.chains, i);
    chain.header = header(now, minTransfer, clock);
    // The same pieces as drawn when found (chainOf), in order.
    piecesOf(now, D.names, D.trips, minTransfer, clock).forEach((p, k) => {
      Object.assign(item(D.pieces, item(chain.pieces, k)), { info: p.info, warn: p.warn });
    });
  });
  D.details.clear();
  previewFallback = null;
  detailAsked = null;
  detailFailed = null;
  lanes.drop("detail");
  fillAsked = null;
  fillFailed = null;
  lanes.drop("fill");
  before = listed ?? before;
  askList();
  buildModel();
  applyPicks();
  render();
}

/**
 * The connections drawn but at the setting "everything": the best overall, those through the picks, the selection.
 * While the list is searched after a flip of the switch, the other setting's, or after the time to change trains
 * was set, the list before, so the plot doesn't go blank meanwhile.
 */
function shownChains(): number[] {
  const best = listed ?? lists.get(settingsKey(!D.limits.restricted)) ?? before ?? [];
  const chains = new Set([...best, ...(candidates?.chains ?? [])]);
  if (pinned !== null) chains.add(pinned);
  return [...chains];
}
/**
 * Whether the whole network is drawn: at the setting "everything", and while there is no list (its search
 * failed, the worker didn't start, or it found none), so the plot is there to hover and pick, as without the list.
 */
function drawsAll(): boolean {
  return show.fallbacks === null || (listed === null ? listFailed !== null : listed.length === 0);
}
/** What the model is built on: the setting, the connections drawn, the selection, whose fallbacks are known. */
function shownKey(): string {
  if (drawsAll()) return "all";
  const chains = shownChains();
  return JSON.stringify([show.id, chains, pinned, chains.filter((i) => D.details.has(i))]);
}

/**
 * The zoom's bounds (`full`) as what is drawn changes: fitted to it after the
 * setting or the heights changed (`refit`; nothing drawn yet, the network's
 * from applyMetric meanwhile), else widened to it, so connections found
 * later fit and the view stays.
 */
function fit(drawn: Domain): void {
  if (drawn.t0 > drawn.t1) return;
  if (refit) {
    full = drawn;
    dom = { ...full };
    refit = false;
  } else
    full = {
      t0: Math.min(full.t0, drawn.t0),
      t1: Math.max(full.t1, drawn.t1),
      y0: 0,
      y1: Math.max(full.y1, drawn.y1),
    };
}

// The network's smallest units (reach.ts), each drawn once and used as hover
// target; stays are resolved by the time under the mouse. Depends only on
// the heights, not on zoom, and on the connections found so far (those
// through picks too), which the hovered ones count among, and on the switch;
// and, unless the setting draws everything, on what it draws (show.ts): the
// connections drawn, the first fallbacks of their changes (asked of the
// worker if not known), the selection's all. `links`: everything, for the
// link's picks to be found in.
function buildModel(links = false): void {
  // The picks' reach is found anew over this network: a hover's narrowed reach from the last one goes.
  hoverPick = null;
  const n = drawsAll() ? null : show.fallbacks;
  let shown: number[] | null = null;
  if (!links && n !== null) {
    const chains = shownChains();
    shown = piecesShown(
      chains.map((i) => ({
        pieces: item(D.chains, i).pieces,
        changes: D.details.get(i)?.changes ?? [],
        fallbacks: i === pinned ? Infinity : n,
      })),
    );
    // Not for the other setting's list kept meanwhile: its fallbacks would be found for the wrong switch.
    if (n > 0 && listed !== null) fill(chains);
  }
  rows = shown === null ? allRows : rowsShown(allRows, D.pieces, shown);
  const net = network(D.pieces, D.network, D.chains, D.limits.restricted, shown);
  const { stays, walks, touching, chainsAt, reach: closure, moment } = net;
  // Which stations one changes trains at depends on the heights: the picks
  // reach over this network what picking them here does, named as here.
  picks = reachedOver(picks, net);
  const edges = net.rides.map((r): Edge => {
    const [a, b] = r.pts;
    const lines: [string, string] = [
      item(D.trips, r.trip),
      `${timeFmt.format(a[0])} ${item(D.names, a[2])} → ${timeFmt.format(b[0])} ${item(D.names, b[2])}`,
    ];
    return { ...r, info: lines.join(" · "), lines };
  });
  // Hover targets, looked up by index from a single set of event listeners.
  const targets: HitTarget[] = [];
  for (const e of edges) {
    if (e.pts[0][2] === e.pts[1][2]) continue;
    // On this train between two stops: reachable is what could lead onto it,
    // what it leads to, and the connections riding it.
    const [a, b] = e.pts;
    const id = `ride:${String(e.trip)}:${String(a[0])}:${String(b[0])}`;
    const src = onStretch(e);
    let t: Target | null = null;
    targets.push({
      pts: e.pts,
      at: () => {
        t ??= {
          id,
          info: e.info,
          lines: e.lines,
          trip: e.trip,
          chains: [...e.chains],
          pts: e.pts,
          spot: { piece: e.piece, from: a[0], to: b[0] },
          need: { kind: "ride", trip: e.trip, from: a[2], at: a[0], to: b[2], until: b[0] },
          reach: {
            key: id,
            with: e.chains,
            segments: closure(src),
            from: src,
          },
        };
        return t;
      },
    });
  }
  for (const [s, { y, spans }] of stays) {
    let reach: Reach | null = null;
    for (const [from, to] of runsOf(spans))
      targets.push({
        stay: s,
        pts: [
          [from, y, s],
          [to, y, s],
        ],
        at: (time) => {
          const { t, here, pts } = stayAt(spans, from, to, time, y, s);
          const trains = [...new Set(here.flatMap((w) => (w.trip === undefined ? [] : [w.trip])))];
          const waiting = here.some((w) => w.trip === undefined);
          const parts = [waiting ? "waiting" : null, ...trains.map((tr) => `standing: ${item(D.trips, tr)}`)].filter(
            (x): x is string => x !== null,
          );
          // The moment names what is reachable, so the highlight is rebuilt
          // only when it changes. Its source is this time's own: moments alike
          // at these heights can differ at another metric's.
          const key = moment(s, t);
          const src: Source = { at: [[s, t]] };
          const r: Reach = reach?.key === key ? reach : { key, segments: closure(src) };
          reach = r;
          const trip = trains.length === 1 && !waiting ? trains[0] : undefined;
          // A pick of a moment in this run is this run's, whatever run it was picked on: below "everything"
          // the runs are of what is drawn, so they start and end elsewhere at another setting or from the link.
          // Of several, the one nearest the moment hovered (two picked in runs that are one here). Else the run
          // is named by its start and end: a shorter run starting with a longer one picked is another run.
          let picked: Picked | undefined;
          for (const p of picks)
            if (p.need?.kind === "stay" && p.need.station === s && from <= p.need.at && p.need.at <= to)
              if (picked?.need?.kind !== "stay" || Math.abs(p.need.at - t) < Math.abs(picked.need.at - t)) picked = p;
          return {
            id: picked?.id ?? `stay:${String(s)}:${String(from)}-${String(to)}`,
            info: `at ${item(D.names, s)} · ${timeFmt.format(t)} · ${parts.join(" · ")}`,
            ...(trip === undefined ? {} : { trip }),
            chains: chainsAt(s, t),
            reach: { ...r, from: src },
            pts,
            spot: { station: s, t },
            need: { kind: "stay", station: s, at: t },
          };
        },
      });
  }
  for (const [pi, chains] of walks) {
    const p = item(D.pieces, pi);
    const [first, last] = [p.pts[0], p.pts[p.pts.length - 1]];
    // By where and when, not by piece: the drawn connections' own pieces stand for the network's below "everything".
    const t: Target = {
      id: `walk:${p.raw.map(([time, s]) => `${String(s)}@${String(time)}`).join(">")}`,
      info: p.info,
      chains: [...chains],
      pts: p.pts,
      ...(first && last
        ? {
            spot: { piece: pi, from: first[0], to: last[0] },
            need: { kind: "walk", from: first[2], to: last[2], at: first[0] },
          }
        : {}),
    };
    targets.push({ pts: t.pts, at: () => t });
  }
  // A station on the axis: every connection touching it, and what is
  // reachable through it at any time (arriving whenever, leaving whenever).
  const stationTargets = new Map<number, Target>();
  const stationTarget = (s: number): Target =>
    entry(stationTargets, s, () => {
      const chains = touching.get(s) ?? new Set<number>();
      // At the station any time, also on board a train calling there (riding through it).
      const src: Source = { at: [], fwd: [[s, -Infinity]], back: [[s, Infinity]], through: [s] };
      const h = heightOf(s);
      // Only stations with a row have a label to hover.
      if (h === null) throw new Error(`station ${String(s)} has no height`);
      return {
        id: `station:${String(s)}`,
        info: `${item(D.names, s)} · any time`,
        need: { kind: "station", station: s },
        chains: [...chains],
        pts: [
          [full.t0, h, s],
          [full.t1, h, s],
        ],
        reach: {
          key: `station:${String(s)}`,
          with: chains,
          segments: closure(src),
          from: src,
        },
      };
    });
  model = {
    edges,
    waits: net.waits,
    walks: [...walks.keys()],
    targets,
    stationTarget,
    // By the list found on load, not the picks': stable while exploring.
    weights: weigh(
      (listed ?? []).map((i) => item(found, i)),
      [
        ...edges.flatMap((e) => (e.pts[0][2] === e.pts[1][2] ? [] : [[e.pts[0][2], e.pts[1][2]]])),
        ...[...walks.keys()].map((pi) => item(D.pieces, pi).raw.map(([, s]) => s)),
      ],
    ),
    key: links ? null : shownKey(),
    extent: extent(D, shown ?? D.network),
  };
  if (!links) fit(model.extent);
}

/** The time ticks for domain `d`: the coarsest step that still gives about ten labels. */
function drawAxis(axis: SVGGElement, { W, H, m }: Geom, d: Domain): void {
  axis.replaceChildren();
  const x = (t: number): number => m.l + ((t - d.t0) / (d.t1 - d.t0)) * (W - m.l - m.r);
  const step = tickStep(d.t1 - d.t0, W - m.l - m.r);
  for (let t = Math.ceil(d.t0 / step) * step; t <= d.t1; t += step) {
    el("line", { x1: x(t), x2: x(t), y1: m.t, y2: H - m.b }, axis);
    el("text", { x: x(t), y: H - 10, "text-anchor": "middle" }, axis).textContent = tickFmt.format(t);
  }
}

function render(): void {
  const md = model;
  if (!md) return;
  drawnRows = rowsShownKey();
  const shownRows = rowStationsShown();
  const W = plotEl.clientWidth,
    H = plotEl.clientHeight;
  // Station names take up to 40 % of a narrow plot (phones), else 240 px.
  const m = { l: Math.min(240, Math.round(W * 0.4)), r: 16, t: 14, b: 28 };
  // Closed (the panel or its sheet over the whole page): drawn again when
  // opened; what was found meanwhile reaches the panel all the same.
  if (W - m.l - m.r < 1 || H - m.t - m.b < 1) {
    refresh();
    return;
  }
  // The plot's own drawing only, not the legend's line samples.
  plotEl.querySelectorAll(":scope > svg").forEach((s) => {
    s.remove();
  });
  const g: Geom = { W, H, m };
  geom = g;
  // Drawn for the domain now; the highlights drawn later over this drawing too, also while it is moved (follow).
  const drawn = { ...dom };
  const x = (t: number): number => m.l + ((t - drawn.t0) / (drawn.t1 - drawn.t0)) * (W - m.l - m.r);
  const y = (v: number): number => m.t + ((drawn.y1 - v) / (drawn.y1 - drawn.y0 || 1)) * (H - m.t - m.b);
  const svg = el("svg", { width: W, height: H });
  plotEl.insertBefore(svg, tipEl);
  const defs = el("defs", {}, svg);
  const clip = el(
    "rect",
    { x: m.l, y: m.t - 6, width: W - m.l - m.r, height: H - m.b - m.t + 6 },
    el("clipPath", { id: "area" }, defs),
  );
  const rowClip = el(
    "rect",
    { x: m.l, y: m.t - 1, width: W - m.l - m.r, height: H - m.b - m.t + 2 },
    el("clipPath", { id: "rows" }, defs),
  );

  // Rows: the stations of what the panel shows (rowStationsShown), and zoomed in on the heights, others as room
  // allows (labels.ts withRoom), the weightiest first. Stays elsewhere aren't drawn, nor hovered; those at the
  // shown stations are, in view or not: a pan or zoom moves this drawing before it is drawn anew.
  const inView = rows.map((s) => ({ ...s, py: y(s.y) })).filter((s) => s.py >= m.t - 1 && s.py <= H - m.b + 1);
  const zoom = (full.y1 - full.y0) / (drawn.y1 - drawn.y0 || 1);
  const budget = Math.floor((H - m.t - m.b) / rowRoom(zoom)) + 1;
  const roomed =
    shownRows &&
    withRoom(
      inView.map((s) => s.i),
      shownRows,
      budget,
      md.weights,
    );
  const st = inView.filter((s) => roomed?.has(s.i) ?? true);
  const withRows = shownRows && roomed && new Set([...shownRows, ...roomed]);
  // Station bands, alternating hue, so neighbouring stations are told apart.
  const bands = el("g", { "clip-path": "url(#area)" }, svg);
  st.forEach((s, k) => {
    const prev = st[k - 1],
      next = st[k + 1];
    const above = prev ? (prev.py + s.py) / 2 : m.t;
    const below = next ? (s.py + next.py) / 2 : H - m.b;
    el(
      "rect",
      {
        x: m.l,
        y: above,
        width: W - m.l - m.r,
        height: Math.max(0, below - above),
        fill: bandColor(s.i),
        "fill-opacity": 0.05,
      },
      bands,
    );
  });

  // A dashed line per row; the names go over them (placeNames), to the most
  // important stations that fit, placed again as what is looked at changes.
  const rowLines = el("g", { class: "station", "clip-path": "url(#rows)" }, svg);
  for (const s of st) el("line", { x1: m.l, x2: W - m.r, y1: s.py, y2: s.py }, rowLines);
  const nameLayer = el("g", { class: "station names" }, svg);

  const axis = el("g", { class: "axis" }, svg);
  drawAxis(axis, g, drawn);

  const pts = (p: { pts: readonly XY[] }): string =>
    p.pts.map(([t, v]) => `${x(t).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  const base = el("g", { class: "base", "clip-path": "url(#area)" }, svg);
  for (const e of md.edges) el("polyline", { points: pts(e), class: "ride", stroke: trainColor(e.trip) }, base);
  // Stays only where their station has a row: elsewhere they are what the list leaves out.
  for (const pi of md.waits) {
    const p = item(D.pieces, pi);
    if (withRows?.has(p.raw[0]?.[1] ?? -1) ?? true) el("polyline", { points: pts(p), class: "wait" }, base);
  }
  for (const pi of md.walks) el("polyline", { points: pts(item(D.pieces, pi)), class: "walk" }, base);
  const overlay = el("g", { class: "overlay", "clip-path": "url(#area)" }, svg);

  const hits = el("g", { "clip-path": "url(#area)" }, svg);
  md.targets.forEach((t, i) => {
    if (t.stay === undefined || (withRows?.has(t.stay) ?? true))
      el("polyline", { points: pts(t), class: "hit", "data-t": i }, hits);
  });
  const timeAt = (e: MouseEvent): number =>
    dom.t0 + ((e.clientX - svg.getBoundingClientRect().left - m.l) / (W - m.l - m.r)) * (dom.t1 - dom.t0);
  // Hit lines are 9 px wide, so lines of nearby stations (Ludwigshafen Mitte
  // 2 min above Mannheim Hbf) overlap: the line nearest to the mouse wins, not
  // the one drawn last.
  // The hit lines with `key` under the mouse, nearest first. The mouse taken
  // back to where the drawing was drawn, if it has been moved since (follow).
  const byDistance = (e: MouseEvent, key: string): number[] => {
    const r = svg.getBoundingClientRect(),
      a = reframe(drawn, dom, g),
      px = (e.clientX - r.left - a.tx) / a.sx,
      py = (e.clientY - r.top - a.ty) / a.sy;
    const found: [number, number][] = [];
    for (const h of document.elementsFromPoint(e.clientX, e.clientY)) {
      if (!(h instanceof SVGPolylineElement)) continue;
      const i = h.dataset[key];
      if (i !== undefined) found.push([distanceToLine(px, py, [...h.points]), Number(i)]);
    }
    return found.sort((a, b) => a[0] - b[0]).map(([, i]) => i);
  };
  const nearest = (e: MouseEvent, key: string): number | null => byDistance(e, key)[0] ?? null;
  // With picks, what their highlight leaves grey can't be hovered or picked:
  // the nearest line that can be, if any is under the mouse.
  const targetAt = (e: MouseEvent): Target | null => {
    const time = timeAt(e);
    for (const i of byDistance(e, "t")) {
      const t = item(md.targets, i).at(time);
      if (live(t)) return t;
    }
    return null;
  };
  hits.addEventListener("pointermove", (e) => {
    if (drag || moving || e.pointerType === "touch") return;
    hoverTarget = targetAt(e);
    refresh();
    moveTip(e);
  });
  hits.addEventListener("pointerout", (e) => {
    if (moving || e.pointerType === "touch") return;
    hoverTarget = null;
    refresh();
  });
  hits.addEventListener("click", (e) => {
    e.stopPropagation();
    if (dragged) return;
    const t = targetAt(e);
    if (t) clicked(t, e);
  });

  const hoverLayer = el("g", { "clip-path": "url(#area)" }, svg);
  const fbLayer = el("g", { class: "fallback", "clip-path": "url(#area)" }, svg);
  const fbTargetAt = (e: MouseEvent): Hover | null => {
    const i = nearest(e, "f");
    return i === null ? null : (view?.fbTargets[i]?.at(timeAt(e)) ?? null);
  };
  fbLayer.addEventListener("pointermove", (e) => {
    if (drag || moving || e.pointerType === "touch") return;
    hoverTarget = fbTargetAt(e);
    refresh();
    moveTip(e);
  });
  fbLayer.addEventListener("pointerout", (e) => {
    if (moving || e.pointerType === "touch") return;
    hoverTarget = null;
    refresh();
  });
  // Clicking a fallback keeps the selection it belongs to; a tap names it, as hovering does.
  fbLayer.addEventListener("click", (e) => {
    e.stopPropagation();
    if (dragged || pressedBy !== "touch") return;
    hoverTarget = fbTargetAt(e);
    refresh();
    moveTip(e);
  });
  const labels = el("g", { class: "change-labels", "clip-path": "url(#area)" }, svg);
  // A hovered or tapped station without a name shows it here, over everything.
  const peek = el("g", { class: "peek" }, svg);
  svg.addEventListener("click", () => {
    if (dragged) return;
    // A tap beside what a tap shows (a highlight and tooltip, a grey row's
    // name) ends only that (a mouse's hover has ended by then); beside
    // nothing, the picks go.
    if (hoverTarget || peeked !== null) {
      hoverTarget = null;
      peeked = null;
      tappedRow = null;
    } else clearPicks();
    refresh();
  });

  view = {
    svg,
    dom: drawn,
    x,
    y,
    pts,
    area: [bands, base, overlay, hits, hoverLayer, fbLayer],
    clip,
    rowLines,
    rowClip,
    axis,
    overlay,
    hoverLayer,
    fbLayer,
    labels,
    rows: st,
    withRows,
    geom: g,
    nameLayer,
    names: [],
    named: new Set(),
    lookKey: null,
    peek,
    overlayKey: null,
    fbKey: undefined,
    fbTargets: [],
  };
  refresh();
}

/** How wide the band at the axis is where the leaders and ticks are: the names end left of it. */
const ROW_BAND = 26;

/**
 * The station names over the rows in view (labels.ts): origin and
 * destination, the stations of what is looked at (the selected and
 * previewed connections, the picks), then the most important that fit, each
 * joined to its row by a leader in its band's colour. The other rows get a
 * tick. Every row, named or not, has its share of the band at the axis
 * (`ROW_BAND`), which hovers and taps like a name (peekAt shows an unnamed
 * row's). Placed again only when what is looked at changes; whether they were.
 */
function placeNames(view: View): boolean {
  const md = model;
  const lookKey = JSON.stringify([pinned, preview, picks.map((p) => p.id)]);
  if (!md || lookKey === view.lookKey) return false;
  view.lookKey = lookKey;
  // The names under the mouse go now, without their pointerleave, the only
  // thing that ends their hover: it goes with them, else its tooltip and
  // highlight stayed wherever the mouse went (a click on a name re-places them).
  if (onNames) {
    onNames = false;
    hoverTarget = null;
    peeked = null;
  }
  const { rows: st, nameLayer } = view;
  const { H, m } = view.geom;
  // Where the selected and previewed connections board, change and alight,
  // and the picks: always named; their other calls as far as they fit.
  const always = new Set<number>(),
    passed = new Set<number>();
  for (const i of [pinned, preview])
    if (i !== null)
      for (const pi of item(D.chains, i).pieces) {
        const { raw } = item(D.pieces, pi);
        for (const end of [raw[0], raw[raw.length - 1]]) if (end) always.add(end[1]);
        for (const [, s] of raw) passed.add(s);
      }
  for (const p of picks) for (const [, s] of p.raw) always.add(s);
  const height = H - m.t - m.b;
  const named = chooseLabels(
    st.map((s) => s.i),
    height,
    { ends: [D.limits.origin, D.limits.destination], always, passed, weights: md.weights },
  );
  view.named = named;
  nameLayer.replaceChildren();
  const names: [number, SVGElement[]][] = [];
  // Each row's share of the band at the axis, where the leaders and ticks are (never under the names), named or
  // not: a row picked there is named and still there for the next click. Rows at one height are one place on the
  // axis (whole minutes often share one): the gap to the next height is split in proportion to the rows on either
  // side, so each row gets as much of it as its neighbours, at most half a name's gap per row on each side; the
  // first and last heights in view reach at most the svg's edge, the pointer gets no further. The rows at one
  // height split their span in order. None is 0 px tall, none lies over another, the pointer on a tick hovers its
  // row (one of those at its height).
  const heights: { py: number; rows: typeof st }[] = [];
  for (const s of st) {
    const h = heights.at(-1);
    if (h?.py === s.py) h.rows.push(s);
    else heights.push({ py: s.py, rows: [s] });
  }
  const toward = (h: (typeof heights)[number], o: (typeof heights)[number] | undefined, edge: number): number => {
    const n = h.rows.length;
    return Math.min((LABEL_GAP / 2) * n, o ? (Math.abs(o.py - h.py) * n) / (n + o.rows.length) : edge);
  };
  // The named rows' areas, for their names' entries below.
  const namedAreas = new Map<number, SVGElement>();
  heights.forEach((h, k) => {
    const up = toward(h, heights[k - 1], h.py);
    const each = (up + toward(h, heights[k + 1], H - h.py)) / h.rows.length;
    h.rows.forEach((s, j) => {
      const area = el(
        "rect",
        {
          x: m.l - ROW_BAND,
          y: h.py - up + j * each,
          width: ROW_BAND,
          height: each,
          class: named.has(s.i) ? "station-hit named" : "station-hit",
        },
        nameLayer,
      );
      hoverable(area, s.i, md);
      if (named.has(s.i)) {
        namedAreas.set(s.i, area);
        return;
      }
      const tick = el(
        "polyline",
        {
          points: `${String(m.l - 6)},${String(s.py)} ${String(m.l)},${String(s.py)}`,
          class: "tick",
          stroke: bandColor(s.i),
        },
        nameLayer,
      );
      names.push([s.i, [area, tick]]);
    });
  });
  // The names pushed apart where rows are close, joined to their row by a leader.
  const shown = st.filter((s) => named.has(s.i));
  const gap = labelGap(shown.length, height);
  const at = spreadLabels(
    shown.map((s) => s.py),
    gap,
    H - m.b,
  );
  shown.forEach((s, k) => {
    const ak = item(at, k);
    const leader = el(
      "polyline",
      {
        points: `${String(m.l - 26)},${String(ak)} ${String(m.l - 8)},${String(s.py)} ${String(m.l)},${String(s.py)}`,
        class: "leader",
        stroke: bandColor(s.i),
      },
      nameLayer,
    );
    const t = el(
      "text",
      { x: m.l - 30, y: ak + gap / 3, "text-anchor": "end", "font-size": Math.min(11, gap), class: "station-name" },
      nameLayer,
    );
    fitText(t, s.name, m.l - 34);
    hoverable(t, s.i, md);
    const area = namedAreas.get(s.i);
    names.push([s.i, area ? [t, leader, area] : [t, leader]]);
  });
  view.names = names;
  return true;
}

/**
 * Like a line in the plot: hovering a station's name (or its row's share of
 * the band at the axis) previews what passes through the station at any
 * time, clicking lists the connections touching it.
 */
function hoverable(e: SVGElement, s: number, md: Model): void {
  e.addEventListener("pointermove", (ev) => {
    if (drag || moving || ev.pointerType === "touch") return;
    onNames = true;
    // Outside the picks' highlight a station is as dead as a grey line; a
    // row without a name still shows it, greyed.
    if (!liveStation(s)) {
      if (hoverTarget !== null || peeked !== s) {
        hoverTarget = null;
        peeked = s;
        refresh();
      }
      return;
    }
    hoverTarget = md.stationTarget(s);
    refresh();
    moveTip(ev);
  });
  e.addEventListener("pointerleave", (ev) => {
    if (ev.pointerType === "touch") return;
    onNames = false;
    // Its hover ended with the move (startMove).
    if (moving) return;
    hoverTarget = null;
    peeked = null;
    refresh();
  });
  e.addEventListener("click", (ev) => {
    // Not through to the plot either: that would clear the picks.
    ev.stopPropagation();
    if (dragged) return;
    if (liveStation(s)) clicked(md.stationTarget(s), ev);
    else if (!view?.named.has(s)) {
      // A tap shows a grey row's name as hovering does; a grey name shown already, nothing (else the next tap on the
      // background only ended that, keeping the picks).
      hoverTarget = null;
      peeked = s;
      refresh();
    }
  });
}

/**
 * The hovered (or tapped) station's name if its row has none: at its row,
 * over its neighbours; greyed for a station the picks' highlight leaves grey
 * (`peeked`), as its name would be. Shown by a tap (`tappedRow`), a box over
 * the row's band at the axis at the name's height (`.band`) and the name's
 * background take the next tap as its row's (`.tap`), the tick included: on
 * a crowded plot the row's own share of the band is a pixel or two, under the
 * finger a neighbour's. Not the rest of the margin: the neighbours' names
 * there take their own taps. Shown by the mouse nothing takes the pointer: it
 * would end the row's hover.
 */
function peekAt(view: View): void {
  const { peek, rows: st, named } = view;
  const { m } = view.geom;
  peek.replaceChildren();
  const need = hoverTarget && isTarget(hoverTarget) ? hoverTarget.need : undefined;
  const s = need?.kind === "station" ? need.station : peeked;
  if (s === null || named.has(s)) return;
  const row = st.find((r) => r.i === s);
  if (!row) return;
  peek.classList.toggle("blocked", s === peeked);
  const back = el("rect", { y: row.py - 8, height: 16, rx: 3, class: "back" }, peek);
  const t = el("text", { x: m.l - 10, y: row.py + 4, "text-anchor": "end", class: "name" }, peek);
  fitText(t, row.name, m.l - 14);
  const w = t.getComputedTextLength();
  back.setAttribute("x", String(m.l - 13 - w));
  back.setAttribute("width", String(w + 6));
  if (s === tappedRow && s !== peeked && model) {
    back.classList.add("tap");
    hoverable(back, s, model);
    const band = el("rect", { x: m.l - ROW_BAND, y: row.py - 8, width: ROW_BAND, height: 16, class: "band tap" }, peek);
    hoverable(band, s, model);
  }
}

// Zoom and pan: wheel zooms around the mouse (Shift: time only, Alt: height
// only), dragging pans, two fingers pinch (sideways: time, up and down:
// height), double-click or the button resets.
//
// Drawing the plot anew takes ~100 ms on a long trip (451 rides on Göteborg →
// Bad Dürkheim, ~12 300 SVG elements), too slow for every wheel step. While the
// wheel turns, a drag pans or fingers pinch (`moving`), the drawing is moved
// instead (follow): what was drawn for `view.dom` scaled and shifted to `dom`,
// the axis's times written anew. It is drawn anew once the wheel has been still
// for `SETTLE_MS`, the drag or pinch ends, or everything is shown again.
let frame: number | null = null;
function scheduleRender(): void {
  frame ??= requestAnimationFrame(() => {
    frame = null;
    render();
  });
}
const SETTLE_MS = 150;
let moving = false;
let settle: number | undefined;
let following: number | null = null;
/**
 * A zoom or pan begins: no hover until it ends. A mouse's hover ends (the
 * line under it won't be after the move; it hovers again when it moves); a
 * tap's stays, moved with the plot, its tooltip hidden as the fingers move.
 */
function startMove(byMouse: boolean): void {
  tip.shown = false;
  if (moving) return;
  moving = true;
  if (byMouse && (hoverTarget !== null || peeked !== null)) {
    hoverTarget = null;
    peeked = null;
    refresh();
  }
}
/** The drawing moved to `dom` in the next frame. */
function scheduleFollow(): void {
  following ??= requestAnimationFrame(() => {
    following = null;
    if (moving && view) follow(view);
  });
}
/** The zoom or pan ends: drawn anew for where it ended, the names placed again. */
function endMove(): void {
  clearTimeout(settle);
  if (!moving) return;
  moving = false;
  render();
}
/**
 * What was drawn for `v.dom`, moved to `dom` without drawing it anew: the
 * plot area's layers scaled and shifted (their lines keep their widths:
 * `vector-effect` in plot.html), their clip moved back to stay in place; the
 * rows' lines with the heights only. Text isn't scaled: the change labels
 * and station names follow a pan (the names only of the heights) and are
 * hidden while scaled, until drawn anew; the axis's times are written anew.
 */
function follow(v: View): void {
  const { sx, sy, tx, ty } = reframe(v.dom, dom, v.geom);
  const moved = `matrix(${String(sx)} 0 0 ${String(sy)} ${String(tx)} ${String(ty)})`;
  for (const g of v.area) g.setAttribute("transform", moved);
  v.clip.setAttribute(
    "transform",
    `matrix(${String(1 / sx)} 0 0 ${String(1 / sy)} ${String(-tx / sx)} ${String(-ty / sy)})`,
  );
  v.rowLines.setAttribute("transform", `matrix(1 0 0 ${String(sy)} 0 ${String(ty)})`);
  v.rowClip.setAttribute("transform", `matrix(1 0 0 ${String(1 / sy)} 0 ${String(-ty / sy)})`);
  // A pan's spans differ from the drawn ones in the last digits only.
  const scaled = (k: number): boolean => Math.abs(k - 1) > 1e-6;
  const show = (g: SVGGElement, shown: boolean, transform: string): void => {
    g.setAttribute("transform", transform);
    g.style.visibility = shown ? "" : "hidden";
  };
  show(v.labels, !scaled(sx) && !scaled(sy), moved);
  for (const g of [v.nameLayer, v.peek]) show(g, !scaled(sy), `translate(0 ${String(ty)})`);
  drawAxis(v.axis, v.geom, dom);
}
function mouseInPlot(e: MouseEvent, { W, H, m }: Geom): { px: number; py: number; fx: number; fy: number } {
  const r = plotEl.getBoundingClientRect();
  const px = e.clientX - r.left,
    py = e.clientY - r.top;
  return { px, py, fx: (px - m.l) / (W - m.l - m.r), fy: (py - m.t) / (H - m.t - m.b) };
}
plotEl.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    if (!geom) return;
    startMove(true);
    const { fx, fy } = mouseInPlot(e, geom);
    dom = zoom(dom, full, { fx, fy }, Math.exp(e.deltaY * 0.0015), { time: !e.altKey, height: !e.shiftKey });
    scheduleFollow();
    clearTimeout(settle);
    settle = window.setTimeout(endMove, SETTLE_MS);
  },
  { passive: false },
);
let drag: { x: number; y: number; dom: Domain } | null = null,
  dragged = false;
/** Pointers down on the plot (mouse, pen or fingers), where they are now. */
const fingers = new Map<number, Finger>();
let pinching: { from: [Finger, Finger]; dom: Domain } | null = null;
const inPlot = (e: PointerEvent): Finger => {
  const r = plotEl.getBoundingClientRect();
  return { x: e.clientX - r.left, y: e.clientY - r.top };
};
const two = (): [Finger, Finger] | null => {
  const [a, b] = fingers.values();
  return a !== undefined && b !== undefined ? [a, b] : null;
};
plotEl.addEventListener("pointerdown", (e) => {
  pressedBy = e.pointerType;
  if (e.pointerType === "mouse" && e.button !== 0) return;
  fingers.set(e.pointerId, inPlot(e));
  const pair = two();
  if (pair) {
    // A second finger: pinch from here; nothing gets picked when they lift.
    pinching = { from: pair, dom: { ...dom } };
    drag = null;
    dragged = true;
    tip.shown = false;
  } else {
    drag = { x: e.clientX, y: e.clientY, dom: { ...dom } };
    dragged = false;
  }
});
// A mouse, pen or trackpad moving: what it hovers is no tap's, so no box takes the pointer for one.
window.addEventListener(
  "pointermove",
  (e) => {
    if (e.pointerType === "touch" || tappedRow === null) return;
    tappedRow = null;
    refresh();
  },
  { capture: true },
);
window.addEventListener("pointermove", (e) => {
  if (!fingers.has(e.pointerId) || !geom) return;
  fingers.set(e.pointerId, inPlot(e));
  const pair = two();
  if (pinching && pair) {
    startMove(false);
    dom = pinch(pinching.dom, full, pinching.from, pair, geom);
    scheduleFollow();
    return;
  }
  if (!drag) return;
  const dx = e.clientX - drag.x,
    dy = e.clientY - drag.y;
  if (!dragged && Math.hypot(dx, dy) < 4) return;
  dragged = true;
  startMove(e.pointerType !== "touch");
  dom = pan(drag.dom, full, dx, dy, geom);
  scheduleFollow();
});
const lift = (e: PointerEvent): void => {
  if (!fingers.delete(e.pointerId)) return;
  const moved = pinching !== null || (drag !== null && dragged);
  pinching = null;
  drag = null;
  if (moved) endMove();
  // The click that ends a drag must not select or clear; let it pass first.
  if (fingers.size === 0 && dragged)
    setTimeout(() => {
      dragged = false;
    }, 0);
};
window.addEventListener("pointerup", lift);
window.addEventListener("pointercancel", lift);
/** Everything drawn shown, drawn at once: the zoom's bounds fitted to it again. */
function showAll(): void {
  refit = true;
  if (model) fit(model.extent);
  dom = { ...full };
  clearTimeout(settle);
  moving = false;
  render();
}
plotEl.addEventListener("dblclick", showAll);
byId("reset", HTMLButtonElement).addEventListener("click", showAll);

// Clicking a line or station picks it; clicking it again unpicks it. Several
// picks narrow down: the listed connections pass all of them, the highlight is
// what is reachable through each. One connection left is selected directly.
function choose(target: Target | Picked): void {
  endTap();
  picks = toggle(picks, asPick(target));
  applyPicks();
  writeLink();
  peeked = null;
  refresh();
}
/** What last pressed on the plot: "mouse", "pen" or "touch". */
let pressedBy = "mouse";
/**
 * A click on a line or station name picks it. A finger hovers nowhere, so
 * there a first tap shows what hovering shows (the highlight, the tooltip),
 * and a tap on the same line again picks it.
 */
function clicked(target: Target, e: MouseEvent): void {
  if (pressedBy === "touch" && !(hoverTarget && isTarget(hoverTarget) && hoverTarget.id === target.id)) {
    hoverTarget = target;
    tappedRow = target.need?.kind === "station" ? target.need.station : null;
    refresh();
    moveTip(e);
  } else choose(target);
}
/**
 * What a tap shows ends with what it leads to: a pick, a selection or back in
 * the panel. A mouse's hover follows the mouse instead.
 */
function endTap(): void {
  tappedRow = null;
  if (pressedBy !== "touch") return;
  hoverTarget = null;
  peeked = null;
}
/**
 * Connections just found (the list's or the picks' search), or what is drawn
 * changed: the model is rebuilt and drawn, as the hover handlers use the
 * drawn one, and so does the hover, and the picks' highlight (their reach
 * found anew over it).
 */
function foundMore(): void {
  buildModel();
  const narrowed = narrow(picks);
  if (candidates && narrowed) candidates = { ...candidates, reach: narrowed.reach };
  if (model && hoverTarget && isTarget(hoverTarget))
    hoverTarget = againIn(hoverTarget, model.targets, model.stationTarget);
  render();
}
/** What is drawn changed (the setting, the connections found, the selection, fallbacks found): built and drawn anew (foundMore, which refreshes). */
function reshown(): boolean {
  if (model === null || model.key === shownKey()) return false;
  foundMore();
  return true;
}
/** A line's or station's hover, not a fallback's: the model has it. */
const isTarget = (h: Hover): h is Target => "id" in h;
const asPick = (t: Target | Picked): Picked => ({
  id: t.id,
  info: t.info,
  pts: t.pts,
  raw: "raw" in t ? t.raw : t.pts.flatMap(([time, , s]) => (s === undefined ? [] : [[time, s] as const])),
  need: t.need ?? null,
  reach: t.reach ?? null,
  ...(t.spot === undefined ? {} : { spot: t.spot }),
});
/** The picks' list, or its search; a selection follows once it is found. */
function applyPicks(): void {
  // A change of picks asks anew, also for fallbacks whose search failed: the
  // connection it leaves may be selected without the panel's select (pinAfter).
  detailFailed = null;
  candidates = withBest(narrow(picks));
  // Without picks the list is the best overall: a selection from it stays while listed.
  if (candidates) {
    if (!candidates.pending) pin(linkedIn(candidates.chains) ?? pinAfter(candidates.chains, pinned));
  } else if (listed !== null) pinListed(listed);
}
/** Without picks, the selection once the list is known: the link's if listed, else the one selected while it is listed. */
function pinListed(list: readonly number[]): void {
  pin(linkedIn(list) ?? (pinned !== null && list.includes(pinned) ? pinned : null));
}

/**
 * The picks together with the best connections passing all of them, found
 * in the page over the drawn network (raptor.ts, in the worker): the
 * server's listed ones, and others beaten overall but best through the
 * picks. Searches are kept.
 */
interface Candidates extends Narrowed {
  chains: number[];
  /** Being searched: `chains` is empty until found. */
  pending: boolean;
  /** Why the search failed, if it did: `chains` is empty; picking again asks again. */
  failed: string | null;
}
const searched = new Map<string, number[]>();
/** The needs whose search was asked for last. */
let picksAsked: string | null = null;
function withBest(n: Narrowed | null): Candidates | null {
  // A search still running for other picks is of no use any more.
  if (n === null) {
    lanes.drop("picks");
    return null;
  }
  // Found per setting of the panel's: the same picks list otherwise with the switch off.
  const key = JSON.stringify([D.limits.restricted, D.limits.minTransfer, n.needs]);
  const chains = searched.get(key);
  if (chains !== undefined) {
    lanes.drop("picks");
    return { ...n, chains, pending: false, failed: null };
  }
  if (picksAsked !== key || !lanes.pending("picks")) {
    picksAsked = key;
    lanes.ask(
      "picks",
      { kind: "best", needs: n.needs, restricted: D.limits.restricted, minTransfer: D.limits.minTransfer },
      (answer) => {
        if (answer.kind !== "best") return;
        const known = D.chains.length;
        searched.set(key, answer.found.map(chainOf));
        applyPicks();
        if (D.chains.length > known) foundMore();
        else refresh();
      },
      (why) => {
        // The lane hands on only the latest search, which is for the picks
        // waiting for it (other picks drop or replace it). Not kept: the
        // next change of the picks asks again. Their list empty, the
        // selection kept while searching goes (pinAfter), so the panel
        // says why there is none.
        if (candidates?.pending) {
          candidates = { ...candidates, pending: false, failed: why };
          pin(linkedIn(candidates.chains) ?? pinAfter(candidates.chains, pinned));
        }
        refresh();
      },
    );
  }
  return { ...n, chains: [], pending: true, failed: null };
}

/** The connection's index in `D.chains`: a known one's, else a new one, drawn and described here. */
function chainOf(c: Connection): number {
  const known = bySignature.get(signature(c.steps));
  if (known !== undefined) return known;
  const pieces = piecesOf(c, D.names, D.trips, D.limits.minTransfer, clock).map((p) => {
    addPiece(D, p, metricIndex);
    return D.pieces.length - 1;
  });
  const missed = c.slack !== null && c.slack < 0;
  D.chains.push({ header: header(c, D.limits.minTransfer, clock), missed, pieces });
  found.push(c);
  const i = D.chains.length - 1;
  bySignature.set(signature(c.steps), i);
  return i;
}
function clearPicks(): void {
  picks = [];
  candidates = null;
  linked = null;
  pin(null);
  preview = null;
  // A grey row's peek: the picks that left it grey are gone.
  peeked = null;
  lanes.drop("picks");
}

/** Whether `t` can be hovered and picked: with picks, only inside their highlight (or picked itself). */
function live(t: Target): boolean {
  const segments = candidates?.reach?.segments;
  if (segments === undefined || t.spot === undefined || picks.some((p) => p.id === t.id)) return true;
  return covers(segments, D.pieces, t.spot);
}

/** Whether station `s`'s name can be hovered and picked: with picks, only if their highlight touches it (or it is picked). */
function liveStation(s: number): boolean {
  const segments = candidates?.reach?.segments;
  if (segments === undefined || picks.some((p) => p.id === `station:${String(s)}`)) return true;
  return touchedBy(segments).has(s);
}

// The stations a highlight touches, once per highlight.
const touchedCache = new WeakMap<readonly Segment[], Set<number>>();
function touchedBy(segments: readonly Segment[]): Set<number> {
  let found = touchedCache.get(segments);
  if (found === undefined) {
    found = stationsOf(segments, D.pieces);
    touchedCache.set(segments, found);
  }
  return found;
}

/**
 * With picks, the highlight a click on the hovered line or station would
 * leave: reachable through all picks and it (without it, if it is picked).
 * No search: which connections a click would list is found on the click.
 * Cached while the target and its highlight stay.
 */
let hoverPick: { key: string; result: Narrowed | null } | null = null;
function narrowedOf(h: Hover | null): Narrowed | null {
  if (h === null || !("id" in h) || typeof h.id !== "string" || picks.length === 0) return null;
  const target = asPick({ ...h, id: h.id });
  const key = JSON.stringify([target.id, target.reach?.key, picks.map((p) => p.id), metricIndex, D.limits.restricted]);
  if (hoverPick?.key !== key) hoverPick = { key, result: narrow(toggle(picks, target)) };
  return hoverPick.result;
}

/** Of `chains`, those in the list shown: the best through the picks, or without picks the best overall. */
function shownOf(chains: Iterable<number>): number[] {
  const list = new Set(candidates?.chains ?? listed ?? []);
  return [...chains].filter((i) => list.has(i));
}
/** The listed connections passing the hovered line or station. */
const ridingOf = (h: Hover): number[] => shownOf(h.chains);

/**
 * What follows a change of hover, picks, selection or search: the plot's
 * highlights where it is drawn, the tooltip, the panel. The panel never
 * waits for the plot: closed (the panel or its sheet over all of it, as the
 * split may be stored) the plot has no drawing, and the panel still lists,
 * selects and asks for fallbacks; the plot draws all of it once opened.
 */
function refresh(): void {
  if (reshown()) return;
  // What the panel shows gives other stations rows: drawn anew (render ends here again).
  if (model && rowsShownKey() !== drawnRows) {
    render();
    return;
  }
  // A hover or tap elsewhere ends a grey row's peek.
  if (hoverTarget !== null) peeked = null;
  if (view) highlight(view);
  if (hoverTarget) {
    const { info, lines, trip } = hoverTarget;
    // A ride: the train and where it goes, then the stretch on its own line.
    Object.assign(tip, {
      shown: true,
      swatch: trip === undefined ? null : trainColor(trip),
      name: lines ? lines[0] : info,
      sub: lines ? lines[1] : null,
      notes: whoAt(hoverTarget),
    });
  } else {
    tip.shown = false;
  }
  renderPanel();
  // The tooltip and panel as written, so the tooltip is placed by its new size.
  flushSync();
}

/** The highlights over the drawn plot: the hovered, picked, previewed and selected connections, the selection's fallbacks. */
function highlight(view: View): void {
  const { svg, x, y, pts, overlay, hoverLayer, fbLayer, labels } = view;
  // First: names placed anew may end the hover (placeNames).
  const renamed = placeNames(view);
  const strong = [pinned, preview].filter((i): i is number => i !== null);
  // Hovered stretch shows at full strength; the rest of a clicked list
  // recedes once one of its connections is selected or previewed.
  const soft = new Set<number>(),
    faded = new Set<number>();
  // Hovering shows what is reachable through the point; a clicked point keeps
  // showing it, receding once one of its connections is selected or previewed.
  // With picks, hovering shows what reaching through the hovered line or
  // station too would leave, the listed connections not passing it faded.
  const nr = narrowedOf(hoverTarget);
  const reach = nr ? nr.reach : (hoverTarget?.reach ?? candidates?.reach ?? null);
  const reachFaded = !hoverTarget?.reach && strong.length > 0;
  if (hoverTarget && (nr || !hoverTarget.reach)) ridingOf(hoverTarget).forEach((i) => soft.add(i));
  else if (hoverTarget?.reach?.with) shownOf(hoverTarget.reach.with).forEach((i) => soft.add(i));
  if (candidates)
    candidates.chains.forEach((i) => {
      if (!soft.has(i)) (strong.length || nr ? faded : soft).add(i);
    });
  svg.classList.toggle("focus", strong.length > 0 || soft.size > 0 || faded.size > 0 || reach !== null);

  // Overlay: previewed connections in train colours, the selection thick on top.
  // Redrawn only when the set changes, not on every mouse move.
  const key = JSON.stringify([
    strong,
    [...soft].sort((a, b) => a - b),
    [...faded].sort((a, b) => a - b),
    reach?.key,
    reachFaded,
  ]);
  const recoloured = key !== view.overlayKey;
  if (recoloured) {
    view.overlayKey = key;
    overlay.replaceChildren();
    // A piece, or its stretch between two times (reach highlights).
    const draw = (pi: number, cls: string, from = -Infinity, to = Infinity): void => {
      const p = item(D.pieces, pi);
      // Stays only where their station has a row, as in the drawing under it.
      if (p.kind === "wait" && view.withRows && !view.withRows.has(p.raw[0]?.[1] ?? -1)) return;
      const s = clipLine(p.pts, from, to);
      if (s.length < 2 && p.pts.length >= 2) return;
      const line = el(
        "polyline",
        { points: pts({ pts: s }), class: `${p.kind}${p.warn ? " warn" : ""} ${cls}` },
        overlay,
      );
      if (p.kind === "ride" && p.trip !== null) line.setAttribute("stroke", trainColor(p.trip));
    };
    const mine = new Set(strong.flatMap((i) => item(D.chains, i).pieces));
    const shown = new Set(mine);
    const pieces = (chains: Iterable<number>): Set<number> =>
      new Set([...chains].flatMap((i) => item(D.chains, i).pieces).filter((pi) => !shown.has(pi)));
    const bright = pieces(soft);
    bright.forEach((pi) => shown.add(pi));
    if (reach && reachFaded)
      for (const [pi, ...cut] of reach.segments) if (!shown.has(pi)) draw(pi, "soft faded", ...cut);
    for (const pi of pieces(faded)) draw(pi, "soft faded");
    for (const pi of bright) draw(pi, "soft");
    if (reach && !reachFaded) for (const [pi, ...cut] of reach.segments) if (!shown.has(pi)) draw(pi, "soft", ...cut);
    for (const pi of mine) draw(pi, "strong");
  }
  if (recoloured || renamed) {
    // Stations the highlight doesn't touch recede with its grey parts.
    const touched = reach ? touchedBy(reach.segments) : null;
    for (const [s, els] of view.names) for (const e of els) e.classList.toggle("out", touched?.has(s) === false);
  }
  for (const [s, els] of view.names) for (const e of els) e.classList.toggle("blocked", !liveStation(s));
  peekAt(view);

  hoverLayer.replaceChildren();
  // The picks stay marked, under what is hovered.
  for (const p of picks) el("polyline", { points: pts(p), class: "picked-piece" }, hoverLayer);
  if (hoverTarget) el("polyline", { points: pts(hoverTarget), class: "hover-piece" }, hoverLayer);
  // A train hovered on a card: its rides in the previewed connection, or in the selection.
  const shown = preview ?? pinned;
  if (shown !== null && previewTrip !== null)
    for (const pi of item(D.chains, shown).pieces) {
      const p = item(D.pieces, pi);
      if (p.kind === "ride" && p.trip === previewTrip)
        el("polyline", { points: pts(p), class: "hover-piece" }, hoverLayer);
    }
  // A fallback hovered in the selection's timeline: its pieces.
  const fallback =
    pinned === null || previewFallback === null
      ? undefined
      : D.details.get(pinned)?.changes[previewFallback.change]?.fallbacks[previewFallback.k];
  for (const pi of fallback?.pieces ?? [])
    el("polyline", { points: pts(item(D.pieces, pi)), class: "hover-piece" }, hoverLayer);

  // Fallbacks of the selection, dashed in train colours, hoverable. Redrawn
  // only when the selection changes, so hovering them doesn't replace them.
  const fbKey = (focus: number | null): number | null => (focus === pinned ? focus : null);
  const focus = preview ?? pinned;
  // Drawn once the selection's details are known (the worker finds its fallbacks).
  const fk = fbKey(focus);
  const fbDetail = fk === null ? null : detailOf(fk);
  const drawn = fbDetail === null ? null : fk;
  if (drawn !== view.fbKey) {
    view.fbKey = drawn;
    fbLayer.replaceChildren();
    const fbTargets: FbTarget[] = [];
    view.fbTargets = fbTargets;
    if (fbDetail !== null) {
      // Fallbacks share stretches (the same S1, the wait after the missed
      // train): one target per stretch and per continuous stay, naming all.
      const byPiece = new Map<Piece, Set<Fallback>>(),
        waits = new Map<number, { y: number; spans: { from: number; to: number; f: Fallback }[] }>();
      for (const f of fbDetail.changes.flatMap((ch) => ch.fallbacks)) {
        const g = el("g", {}, fbLayer);
        for (const p of f.pieces.map((pi) => item(D.pieces, pi))) {
          const line = el("polyline", { points: pts(p), class: `${p.kind}${p.warn ? " warn" : ""}` }, g);
          if (p.kind === "ride" && p.trip !== null) line.setAttribute("stroke", trainColor(p.trip));
          const first = p.pts[0],
            last = p.pts[p.pts.length - 1];
          if (!first || !last) continue;
          if (p.kind === "wait") {
            const [from, wy, s] = first,
              [to] = last;
            entry(waits, s, () => ({ y: wy, spans: [] })).spans.push({ from, to, f });
          } else {
            entry(byPiece, p, () => new Set()).add(f);
          }
        }
      }
      const hit = (points: Pt[], at: (time: number) => Hover): void => {
        fbTargets.push({ at });
        el("polyline", { points: pts({ pts: points }), class: "hit", "data-f": fbTargets.length - 1 }, fbLayer);
      };
      for (const [p, fs] of byPiece) {
        // A ride's info is "train · stretch" (`piecesOf`).
        const cut = p.kind === "ride" ? p.info.indexOf(" · ") : -1;
        const t: Hover = {
          info: p.info,
          ...(cut < 0 ? {} : { lines: [p.info.slice(0, cut), p.info.slice(cut + 3)] }),
          ...(p.trip === null ? {} : { trip: p.trip }),
          chains: [],
          fallbacks: [...fs],
          pts: p.pts,
        };
        hit(p.pts, () => t);
      }
      for (const [s, { y: wy, spans }] of waits) {
        for (const [from, to] of runsOf(spans))
          hit(
            [
              [from, wy, s],
              [to, wy, s],
            ],
            (time) => {
              const { t, here, pts: stayPts } = stayAt(spans, from, to, time, wy, s);
              return {
                info: `waiting at ${item(D.names, s)} · ${timeFmt.format(t)}`,
                chains: [],
                fallbacks: [...new Set(here.map((w) => w.f))],
                pts: stayPts,
              };
            },
          );
      }
    }
  }
  labels.replaceChildren();
  if (focus !== null) {
    // Name the changes: their station rows are often too close to tell apart.
    for (const p of item(D.chains, focus)
      .pieces.map((i) => item(D.pieces, i))
      .filter((p) => p.kind === "wait")) {
      const first = p.pts[0];
      if (!first) continue;
      const [t, v] = first;
      el("text", { x: x(t) + 4, y: y(v) - 5 }, labels).textContent = p.info;
    }
  }
}

/** Above the connections or fallbacks missing a change, which come after those making every one. */
const WAITS_LABEL = `Only if a train waits: a change missed by up to ${duration(D.limits.missedBy)} ✗`;
/**
 * The tooltip below the hovered thing's name: the fallbacks there, or how
 * many listed connections pass it (with picks, of those they left).
 */
function whoAt(h: Hover): Note[] {
  const muted = (text: string): Note => ({ text, tone: "muted" });
  if (h.fallbacks) {
    const at = [...new Set(h.fallbacks.map((f) => f.at))];
    return [
      { text: `If the change at ${at.join(" / ")} is missed:`, tone: "accent" },
      ...fallbackLines(h.fallbacks, WAITS_LABEL, (text, label): Note => ({ text, tone: label ? "warn" : "muted" })),
    ];
  }
  if ("id" in h && picks.some((p) => p.id === h.id)) return [muted("picked · click to remove it")];
  const failed = candidates ? candidates.failed : listFailed;
  if (failed !== null) return [muted(`the search failed: ${failed}`)];
  if (candidates ? candidates.pending : listed === null) return [muted("finding the best connections…")];
  const riding = ridingOf(h).length;
  return [
    muted(
      riding
        ? `${String(riding)} of the listed connections · click for the best through it`
        : "none of the listed connections · click for the best through it",
    ),
  ];
}

function moveTip(e: MouseEvent): void {
  const r = plotEl.getBoundingClientRect();
  tipEl.style.left = `${String(Math.max(8, Math.min(e.clientX - r.left + 14, r.width - tipEl.offsetWidth - 8)))}px`;
  tipEl.style.top = `${String(e.clientY - r.top + 14)}px`;
}

let panelKey: string | null = null; // avoid rewriting the panel on every mouse move
function renderPanel(): void {
  // Why the list's search failed (the picks' or the best overall), and the selection's fallbacks'.
  const failed = candidates ? candidates.failed : listFailed;
  const fbFailed = detailFailed !== null && detailFailed.i === pinned ? detailFailed.why : null;
  // A search waited for: the list (the picks' or the best overall), the selection's fallbacks, the drawn ones'.
  const listing = candidates ? candidates.pending : listed === null && failed === null;
  const waiting = listing || lanes.pending("fill") || (pinned !== null && !D.details.has(pinned) && fbFailed === null);
  // Only where the setting draws fallbacks of the connections drawn.
  const drawFailed = show.fallbacks ? (fillFailed?.why ?? null) : null;
  const key = JSON.stringify([
    pinned,
    picks.map((p) => p.id),
    // The lists themselves: a flip may bring a known list as long as the one shown.
    candidates?.chains ?? null,
    listed,
    listing,
    waiting,
    failed,
    fbFailed,
    drawFailed,
    order,
    // The cards' chances and ⚠ flags count from it, whether or not a list comes with it.
    D.limits.minTransfer,
    // The selection's fallbacks found: on their own, as they may come while the list is searched.
    pinned !== null && D.details.has(pinned),
    // The cards' links carry what else it says (the metric, what is drawn, the switch).
    location.href,
  ]);
  if (key === panelKey) return;
  panelKey = key;
  // The picks, each unpicked by clicking it (or its line again).
  Object.assign(panel, {
    failed: failed !== null && pinned === null,
    listing,
    busy: waiting,
    drawFailed,
    picks: picks.map(({ id, info }) => ({ id, info })),
    rows: [],
    more: 0,
    selection: null,
  });
  // Without picks, the best connections; with picks, the best passing them all.
  const list = inOrder(candidates ? candidates.chains : (listed ?? []));
  // What each is among these best for: against them, not those the picks rule out.
  const best = list.map((j) => item(found, j));
  if (pinned !== null) {
    const d = detailOf(pinned);
    const c = item(found, pinned);
    panel.title = "Selected connection";
    panel.selection = {
      i: pinned,
      card: cardOf(c, D.names, D.trips, D.limits.minTransfer, clock),
      strengths: list.includes(pinned) ? strengths(c, best) : null,
      timeline: timelineOf(c, D.names, D.trips, D.limits.minTransfer, clock),
      all: list.length,
      // Those making every change first, then those missing one, under the label.
      changes:
        d?.changes.map((ch) => fallbackRowsOf(ch.fallbacks, c, D.names, D.trips, D.limits.minTransfer, clock)) ?? null,
      failed: fbFailed,
      booking: bahnLink(c, D.bahn, D.names),
    };
    return;
  }
  if (failed !== null || listing) {
    panel.title = failed === null ? "Finding connections…" : `The search failed: ${failed}`;
    return;
  }
  const n = String(list.length);
  panel.title = candidates
    ? picks.length > 1
      ? `${n} best connections pass all ${String(picks.length)}`
      : `${n} best connections pass it`
    : `${n} best connections`;
  // The first ones: the rest takes picks to narrow down, not scrolling.
  const shown = list.slice(0, MAX_LISTED);
  panel.rows = shown.map((i) => {
    const chain = item(D.chains, i),
      c = item(found, i);
    const { names, trips, limits } = D;
    // Found through the picks: beaten by one listed, or a tie of one listed (no label).
    const beaten = listed !== null && !listed.includes(i) && listed.some((j) => beats(item(found, j), c));
    return {
      i,
      card: cardOf(c, names, trips, limits.minTransfer, clock),
      href: linkTo(connectionKey(c, names, trips)),
      header: chain.header,
      route: route(c, names, trips, limits.minTransfer, clock),
      beaten,
      missed: chain.missed,
      strengths: strengths(c, best),
    };
  });
  panel.more = list.length - shown.length;
}

document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  clearPicks();
  refresh();
});

/** The best connections as the switch now says: known, or asked of the worker. */
function askList(): void {
  const restricted = D.limits.restricted;
  const key = settingsKey(restricted);
  listFailed = null;
  listed = lists.get(key) ?? null;
  if (listed !== null) {
    lanes.drop("list");
    return;
  }
  lanes.ask(
    "list",
    { kind: "best", needs: [], restricted, minTransfer: D.limits.minTransfer },
    (answer) => {
      if (answer.kind !== "best") return;
      listed = answer.found.map(chainOf);
      lists.set(key, listed);
      // A selection from the list goes with it (with picks, theirs decide); the link's is selected if listed.
      if (!candidates) pinListed(listed);
      foundMore();
    },
    (why) => {
      listFailed = why;
      refresh();
    },
  );
}

/** The line or station the link picks (pickKey), as this plot draws it: none if it doesn't. */
function linkedPick(key: string): Target | null {
  const place = placeOf(key);
  if (model === null || place === null) return null;
  const { station, at } = place;
  if (at === null) {
    // By the whole key: a name two stations share says which of them.
    for (const row of rows) {
      const t = row.name === station ? model.stationTarget(row.i) : null;
      // Of its kind too: a moment or train cut to its station is no station's pick.
      if (t?.need && pickKey(t.need, D.names, D.trips) === key) return t;
    }
    return null;
  }
  for (const h of model.targets) {
    const first = h.pts[0],
      last = h.pts[h.pts.length - 1];
    const s = first?.[2];
    // A time mistyped in the link (NaN) lies on no line.
    if (!first || !last || s === undefined || item(D.names, s) !== station || !(first[0] <= at && at <= last[0]))
      continue;
    const t = h.at(at);
    if (t.need && pickKey(t.need, D.names, D.trips) === key) return t;
  }
  return null;
}

// The link's picks are looked up in the whole network; what the setting draws
// follows once the list is found (the picks' highlight over it), the link's
// selection once its list is found.
panel.missedLabel = WAITS_LABEL;
buildModel(true);
// Each line or station once: two keys may name one (two moments on one wait,
// a pick repeated), and the panel lists picks by their ids. A pick made at
// another metric's heights and kept on switching (atHeights) may have no row
// or line at the link's: looked up at each metric in turn, then shown at the
// link's, as switching the metric keeps picks.
const linkedKeys = picksIn(location.search);
const linkedAt = metricIndex;
const idOf = new Map<string, string>();
for (const k of [linkedAt, ...D.metrics.keys()]) {
  if (linkedKeys.every((key) => idOf.has(key))) break;
  if (k !== metricIndex) {
    applyMetric(k);
    buildModel(true);
  }
  for (const key of linkedKeys) {
    const t = idOf.has(key) ? null : linkedPick(key);
    if (t === null) continue;
    idOf.set(key, t.id);
    if (!picks.some((p) => p.id === t.id)) picks = [...picks, asPick(t)];
  }
}
if (metricIndex !== linkedAt) applyMetric(linkedAt);
buildModel();
// In the link's order.
const inLink = [...new Set(linkedKeys.flatMap((key) => idOf.get(key) ?? []))];
picks = inLink.flatMap((id) => picks.filter((p) => p.id === id));
if (picks.length > 0) applyPicks();
writeLink();
askList();
// Resizing the window, dragging the divider or the sheet: drawn once per frame.
new ResizeObserver(scheduleRender).observe(plotEl);

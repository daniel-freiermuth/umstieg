import { flushSync, mount } from "svelte";
import Shell from "./Shell.svelte";
import { trainColor } from "./color";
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
  spreadLabels,
  tickStep,
  zoom,
} from "./geometry";
import type { Connection, Need } from "./model";
import { type ListKey, duration, header, inListOrder, piecesOf, route, signature } from "./connections";
import { arrive, fallbackLines, transfers } from "./fallback";
import { restrictedIn, withRestrictions } from "./fields";
import { Lanes, type Reply } from "./lanes";
import { type Narrowed, type Picked, atHeights, narrow, pinAfter, reachedOver, toggle } from "./picks";
import { beats } from "./raptor";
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
}
interface View {
  svg: SVGSVGElement;
  x: (t: number) => number;
  y: (v: number) => number;
  pts: (p: { pts: readonly XY[] }) => string;
  overlay: SVGGElement;
  hoverLayer: SVGGElement;
  fbLayer: SVGGElement;
  labels: SVGGElement;
  /** Each station's name and leader, by station. */
  names: [station: number, els: SVGElement[]][];
  overlayKey: string | null;
  fbKey: number | null | undefined;
  fbTargets: FbTarget[];
}

const D = load(decodeData(parseJson(byId("data", HTMLScriptElement).text), "data"));
// The list, the picks' searches and highlight and the fallbacks keep to boarding and alighting
// restrictions while the panel's switch says so: as the link says, on unless it says off.
D.limits = { ...D.limits, restricted: restrictedIn(location.search) };
const clock = clockIn(D.tz);
/** When connection `i` leaves: the earliest point of its pieces. */
const departureOf = (i: number): number =>
  Math.min(...item(D.chains, i).pieces.map((pi) => item(D.pieces, pi).raw[0]?.[0] ?? Infinity));
/** When connection `i` arrives: the latest point of its pieces. */
const arrivalOf = (i: number): number =>
  Math.max(...item(D.chains, i).pieces.map((pi) => item(D.pieces, pi).raw.at(-1)?.[0] ?? -Infinity));
/** Connection `i`'s place in the list. */
const listKey = (i: number): ListKey => ({
  missed: item(D.chains, i).missed,
  departure: departureOf(i),
  arrival: arrivalOf(i),
});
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
    pieces: D.pieces.map(({ kind, trip, raw, skips, setdowns, noBoard, noAlight, span }) => ({
      kind,
      trip,
      raw,
      skips,
      setdowns,
      noBoard,
      noAlight,
      span,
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
const lists = new Map<boolean, number[]>();
/** Why the list's search failed, if it did. */
let listFailed: string | null = null;

/** Connections listed in the panel at most. */
const MAX_LISTED = 200;
const routeOf = (i: number): string => route(item(found, i), D.names, D.trips, D.limits.minTransfer, clock);
/** The connection whose fallbacks were asked for last. */
let detailAsked: number | null = null;
/** The connection whose fallbacks' search failed, and why: asked again once it is selected again. */
let detailFailed: { i: number; why: string } | null = null;
/**
 * The connection's route and fallbacks per change (over the network, which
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
  const c = item(found, i);
  lanes.ask(
    "detail",
    { kind: "fallbacks", plan: c, restricted: D.limits.restricted },
    (answer) => {
      if (answer.kind !== "fallbacks") return;
      const changes = transfers(c).map((t, change) => ({
        at: item(D.names, t.station),
        fallbacks: (answer.changes[change] ?? []).map((a) => ({
          at: item(D.names, a.station),
          line: a.line,
          pieces: a.pieces.map((p) => addPiece(D, p, metricIndex)),
          arrive: arrive(a.lands, c.arrival, clock),
          missed: a.missed,
        })),
      }));
      D.details.set(i, { route: routeOf(i), changes });
      refresh();
    },
    (why) => {
      detailFailed = { i, why };
      refresh();
    },
  );
  return null;
}

const NS = "http://www.w3.org/2000/svg";
// The page's shell (Shell.svelte): the panel, the divider or sheet, and the
// plot's element, drawn into here; mounted at once, so the plot is there.
const actions: PanelActions = {
  unpick: (id) => {
    const p = picks.find((q) => q.id === id);
    if (p) choose(p);
  },
  preview: (i) => {
    preview = i;
    refresh();
  },
  select: (i) => {
    endTap();
    preview = null;
    pinned = i;
    // Selected again after its fallbacks' search failed: asked again.
    if (detailFailed?.i === i) detailFailed = null;
    refresh();
  },
  back: () => {
    endTap();
    pinned = null;
    refresh();
  },
  restrict,
};
panel.restricted = D.limits.restricted;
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
let preview: number | null = null; // connection hovered in the candidate list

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

let metricIndex = D.metric;
let rows: Row[] = []; // stations with a row, top to bottom
let full: Domain = { t0: Infinity, t1: -Infinity, y0: 0, y1: 0 };
let dom: Domain = { ...full }; // visible part: zoomed and panned
let model: Model | null = null; // shared stretches of the visible connections
let view: View | null = null; // per-render drawing context
let geom: Geom | null = null; // plot area of the last render

// Height of station s per the chosen metric, null if it has none.
function heightOf(s: number): number | null {
  return item(D.metrics, metricIndex).heights[s] ?? null;
}
// Heights per the chosen metric, the picks' too; zoom resets to the full extent.
function applyMetric(k: number): void {
  metricIndex = k;
  rows = applyHeights(D, k);
  picks = atHeights(picks, D.pieces, item(D.metrics, k).heights);
  full = extent(D);
  dom = { ...full };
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
metricSelect.value = String(D.metric);
metricSelect.addEventListener("change", () => {
  applyMetric(+metricSelect.value);
  buildModel();
  // The highlight follows the picks' (buildModel).
  applyPicks();
  render();
});
applyMetric(D.metric);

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
  // The selection's fallbacks are asked again when shown.
  D.details.clear();
  detailAsked = null;
  detailFailed = null;
  lanes.drop("detail");
  askList();
  buildModel();
  applyPicks();
  render();
}

// The network's smallest units (reach.ts), each drawn once and used as hover
// target; stays are resolved by the time under the mouse. Depends only on
// the heights, not on zoom, and on the connections found so far (those
// through picks too), which the hovered ones count among, and on the switch.
function buildModel(): void {
  const net = network(D.pieces, D.network, D.chains, D.limits.restricted);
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
          return {
            id: `stay:${String(s)}:${String(from)}`,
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
    const t: Target = {
      id: `walk:${String(pi)}`,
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
  };
}

function render(): void {
  const md = model;
  if (!md) return;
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
  geom = { W, H, m };
  const x = (t: number): number => m.l + ((t - dom.t0) / (dom.t1 - dom.t0)) * (W - m.l - m.r);
  const y = (v: number): number => m.t + ((dom.y1 - v) / (dom.y1 - dom.y0 || 1)) * (H - m.t - m.b);
  const svg = el("svg", { width: W, height: H });
  plotEl.insertBefore(svg, tipEl);
  const clip = el("clipPath", { id: "area" }, el("defs", {}, svg));
  el("rect", { x: m.l, y: m.t - 6, width: W - m.l - m.r, height: H - m.b - m.t + 6 }, clip);

  // Station bands, alternating hue, so neighbouring stations are told apart.
  // Hue follows the station, not its position, so it stays put when zooming.
  const hue = (i: number): number => (i * 47) % 360;
  const st = rows.map((s) => ({ ...s, py: y(s.y) })).filter((s) => s.py >= m.t - 1 && s.py <= H - m.b + 1);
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
        fill: `hsl(${String(hue(s.i))}, 60%, 50%)`,
        "fill-opacity": 0.05,
      },
      bands,
    );
  });

  // Every visible station gets a label: labels of nearby stations are pushed
  // apart and joined to their row by a leader line in the row's band colour.
  const gap = Math.min(12, (H - m.t - m.b) / Math.max(1, st.length));
  const at = spreadLabels(
    st.map((s) => s.py),
    gap,
    H - m.b,
  );
  const stations = el("g", { class: "station" }, svg);
  const names: [number, SVGElement[]][] = [];
  st.forEach((s, k) => {
    const ak = item(at, k);
    el("line", { x1: m.l, x2: W - m.r, y1: s.py, y2: s.py }, stations);
    const leader = el(
      "polyline",
      {
        points: `${String(m.l - 26)},${String(ak)} ${String(m.l - 8)},${String(s.py)} ${String(m.l)},${String(s.py)}`,
        class: "leader",
        stroke: `hsl(${String(hue(s.i))}, 60%, 50%)`,
      },
      stations,
    );
    const t = el(
      "text",
      { x: m.l - 30, y: ak + gap / 3, "text-anchor": "end", "font-size": Math.min(11, gap), class: "station-name" },
      stations,
    );
    fitText(t, s.name, m.l - 34);
    names.push([s.i, [t, leader]]);
    // Like a line in the plot: hovering previews what passes through the
    // station at any time, clicking lists the connections touching it.
    t.addEventListener("pointermove", (e) => {
      if (drag || e.pointerType === "touch") return;
      // Outside the picks' highlight a name is as dead as a grey line.
      if (!liveStation(s.i)) {
        if (hoverTarget !== null) {
          hoverTarget = null;
          refresh();
        }
        return;
      }
      hoverTarget = md.stationTarget(s.i);
      refresh();
      moveTip(e);
    });
    t.addEventListener("pointerleave", (e) => {
      if (e.pointerType === "touch") return;
      hoverTarget = null;
      refresh();
    });
    t.addEventListener("click", (e) => {
      // Not through to the plot either: that would clear the picks.
      e.stopPropagation();
      if (!dragged && liveStation(s.i)) clicked(md.stationTarget(s.i), e);
    });
  });

  // Time ticks: the coarsest step that still gives about ten labels.
  const axis = el("g", { class: "axis" }, svg);
  const step = tickStep(dom.t1 - dom.t0, W - m.l - m.r);
  for (let t = Math.ceil(dom.t0 / step) * step; t <= dom.t1; t += step) {
    el("line", { x1: x(t), x2: x(t), y1: m.t, y2: H - m.b }, axis);
    el("text", { x: x(t), y: H - 10, "text-anchor": "middle" }, axis).textContent = tickFmt.format(t);
  }

  const pts = (p: { pts: readonly XY[] }): string =>
    p.pts.map(([t, v]) => `${x(t).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  const base = el("g", { class: "base", "clip-path": "url(#area)" }, svg);
  for (const e of md.edges) el("polyline", { points: pts(e), class: "ride", stroke: trainColor(e.trip) }, base);
  for (const pi of md.waits) el("polyline", { points: pts(item(D.pieces, pi)), class: "wait" }, base);
  for (const pi of md.walks) el("polyline", { points: pts(item(D.pieces, pi)), class: "walk" }, base);
  const overlay = el("g", { class: "overlay", "clip-path": "url(#area)" }, svg);

  const hits = el("g", { "clip-path": "url(#area)" }, svg);
  md.targets.forEach((t, i) => el("polyline", { points: pts(t), class: "hit", "data-t": i }, hits));
  const timeAt = (e: MouseEvent): number =>
    dom.t0 + ((e.clientX - svg.getBoundingClientRect().left - m.l) / (W - m.l - m.r)) * (dom.t1 - dom.t0);
  // Hit lines are 9 px wide, so lines of nearby stations (Ludwigshafen Mitte
  // 2 min above Mannheim Hbf) overlap: the line nearest to the mouse wins, not
  // the one drawn last.
  // The hit lines with `key` under the mouse, nearest first.
  const byDistance = (e: MouseEvent, key: string): number[] => {
    const r = svg.getBoundingClientRect(),
      px = e.clientX - r.left,
      py = e.clientY - r.top;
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
    if (drag || e.pointerType === "touch") return;
    hoverTarget = targetAt(e);
    refresh();
    moveTip(e);
  });
  hits.addEventListener("pointerout", (e) => {
    if (e.pointerType === "touch") return;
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
    if (drag || e.pointerType === "touch") return;
    hoverTarget = fbTargetAt(e);
    refresh();
    moveTip(e);
  });
  fbLayer.addEventListener("pointerout", (e) => {
    if (e.pointerType === "touch") return;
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
  svg.addEventListener("click", () => {
    if (dragged) return;
    // A tap beside what a tap shows ends only that (a mouse's hover has ended
    // by then); beside nothing, the picks go.
    if (hoverTarget) hoverTarget = null;
    else clearPicks();
    refresh();
  });

  view = {
    svg,
    x,
    y,
    pts,
    overlay,
    hoverLayer,
    fbLayer,
    labels,
    names,
    overlayKey: null,
    fbKey: undefined,
    fbTargets: [],
  };
  refresh();
}

// Zoom and pan: wheel zooms around the mouse (Shift: time only, Alt: height
// only), dragging pans, two fingers pinch (sideways: time, up and down:
// height), double-click or the button resets.
let frame: number | null = null;
function scheduleRender(): void {
  frame ??= requestAnimationFrame(() => {
    frame = null;
    render();
  });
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
    const { fx, fy } = mouseInPlot(e, geom);
    dom = zoom(dom, full, { fx, fy }, Math.exp(e.deltaY * 0.0015), { time: !e.altKey, height: !e.shiftKey });
    scheduleRender();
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
window.addEventListener("pointermove", (e) => {
  if (!fingers.has(e.pointerId) || !geom) return;
  fingers.set(e.pointerId, inPlot(e));
  const pair = two();
  if (pinching && pair) {
    dom = pinch(pinching.dom, full, pinching.from, pair, geom);
    scheduleRender();
    return;
  }
  if (!drag) return;
  const dx = e.clientX - drag.x,
    dy = e.clientY - drag.y;
  if (!dragged && Math.hypot(dx, dy) < 4) return;
  dragged = true;
  tip.shown = false;
  dom = pan(drag.dom, full, dx, dy, geom);
  scheduleRender();
});
const lift = (e: PointerEvent): void => {
  if (!fingers.delete(e.pointerId)) return;
  pinching = null;
  drag = null;
  // The click that ends a drag must not select or clear; let it pass first.
  if (fingers.size === 0 && dragged)
    setTimeout(() => {
      dragged = false;
    }, 0);
};
window.addEventListener("pointerup", lift);
window.addEventListener("pointercancel", lift);
plotEl.addEventListener("dblclick", () => {
  dom = { ...full };
  scheduleRender();
});
byId("reset", HTMLButtonElement).addEventListener("click", () => {
  dom = { ...full };
  scheduleRender();
});

// Clicking a line or station picks it; clicking it again unpicks it. Several
// picks narrow down: the listed connections pass all of them, the highlight is
// what is reachable through each. One connection left is selected directly.
function choose(target: Target | Picked): void {
  endTap();
  picks = toggle(picks, asPick(target));
  applyPicks();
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
    refresh();
    moveTip(e);
  } else choose(target);
}
/**
 * What a tap shows ends with what it leads to: a pick, a selection or back in
 * the panel. A mouse's hover follows the mouse instead.
 */
function endTap(): void {
  if (pressedBy === "touch") hoverTarget = null;
}
/**
 * Connections just found (the list's or the picks' search) are drawn and
 * counted on hover at once: the model is rebuilt and drawn, as the hover
 * handlers use the drawn one, and so does the hover.
 */
function foundMore(): void {
  buildModel();
  if (model && hoverTarget && isTarget(hoverTarget))
    hoverTarget = againIn(hoverTarget, model.targets, model.stationTarget);
  render();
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
    if (!candidates.pending) pinned = pinAfter(candidates.chains, pinned);
  } else if (pinned !== null && listed !== null && !listed.includes(pinned)) pinned = null;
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
  // Found per switch setting: the same picks list otherwise with it off.
  const key = JSON.stringify([D.limits.restricted, n.needs]);
  const chains = searched.get(key);
  if (chains !== undefined) {
    lanes.drop("picks");
    return { ...n, chains, pending: false, failed: null };
  }
  if (picksAsked !== key || !lanes.pending("picks")) {
    picksAsked = key;
    lanes.ask(
      "picks",
      { kind: "best", needs: n.needs, restricted: D.limits.restricted },
      (answer) => {
        if (answer.kind !== "best") return;
        const known = D.chains.length;
        searched.set(key, inListOrder(answer.found.map(chainOf), listKey));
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
          pinned = pinAfter(candidates.chains, pinned);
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
  pinned = null;
  preview = null;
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
  if (key !== view.overlayKey) {
    view.overlayKey = key;
    overlay.replaceChildren();
    // A piece, or its stretch between two times (reach highlights).
    const draw = (pi: number, cls: string, from = -Infinity, to = Infinity): void => {
      const p = item(D.pieces, pi);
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
    // Stations the highlight doesn't touch recede with its grey parts.
    const touched = reach ? touchedBy(reach.segments) : null;
    for (const [s, els] of view.names) for (const e of els) e.classList.toggle("out", touched?.has(s) === false);
  }
  for (const [s, [name]] of view.names) name?.classList.toggle("blocked", !liveStation(s));

  hoverLayer.replaceChildren();
  // The picks stay marked, under what is hovered.
  for (const p of picks) el("polyline", { points: pts(p), class: "picked-piece" }, hoverLayer);
  if (hoverTarget) el("polyline", { points: pts(hoverTarget), class: "hover-piece" }, hoverLayer);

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
        for (const p of f.pieces) {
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
  // A search waited for: the list (the picks' or the best overall), the selection's fallbacks.
  const listing = candidates ? candidates.pending : listed === null && failed === null;
  const waiting = listing || (pinned !== null && !D.details.has(pinned) && fbFailed === null);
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
    // The selection's fallbacks found: on their own, as they may come while the list is searched.
    pinned !== null && D.details.has(pinned),
  ]);
  if (key === panelKey) return;
  panelKey = key;
  // The picks, each unpicked by clicking it (or its line again).
  Object.assign(panel, {
    busy: waiting,
    picks: picks.map(({ id, info }) => ({ id, info })),
    rows: [],
    more: 0,
    selection: null,
  });
  // Without picks, the best connections; with picks, the best passing them all.
  const list = candidates ? candidates.chains : (listed ?? []);
  if (pinned !== null) {
    const d = detailOf(pinned);
    panel.title = "Selected connection";
    panel.selection = {
      header: item(D.chains, pinned).header,
      route: (d?.route ?? routeOf(pinned)).replaceAll(" ‖", "\n‖").replaceAll("‖ ", "‖\n"),
      all: list.length,
      changes:
        d?.changes.map((ch) => ({
          at: ch.at,
          fallbacks: fallbackLines(ch.fallbacks, WAITS_LABEL, (text, label) => ({ text, label })),
        })) ?? null,
      failed: fbFailed,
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
    const c = item(D.chains, i);
    // Found through the picks: beaten by one listed, or a tie of one listed (no label).
    const beaten = listed !== null && !listed.includes(i) && listed.some((j) => beats(item(found, j), item(found, i)));
    return { i, header: c.header, route: routeOf(i), beaten, missed: c.missed };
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
  listFailed = null;
  listed = lists.get(restricted) ?? null;
  if (listed !== null) {
    lanes.drop("list");
    return;
  }
  lanes.ask(
    "list",
    { kind: "best", needs: [], restricted },
    (answer) => {
      if (answer.kind !== "best") return;
      listed = inListOrder(answer.found.map(chainOf), listKey);
      lists.set(restricted, listed);
      // A selection from the list goes with it (with picks, theirs decide).
      if (!candidates && pinned !== null && !listed.includes(pinned)) pinned = null;
      foundMore();
    },
    (why) => {
      listFailed = why;
      refresh();
    },
  );
}

// The network is drawn at once; the list follows from the worker.
panel.missedLabel = WAITS_LABEL;
buildModel();
askList();
// Resizing the window, dragging the divider or the sheet: drawn once per frame.
new ResizeObserver(scheduleRender).observe(plotEl);

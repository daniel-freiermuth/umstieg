import {
  type Detail,
  type DetailData,
  type Fallback,
  type Piece,
  type Row,
  addDetails,
  applyHeights,
  decodeData,
  decodeDetails,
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
import { type Connection, type Need, bestThrough } from "./best";
import {
  type Drawn,
  type ListKey,
  duration,
  header,
  inListOrder,
  piecesOf,
  route,
  signature,
  signatureOfPieces,
} from "./connections";
import { Fallbacks, WINDOW, arrive, transfers } from "./fallback";
import { type Narrowed, type Picked, atHeights, narrow, pinAfter, reachedOver, toggle } from "./picks";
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
import { entry, item } from "./util";

// What the mouse is over: a line, a station, a fallback.
interface Hover {
  info: string;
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
/** The server's best connections come first in `D.chains`, by departure; those found through picks follow. */
const LISTED = D.chains.length;
const listed = Array.from({ length: LISTED }, (_, i) => i);
const listedBySignature = new Map(
  D.chains.map((c, i) => [signatureOfPieces(c.pieces.map((pi) => item(D.pieces, pi))), i]),
);
const clockFmt = new Intl.DateTimeFormat("en-GB", {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  timeZone: D.tz,
  timeZoneName: "short",
});
const clock = (ms: number): string => clockFmt.format(ms);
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
/** Fallbacks of connections found through picks, over the network (which holds every fallback's stretches). */
const alternatives = new Fallbacks({
  pieces: D.pieces,
  network: D.network,
  limits: D.limits,
  names: D.names,
  trips: D.trips,
  clock,
});

// Connections' routes and fallbacks: in the page of a plot file, otherwise
// asked for when shown (`umstieg serve` keeps them; a night search can list
// 140 000 connections, which would make the page huge).
const DETAILS_AT_ONCE = 500;
/** Connections listed in the panel at most. */
const MAX_LISTED = 200;
/** Connections listed in a tooltip at most. */
const TIP_LISTED = 8;
const asked = new Set<number>(),
  lost = new Set<number>();
/** A connection's route, or what stands in for it until (unless) it arrives. */
const routeOf = (i: number): string =>
  D.details.get(i)?.route ?? (lost.has(i) ? "(details gone: the search has expired, run it again)" : "…");
/** The connection's details if known; otherwise asks for them and redraws once they arrive. */
function detailOf(i: number): Detail | undefined {
  const known = D.details.get(i);
  if (known === undefined) want([i]);
  return known;
}
function want(chains: readonly number[]): void {
  const missing = chains.filter((i) => !D.details.has(i) && !asked.has(i));
  for (let at = 0; at < missing.length; at += DETAILS_AT_ONCE) {
    const ids = missing.slice(at, at + DETAILS_AT_ONCE);
    for (const i of ids) asked.add(i);
    void (async () => {
      try {
        const response = await fetch(`${D.details_url}?ids=${ids.join(",")}`);
        // The server answers only 200, 400 or 404: any other failure is its
        // proxy's (a 502 or 504 while the server is slow), not a gone search.
        if (!response.ok && response.status !== 400 && response.status !== 404)
          throw new Error(`status ${String(response.status)}`);
        // Asked once only: a plot whose search is gone has no details left to give.
        if (response.ok) {
          const got = decodeDetails(parseJson(await response.text()), "details");
          addDetails(
            D,
            got.map((d, k): [number, DetailData] => [item(ids, k), d]),
          );
        } else for (const i of ids) lost.add(i);
      } catch {
        // Failed (a network blip, the laptop asleep) or answered with something
        // else (a proxy's page): asked again when shown again.
        for (const i of ids) asked.delete(i);
        return;
      }
      panelKey = null;
      if (view) view.fbKey = undefined;
      refresh();
    })();
  }
}

const NS = "http://www.w3.org/2000/svg";
const plotEl = byId("plot", HTMLDivElement);
const tip = byId("tip", HTMLDivElement);
const details = byId("details", HTMLDivElement);
const panelTitle = byId("panel-title", HTMLHeadingElement);
const picksEl = byId("picks", HTMLDivElement);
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
// One colour per train, so a train can be followed across all connections.
const trainColor = (t: number): string => `hsl(${String((t * 137.508) % 360)}, 70%, 45%)`;
// Interaction state. Selection only changes on click; hovering only previews.
let pinned: number | null = null; // selected connection
let picks: Picked[] = []; // clicked lines/stations narrowing the list
let candidates: Candidates | null = null; // the picks and the best connections passing them all
let hoverTarget: Hover | null = null; // line under the mouse
let preview: number | null = null; // connection hovered in the candidate list

byId("title", HTMLHeadingElement).textContent = D.title;
byId("subtitle", HTMLParagraphElement).textContent = D.subtitle;
if (D.back) Object.assign(byId("new-search", HTMLAnchorElement), { href: D.back, hidden: false });
const legend = byId("legend", HTMLDivElement);
/** A short line in the legend, drawn as the plot draws it. */
const swatch = (stroke: string, width: number, dash = ""): string =>
  `<svg width="28" height="8" aria-hidden="true"><line x1="2" y1="4" x2="26" y2="4" stroke="${stroke}" ` +
  `stroke-width="${String(width)}" stroke-linecap="round"${dash ? ` stroke-dasharray="${dash}"` : ""}/></svg>`;
function writeLegend(): void {
  const metric = item(D.metrics, metricIndex);
  const ride = `<svg width="28" height="8" aria-hidden="true"><line x1="2" y1="6" x2="14" y2="2" stroke="${trainColor(1)}" stroke-width="2" stroke-linecap="round"/><line x1="14" y1="6" x2="26" y2="2" stroke="${trainColor(2)}" stroke-width="2" stroke-linecap="round"/></svg>`;
  legend.innerHTML =
    `<h3>Reading the plot</h3>` +
    `<p><b>x</b> time (${esc(D.tz)}) · <b>y</b> ${esc(metric.description)} (${esc(metric.unit)}), goal at the bottom</p>` +
    `<ul>` +
    `<li>${ride}<span>riding, one colour per train: steeper is faster, parallel is the same route later</span></li>` +
    `<li>${swatch("var(--wait)", 1.2)}<span>waiting</span></li>` +
    `<li>${swatch("var(--warn)", 1.6)}<span>a change below the minimum transfer, or missed ✗: works only if a train waits</span></li>` +
    `<li>${swatch("var(--wait)", 1.2, "3 3")}<span>walking</span></li>` +
    `<li>${swatch(trainColor(3), 2.2, "7 4")}<span>fallbacks of the selection, <span style="color:var(--accent)">orange dots</span> their waits</span></li>` +
    `</ul>` +
    `<h3>Using it</h3>` +
    `<ul class="muted">` +
    `<li>Hover a line or station name: what is reachable through it.</li>` +
    `<li>Click it: only the best connections passing it are listed; click more to narrow down, the background to clear.</li>` +
    `<li>Wheel zooms (Shift: time only, Alt: height only), drag pans, two fingers zoom, double-click resets.</li>` +
    `</ul>` +
    `<h3>This search</h3>` +
    `<ul class="muted">${D.about.map((line) => `<li><span>${linked(line)}</span></li>`).join("")}</ul>`;
}
/** `text` escaped, its web addresses as links. */
function linked(text: string): string {
  return esc(text).replace(
    /https:\/\/[^\s<]+[^\s<.,)]/g,
    (url) => `<a href="${url}" target="_blank" rel="noopener">${url}</a>`,
  );
}
// Opens on hover; a click (a tap) keeps it open until the next press elsewhere.
const info = byId("info", HTMLDivElement);
const infoBtn = byId("info-btn", HTMLButtonElement);
infoBtn.addEventListener("click", () => {
  infoBtn.setAttribute("aria-expanded", String(info.classList.toggle("open")));
});
// Captured: the plot stops its clicks from bubbling.
document.addEventListener(
  "pointerdown",
  (e) => {
    if (e.target instanceof Node && info.contains(e.target)) return;
    info.classList.remove("open");
    infoBtn.setAttribute("aria-expanded", "false");
  },
  true,
);
// Not through to the plot: no panning, zooming or clearing from inside it.
for (const type of ["pointerdown", "wheel", "dblclick", "click"])
  info.addEventListener(type, (e) => {
    e.stopPropagation();
  });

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
const ESCAPES: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" };
function esc(s: string): string {
  return s.replace(/[&<>"]/g, (ch) => ESCAPES[ch] ?? ch);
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

// The network's smallest units (reach.ts), each drawn once and used as hover
// target; stays are resolved by the time under the mouse. Depends only on
// the heights, not on zoom.
function buildModel(): void {
  const net = network(D.pieces, D.network, D.chains.slice(0, LISTED));
  const { stays, walks, touching, chainsAt, reach: closure, moment } = net;
  // Which stations one changes trains at depends on the heights: the picks
  // reach over this network what picking them here does, named as here.
  picks = reachedOver(picks, net);
  const edges = net.rides.map((r): Edge => {
    const [a, b] = r.pts;
    const info = `${item(D.trips, r.trip)} · ${timeFmt.format(a[0])} ${item(D.names, a[2])} → ${timeFmt.format(b[0])} ${item(D.names, b[2])}`;
    return { ...r, info };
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
      const src: Source = { at: [], fwd: [[s, -Infinity]], back: [[s, Infinity]] };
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
  // The plot's own drawing only, not the legend's line samples.
  plotEl.querySelectorAll(":scope > svg").forEach((s) => {
    s.remove();
  });
  const W = plotEl.clientWidth,
    H = plotEl.clientHeight;
  // Station names take up to 40 % of a narrow plot (phones), else 240 px.
  const m = { l: Math.min(240, Math.round(W * 0.4)), r: 16, t: 14, b: 28 };
  geom = { W, H, m };
  const x = (t: number): number => m.l + ((t - dom.t0) / (dom.t1 - dom.t0)) * (W - m.l - m.r);
  const y = (v: number): number => m.t + ((dom.y1 - v) / (dom.y1 - dom.y0 || 1)) * (H - m.t - m.b);
  const svg = el("svg", { width: W, height: H });
  plotEl.insertBefore(svg, tip);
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
    t.addEventListener("mousemove", (e) => {
      if (drag) return;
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
    t.addEventListener("mouseleave", () => {
      hoverTarget = null;
      refresh();
    });
    t.addEventListener("click", (e) => {
      // Not through to the plot either: that would clear the picks.
      e.stopPropagation();
      if (!dragged && liveStation(s.i)) choose(md.stationTarget(s.i));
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
  hits.addEventListener("mousemove", (e) => {
    if (drag) return;
    hoverTarget = targetAt(e);
    refresh();
    moveTip(e);
  });
  hits.addEventListener("mouseout", () => {
    hoverTarget = null;
    refresh();
  });
  hits.addEventListener("click", (e) => {
    e.stopPropagation();
    if (dragged) return;
    const t = targetAt(e);
    if (t) choose(t);
  });

  const hoverLayer = el("g", { "clip-path": "url(#area)" }, svg);
  const fbLayer = el("g", { class: "fallback", "clip-path": "url(#area)" }, svg);
  const fbTargetAt = (e: MouseEvent): Hover | null => {
    const i = nearest(e, "f");
    return i === null ? null : (view?.fbTargets[i]?.at(timeAt(e)) ?? null);
  };
  fbLayer.addEventListener("mousemove", (e) => {
    if (drag) return;
    hoverTarget = fbTargetAt(e);
    refresh();
    moveTip(e);
  });
  fbLayer.addEventListener("mouseout", () => {
    hoverTarget = null;
    refresh();
  });
  // Clicking a fallback keeps the selection it belongs to.
  fbLayer.addEventListener("click", (e) => {
    e.stopPropagation();
  });
  const labels = el("g", { class: "change-labels", "clip-path": "url(#area)" }, svg);
  svg.addEventListener("click", () => {
    if (dragged) return;
    clearPicks();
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
  if (e.pointerType === "mouse" && e.button !== 0) return;
  fingers.set(e.pointerId, inPlot(e));
  const pair = two();
  if (pair) {
    // A second finger: pinch from here; nothing gets picked when they lift.
    pinching = { from: pair, dom: { ...dom } };
    drag = null;
    dragged = true;
    tip.style.display = "none";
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
  tip.style.display = "none";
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
  picks = toggle(picks, asPick(target));
  applyPicks();
  refresh();
}
const asPick = (t: Target | Picked): Picked => ({
  id: t.id,
  info: t.info,
  pts: t.pts,
  raw: "raw" in t ? t.raw : t.pts.flatMap(([time, , s]) => (s === undefined ? [] : [[time, s] as const])),
  need: t.need ?? null,
  reach: t.reach ?? null,
  ...(t.spot === undefined ? {} : { spot: t.spot }),
});
function applyPicks(): void {
  candidates = withBest(narrow(picks));
  // Without picks the list is the server's: a selection from it stays while listed.
  if (candidates) pinned = pinAfter(candidates.chains, pinned);
  else if (pinned !== null && pinned >= LISTED) pinned = null;
}

/**
 * The picks together with the best connections passing all of them, found
 * in the page over the drawn network (best.ts): the server's listed ones,
 * and others beaten overall but best through the picks. Searches are kept.
 */
interface Candidates extends Narrowed {
  chains: number[];
  /** Whether the search finished (it is cut short past a step limit). */
  complete: boolean;
}
const searched = new Map<string, { chains: number[]; complete: boolean }>();
function withBest(n: Narrowed | null): Candidates | null {
  if (n === null) return null;
  const key = JSON.stringify(n.needs);
  let found = searched.get(key);
  if (found === undefined) {
    const { found: conns, complete } = bestThrough(D.pieces, D.network, D.names.length, D.limits, n.needs);
    found = { chains: inListOrder(conns.map(chainOf), listKey), complete };
    searched.set(key, found);
    applyHeights(D, metricIndex);
  }
  return { ...n, ...found };
}

/** The connection's index in `D.chains`: a listed one's, else a new one, drawn and described here. */
function chainOf(c: Connection): number {
  const listed = listedBySignature.get(signature(c.steps));
  if (listed !== undefined) return listed;
  const add = (p: Drawn): Piece => {
    // Drawn only: the search runs over `D.network`, which these never join.
    const piece = { ...p, skips: [], setdowns: [], span: null, pts: [] };
    D.pieces.push(piece);
    return piece;
  };
  const pieces = piecesOf(c, D.names, D.trips, D.limits.minTransfer, clock).map((p) => {
    add(p);
    return D.pieces.length - 1;
  });
  const missed = c.slack !== null && c.slack < 0;
  D.chains.push({ header: header(c, D.limits.minTransfer, clock), missed, pieces });
  const i = D.chains.length - 1;
  // Fallbacks per change, as the server computes them for the listed ones; every change named.
  const changes: { at: string; fallbacks: number }[] = [];
  const fallbacks = transfers(c).flatMap((t, change) => {
    const found = alternatives.forChange(c, change).map((a) => ({
      at: item(D.names, a.station),
      line: a.line,
      pieces: a.pieces.map(add),
      arrive: arrive(a.lands, c.arrival, clock),
    }));
    changes.push({ at: item(D.names, t.station), fallbacks: found.length });
    return found;
  });
  D.details.set(i, { route: route(c, D.names, D.trips, D.limits.minTransfer, clock), fallbacks, changes });
  listedBySignature.set(signature(c.steps), i);
  return i;
}
function clearPicks(): void {
  picks = [];
  candidates = null;
  pinned = null;
  preview = null;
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
 * With picks, what clicking the hovered line or station would leave: the
 * connections passing all picks and it, and their shared highlight (without
 * it, if it is picked). Cached while the target and its highlight stay.
 */
let hoverPick: { key: string; result: Candidates | null } | null = null;
function previewOf(h: Hover | null): Candidates | null {
  if (h === null || !("id" in h) || typeof h.id !== "string" || picks.length === 0) return null;
  const target = asPick({ ...h, id: h.id });
  const key = JSON.stringify([target.id, target.reach?.key, picks.map((p) => p.id), metricIndex]);
  if (hoverPick?.key !== key) hoverPick = { key, result: withBest(narrow(toggle(picks, target))) };
  return hoverPick.result;
}

function refresh(): void {
  if (!view) return;
  const { svg, x, y, pts, overlay, hoverLayer, fbLayer, labels } = view;
  const strong = [pinned, preview].filter((i): i is number => i !== null);
  // Hovered stretch shows at full strength; the rest of a clicked list
  // recedes once one of its connections is selected or previewed.
  const soft = new Set<number>(),
    faded = new Set<number>();
  // Hovering shows what is reachable through the point; a clicked point keeps
  // showing it, receding once one of its connections is selected or previewed.
  // With picks, hovering previews the click: what remains with the hovered
  // line or station picked too (or unpicked), the connections dropped faded.
  const pv = previewOf(hoverTarget);
  const reach = pv ? pv.reach : (hoverTarget?.reach ?? candidates?.reach ?? null);
  const reachFaded = !hoverTarget?.reach && strong.length > 0;
  if (pv) pv.chains.forEach((i) => soft.add(i));
  else if (hoverTarget && !hoverTarget.reach) hoverTarget.chains.forEach((i) => soft.add(i));
  else if (hoverTarget?.reach?.with) hoverTarget.reach.with.forEach((i) => soft.add(i));
  if (candidates)
    candidates.chains.forEach((i) => {
      if (!soft.has(i)) (strong.length || pv ? faded : soft).add(i);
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
  // Drawn once the selection's details are known.
  const fbDetail = ((k) => (k === null ? undefined : detailOf(k)))(fbKey(focus));
  const fk = fbDetail === undefined ? null : fbKey(focus);
  if (fk !== view.fbKey) {
    view.fbKey = fk;
    fbLayer.replaceChildren();
    const fbTargets: FbTarget[] = [];
    view.fbTargets = fbTargets;
    if (fbDetail !== undefined) {
      // Fallbacks share stretches (the same S1, the wait after the missed
      // train): one target per stretch and per continuous stay, naming all.
      const byPiece = new Map<Piece, Set<Fallback>>(),
        waits = new Map<number, { y: number; spans: { from: number; to: number; f: Fallback }[] }>();
      for (const f of fbDetail.fallbacks) {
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
        const t: Hover = {
          info: p.info,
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

  if (hoverTarget) {
    const { info, trip } = hoverTarget;
    const swatch = trip === undefined ? "" : `<span style="color:${trainColor(trip)}">■</span> `;
    const who = whoAt(hoverTarget, pv);
    tip.innerHTML = `<b>${swatch}${esc(info)}</b>${who}`;
    tip.style.display = "block";
  } else {
    tip.style.display = "none";
  }
  renderPanel();
}

const muted = (html: string): string => `<br><span style="color:var(--muted)">${html}</span>`;

/**
 * The tooltip below the hovered thing's name: the fallbacks there, or the
 * listed connections passing it; with picks, what a click would leave.
 */
function whoAt(h: Hover, pv: Candidates | null): string {
  if (h.fallbacks) {
    const at = [...new Set(h.fallbacks.map((f) => f.at))];
    return (
      `<br><span style="color:var(--accent)">If the change at ${esc(at.join(" / "))} is missed:</span>` +
      h.fallbacks.map((f) => muted(`• ${esc(f.line)} · arrive ${esc(f.arrive)}`)).join("")
    );
  }
  const chains = pv ? pv.chains : h.chains;
  const k = String(chains.length);
  let note: string;
  const picked = "id" in h && picks.some((p) => p.id === h.id);
  // The only pick leaves nothing to preview when removed.
  if (picked)
    note = pv ? `picked · click to remove it: ${k} best connections pass the others` : "picked · click to remove it";
  else if (pv === null)
    note = chains.length
      ? `${k} of the listed connections · click for the best through it`
      : "none of the listed connections · click for the best through it";
  else
    note = chains.length
      ? `${k} best connection${chains.length > 1 ? "s pass" : " passes"} your picks and this · click to narrow to ${chains.length > 1 ? "them" : "it"}`
      : "no connection passes your picks and this";
  const only = chains.length === 1 ? chains[0] : undefined;
  if (only !== undefined) {
    want([only]);
    const one = `<br><b>${esc(item(D.chains, only).header)}</b><span style="color:var(--muted)">${esc(routeOf(only))}</span>`;
    return pv === null && !picked ? one : muted(note) + one;
  }
  const shown = inListOrder(chains, listKey).slice(0, TIP_LISTED);
  const list = shown.map((i) => `• ${esc(item(D.chains, i).header)}`);
  if (chains.length > shown.length) list.push(`… and ${String(chains.length - shown.length)} more`);
  return muted(note) + (list.length ? `<br>${list.join("<br>")}` : "");
}

function moveTip(e: MouseEvent): void {
  const r = plotEl.getBoundingClientRect();
  tip.style.left = `${String(Math.min(e.clientX - r.left + 14, r.width - tip.offsetWidth - 8))}px`;
  tip.style.top = `${String(e.clientY - r.top + 14)}px`;
}

let panelKey: string | null = null; // avoid rebuilding the panel (and losing its hover) on every mouse move
function renderPanel(): void {
  const key = JSON.stringify([pinned, picks.map((p) => p.id), candidates?.chains.length ?? null]);
  if (key === panelKey) return;
  panelKey = key;
  // The picks, each unpicked by clicking it (or its line again).
  picksEl.replaceChildren();
  for (const p of picks) {
    const row = document.createElement("div");
    row.className = "pick";
    row.title = "Click to remove";
    row.innerHTML = `<span>${esc(p.info)}</span><span class="x">×</span>`;
    row.addEventListener("click", () => {
      choose(p);
    });
    picksEl.appendChild(row);
  }
  if (picks.length) {
    const hint = document.createElement("div");
    hint.className = "pick-hint";
    hint.textContent = "Click more lines or stations to narrow down, the background to clear.";
    picksEl.appendChild(hint);
  }
  // Without picks, the server's best connections; with picks, the best passing them all.
  const list = candidates ? candidates.chains : listed;
  if (pinned !== null) {
    panelTitle.textContent = "Selected connection";
    const c = item(D.chains, pinned);
    const d = detailOf(pinned);
    let html = list.length > 1 ? `<span class="back" id="back">← all ${String(list.length)} connections</span>` : "";
    const route = routeOf(pinned);
    html += `<b>${esc(c.header)}</b>\n${esc(route).replaceAll(" ‖", "\n‖").replaceAll("‖ ", "‖\n")}`;
    // Every change, also one nothing goes from within the window if missed: the riskiest.
    let next = 0;
    for (const ch of d?.changes ?? []) {
      html += `\n\n<span class="fb">If the change at ${esc(ch.at)} is missed:</span>`;
      if (ch.fallbacks === 0) html += `\n<span class="fb">nothing within ${esc(duration(WINDOW))}</span>`;
      for (const f of (d?.fallbacks ?? []).slice(next, next + ch.fallbacks))
        html += `\n<span class="fb">• ${esc(f.line)} · arrive ${esc(f.arrive)}</span>`;
      next += ch.fallbacks;
    }
    details.innerHTML = html;
    document.getElementById("back")?.addEventListener("click", () => {
      pinned = null;
      refresh();
    });
    return;
  }
  const n = String(list.length);
  panelTitle.textContent = candidates
    ? (picks.length > 1 ? `${n} best connections pass all ${String(picks.length)}` : `${n} best connections pass it`) +
      (candidates.complete ? "" : " (search cut short)")
    : `${n} best connections`;
  details.replaceChildren();
  // The first ones: the rest takes picks to narrow down, not scrolling.
  const shown = list.slice(0, MAX_LISTED);
  want(shown);
  // Feasible ones come first: the missed ones get a label above them.
  let labelled = false;
  for (const i of shown) {
    const c = item(D.chains, i);
    if (c.missed && !labelled) {
      labelled = true;
      const label = document.createElement("div");
      label.className = "missed-label";
      label.textContent = `Only if a train waits: a change missed by up to ${duration(D.limits.missedBy)} ✗`;
      details.appendChild(label);
    }
    const row = document.createElement("div");
    row.className = "candidate";
    const route = routeOf(i);
    // Found through the picks: not among the best overall.
    const note = i < LISTED ? "" : ` <span class="unlisted">· beaten overall</span>`;
    row.innerHTML = `<b>${esc(c.header)}</b>${note}<div class="route">${esc(route)}</div>`;
    row.addEventListener("mouseenter", () => {
      preview = i;
      refresh();
    });
    row.addEventListener("mouseleave", () => {
      preview = null;
      refresh();
    });
    row.addEventListener("click", () => {
      preview = null;
      pinned = i;
      refresh();
    });
    details.appendChild(row);
  }
  const more = list.length - shown.length;
  if (more > 0) {
    const note = document.createElement("div");
    note.className = "pick-hint";
    note.textContent = `… and ${String(more)} more: click lines or stations to narrow down.`;
    details.appendChild(note);
  }
}

document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  clearPicks();
  refresh();
});

buildModel();
new ResizeObserver(render).observe(plotEl);

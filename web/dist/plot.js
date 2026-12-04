// decode.ts
class DecodeError extends Error {
}
function fail(path, expected) {
  throw new DecodeError(`${path}: expected ${expected}`);
}
function toJson(value) {
  if (value === null || typeof value === "string" || typeof value === "number" || typeof value === "boolean") {
    return value;
  }
  if (Array.isArray(value))
    return value.map((x) => toJson(x));
  if (typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, x]) => [key, toJson(x)]));
  }
  return fail("$", "JSON");
}
function parseJson(text) {
  const value = JSON.parse(text);
  return toJson(value);
}
var isArray = (value) => Array.isArray(value);
var isObject = (value) => typeof value === "object" && value !== null && !isArray(value);
var string = (v, path) => typeof v === "string" ? v : fail(path, "a string");
var number = (v, path) => typeof v === "number" ? v : fail(path, "a number");
var boolean = (v, path) => typeof v === "boolean" ? v : fail(path, "a boolean");
var nullable = (decode) => (v, path) => v === null ? null : decode(v, path);
var array = (decode) => (v, path) => isArray(v) ? v.map((x, i) => decode(x, `${path}[${String(i)}]`)) : fail(path, "an array");
var pair = (first, second) => (v, path) => {
  if (!isArray(v) || v.length !== 2)
    return fail(path, "a pair");
  const [a, b] = v;
  if (a === undefined || b === undefined)
    return fail(path, "a pair");
  return [first(a, `${path}[0]`), second(b, `${path}[1]`)];
};
var oneOf = (...options) => (v, path) => options.find((o) => o === v) ?? fail(path, `one of ${options.join(", ")}`);
var object = (v, path) => isObject(v) ? v : fail(path, "an object");
function field(o, name, decode, path) {
  const v = Object.hasOwn(o, name) ? o[name] : undefined;
  return v === undefined ? fail(`${path}.${name}`, "a value") : decode(v, `${path}.${name}`);
}
var record = (decode) => (v, path) => {
  const o = object(v, path);
  return Object.fromEntries(Object.entries(o).map(([key, x]) => [key, decode(x, `${path}.${key}`)]));
};

// util.ts
function item(xs, i) {
  const x = xs[i];
  if (x === undefined)
    throw new Error(`index ${String(i)} out of range`);
  return x;
}
function entry(m, k, make) {
  let v = m.get(k);
  if (v === undefined) {
    v = make();
    m.set(k, v);
  }
  return v;
}

// data.ts
var kinds = ["ride", "wait", "walk"];
var decodeMetric = (v, path) => {
  const o = object(v, path);
  return {
    id: field(o, "id", string, path),
    unit: field(o, "unit", string, path),
    description: field(o, "description", string, path),
    heights: field(o, "heights", array(nullable(number)), path)
  };
};
var decodePiece = (v, path) => {
  const o = object(v, path);
  return {
    kind: field(o, "kind", oneOf(...kinds), path),
    info: field(o, "info", string, path),
    warn: field(o, "warn", boolean, path),
    trip: field(o, "trip", nullable(number), path),
    pts: field(o, "pts", array(pair(number, number)), path),
    skips: field(o, "skips", array(number), path),
    setdowns: field(o, "setdowns", array(number), path),
    span: field(o, "span", nullable(pair(number, number)), path)
  };
};
var decodeData = (v, path) => {
  const o = object(v, path);
  return {
    title: field(o, "title", string, path),
    subtitle: field(o, "subtitle", string, path),
    about: field(o, "about", array(string), path),
    back: field(o, "back", nullable(string), path),
    tz: field(o, "tz", string, path),
    metrics: field(o, "metrics", array(decodeMetric), path),
    metric: field(o, "metric", number, path),
    stations: field(o, "stations", array(number), path),
    names: field(o, "names", array(string), path),
    trips: field(o, "trips", array(string), path),
    pieces: field(o, "pieces", array(decodePiece), path),
    network: field(o, "network", array(number), path),
    limits: field(o, "limits", (l, p) => {
      const ol = object(l, p);
      const n = (name) => field(ol, name, number, p);
      return {
        origin: n("origin"),
        destination: n("destination"),
        depart_from: n("depart_from"),
        depart_until: n("depart_until"),
        max_duration: n("max_duration"),
        max_changes: n("max_changes"),
        missed_by: n("missed_by"),
        min_transfer: n("min_transfer"),
        lower_bound: field(ol, "lower_bound", nullable(array(nullable(number))), p)
      };
    }, path)
  };
};
function load(data) {
  const { pieces: rawPieces, limits: l, ...rest } = data;
  const limits = {
    origin: l.origin,
    destination: l.destination,
    from: l.depart_from * 60000,
    until: l.depart_until * 60000,
    maxDuration: l.max_duration * 60000,
    maxChanges: l.max_changes,
    missedBy: l.missed_by * 60000,
    minTransfer: l.min_transfer * 60000,
    lowerBound: l.lower_bound?.map((s) => s === null ? -Infinity : s * 1000) ?? null
  };
  const pieces = rawPieces.map(({ kind, info, warn, trip, pts, skips, setdowns, span }) => ({
    kind,
    info,
    warn,
    trip,
    raw: pts.map(([m, s]) => [m * 60000, s]),
    skips,
    setdowns,
    span,
    pts: []
  }));
  return { ...rest, limits, pieces, chains: [], details: new Map };
}
function applyHeights(plot, metric) {
  const heights = item(plot.metrics, metric).heights;
  for (const p of plot.pieces)
    p.pts = p.raw.flatMap(([t, s]) => {
      const h = heights[s] ?? null;
      return h === null ? [] : [[t, h, s]];
    });
  return plot.stations.flatMap((s) => {
    const h = heights[s] ?? null;
    return h === null ? [] : [{ i: s, name: item(plot.names, s), y: h }];
  }).sort((a, b) => b.y - a.y || a.name.localeCompare(b.name));
}
function extent(plot) {
  const full = { t0: Infinity, t1: -Infinity, y0: 0, y1: 0 };
  for (const i of plot.network)
    for (const [t, v] of item(plot.pieces, i).pts) {
      full.t0 = Math.min(full.t0, t);
      full.t1 = Math.max(full.t1, t);
      full.y1 = Math.max(full.y1, v);
    }
  full.t0 -= 10 * 60000;
  full.t1 += 10 * 60000;
  return full;
}

// dom.ts
function byId(id, type) {
  const element = document.getElementById(id);
  if (!(element instanceof type))
    throw new Error(`#${id} missing`);
  return element;
}

// geometry.ts
function clipLine(pts, from, to) {
  if (from === -Infinity && to === Infinity)
    return pts;
  const at = (a, b, t) => [t, a[1] + (b[1] - a[1]) * (t - a[0]) / (b[0] - a[0]), a[2]];
  const cut = [];
  const push = (q) => {
    const l = cut[cut.length - 1];
    if (l?.[0] !== q[0] || l[1] !== q[1])
      cut.push(q);
  };
  for (let k = 1;k < pts.length; k++) {
    const a = item(pts, k - 1), b = item(pts, k);
    if (b[0] < from || a[0] > to)
      continue;
    if (a[0] === b[0]) {
      push(a);
      push(b);
      continue;
    }
    push(at(a, b, Math.max(a[0], from)));
    push(at(a, b, Math.min(b[0], to)));
  }
  return cut;
}
var MIN_T = 10 * 60000;
function clampDomain(dom, full) {
  let { t0, t1, y0, y1 } = dom;
  const minY = (full.y1 - full.y0) / 200;
  if (t1 - t0 < MIN_T) {
    const c = (t0 + t1) / 2;
    t0 = c - MIN_T / 2;
    t1 = c + MIN_T / 2;
  }
  if (y1 - y0 < minY) {
    const c = (y0 + y1) / 2;
    y0 = c - minY / 2;
    y1 = c + minY / 2;
  }
  const span = (lo, hi, a, b) => {
    if (hi - lo > b - a)
      return [a, b];
    if (lo < a)
      return [a, a + hi - lo];
    if (hi > b)
      return [b - (hi - lo), b];
    return [lo, hi];
  };
  [t0, t1] = span(t0, t1, full.t0, full.t1);
  [y0, y1] = span(y0, y1, full.y0, full.y1);
  return { t0, t1, y0, y1 };
}
function zoom(dom, full, { fx, fy }, k, { time, height }) {
  let { t0, t1, y0, y1 } = dom;
  if (time) {
    const at = t0 + fx * (t1 - t0);
    [t0, t1] = [at - (at - t0) * k, at + (t1 - at) * k];
  }
  if (height) {
    const at = y1 - fy * (y1 - y0);
    [y0, y1] = [at - (at - y0) * k, at + (y1 - at) * k];
  }
  return clampDomain({ t0, t1, y0, y1 }, full);
}
function pan(start, full, dx, dy, { W, H, m }) {
  const dt = dx / (W - m.l - m.r) * (start.t1 - start.t0);
  const dv = dy / (H - m.t - m.b) * (start.y1 - start.y0);
  return clampDomain({ t0: start.t0 - dt, t1: start.t1 - dt, y0: start.y0 + dv, y1: start.y1 + dv }, full);
}
var PINCH_MIN = 40;
function pinch(start, full, from, to, g) {
  const mid = ([a, b]) => ({ x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });
  const k = (was, now) => Math.abs(was) < PINCH_MIN || Math.abs(now) < PINCH_MIN ? 1 : Math.abs(was) / Math.abs(now);
  const [m0, m1] = [mid(from), mid(to)];
  const at = { fx: (m0.x - g.m.l) / (g.W - g.m.l - g.m.r), fy: (m0.y - g.m.t) / (g.H - g.m.t - g.m.b) };
  const kt = k(from[1].x - from[0].x, to[1].x - to[0].x);
  const ky = k(from[1].y - from[0].y, to[1].y - to[0].y);
  const zoomed = zoom(zoom(start, full, at, kt, { time: true, height: false }), full, at, ky, {
    time: false,
    height: true
  });
  return pan(zoomed, full, m1.x - m0.x, m1.y - m0.y, g);
}
var TICK_STEPS = [5, 10, 15, 30, 60, 120, 180, 360].map((mins) => mins * 60000);
var TICK_WIDTH = 50;
function tickStep(span, width) {
  const most = Math.min(12, Math.max(2, Math.floor(width / TICK_WIDTH)));
  return TICK_STEPS.find((s) => span / s <= most) ?? item(TICK_STEPS, TICK_STEPS.length - 1);
}
function spreadLabels(ys, gap, bottom) {
  const at = [...ys];
  for (let k = 1;k < at.length; k++)
    at[k] = Math.max(item(at, k), item(at, k - 1) + gap);
  const lastAt = at[at.length - 1];
  if (lastAt !== undefined && lastAt > bottom) {
    at[at.length - 1] = bottom;
    for (let k = at.length - 2;k >= 0; k--)
      at[k] = Math.min(item(at, k), item(at, k + 1) - gap);
  }
  return at;
}
function distanceToLine(px, py, p) {
  let best = Infinity;
  for (let k = 0;k < p.length; k++) {
    const a = item(p, k), b = item(p, Math.min(k + 1, p.length - 1));
    const dx = b.x - a.x, dy = b.y - a.y, len = dx * dx + dy * dy;
    const u = len ? Math.max(0, Math.min(1, ((px - a.x) * dx + (py - a.y) * dy) / len)) : 0;
    best = Math.min(best, Math.hypot(px - a.x - u * dx, py - a.y - u * dy));
  }
  return best;
}

// connections.ts
function duration(ms) {
  const m = Math.round(ms / 60000);
  return m >= 60 ? `${String(Math.floor(m / 60))}h${String(m % 60).padStart(2, "0")}` : `${String(m)}m`;
}
function buffer(ms, minTransfer) {
  if (ms < 0)
    return `missed ${duration(-ms)}✗`;
  return `${duration(ms)}${ms < minTransfer ? "⚠" : ""}`;
}
var trainName = (trip) => trip.split(" → ")[0] ?? trip;
function signature(steps) {
  return steps.map((s) => {
    if (s.kind === "walk")
      return `w${String(s.from)}>${String(s.to)}@${String(s.start)}`;
    const a = s.calls[0], b = s.calls[s.calls.length - 1];
    return `${String(s.trip)}:${String(a?.station)}@${String(a?.dep)}>${String(b?.station)}@${String(b?.arr)}`;
  }).join(" ");
}
function header(c, minTransfer, clock) {
  const min = c.slack === null ? "direct" : `min ${buffer(c.slack, minTransfer)}`;
  return `${clock(c.departure)} → ${clock(c.arrival)}  ${duration(c.arrival - c.departure)}  ${String(c.changes)}×  ${min}`;
}
var inListOrder = (chains, keyOf) => chains.map((i) => [keyOf(i), i]).sort(([a, i], [b, j]) => Number(a.missed) - Number(b.missed) || a.departure - b.departure || a.arrival - b.arrival || i - j).map(([, i]) => i);
function route(c, names, trips, minTransfer, clock, rejoin = null, start = null) {
  const name = (s) => item(names, s);
  const rides = c.steps.flatMap((s, i) => s.kind === "ride" ? [i] : []);
  const [first, final] = [rides[0] ?? 0, rides[rides.length - 1] ?? 0];
  const walking = (s) => `walk ${duration(s.end - s.start)} to ${name(s.to)}`;
  const walks = (steps) => steps.flatMap((s) => s.kind === "walk" ? [walking(s)] : []);
  const parts = [];
  let last = null;
  let walked = 0;
  let now = -Infinity;
  let after = 0;
  for (const [i, s] of c.steps.entries()) {
    if (s.kind === "walk") {
      if (i === rejoin) {
        parts.push(...walks(c.steps.slice(after, i)), `${walking(s)} (back on plan)`);
        return parts.join(" ");
      }
      walked += s.end - s.start;
      now = Math.max(now, s.end);
      continue;
    }
    if (i === first)
      parts.push(...walks(c.steps.slice(0, i)));
    const a = item(s.calls, 0), b = item(s.calls, s.calls.length - 1);
    if (a.dep === null || b.arr === null)
      continue;
    let from = "";
    if (last !== null) {
      const walk = walked > 0 ? ` walk ${duration(walked)}` : "";
      parts.push(`‖${buffer(a.dep - now, minTransfer)}${walk}‖`);
      if (name(a.station) !== name(last[0]))
        from = ` ${name(a.station)}`;
    } else if (start !== null && c.steps[0]?.kind === "ride" && name(a.station) !== name(start)) {
      from = ` ${name(a.station)}`;
    }
    if (i === rejoin) {
      parts.push(`${clock(a.dep)}${from} ${trainName(item(trips, s.trip))} (back on plan)`);
      return parts.join(" ");
    }
    parts.push(`${clock(a.dep)}${from} ${trainName(item(trips, s.trip))} → ${clock(b.arr)} ${name(b.station)}`);
    last = [b.station, b.arr];
    now = Math.max(now, b.arr);
    walked = 0;
    after = i + 1;
  }
  parts.push(...walks(c.steps.slice(final + 1)));
  return parts.join(" ");
}
function piecesOf(c, names, trips, minTransfer, clock, fallback = null) {
  const name = (s) => item(names, s);
  const out = [];
  let here = fallback?.start ?? null;
  let now = here?.[1] ?? -Infinity;
  let ride = 0;
  for (const [i, s] of c.steps.entries()) {
    if (s.kind === "walk") {
      if (i === fallback?.until)
        break;
      const start = here === null ? s.start : here[1];
      const end = start + s.end - s.start;
      out.push({
        kind: "walk",
        info: `walk ${duration(s.end - s.start)} to ${name(s.to)}`,
        warn: false,
        trip: null,
        raw: [
          [start, s.from],
          [end, s.to]
        ]
      });
      if (here !== null) {
        here = [s.to, end];
        now = Math.max(now, end);
      }
      continue;
    }
    const a = s.calls[0], b = s.calls[s.calls.length - 1];
    if (!a || !b || a.dep === null || b.arr === null)
      continue;
    if (here !== null) {
      const wait = a.dep - now;
      const missed = ride === 0;
      out.push({
        kind: "wait",
        info: missed ? `${duration(wait)} at ${name(a.station)} after the missed train` : `${buffer(wait, minTransfer)} at ${name(a.station)}`,
        warn: !missed && wait < minTransfer,
        trip: null,
        raw: [
          [Math.min(here[1], a.dep), a.station],
          [Math.max(here[1], a.dep), a.station]
        ]
      });
    }
    if (i === fallback?.until)
      break;
    const raw = [];
    s.calls.forEach((call, k) => {
      if (k > 0 && call.arr !== null)
        raw.push([call.arr, call.station]);
      if (k < s.calls.length - 1 && call.dep !== null)
        raw.push([call.dep, call.station]);
    });
    out.push({
      kind: "ride",
      info: `${item(trips, s.trip)} · ${clock(a.dep)} ${name(a.station)} → ${clock(b.arr)} ${name(b.station)}`,
      warn: false,
      trip: s.trip,
      raw
    });
    here = [b.station, b.arr];
    now = Math.max(now, b.arr);
    ride++;
  }
  return out;
}

// model.ts
function boardAt(s) {
  const t = item(s.calls, 0).dep;
  if (t === null)
    throw new Error("a ride leaves where it is boarded");
  return t;
}
function alightAt(s) {
  const t = item(s.calls, s.calls.length - 1).arr;
  if (t === null)
    throw new Error("a ride arrives where it is left");
  return t;
}
var ENOUGH_BUFFER = 90 * 60000;
function callsOf(raw) {
  const calls = [];
  for (const [t, s] of raw) {
    const last = calls[calls.length - 1];
    if (last?.station === s)
      last.dep = t;
    else
      calls.push({ station: s, arr: t, dep: t });
  }
  const first = calls[0], end = calls[calls.length - 1];
  if (first)
    first.arr = null;
  if (end)
    end.dep = null;
  return calls;
}

// raptor.ts
var NONE = new Map;
var since = (b) => Math.max(b.arr, b.plan);
var capped = (slack) => Math.min(slack ?? ENOUGH_BUFFER, ENOUGH_BUFFER);
function beats(a, b) {
  const [x, y] = [
    [a.departure, a.arrival, a.changes, capped(a.slack)],
    [b.departure, b.arrival, b.changes, capped(b.slack)]
  ];
  return x.some((v, k) => v !== y[k]) && x[0] >= y[0] && x[1] <= y[1] && x[2] <= y[2] && x[3] >= y[3];
}
function noWorse(a, b) {
  return a.departure >= b.departure && a.arrival <= b.arrival && a.changes <= b.changes && capped(a.slack) >= capped(b.slack) && (a.back?.since ?? Infinity) <= (b.back?.since ?? Infinity);
}
var covers = (a, b) => (a & b) === b;
function dominates(a, b, timed) {
  return a.dep >= b.dep && (covers(b.met, timed) && b.rides > 0 ? a.arr <= b.arr : a.arr === b.arr) && a.now <= b.now && a.rides <= b.rides && capped(a.slack) >= capped(b.slack) && covers(a.met, b.met) && a.cues === b.cues && backs(a.back, b.back);
}
function backs(a, b) {
  if (b === null)
    return true;
  if (a?.at !== b.at)
    return false;
  return a.arr <= b.arr && a.plan <= b.plan;
}
var same = (a, b) => a.dep === b.dep && a.arr === b.arr && a.now === b.now && a.rides === b.rides && capped(a.slack) === capped(b.slack) && a.met === b.met && a.cues === b.cues && (a.back === b.back || a.back !== null && b.back !== null && a.back.at === b.back.at && a.back.arr === b.back.arr && a.back.plan === b.back.plan);
function joinedRuns(pieces, network) {
  const byTrip = new Map;
  for (const p of network.map((pi) => item(pieces, pi))) {
    if (p.trip === null)
      continue;
    const calls = callsOf(p.raw);
    const at = (points) => {
      const out = new Set;
      let call = -1;
      p.raw.forEach(([, s], i) => {
        if (p.raw[i - 1]?.[1] !== s)
          call++;
        if (points.includes(i))
          out.add(call);
      });
      return out;
    };
    const list = byTrip.get(p.trip) ?? [];
    byTrip.set(p.trip, list);
    list.push({ span: p.span, run: { trip: p.trip, calls, skips: at(p.skips), setdowns: at(p.setdowns) } });
  }
  const runs = [];
  for (const list of byTrip.values()) {
    list.sort((a, b) => (a.span?.[0] ?? 0) - (b.span?.[0] ?? 0));
    let current = null;
    for (const next of list) {
      const end = current?.span?.[1];
      if (current && end !== undefined && end === next.span?.[0]) {
        const n = current.run.calls.length - 1;
        const joint = { ...item(current.run.calls, n), dep: item(next.run.calls, 0).dep };
        current.run = {
          trip: current.run.trip,
          calls: [...current.run.calls.slice(0, n), joint, ...next.run.calls.slice(1)],
          skips: new Set([...current.run.skips, ...[...next.run.skips].map((k) => k + n)]),
          setdowns: new Set([
            ...[...current.run.setdowns].filter((k) => k !== n),
            ...[...next.run.setdowns].map((k) => k + n)
          ])
        };
        current.span = [current.span?.[0] ?? 0, next.span[1]];
      } else {
        if (current)
          runs.push(current.run);
        current = { span: next.span, run: next.run };
      }
    }
    if (current)
      runs.push(current.run);
  }
  return runs;
}
function bestConnections(pieces, network, limits, needs, { rideFirst = false, plan = [], missed } = {}) {
  const runs = joinedRuns(pieces, network);
  const walks = new Map;
  for (const p of network.map((pi) => item(pieces, pi))) {
    if (p.kind !== "walk")
      continue;
    const [a, b] = [item(p.raw, 0), item(p.raw, p.raw.length - 1)];
    const from = walks.get(a[1]) ?? new Map;
    walks.set(a[1], from);
    from.set(b[1], Math.min(from.get(b[1]) ?? Infinity, b[0] - a[0]));
  }
  const { origin, destination, missedBy, maxDuration, maxChanges, lowerBound: lb } = limits;
  const bit = (k) => 1 << k;
  const all = (1 << needs.length) - 1;
  const atStation = (s) => needs.reduce((m, n, k) => n.kind === "station" && n.station === s ? m | bit(k) : m, 0);
  const staying = (s, from, to) => needs.reduce((m, n, k) => n.kind === "stay" && n.station === s && from <= n.at && n.at <= to ? m | bit(k) : m, 0);
  const stretch = (trip, a, b) => needs.reduce((m, n, k) => n.kind === "ride" && n.trip === trip && n.from === a.station && n.at === a.dep && n.to === b.station && n.until === b.arr ? m | bit(k) : m, 0);
  const walking = (from, to, start2) => needs.reduce((m, n, k) => n.kind === "walk" && n.from === from && n.to === to && n.at === start2 ? m | bit(k) : m, 0);
  const timedAt = new Map;
  const walkedFrom = new Map;
  for (const [from, tos] of walks)
    for (const to of tos.keys())
      entry(walkedFrom, to, () => []).push(from);
  needs.forEach((n, k) => {
    if (n.kind !== "walk" && n.kind !== "stay")
      return;
    const at = n.kind === "walk" ? n.from : n.station;
    const seen = new Set([at]);
    for (const queue = [at];queue.length > 0; ) {
      const s = item(queue, queue.length - 1);
      queue.pop();
      timedAt.set(s, (timedAt.get(s) ?? 0) | bit(k));
      for (const f of walkedFrom.get(s) ?? []) {
        if (seen.has(f))
          continue;
        seen.add(f);
        queue.push(f);
      }
    }
  });
  const timedFor = (l) => timedAt.get(l.station) ?? 0;
  const bags = new Map;
  const keep = (l) => {
    const bag = bags.get(l.station) ?? [];
    if (bag.some((o) => dominates(o, l, timedFor(l)) && !same(o, l)))
      return false;
    bags.set(l.station, bag.filter((o) => !(dominates(l, o, timedFor(o)) && !same(l, o))));
    bags.get(l.station)?.push(l);
    return true;
  };
  const arrived = [];
  const rideOf = (run, from, to) => {
    const calls = run.calls.slice(from, to + 1);
    return {
      kind: "ride",
      trip: run.trip,
      calls,
      passes: calls.flatMap((_, k) => run.skips.has(from + k) ? [k] : [])
    };
  };
  const planAt = plan.flatMap((s, k) => [
    ...k === 0 ? [s.kind === "walk" ? s.start : boardAt(s)] : [],
    s.kind === "walk" ? s.end : alightAt(s)
  ]);
  const walkBack = (l, to, at) => {
    const walksOn = (k2) => {
      const s2 = plan[k2];
      return s2?.kind === "walk" && s2.from === l.station && s2.to === to;
    };
    if (l.back && walksOn(l.back.at))
      return { ...l.back, at: l.back.at + 1 };
    const k = plan.findIndex((_, k2) => walksOn(k2));
    const s = plan[k];
    return s?.kind === "walk" && at <= s.start ? { at: k + 1, arr: l.arr, plan: s.start, from: k } : null;
  };
  const legs = runs.map((run) => plan.flatMap((s, k) => {
    if (s.kind !== "ride" || s.trip !== run.trip)
      return [];
    const [a, b] = [item(s.calls, 0), item(s.calls, s.calls.length - 1)];
    const on = run.calls.findIndex((c) => c.station === a.station && c.dep === a.dep);
    const off = run.calls.findIndex((c) => c.station === b.station && c.arr === b.arr);
    return [{ k, on, off }];
  }));
  const boardBacks = (run, rides, j, here, kept) => rides.flatMap(({ k, on, off }) => {
    const met = j === on ? kept?.at === k ? kept : { at: k, arr: here, plan: item(planAt, k), from: k } : j < on ? { at: k, arr: item(run.calls, on).arr ?? here, plan: item(planAt, k), from: k } : { at: k, arr: here, plan: item(run.calls, j).arr ?? here, from: k };
    return [[off, { ...met, at: k + 1 }]];
  });
  const cue = (cues, at, b) => covers(cues.get(at) ?? 0, b) ? cues : new Map(cues).set(at, (cues.get(at) ?? 0) | b);
  const cued = (cues, from, to, start2, end) => needs.reduce((c, n, k) => {
    if (n.kind === "walk" && n.from === from && n.to === to)
      return cue(c, n.at - start2, bit(k));
    if (n.kind === "stay" && n.station === to)
      return cue(c, n.at - end, bit(k));
    return c;
  }, cues);
  const walkOn = (from) => {
    const walked = [];
    const on = (l) => {
      for (const [to, d] of walks.get(l.station) ?? []) {
        const end = l.arr + d;
        if (end > l.dep + maxDuration || to === origin || to === destination && l.rides === 0)
          continue;
        const label = {
          dep: l.dep,
          arr: end,
          now: Math.max(l.now, end),
          rides: l.rides,
          slack: l.slack,
          ...l.rides > 0 ? {
            met: l.met | staying(l.station, l.arr, l.arr) | walking(l.station, to, l.arr) | atStation(to),
            cues: l.cues,
            back: walkBack(l, to, l.arr)
          } : {
            met: l.met | atStation(to),
            cues: cued(l.cues, l.station, to, l.arr, end),
            back: walkBack(l, to, -Infinity)
          },
          station: to,
          step: { kind: "walk", from: l.station, to, start: l.arr, end },
          prev: l
        };
        if (bags.get(to)?.some((o) => dominates(o, label, timedFor(label))) || !keep(label))
          continue;
        if (to === destination)
          arrived.push(label);
        else
          walked.push(label);
      }
    };
    from.forEach(on);
    for (const l of walked)
      on(l);
    return walked;
  };
  const start = {
    dep: 0,
    arr: 0,
    now: 0,
    rides: 0,
    slack: null,
    met: atStation(origin),
    cues: NONE,
    station: origin,
    step: null,
    prev: null,
    back: null
  };
  let fresh = rideFirst ? [start] : [start, ...walkOn([start])];
  for (let round = 1;round <= maxChanges + 1 && fresh.length > 0; round++) {
    const boarding = new Map;
    for (const l of fresh)
      (boarding.get(l.station) ?? boarding.set(l.station, []).get(l.station))?.push(l);
    const next = [];
    for (const [r, run] of runs.entries()) {
      let aboard = [];
      const onPlan = item(legs, r);
      run.calls.forEach((c, j) => {
        if (aboard.length) {
          const prev = item(run.calls, j - 1);
          const arr = c.arr;
          if (arr === null || c.station === origin)
            aboard = [];
          else
            aboard = aboard.filter((a) => arr >= a.boarded && arr <= a.dep + maxDuration);
          const passed = run.skips.has(j);
          for (const a of aboard) {
            a.met |= stretch(run.trip, prev, c);
            if (!passed)
              a.met |= atStation(c.station);
          }
          for (const a of aboard) {
            if (passed || arr === null)
              continue;
            if (lb !== null && !((lb[c.station] ?? Infinity) < a.bound))
              continue;
            const step = rideOf(run, a.board, j);
            const back = a.backs.find(([call]) => call === j)?.[1] ?? null;
            const label = {
              dep: a.dep,
              arr,
              now: Math.max(a.now, arr),
              rides: round,
              slack: a.slack,
              met: a.met,
              cues: NONE,
              station: c.station,
              step,
              prev: a.from,
              back
            };
            if (!keep(label))
              continue;
            if (c.station === destination)
              arrived.push(label);
            else
              next.push(label);
          }
          if (!passed && arr !== null && c.dep !== null)
            for (const a of aboard)
              a.met |= staying(c.station, arr, c.dep);
        }
        const boarded = c.dep;
        if (boarded === null || run.skips.has(j) || run.setdowns.has(j))
          return;
        for (const l of boarding.get(c.station) ?? []) {
          let dep, now, slack, met, here, kept;
          if (l.rides === 0) {
            const out = boarded - l.arr;
            if (out < limits.from || out > limits.until)
              continue;
            dep = out;
            now = boarded;
            slack = null;
            met = l.met | (l.cues.get(out) ?? 0);
            here = boarded;
            const there = out + (l.back?.arr ?? 0);
            kept = l.back && there <= l.back.plan ? { ...l.back, arr: there } : null;
          } else {
            if (boarded < l.now - missedBy)
              continue;
            dep = l.dep;
            now = l.now;
            slack = Math.min(l.slack ?? Infinity, boarded - l.now);
            met = l.met | staying(l.station, Math.min(l.arr, boarded), Math.max(l.arr, boarded));
            here = l.arr;
            kept = l.back;
          }
          if (missed?.trip === run.trip && (boarded <= boardAt(missed) || boarded < now))
            continue;
          met |= atStation(c.station);
          const bound = lb === null ? Infinity : lb[c.station] ?? -Infinity;
          const backs2 = boardBacks(run, onPlan, j, here, kept);
          aboard.push({ from: l, board: j, boarded, dep, now, slack, met, bound, backs: backs2 });
        }
      });
    }
    fresh = [...next, ...walkOn(next)].filter((l) => bags.get(l.station)?.includes(l));
  }
  const done = (bags.get(destination) ?? []).filter((l) => arrived.includes(l) && covers(l.met, all));
  const backSince = (l) => l.back?.at === plan.length ? since(l.back) : Infinity;
  const key = (l) => [
    l.dep,
    l.arr,
    l.rides,
    capped(l.slack),
    backSince(l)
  ];
  const beaten = (b) => done.some((a) => {
    const [x, y] = [key(a), key(b)];
    return x.some((v, k) => v !== y[k]) && x[0] >= y[0] && x[1] <= y[1] && x[2] <= y[2] && x[3] >= y[3] && x[4] <= y[4];
  });
  const found = done.filter((l) => !beaten(l)).map((l) => connection(l));
  found.sort((a, b) => b.departure - a.departure || a.arrival - b.arrival);
  return found;
  function connection(l) {
    const steps = [];
    for (let at = l;at?.step; at = at.prev)
      steps.unshift(at.step);
    for (const [i, s] of steps.entries()) {
      if (s.kind === "ride")
        break;
      steps[i] = { ...s, start: l.dep + s.start, end: l.dep + s.end };
    }
    const back = l.back?.at === plan.length ? { since: since(l.back), step: steps.length - plan.length + l.back.from } : null;
    return {
      steps,
      departure: l.dep,
      arrival: l.arr,
      changes: l.rides - 1,
      slack: l.slack,
      ...back && { back }
    };
  }
}

// fallback.ts
var WINDOW = 2 * 60 * 60000;
var EXTRA = 60 * 60000;
function transfers(c) {
  const out = [];
  let arrived = null;
  let now = -Infinity;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      now = Math.max(now, s.end);
      continue;
    }
    const board = item(s.calls, 0), alight = item(s.calls, s.calls.length - 1);
    if (arrived !== null && board.dep !== null)
      out.push({ station: arrived[0], arrival: arrived[1], departure: board.dep, ready: now });
    if (alight.arr !== null)
      now = Math.max(now, alight.arr);
    arrived = [alight.station, now];
  }
  return out;
}

class Fallbacks {
  ground;
  cache = new Map;
  constructor(ground) {
    this.ground = ground;
  }
  candidates(station, missed, ready, plan, rideFirst = false) {
    const after = Math.max(boardAt(missed) + 60000, ready);
    const key = `${String(station)}@${String(after)}${rideFirst ? " ride" : ""} ${signature(plan.steps)}`;
    const known = this.cache.get(key);
    if (known)
      return known;
    const g = this.ground;
    const limits = {
      ...g.limits,
      origin: station,
      from: after,
      until: after + WINDOW,
      maxDuration: Infinity,
      maxChanges: Infinity,
      lowerBound: null
    };
    const fastestWith = (missedBy) => Math.min(...bestConnections(g.pieces, g.network, { ...limits, missedBy }, [], { missed }).map((c) => c.arrival - c.departure));
    const made = fastestWith(0);
    const fastest = made === Infinity ? fastestWith(limits.missedBy) : made;
    const found = bestConnections(g.pieces, g.network, { ...limits, maxDuration: fastest + EXTRA }, [], {
      rideFirst,
      plan: plan.steps,
      missed
    });
    this.cache.set(key, found);
    return found;
  }
  forChange(plan, change) {
    const g = this.ground;
    const t = item(transfers(plan), change);
    const missed = item(plan.steps.filter((s) => s.kind === "ride"), change + 1);
    let found = this.candidates(t.station, missed, t.arrival, plan);
    const boardsAt = item(missed.calls, 0).station;
    if (boardsAt !== t.station) {
      const fromBoarding = this.candidates(boardsAt, missed, t.ready, plan, true).filter((c) => !ridesBack(c, found, t.station));
      found = once([...found, ...fromBoarding]);
    }
    const ranked = found.map((c) => {
      const { back, changes, slack, lands } = standing(c);
      const line = route(c, g.names, g.trips, g.limits.minTransfer, g.clock, back, t.station);
      return { c, back, changes, slack, lands, line, missed: slack < 0, since: c.back?.since ?? Infinity };
    });
    ranked.sort((a, b) => Number(a.missed) - Number(b.missed) || a.since - b.since || a.lands - b.lands || a.changes - b.changes || b.slack - a.slack || byText(a.line, b.line));
    return ranked.map((r) => {
      const first = r.c.steps[0];
      const there = first?.kind === "ride" && item(first.calls, 0).station !== t.station ? t.ready : t.arrival;
      const since2 = Math.max(t.departure, there);
      return {
        station: t.station,
        line: r.line,
        lands: r.lands,
        missed: r.missed,
        pieces: piecesOf(r.c, g.names, g.trips, g.limits.minTransfer, g.clock, {
          start: [t.station, since2],
          until: r.back
        })
      };
    });
  }
}
var way = (steps) => signature(steps.map((s) => ({ ...s, start: 0, end: 0 })));
function ridesBack(c, listed, at) {
  const own = firstTrain(c)?.key;
  const others = listed.filter((l) => {
    const f = firstTrain(l);
    return f?.key !== own || f?.walked !== false;
  });
  const beaten = (steps) => {
    const on = goingOn(c, steps);
    return on !== null && others.some((l) => noWorse(l, on));
  };
  return c.steps.some((s, i) => {
    const rest = c.steps.slice(i + 1);
    if (s.kind === "walk")
      return s.to === at && beaten(rest);
    const through = s.calls.slice(1, -1).some((x, k) => x.station === at && !s.passes.includes(k + 1) && beaten([{ ...s, calls: s.calls.slice(k + 1) }, ...rest]));
    return through || item(s.calls, s.calls.length - 1).station === at && beaten(rest);
  });
}
function goingOn(c, steps) {
  const first = steps.findIndex((s) => s.kind === "ride");
  const ride = steps[first];
  if (ride?.kind !== "ride")
    return null;
  const walking = steps.slice(0, first).reduce((t, s) => t + (s.kind === "walk" ? s.end - s.start : 0), 0);
  return {
    departure: boardAt(ride) - walking,
    arrival: c.arrival,
    changes: steps.filter((s) => s.kind === "ride").length - 1,
    slack: Math.min(...transfers({ steps }).map((x) => x.departure - x.ready)),
    ...c.back && { back: c.back }
  };
}
function firstTrain(c) {
  const first = c.steps.findIndex((s) => s.kind === "ride");
  const ride = c.steps[first];
  if (ride?.kind !== "ride")
    return null;
  const end = item(ride.calls, ride.calls.length - 1);
  const key = `${String(ride.trip)}>${String(end.station)}@${String(end.arr)} ${way(c.steps.slice(first + 1))}`;
  return { key, board: ride.calls.length, walked: first > 0 };
}
function once(found) {
  const copies = found.flatMap((c) => {
    const f = firstTrain(c);
    return f ? [{ c, ...f }] : [];
  });
  copies.sort((a, b) => b.board - a.board);
  const direct = new Set(copies.filter((x) => !x.walked).map((x) => `${x.key}|${String(x.board)}`));
  const slots = new Set;
  return copies.filter((x) => {
    const slot = x.walked ? `${x.key}|${String(x.board)}` : x.key;
    if (slots.has(slot) || x.walked && direct.has(slot))
      return false;
    slots.add(slot);
    return true;
  }).map((x) => x.c);
}
function standing(c) {
  const slack = Math.min(...transfers(c).map((x) => x.departure - x.ready));
  return { back: c.back?.step ?? null, changes: c.changes, slack, lands: c.arrival };
}
var byText = (a, b) => a < b ? -1 : a > b ? 1 : 0;
var arrive = (lands, planned, clock) => `${clock(lands)} (+${duration(Math.max(0, lands - planned))})`;
var fallbackLines = (fallbacks, label, line) => {
  const missed = fallbacks.filter((f) => f.missed);
  const text = (f) => line(`• ${f.line} · arrive ${f.arrive}`, false);
  return fallbacks.filter((f) => !f.missed).map(text).join("") + (missed.length > 0 ? line(label, true) + missed.map(text).join("") : "");
};

// reach.ts
function inCalls(p, firsts) {
  const marked = new Set;
  let inside = false;
  p.raw.forEach(([t, s], i) => {
    if (p.raw[i - 1]?.[1] !== s)
      inside = firsts.includes(i);
    if (inside)
      marked.add(`${String(t)}:${String(s)}`);
  });
  return (x) => marked.has(`${String(x[0])}:${String(x[2])}`);
}
function callsAt(p) {
  const passed = inCalls(p, p.skips);
  return (x) => !passed(x);
}
function covers2(segments, lines, spot) {
  if ("piece" in spot) {
    const { piece, from, to } = spot;
    return segments.some(([pi, a, b]) => pi === piece && (from === to ? a <= from && from <= b : a < to && b > from));
  }
  const { station, t } = spot;
  return segments.some(([pi, a, b]) => {
    if (t < a || t > b)
      return false;
    const line = item(lines, pi), calls = callsAt(line);
    return line.pts.some((q, k) => {
      const p = line.pts[k - 1];
      return p?.[2] === station && q[2] === station && p[0] <= t && t <= q[0] && calls(p);
    });
  });
}
function stationsOf(segments, lines) {
  const out = new Set;
  for (const [pi, a, b] of segments) {
    const line = item(lines, pi), calls = callsAt(line);
    line.pts.forEach((q, k) => {
      const p = line.pts[k - 1];
      const near = a <= q[0] && q[0] <= b || p?.[2] === q[2] && p[0] <= b && a <= q[0];
      if (near && calls(q))
        out.add(q[2]);
    });
  }
  return out;
}
function runsOf(spans) {
  return mergeIntervals(spans.map((w) => [w.from, w.to]));
}
function mergeIntervals(list) {
  const runs = [];
  for (const [a, b] of [...list].sort((x, y) => x[0] - y[0])) {
    const last = runs[runs.length - 1];
    if (last && a <= last[1])
      last[1] = Math.max(last[1], b);
    else
      runs.push([a, b]);
  }
  return runs;
}
function stayAt(spans, from, to, time, y, s) {
  const t = Math.min(to, Math.max(from, time));
  const here = spans.filter((w) => w.from <= t && t <= w.to);
  return {
    t,
    here,
    pts: [
      [from, y, s],
      [to, y, s]
    ]
  };
}
function intersectReach(segmentLists) {
  const maps = segmentLists.map((list) => {
    const m = new Map;
    for (const [pi, a, b] of list)
      entry(m, pi, () => []).push([a, b]);
    return m;
  });
  const [head, ...rest] = maps;
  if (!head)
    return [];
  const out = [];
  for (const [pi, first] of head) {
    let cur = first;
    for (const m of rest) {
      const other = m.get(pi);
      if (!other) {
        cur = [];
        break;
      }
      const next = [];
      for (const [a, b] of cur)
        for (const [c, d] of other) {
          const lo = Math.max(a, c), hi = Math.min(b, d);
          if (lo <= hi)
            next.push([lo, hi]);
        }
      cur = next;
    }
    for (const [a, b] of cur)
      out.push([pi, a, b]);
  }
  return out;
}
function onStretch(r) {
  const [[t, , s]] = r.pts;
  return { at: [], back: r.stops[0] ? [[s, t]] : [], ride: { trip: r.trip, from: t, until: t } };
}
var atMost = (v, t) => v !== undefined && v <= t;
var atLeast = (v, t) => v !== undefined && v >= t;
function early(ea, foot, x, t) {
  if (atMost(ea.get(x), t))
    return;
  ea.set(x, t);
  for (const [y, d] of foot.get(x) ?? [])
    early(ea, foot, y, t + d);
}
function late(ld, footBack, x, t) {
  if (atLeast(ld.get(x), t))
    return;
  ld.set(x, t);
  for (const [y, d] of footBack.get(x) ?? [])
    late(ld, footBack, y, t - d);
}
var stretchKey = (trip, a, b) => `${String(trip)}:${String(a[0])}:${String(a[2])}:${String(b[0])}:${String(b[2])}`;
function network(pieces, base, chains) {
  const rides = new Map, waits = [], walks = new Map, stays = new Map;
  const walkKey = (p) => p.pts.map(([t, , s]) => `${String(s)}@${String(t)}`).join(">");
  const walkAt = new Map;
  const stay = (s, y, span) => {
    entry(stays, s, () => ({ y, spans: [] })).spans.push(span);
  };
  for (const pi of base) {
    const p = item(pieces, pi);
    if (p.trip !== null) {
      const stops = callsAt(p), setsDown = inCalls(p, p.setdowns);
      for (let k = 1;k < p.pts.length; k++) {
        const a = item(p.pts, k - 1), b = item(p.pts, k);
        const at = [stops(a) && !setsDown(a), stops(b)];
        rides.set(stretchKey(p.trip, a, b), { trip: p.trip, pts: [a, b], piece: pi, chains: new Set, stops: at });
        if (a[2] === b[2] && stops(a))
          stay(a[2], a[1], { from: a[0], to: b[0], trip: p.trip });
      }
    } else if (p.kind === "wait") {
      const first = p.pts[0], last = p.pts[p.pts.length - 1];
      if (!first || !last)
        continue;
      waits.push(pi);
      stay(first[2], first[1], { from: first[0], to: last[0] });
    } else {
      walks.set(pi, new Set);
      walkAt.set(walkKey(p), pi);
    }
  }
  const present = new Map, touching = new Map;
  chains.forEach((c, i) => {
    for (const pi of c.pieces) {
      const p = item(pieces, pi);
      const calls = callsAt(p);
      for (const q of p.pts)
        if (calls(q))
          entry(touching, q[2], () => new Set).add(i);
      if (p.trip !== null) {
        for (let k = 1;k < p.pts.length; k++) {
          const a = item(p.pts, k - 1), b = item(p.pts, k);
          rides.get(stretchKey(p.trip, a, b))?.chains.add(i);
          if (a[2] === b[2] && calls(a))
            entry(present, a[2], () => []).push({ from: a[0], to: b[0], chain: i });
        }
      } else if (p.kind === "wait") {
        const first = p.pts[0], last = p.pts[p.pts.length - 1];
        if (first && last)
          entry(present, first[2], () => []).push({ from: first[0], to: last[0], chain: i });
      } else {
        const w = walkAt.get(walkKey(p));
        if (w !== undefined)
          walks.get(w)?.add(i);
      }
    }
  });
  const chainsAt = (station, t) => [
    ...new Set((present.get(station) ?? []).filter((w) => w.from <= t && t <= w.to).map((w) => w.chain))
  ];
  const all = [...rides.values()];
  const groups = (key, later) => {
    const by = new Map;
    for (const r of all)
      entry(by, key(r), () => []).push(r);
    return [...by].sort((x, y) => later ? y[0] - x[0] : x[0] - y[0]).map(([, rs]) => rs);
  };
  const byDep = groups((r) => r.pts[0][0], false), byArr = groups((r) => r.pts[1][0], true);
  const foot = new Map, footBack = new Map;
  for (const pi of walks.keys()) {
    const p = item(pieces, pi);
    const a = p.pts[0], b = p.pts[p.pts.length - 1];
    if (!a || !b)
      continue;
    entry(foot, a[2], () => []).push([b[2], b[0] - a[0]]);
    entry(footBack, b[2], () => []).push([a[2], b[0] - a[0]]);
  }
  const reach = (src) => {
    const ea = new Map, ld = new Map;
    for (const [s, t] of src.at) {
      early(ea, foot, s, t);
      late(ld, footBack, s, t);
    }
    for (const [s, t] of src.back ?? [])
      late(ld, footBack, s, t);
    for (const [s, t] of src.fwd ?? [])
      early(ea, foot, s, t);
    const raw = new Map;
    const add = (pi, a, b) => {
      entry(raw, pi, () => []).push([a, b]);
    };
    const boarded = new Map(src.ride ? [[src.ride.trip, src.ride.from]] : []);
    const ahead = new Set, behind = new Set;
    for (const group of byDep) {
      for (let again = true;again; ) {
        again = false;
        for (const r of group) {
          const [a, b] = r.pts;
          const since2 = boarded.get(r.trip);
          if (ahead.has(r) || !(since2 !== undefined && a[0] >= since2 || r.stops[0] && atMost(ea.get(a[2]), a[0])))
            continue;
          boarded.set(r.trip, a[0]);
          const boarding = src.ride?.trip === r.trip && b[0] <= src.ride.from;
          if (!boarding && r.stops[1])
            early(ea, foot, b[2], b[0]);
          ahead.add(r);
          again ||= b[0] === a[0];
        }
      }
    }
    const alighted = new Map(src.ride ? [[src.ride.trip, src.ride.until]] : []);
    for (const group of byArr) {
      for (let again = true;again; ) {
        again = false;
        for (const r of group) {
          const [a, b] = r.pts;
          const until = alighted.get(r.trip);
          if (behind.has(r) || !(until !== undefined && b[0] <= until || r.stops[1] && atLeast(ld.get(b[2]), b[0])))
            continue;
          alighted.set(r.trip, b[0]);
          if (r.stops[0])
            late(ld, footBack, a[2], a[0]);
          behind.add(r);
          again ||= b[0] === a[0];
        }
      }
    }
    for (const r of new Set([...ahead, ...behind]))
      add(r.piece, r.pts[0][0], r.pts[1][0]);
    for (const pi of waits) {
      const p = item(pieces, pi);
      const first = p.pts[0], last = p.pts[p.pts.length - 1];
      if (!first || !last)
        continue;
      const [from, , s] = first, to = last[0];
      const there = ea.get(s), by = ld.get(s);
      if (there !== undefined && to >= there)
        add(pi, Math.max(from, there), to);
      if (by !== undefined && from <= by)
        add(pi, from, Math.min(to, by));
    }
    for (const pi of walks.keys()) {
      const p = item(pieces, pi);
      const a = p.pts[0], b = p.pts[p.pts.length - 1];
      if (!a || !b)
        continue;
      if (atMost(ea.get(a[2]), a[0]) || atLeast(ld.get(b[2]), b[0]))
        add(pi, a[0], b[0]);
    }
    const out = [];
    for (const [pi, list] of raw)
      for (const [a, b] of mergeIntervals(list))
        out.push([pi, a, b]);
    return out;
  };
  const leaving = new Map, arriving = new Map;
  const waitsAt = new Map;
  const mark = (m, s, t) => {
    entry(m, s, () => []).push(t);
  };
  for (const {
    pts: [a, b]
  } of all) {
    mark(leaving, a[2], a[0]);
    mark(arriving, b[2], b[0]);
  }
  for (const pi of [...waits, ...walks.keys()]) {
    const p = item(pieces, pi);
    const a = p.pts[0], b = p.pts[p.pts.length - 1];
    if (!a || !b)
      continue;
    const wait = p.kind === "wait";
    mark(leaving, a[2], wait ? b[0] : a[0]);
    mark(arriving, b[2], wait ? a[0] : b[0]);
    if (wait)
      entry(waitsAt, a[2], () => []).push([a[0], b[0]]);
  }
  const moment = (station, t) => {
    const ea = new Map, ld = new Map;
    early(ea, foot, station, t);
    late(ld, footBack, station, t);
    let ahead = 0, behind = 0;
    for (const [x, there] of ea)
      ahead += (leaving.get(x) ?? []).filter((v) => v >= there).length;
    for (const [x, by] of ld)
      behind += (arriving.get(x) ?? []).filter((v) => v <= by).length;
    const cut = [...ea].some(([x, there]) => (waitsAt.get(x) ?? []).some(([from, to]) => from < there && there <= to && !atLeast(ld.get(x), there))) || [...ld].some(([x, by]) => (waitsAt.get(x) ?? []).some(([from, to]) => from <= by && by < to && !atMost(ea.get(x), by)));
    return `${String(station)}:${String(ahead)}:${String(behind)}${cut ? `@${String(t)}` : ""}`;
  };
  return { rides: all, stays, waits, walks, chainsAt, touching, reach, moment };
}

// picks.ts
function narrow(picks) {
  if (picks.length === 0)
    return null;
  const reaches = picks.map((p) => p.reach).filter((r) => r !== null);
  const reach = reaches.length ? {
    key: picks.map((p) => p.reach?.key ?? p.id).join("|"),
    segments: intersectReach(reaches.map((r) => r.segments))
  } : null;
  const needs = picks.flatMap((p) => p.need === null ? [] : [p.need]);
  return { info: picks.map((p) => p.info).join(" + "), needs, reach };
}
function pinAfter(chains, pinned) {
  if (chains.length === 1)
    return item(chains, 0);
  return pinned !== null && chains.includes(pinned) ? pinned : null;
}
function toggle(picks, target) {
  return picks.some((p) => p.id === target.id) ? picks.filter((p) => p.id !== target.id) : [...picks, target];
}
function atHeights(picks, pieces, heights) {
  return picks.map((p) => {
    const spot = p.spot;
    if (spot !== undefined && "piece" in spot) {
      const { raw } = item(pieces, spot.piece);
      const call = (c) => raw.findIndex(([t, s]) => t === c?.[0] && s === c[1]);
      return { ...p, pts: stretch(raw, heights, call(p.raw[0]), call(p.raw[p.raw.length - 1])) };
    }
    return {
      ...p,
      pts: p.raw.flatMap(([t, s]) => {
        const h = heights[s] ?? null;
        return h === null ? [] : [[t, h, s]];
      })
    };
  });
}
function reachedOver(picks, net) {
  return picks.map((p) => {
    if (p.reach?.from === undefined)
      return p;
    const { from } = p.reach;
    const { ride } = from;
    const across = ride && net.rides.find((r) => r.trip === ride.trip && r.pts[0][0] < ride.from && ride.from < r.pts[1][0]);
    const [at, ...more] = from.at;
    const one = at !== undefined && more.length === 0 && from.fwd === undefined && from.back === undefined && !ride;
    return {
      ...p,
      reach: {
        ...p.reach,
        key: one ? net.moment(...at) : p.reach.key,
        segments: net.reach(across ? onStretch(across) : from)
      }
    };
  });
}
function stretch(raw, heights, from, to) {
  const drawn = raw.flatMap(([t, s], k) => {
    const h = heights[s] ?? null;
    return h === null ? [] : [{ k, pt: [t, h, s] }];
  });
  const on = (a, b, t) => [
    t,
    a[0] === b[0] ? a[1] : a[1] + (b[1] - a[1]) * (t - a[0]) / (b[0] - a[0]),
    a[2]
  ];
  const cut = [];
  const push = (q) => {
    const l = cut[cut.length - 1];
    if (l?.[0] !== q[0] || l[1] !== q[1])
      cut.push(q);
  };
  for (let n = 1;n < drawn.length; n++) {
    const a = item(drawn, n - 1), b = item(drawn, n);
    if (b.k <= from)
      continue;
    if (a.k >= to)
      continue;
    push(a.k < from ? on(a.pt, b.pt, item(raw, from)[0]) : a.pt);
    push(b.k > to ? on(a.pt, b.pt, item(raw, to)[0]) : b.pt);
  }
  return cut;
}

// hover.ts
function againIn(old, targets, stationTarget) {
  if (old.need?.kind === "station")
    return stationTarget(old.need.station);
  const spot = old.spot;
  if (spot === undefined)
    return null;
  const [time, station] = "station" in spot ? [spot.t, spot.station] : [spot.from, old.pts[0]?.[2]];
  for (const h of targets) {
    const first = h.pts[0], last = h.pts[h.pts.length - 1];
    if (!first || !last || first[2] !== station || time < first[0] || time > last[0])
      continue;
    const t = h.at(time);
    if (t.id === old.id || "station" in spot && t.spot !== undefined && "station" in t.spot)
      return t;
  }
  return null;
}

// plot.ts
var D = load(decodeData(parseJson(byId("data", HTMLScriptElement).text), "data"));
var clockFmt = new Intl.DateTimeFormat("en-GB", {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  timeZone: D.tz,
  timeZoneName: "short"
});
var clock = (ms) => clockFmt.format(ms);
var departureOf = (i) => Math.min(...item(D.chains, i).pieces.map((pi) => item(D.pieces, pi).raw[0]?.[0] ?? Infinity));
var arrivalOf = (i) => Math.max(...item(D.chains, i).pieces.map((pi) => item(D.pieces, pi).raw.at(-1)?.[0] ?? -Infinity));
var listKey = (i) => ({
  missed: item(D.chains, i).missed,
  departure: departureOf(i),
  arrival: arrivalOf(i)
});
var alternatives = new Fallbacks({
  pieces: D.pieces,
  network: D.network,
  limits: D.limits,
  names: D.names,
  trips: D.trips,
  clock
});
var found = [];
var bySignature = new Map;
var listed = inListOrder(bestConnections(D.pieces, D.network, D.limits, []).map(chainOf), listKey);
var LISTED = D.chains.length;
var MAX_LISTED = 200;
var routeOf = (i) => route(item(found, i), D.names, D.trips, D.limits.minTransfer, clock);
function detailOf(i) {
  const known = D.details.get(i);
  if (known)
    return known;
  const c = item(found, i);
  const changes = transfers(c).map((t, change) => ({
    at: item(D.names, t.station),
    fallbacks: alternatives.forChange(c, change).map((a) => ({
      at: item(D.names, a.station),
      line: a.line,
      pieces: a.pieces.map(addPiece),
      arrive: arrive(a.lands, c.arrival, clock),
      missed: a.missed
    }))
  }));
  const detail = { route: routeOf(i), changes };
  D.details.set(i, detail);
  applyHeights(D, metricIndex);
  return detail;
}
function addPiece(p) {
  const piece = { ...p, skips: [], setdowns: [], span: null, pts: [] };
  D.pieces.push(piece);
  return piece;
}
var NS = "http://www.w3.org/2000/svg";
var plotEl = byId("plot", HTMLDivElement);
var tip = byId("tip", HTMLDivElement);
var details = byId("details", HTMLDivElement);
var panelTitle = byId("panel-title", HTMLHeadingElement);
var picksEl = byId("picks", HTMLDivElement);
var tickFmt = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  timeZone: D.tz
});
var timeFmt = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  timeZone: D.tz,
  timeZoneName: "short"
});
var trainColor = (t) => `hsl(${String(t * 137.508 % 360)}, 70%, 45%)`;
var pinned = null;
var picks = [];
var candidates = null;
var hoverTarget = null;
var preview = null;
byId("title", HTMLHeadingElement).textContent = D.title;
byId("subtitle", HTMLParagraphElement).textContent = D.subtitle;
if (D.back)
  Object.assign(byId("new-search", HTMLAnchorElement), { href: D.back, hidden: false });
var legend = byId("legend", HTMLDivElement);
var swatch = (stroke, width, dash = "") => `<svg width="28" height="8" aria-hidden="true"><line x1="2" y1="4" x2="26" y2="4" stroke="${stroke}" ` + `stroke-width="${String(width)}" stroke-linecap="round"${dash ? ` stroke-dasharray="${dash}"` : ""}/></svg>`;
function writeLegend() {
  const metric = item(D.metrics, metricIndex);
  const ride = `<svg width="28" height="8" aria-hidden="true"><line x1="2" y1="6" x2="14" y2="2" stroke="${trainColor(1)}" stroke-width="2" stroke-linecap="round"/><line x1="14" y1="6" x2="26" y2="2" stroke="${trainColor(2)}" stroke-width="2" stroke-linecap="round"/></svg>`;
  legend.innerHTML = `<h3>Reading the plot</h3>` + `<p><b>x</b> time (${esc(D.tz)}) · <b>y</b> ${esc(metric.description)} (${esc(metric.unit)}), goal at the bottom</p>` + `<ul>` + `<li>${ride}<span>riding, one colour per train: steeper is faster, parallel is the same route later</span></li>` + `<li>${swatch("var(--wait)", 1.2)}<span>waiting</span></li>` + `<li>${swatch("var(--warn)", 1.6)}<span>a change below the minimum transfer, or missed ✗: works only if a train waits</span></li>` + `<li>${swatch("var(--wait)", 1.2, "3 3")}<span>walking</span></li>` + `<li>${swatch(trainColor(3), 2.2, "7 4")}<span>fallbacks of the selection, <span style="color:var(--accent)">orange dots</span> their waits</span></li>` + `</ul>` + `<h3>Using it</h3>` + `<ul class="muted">` + `<li>Hover a line or station name: what is reachable through it.</li>` + `<li>Click it: only the best connections passing it are listed; click more to narrow down, the background to clear.</li>` + `<li>Wheel zooms (Shift: time only, Alt: height only), drag pans, two fingers zoom, double-click resets.</li>` + `</ul>` + `<h3>This search</h3>` + `<ul class="muted">${D.about.map((line) => `<li><span>${linked(line)}</span></li>`).join("")}</ul>`;
}
function linked(text) {
  return esc(text).replace(/https:\/\/[^\s<]+[^\s<.,)]/g, (url) => `<a href="${url}" target="_blank" rel="noopener">${url}</a>`);
}
var info = byId("info", HTMLDivElement);
var infoBtn = byId("info-btn", HTMLButtonElement);
infoBtn.addEventListener("click", () => {
  infoBtn.setAttribute("aria-expanded", String(info.classList.toggle("open")));
});
document.addEventListener("pointerdown", (e) => {
  if (e.target instanceof Node && info.contains(e.target))
    return;
  info.classList.remove("open");
  infoBtn.setAttribute("aria-expanded", "false");
}, true);
for (const type of ["pointerdown", "wheel", "dblclick", "click"])
  info.addEventListener(type, (e) => {
    e.stopPropagation();
  });
function fitText(t, text, width) {
  t.textContent = text;
  const whole = t.getComputedTextLength();
  if (whole <= width)
    return;
  let keep = Math.max(1, Math.floor(text.length * width / whole));
  t.textContent = text.slice(0, keep).trimEnd() + "…";
  while (keep > 1 && t.getComputedTextLength() > width)
    t.textContent = text.slice(0, --keep).trimEnd() + "…";
  el("title", {}, t).textContent = text;
}
function el(name, attrs, parent) {
  const e = document.createElementNS(NS, name);
  for (const [k, v] of Object.entries(attrs))
    e.setAttribute(k, String(v));
  if (parent)
    parent.appendChild(e);
  return e;
}
var ESCAPES = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" };
function esc(s) {
  return s.replace(/[&<>"]/g, (ch) => ESCAPES[ch] ?? ch);
}
var metricIndex = D.metric;
var rows = [];
var full = { t0: Infinity, t1: -Infinity, y0: 0, y1: 0 };
var dom = { ...full };
var model = null;
var view = null;
var geom = null;
function heightOf(s) {
  return item(D.metrics, metricIndex).heights[s] ?? null;
}
function applyMetric(k) {
  metricIndex = k;
  rows = applyHeights(D, k);
  picks = atHeights(picks, D.pieces, item(D.metrics, k).heights);
  full = extent(D);
  dom = { ...full };
  writeLegend();
}
var metricSelect = byId("metric", HTMLSelectElement);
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
  applyPicks();
  render();
});
applyMetric(D.metric);
function buildModel() {
  const net = network(D.pieces, D.network, D.chains);
  const { stays, walks, touching, chainsAt, reach: closure, moment } = net;
  picks = reachedOver(picks, net);
  const edges = net.rides.map((r) => {
    const [a, b] = r.pts;
    const lines = [
      item(D.trips, r.trip),
      `${timeFmt.format(a[0])} ${item(D.names, a[2])} → ${timeFmt.format(b[0])} ${item(D.names, b[2])}`
    ];
    return { ...r, info: lines.join(" · "), lines };
  });
  const targets = [];
  for (const e of edges) {
    if (e.pts[0][2] === e.pts[1][2])
      continue;
    const [a, b] = e.pts;
    const id = `ride:${String(e.trip)}:${String(a[0])}:${String(b[0])}`;
    const src = onStretch(e);
    let t = null;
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
            from: src
          }
        };
        return t;
      }
    });
  }
  for (const [s, { y, spans }] of stays) {
    let reach = null;
    for (const [from, to] of runsOf(spans))
      targets.push({
        pts: [
          [from, y, s],
          [to, y, s]
        ],
        at: (time) => {
          const { t, here, pts } = stayAt(spans, from, to, time, y, s);
          const trains = [...new Set(here.flatMap((w) => w.trip === undefined ? [] : [w.trip]))];
          const waiting = here.some((w) => w.trip === undefined);
          const parts = [waiting ? "waiting" : null, ...trains.map((tr) => `standing: ${item(D.trips, tr)}`)].filter((x) => x !== null);
          const key = moment(s, t);
          const src = { at: [[s, t]] };
          const r = reach?.key === key ? reach : { key, segments: closure(src) };
          reach = r;
          const trip = trains.length === 1 && !waiting ? trains[0] : undefined;
          return {
            id: `stay:${String(s)}:${String(from)}`,
            info: `at ${item(D.names, s)} · ${timeFmt.format(t)} · ${parts.join(" · ")}`,
            ...trip === undefined ? {} : { trip },
            chains: chainsAt(s, t),
            reach: { ...r, from: src },
            pts,
            spot: { station: s, t },
            need: { kind: "stay", station: s, at: t }
          };
        }
      });
  }
  for (const [pi, chains] of walks) {
    const p = item(D.pieces, pi);
    const [first, last] = [p.pts[0], p.pts[p.pts.length - 1]];
    const t = {
      id: `walk:${String(pi)}`,
      info: p.info,
      chains: [...chains],
      pts: p.pts,
      ...first && last ? {
        spot: { piece: pi, from: first[0], to: last[0] },
        need: { kind: "walk", from: first[2], to: last[2], at: first[0] }
      } : {}
    };
    targets.push({ pts: t.pts, at: () => t });
  }
  const stationTargets = new Map;
  const stationTarget = (s) => entry(stationTargets, s, () => {
    const chains = touching.get(s) ?? new Set;
    const src = { at: [], fwd: [[s, -Infinity]], back: [[s, Infinity]] };
    const h = heightOf(s);
    if (h === null)
      throw new Error(`station ${String(s)} has no height`);
    return {
      id: `station:${String(s)}`,
      info: `${item(D.names, s)} · any time`,
      need: { kind: "station", station: s },
      chains: [...chains],
      pts: [
        [full.t0, h, s],
        [full.t1, h, s]
      ],
      reach: {
        key: `station:${String(s)}`,
        with: chains,
        segments: closure(src),
        from: src
      }
    };
  });
  model = {
    edges,
    waits: net.waits,
    walks: [...walks.keys()],
    targets,
    stationTarget
  };
}
function render() {
  const md = model;
  if (!md)
    return;
  plotEl.querySelectorAll(":scope > svg").forEach((s) => {
    s.remove();
  });
  const { clientWidth: W, clientHeight: H } = plotEl;
  const m = { l: Math.min(240, Math.round(W * 0.4)), r: 16, t: 14, b: 28 };
  geom = { W, H, m };
  const x = (t) => m.l + (t - dom.t0) / (dom.t1 - dom.t0) * (W - m.l - m.r);
  const y = (v) => m.t + (dom.y1 - v) / (dom.y1 - dom.y0 || 1) * (H - m.t - m.b);
  const svg = el("svg", { width: W, height: H });
  plotEl.insertBefore(svg, tip);
  const clip = el("clipPath", { id: "area" }, el("defs", {}, svg));
  el("rect", { x: m.l, y: m.t - 6, width: W - m.l - m.r, height: H - m.b - m.t + 6 }, clip);
  const hue = (i) => i * 47 % 360;
  const st = rows.map((s) => ({ ...s, py: y(s.y) })).filter((s) => s.py >= m.t - 1 && s.py <= H - m.b + 1);
  const bands = el("g", { "clip-path": "url(#area)" }, svg);
  st.forEach((s, k) => {
    const prev = st[k - 1], next = st[k + 1];
    const above = prev ? (prev.py + s.py) / 2 : m.t;
    const below = next ? (s.py + next.py) / 2 : H - m.b;
    el("rect", {
      x: m.l,
      y: above,
      width: W - m.l - m.r,
      height: Math.max(0, below - above),
      fill: `hsl(${String(hue(s.i))}, 60%, 50%)`,
      "fill-opacity": 0.05
    }, bands);
  });
  const gap = Math.min(12, (H - m.t - m.b) / Math.max(1, st.length));
  const at = spreadLabels(st.map((s) => s.py), gap, H - m.b);
  const stations = el("g", { class: "station" }, svg);
  const names = [];
  st.forEach((s, k) => {
    const ak = item(at, k);
    el("line", { x1: m.l, x2: W - m.r, y1: s.py, y2: s.py }, stations);
    const leader = el("polyline", {
      points: `${String(m.l - 26)},${String(ak)} ${String(m.l - 8)},${String(s.py)} ${String(m.l)},${String(s.py)}`,
      class: "leader",
      stroke: `hsl(${String(hue(s.i))}, 60%, 50%)`
    }, stations);
    const t = el("text", { x: m.l - 30, y: ak + gap / 3, "text-anchor": "end", "font-size": Math.min(11, gap), class: "station-name" }, stations);
    fitText(t, s.name, m.l - 34);
    names.push([s.i, [t, leader]]);
    t.addEventListener("mousemove", (e) => {
      if (drag)
        return;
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
      e.stopPropagation();
      if (!dragged && liveStation(s.i))
        choose(md.stationTarget(s.i));
    });
  });
  const axis = el("g", { class: "axis" }, svg);
  const step = tickStep(dom.t1 - dom.t0, W - m.l - m.r);
  for (let t = Math.ceil(dom.t0 / step) * step;t <= dom.t1; t += step) {
    el("line", { x1: x(t), x2: x(t), y1: m.t, y2: H - m.b }, axis);
    el("text", { x: x(t), y: H - 10, "text-anchor": "middle" }, axis).textContent = tickFmt.format(t);
  }
  const pts = (p) => p.pts.map(([t, v]) => `${x(t).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
  const base = el("g", { class: "base", "clip-path": "url(#area)" }, svg);
  for (const e of md.edges)
    el("polyline", { points: pts(e), class: "ride", stroke: trainColor(e.trip) }, base);
  for (const pi of md.waits)
    el("polyline", { points: pts(item(D.pieces, pi)), class: "wait" }, base);
  for (const pi of md.walks)
    el("polyline", { points: pts(item(D.pieces, pi)), class: "walk" }, base);
  const overlay = el("g", { class: "overlay", "clip-path": "url(#area)" }, svg);
  const hits = el("g", { "clip-path": "url(#area)" }, svg);
  md.targets.forEach((t, i) => el("polyline", { points: pts(t), class: "hit", "data-t": i }, hits));
  const timeAt = (e) => dom.t0 + (e.clientX - svg.getBoundingClientRect().left - m.l) / (W - m.l - m.r) * (dom.t1 - dom.t0);
  const byDistance = (e, key) => {
    const r = svg.getBoundingClientRect(), px = e.clientX - r.left, py = e.clientY - r.top;
    const found2 = [];
    for (const h of document.elementsFromPoint(e.clientX, e.clientY)) {
      if (!(h instanceof SVGPolylineElement))
        continue;
      const i = h.dataset[key];
      if (i !== undefined)
        found2.push([distanceToLine(px, py, [...h.points]), Number(i)]);
    }
    return found2.sort((a, b) => a[0] - b[0]).map(([, i]) => i);
  };
  const nearest = (e, key) => byDistance(e, key)[0] ?? null;
  const targetAt = (e) => {
    const time = timeAt(e);
    for (const i of byDistance(e, "t")) {
      const t = item(md.targets, i).at(time);
      if (live(t))
        return t;
    }
    return null;
  };
  hits.addEventListener("mousemove", (e) => {
    if (drag)
      return;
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
    if (dragged)
      return;
    const t = targetAt(e);
    if (t)
      choose(t);
  });
  const hoverLayer = el("g", { "clip-path": "url(#area)" }, svg);
  const fbLayer = el("g", { class: "fallback", "clip-path": "url(#area)" }, svg);
  const fbTargetAt = (e) => {
    const i = nearest(e, "f");
    return i === null ? null : view?.fbTargets[i]?.at(timeAt(e)) ?? null;
  };
  fbLayer.addEventListener("mousemove", (e) => {
    if (drag)
      return;
    hoverTarget = fbTargetAt(e);
    refresh();
    moveTip(e);
  });
  fbLayer.addEventListener("mouseout", () => {
    hoverTarget = null;
    refresh();
  });
  fbLayer.addEventListener("click", (e) => {
    e.stopPropagation();
  });
  const labels = el("g", { class: "change-labels", "clip-path": "url(#area)" }, svg);
  svg.addEventListener("click", () => {
    if (dragged)
      return;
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
    fbTargets: []
  };
  refresh();
}
var frame = null;
function scheduleRender() {
  frame ??= requestAnimationFrame(() => {
    frame = null;
    render();
  });
}
function mouseInPlot(e, { W, H, m }) {
  const r = plotEl.getBoundingClientRect();
  const px = e.clientX - r.left, py = e.clientY - r.top;
  return { px, py, fx: (px - m.l) / (W - m.l - m.r), fy: (py - m.t) / (H - m.t - m.b) };
}
plotEl.addEventListener("wheel", (e) => {
  e.preventDefault();
  if (!geom)
    return;
  const { fx, fy } = mouseInPlot(e, geom);
  dom = zoom(dom, full, { fx, fy }, Math.exp(e.deltaY * 0.0015), { time: !e.altKey, height: !e.shiftKey });
  scheduleRender();
}, { passive: false });
var drag = null;
var dragged = false;
var fingers = new Map;
var pinching = null;
var inPlot = (e) => {
  const r = plotEl.getBoundingClientRect();
  return { x: e.clientX - r.left, y: e.clientY - r.top };
};
var two = () => {
  const [a, b] = fingers.values();
  return a !== undefined && b !== undefined ? [a, b] : null;
};
plotEl.addEventListener("pointerdown", (e) => {
  if (e.pointerType === "mouse" && e.button !== 0)
    return;
  fingers.set(e.pointerId, inPlot(e));
  const pair2 = two();
  if (pair2) {
    pinching = { from: pair2, dom: { ...dom } };
    drag = null;
    dragged = true;
    tip.style.display = "none";
  } else {
    drag = { x: e.clientX, y: e.clientY, dom: { ...dom } };
    dragged = false;
  }
});
window.addEventListener("pointermove", (e) => {
  if (!fingers.has(e.pointerId) || !geom)
    return;
  fingers.set(e.pointerId, inPlot(e));
  const pair2 = two();
  if (pinching && pair2) {
    dom = pinch(pinching.dom, full, pinching.from, pair2, geom);
    scheduleRender();
    return;
  }
  if (!drag)
    return;
  const dx = e.clientX - drag.x, dy = e.clientY - drag.y;
  if (!dragged && Math.hypot(dx, dy) < 4)
    return;
  dragged = true;
  tip.style.display = "none";
  dom = pan(drag.dom, full, dx, dy, geom);
  scheduleRender();
});
var lift = (e) => {
  if (!fingers.delete(e.pointerId))
    return;
  pinching = null;
  drag = null;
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
function choose(target) {
  picks = toggle(picks, asPick(target));
  if (applyPicks()) {
    if (model && hoverTarget && isTarget(hoverTarget))
      hoverTarget = againIn(hoverTarget, model.targets, model.stationTarget);
    render();
  } else
    refresh();
}
var isTarget = (h) => ("id" in h);
var asPick = (t) => ({
  id: t.id,
  info: t.info,
  pts: t.pts,
  raw: "raw" in t ? t.raw : t.pts.flatMap(([time, , s]) => s === undefined ? [] : [[time, s]]),
  need: t.need ?? null,
  reach: t.reach ?? null,
  ...t.spot === undefined ? {} : { spot: t.spot }
});
function applyPicks() {
  const known = D.chains.length;
  candidates = withBest(narrow(picks));
  const found2 = D.chains.length > known;
  if (found2)
    buildModel();
  if (candidates)
    pinned = pinAfter(candidates.chains, pinned);
  else if (pinned !== null && pinned >= LISTED)
    pinned = null;
  return found2;
}
var searched = new Map;
function withBest(n) {
  if (n === null)
    return null;
  const key = JSON.stringify(n.needs);
  let chains = searched.get(key);
  if (chains === undefined) {
    chains = inListOrder(bestConnections(D.pieces, D.network, D.limits, n.needs).map(chainOf), listKey);
    searched.set(key, chains);
    applyHeights(D, metricIndex);
  }
  return { ...n, chains };
}
function chainOf(c) {
  const known = bySignature.get(signature(c.steps));
  if (known !== undefined)
    return known;
  const pieces = piecesOf(c, D.names, D.trips, D.limits.minTransfer, clock).map((p) => {
    addPiece(p);
    return D.pieces.length - 1;
  });
  const missed = c.slack !== null && c.slack < 0;
  D.chains.push({ header: header(c, D.limits.minTransfer, clock), missed, pieces });
  found.push(c);
  const i = D.chains.length - 1;
  bySignature.set(signature(c.steps), i);
  return i;
}
function clearPicks() {
  picks = [];
  candidates = null;
  pinned = null;
  preview = null;
}
function live(t) {
  const segments = candidates?.reach?.segments;
  if (segments === undefined || t.spot === undefined || picks.some((p) => p.id === t.id))
    return true;
  return covers2(segments, D.pieces, t.spot);
}
function liveStation(s) {
  const segments = candidates?.reach?.segments;
  if (segments === undefined || picks.some((p) => p.id === `station:${String(s)}`))
    return true;
  return touchedBy(segments).has(s);
}
var touchedCache = new WeakMap;
function touchedBy(segments) {
  let found2 = touchedCache.get(segments);
  if (found2 === undefined) {
    found2 = stationsOf(segments, D.pieces);
    touchedCache.set(segments, found2);
  }
  return found2;
}
var hoverPick = null;
function narrowedOf(h) {
  if (h === null || !("id" in h) || typeof h.id !== "string" || picks.length === 0)
    return null;
  const target = asPick({ ...h, id: h.id });
  const key = JSON.stringify([target.id, target.reach?.key, picks.map((p) => p.id), metricIndex]);
  if (hoverPick?.key !== key)
    hoverPick = { key, result: narrow(toggle(picks, target)) };
  return hoverPick.result;
}
function shownOf(chains) {
  const list = new Set(candidates?.chains ?? listed);
  return [...chains].filter((i) => list.has(i));
}
var ridingOf = (h) => shownOf(h.chains);
function refresh() {
  if (!view)
    return;
  const { svg, x, y, pts, overlay, hoverLayer, fbLayer, labels } = view;
  const strong = [pinned, preview].filter((i) => i !== null);
  const soft = new Set, faded = new Set;
  const nr = narrowedOf(hoverTarget);
  const reach = nr ? nr.reach : hoverTarget?.reach ?? candidates?.reach ?? null;
  const reachFaded = !hoverTarget?.reach && strong.length > 0;
  if (hoverTarget && (nr || !hoverTarget.reach))
    ridingOf(hoverTarget).forEach((i) => soft.add(i));
  else if (hoverTarget?.reach?.with)
    shownOf(hoverTarget.reach.with).forEach((i) => soft.add(i));
  if (candidates)
    candidates.chains.forEach((i) => {
      if (!soft.has(i))
        (strong.length || nr ? faded : soft).add(i);
    });
  svg.classList.toggle("focus", strong.length > 0 || soft.size > 0 || faded.size > 0 || reach !== null);
  const key = JSON.stringify([
    strong,
    [...soft].sort((a, b) => a - b),
    [...faded].sort((a, b) => a - b),
    reach?.key,
    reachFaded
  ]);
  if (key !== view.overlayKey) {
    view.overlayKey = key;
    overlay.replaceChildren();
    const draw = (pi, cls, from = -Infinity, to = Infinity) => {
      const p = item(D.pieces, pi);
      const s = clipLine(p.pts, from, to);
      if (s.length < 2 && p.pts.length >= 2)
        return;
      const line = el("polyline", { points: pts({ pts: s }), class: `${p.kind}${p.warn ? " warn" : ""} ${cls}` }, overlay);
      if (p.kind === "ride" && p.trip !== null)
        line.setAttribute("stroke", trainColor(p.trip));
    };
    const mine = new Set(strong.flatMap((i) => item(D.chains, i).pieces));
    const shown = new Set(mine);
    const pieces = (chains) => new Set([...chains].flatMap((i) => item(D.chains, i).pieces).filter((pi) => !shown.has(pi)));
    const bright = pieces(soft);
    bright.forEach((pi) => shown.add(pi));
    if (reach && reachFaded) {
      for (const [pi, ...cut] of reach.segments)
        if (!shown.has(pi))
          draw(pi, "soft faded", ...cut);
    }
    for (const pi of pieces(faded))
      draw(pi, "soft faded");
    for (const pi of bright)
      draw(pi, "soft");
    if (reach && !reachFaded) {
      for (const [pi, ...cut] of reach.segments)
        if (!shown.has(pi))
          draw(pi, "soft", ...cut);
    }
    for (const pi of mine)
      draw(pi, "strong");
    const touched = reach ? touchedBy(reach.segments) : null;
    for (const [s, els] of view.names)
      for (const e of els)
        e.classList.toggle("out", touched?.has(s) === false);
  }
  for (const [s, [name]] of view.names)
    name?.classList.toggle("blocked", !liveStation(s));
  hoverLayer.replaceChildren();
  for (const p of picks)
    el("polyline", { points: pts(p), class: "picked-piece" }, hoverLayer);
  if (hoverTarget)
    el("polyline", { points: pts(hoverTarget), class: "hover-piece" }, hoverLayer);
  const fbKey = (focus2) => focus2 === pinned ? focus2 : null;
  const focus = preview ?? pinned;
  const fk = fbKey(focus);
  const fbDetail = fk === null ? undefined : detailOf(fk);
  if (fk !== view.fbKey) {
    view.fbKey = fk;
    fbLayer.replaceChildren();
    const fbTargets = [];
    view.fbTargets = fbTargets;
    if (fbDetail !== undefined) {
      const byPiece = new Map, waits = new Map;
      for (const f of fbDetail.changes.flatMap((ch) => ch.fallbacks)) {
        const g = el("g", {}, fbLayer);
        for (const p of f.pieces) {
          const line = el("polyline", { points: pts(p), class: `${p.kind}${p.warn ? " warn" : ""}` }, g);
          if (p.kind === "ride" && p.trip !== null)
            line.setAttribute("stroke", trainColor(p.trip));
          const first = p.pts[0], last = p.pts[p.pts.length - 1];
          if (!first || !last)
            continue;
          if (p.kind === "wait") {
            const [from, wy, s] = first, [to] = last;
            entry(waits, s, () => ({ y: wy, spans: [] })).spans.push({ from, to, f });
          } else {
            entry(byPiece, p, () => new Set).add(f);
          }
        }
      }
      const hit = (points, at) => {
        fbTargets.push({ at });
        el("polyline", { points: pts({ pts: points }), class: "hit", "data-f": fbTargets.length - 1 }, fbLayer);
      };
      for (const [p, fs] of byPiece) {
        const cut = p.kind === "ride" ? p.info.indexOf(" · ") : -1;
        const t = {
          info: p.info,
          ...cut < 0 ? {} : { lines: [p.info.slice(0, cut), p.info.slice(cut + 3)] },
          ...p.trip === null ? {} : { trip: p.trip },
          chains: [],
          fallbacks: [...fs],
          pts: p.pts
        };
        hit(p.pts, () => t);
      }
      for (const [s, { y: wy, spans }] of waits) {
        for (const [from, to] of runsOf(spans))
          hit([
            [from, wy, s],
            [to, wy, s]
          ], (time) => {
            const { t, here, pts: stayPts } = stayAt(spans, from, to, time, wy, s);
            return {
              info: `waiting at ${item(D.names, s)} · ${timeFmt.format(t)}`,
              chains: [],
              fallbacks: [...new Set(here.map((w) => w.f))],
              pts: stayPts
            };
          });
      }
    }
  }
  labels.replaceChildren();
  if (focus !== null) {
    for (const p of item(D.chains, focus).pieces.map((i) => item(D.pieces, i)).filter((p2) => p2.kind === "wait")) {
      const first = p.pts[0];
      if (!first)
        continue;
      const [t, v] = first;
      el("text", { x: x(t) + 4, y: y(v) - 5 }, labels).textContent = p.info;
    }
  }
  if (hoverTarget) {
    const { info: info2, lines, trip } = hoverTarget;
    const swatch2 = trip === undefined ? "" : `<span style="color:${trainColor(trip)}">■</span> `;
    const name = lines ? `<b>${swatch2}${esc(lines[0])}</b>${esc(lines[1])}` : `<b>${swatch2}${esc(info2)}</b>`;
    tip.innerHTML = name + whoAt(hoverTarget);
    tip.style.display = "block";
  } else {
    tip.style.display = "none";
  }
  renderPanel();
}
var WAITS_LABEL = `Only if a train waits: a change missed by up to ${duration(D.limits.missedBy)} ✗`;
var muted = (html) => `<span style="display:block;color:var(--muted)">${html}</span>`;
function whoAt(h) {
  if (h.fallbacks) {
    const at = [...new Set(h.fallbacks.map((f) => f.at))];
    return `<span style="display:block;color:var(--accent)">If the change at ${esc(at.join(" / "))} is missed:</span>` + fallbackLines(h.fallbacks, WAITS_LABEL, (text, label) => label ? `<span style="display:block;color:var(--warn)">${esc(text)}</span>` : muted(esc(text)));
  }
  if ("id" in h && picks.some((p) => p.id === h.id))
    return muted("picked · click to remove it");
  const riding = ridingOf(h).length;
  return muted(riding ? `${String(riding)} of the listed connections · click for the best through it` : "none of the listed connections · click for the best through it");
}
function moveTip(e) {
  const r = plotEl.getBoundingClientRect();
  tip.style.left = `${String(Math.min(e.clientX - r.left + 14, r.width - tip.offsetWidth - 8))}px`;
  tip.style.top = `${String(e.clientY - r.top + 14)}px`;
}
var panelKey = null;
function renderPanel() {
  const key = JSON.stringify([pinned, picks.map((p) => p.id), candidates?.chains.length ?? null]);
  if (key === panelKey)
    return;
  panelKey = key;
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
  const list = candidates ? candidates.chains : listed;
  if (pinned !== null) {
    panelTitle.textContent = "Selected connection";
    const c = item(D.chains, pinned);
    const d = detailOf(pinned);
    let html = list.length > 1 ? `<span class="back" id="back">← all ${String(list.length)} connections</span>` : "";
    html += `<b>${esc(c.header)}</b>
${esc(d.route).replaceAll(" ‖", `
‖`).replaceAll("‖ ", `‖
`)}`;
    for (const ch of d.changes) {
      html += `

<span class="fb">If the change at ${esc(ch.at)} is missed:</span>`;
      if (ch.fallbacks.length === 0)
        html += `
<span class="fb">nothing within ${esc(duration(WINDOW))}</span>`;
      html += fallbackLines(ch.fallbacks, WAITS_LABEL, (text, label) => label ? `
<span class="missed-label">${esc(text)}</span>` : `
<span class="fb">${esc(text)}</span>`);
    }
    details.innerHTML = html;
    document.getElementById("back")?.addEventListener("click", () => {
      pinned = null;
      refresh();
    });
    return;
  }
  const n = String(list.length);
  panelTitle.textContent = candidates ? picks.length > 1 ? `${n} best connections pass all ${String(picks.length)}` : `${n} best connections pass it` : `${n} best connections`;
  details.replaceChildren();
  const shown = list.slice(0, MAX_LISTED);
  let labelled = false;
  for (const i of shown) {
    const c = item(D.chains, i);
    if (c.missed && !labelled) {
      labelled = true;
      const label = document.createElement("div");
      label.className = "missed-label";
      label.textContent = WAITS_LABEL;
      details.appendChild(label);
    }
    const row = document.createElement("div");
    row.className = "candidate";
    const route2 = routeOf(i);
    const beaten = i >= LISTED && listed.some((j) => beats(item(found, j), item(found, i)));
    const note = beaten ? ` <span class="unlisted">· beaten overall</span>` : "";
    row.innerHTML = `<b>${esc(c.header)}</b>${note}<div class="route">${esc(route2)}</div>`;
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
  if (e.key !== "Escape")
    return;
  clearPicks();
  refresh();
});
buildModel();
new ResizeObserver(render).observe(plotEl);

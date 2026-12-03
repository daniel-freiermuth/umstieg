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
var decodeDetail = (v, path) => {
  const o = object(v, path);
  return {
    route: field(o, "route", string, path),
    fallbacks: field(o, "fallbacks", array(pair(number, string)), path),
    changes: field(o, "changes", array(pair(string, number)), path)
  };
};
var decodeDetails = array(decodeDetail);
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
    fallbacks: field(o, "fallbacks", array((f, p) => {
      const of = object(f, p);
      return {
        at: field(of, "at", string, p),
        line: field(of, "line", string, p),
        pieces: field(of, "pieces", array(number), p)
      };
    }), path),
    chains: field(o, "chains", array((c, p) => {
      const oc = object(c, p);
      return {
        header: field(oc, "header", string, p),
        missed: field(oc, "missed", boolean, p),
        pieces: field(oc, "pieces", array(number), p)
      };
    }), path),
    details_url: field(o, "details_url", string, path),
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
        keep_detours: field(ol, "keep_detours", boolean, p),
        lower_bound: field(ol, "lower_bound", nullable(array(nullable(number))), p)
      };
    }, path)
  };
};
function load(data) {
  const { pieces: rawPieces, fallbacks: rawFallbacks, chains, limits: l, ...rest } = data;
  const limits = {
    origin: l.origin,
    destination: l.destination,
    from: l.depart_from * 60000,
    until: l.depart_until * 60000,
    maxDuration: l.max_duration * 60000,
    maxChanges: l.max_changes,
    missedBy: l.missed_by * 60000,
    minTransfer: l.min_transfer * 60000,
    keepDetours: l.keep_detours,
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
  const fallbacks = rawFallbacks.map((f) => ({ at: f.at, line: f.line, pieces: f.pieces.map((i) => item(pieces, i)) }));
  return { ...rest, limits, pieces, fallbacks, chains, details: new Map };
}
function addDetails(plot, details) {
  for (const [i, { route, fallbacks, changes }] of details)
    plot.details.set(i, {
      route,
      fallbacks: fallbacks.map(([f, arrive]) => ({ ...item(plot.fallbacks, f), arrive })),
      changes: changes.map(([at, n]) => ({ at, fallbacks: n }))
    });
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
function signatureOfPieces(pieces) {
  return pieces.flatMap((p) => {
    const a = p.raw[0], b = p.raw[p.raw.length - 1];
    if (!a || !b || p.kind === "wait")
      return [];
    if (p.kind === "walk")
      return [`w${String(a[1])}>${String(b[1])}@${String(a[0])}`];
    return [`${String(p.trip)}:${String(a[1])}@${String(a[0])}>${String(b[1])}@${String(b[0])}`];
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
  const walks = (steps) => steps.flatMap((s) => s.kind === "walk" ? [`walk ${duration(s.end - s.start)} to ${name(s.to)}`] : []);
  const parts = walks(c.steps.slice(0, first));
  let last = null;
  let walked = 0;
  let now = -Infinity;
  let ride = 0;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      walked += s.end - s.start;
      now = Math.max(now, s.end);
      continue;
    }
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
    if (ride === rejoin) {
      parts.push(`${clock(a.dep)}${from} ${trainName(item(trips, s.trip))} (back on plan)`);
      return parts.join(" ");
    }
    parts.push(`${clock(a.dep)}${from} ${trainName(item(trips, s.trip))} → ${clock(b.arr)} ${name(b.station)}`);
    last = [b.station, b.arr];
    now = Math.max(now, b.arr);
    walked = 0;
    ride++;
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
  for (const s of c.steps) {
    if (s.kind === "walk") {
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
    if (ride === fallback?.until)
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

// best.ts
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
function skippedCalls(raw, skips) {
  const out = new Set;
  let call = -1;
  raw.forEach(([, s], i) => {
    if (raw[i - 1]?.[1] !== s)
      call++;
    if (skips.includes(i))
      out.add(call);
  });
  return out;
}
var keyOf = (c) => ({
  dep: c.departure,
  arr: c.arrival,
  changes: c.changes,
  slack: Math.min(c.slack ?? ENOUGH_BUFFER, ENOUGH_BUFFER)
});
var beats = (a, b) => (a.dep !== b.dep || a.arr !== b.arr || a.changes !== b.changes || a.slack !== b.slack) && a.dep >= b.dep && a.arr <= b.arr && a.changes <= b.changes && a.slack >= b.slack;
var needTime = (n) => n.kind === "station" ? null : n.at;
function meets(steps, n) {
  switch (n.kind) {
    case "ride":
      return steps.some((s) => s.kind === "ride" && s.trip === n.trip && s.calls.some((c, k) => {
        const next = s.calls[k + 1];
        return c.station === n.from && c.dep === n.at && next?.station === n.to && next.arr === n.until;
      }));
    case "walk":
      return steps.some((s) => s.kind === "walk" && s.from === n.from && s.to === n.to && s.start === n.at);
    case "station":
      return steps.some((s) => s.kind === "walk" ? s.from === n.station || s.to === n.station : s.calls.some((c, k) => c.station === n.station && !s.passes.includes(k)));
    case "stay":
      return presence(steps).some(([s, a, b]) => s === n.station && a <= n.at && n.at <= b);
  }
}
function presence(steps) {
  const out = [];
  let here = null;
  for (const s of steps) {
    if (s.kind === "walk") {
      if (here)
        out.push([here[0], here[1], s.start]);
      here = [s.to, s.end];
      continue;
    }
    const first = s.calls[0], last = s.calls[s.calls.length - 1];
    if (!first || !last)
      continue;
    if (here && first.dep !== null)
      out.push([here[0], Math.min(here[1], first.dep), Math.max(here[1], first.dep)]);
    s.calls.slice(1, -1).forEach((c, k) => {
      if (c.arr !== null && c.dep !== null && !s.passes.includes(k + 1))
        out.push([c.station, c.arr, c.dep]);
    });
    here = last.arr === null ? null : [last.station, last.arr];
  }
  return out;
}
function detourUnless(presence2, earlier, dep, deadline, limits, reached) {
  const unless = [];
  const here = presence2[presence2.length - 1];
  if (!here)
    return unless;
  let worst = here.arrival === null ? Infinity : dep - here.arrival;
  for (let stop = presence2.length - 2;stop >= 0; stop--) {
    const p = item(presence2, stop);
    const at = earlier.findIndex((c) => c.station === p.station);
    const caught = at < 0 ? null : item(earlier, at).dep;
    if (caught !== null && caught >= p.since) {
      const direct = p.arrival === null ? Infinity : caught - p.arrival;
      const comfortable = direct >= limits.minTransfer && direct >= Math.min(worst, p.slackOut ?? Infinity);
      const leaves = p.starts === null ? null : caught - p.starts;
      const stations = comfortable && (leaves === null || leaves <= limits.until) ? notYetPassed(stop, earlier.slice(at + 1), reached) : null;
      if (stations) {
        const by = leaves === null ? Infinity : leaves + limits.maxDuration;
        const lb = limits.lowerBound;
        const remaining = lb ? lb[p.station] ?? -Infinity : null;
        const forward = remaining === null || remaining >= (lb?.[here.station] ?? -Infinity);
        if (stations.length === 0 && by >= deadline && forward)
          return null;
        unless.push({ stations, by, remaining });
      }
    }
    worst = Math.min(worst, p.slackOut ?? Infinity);
  }
  return unless;
}
function notYetPassed(stop, calls, reached) {
  const stations = [];
  for (const c of calls) {
    const r = reached(c.station);
    if (r === null)
      stations.push(c.station);
    else if (r <= stop)
      return null;
  }
  return stations;
}
function reach(departures, walks, destination, missedBy, maxBoardings) {
  const position = new Map;
  for (const list of departures.values())
    list.forEach(([run, k], i) => {
      const at = position.get(run) ?? new Int32Array(run.calls.length).fill(-1);
      position.set(run, at);
      at[k] = i;
    });
  const behinds = new Map;
  const lastStop = new Map;
  for (const run of position.keys()) {
    const last = new Map;
    run.calls.forEach((c, j) => {
      last.set(c.station, j);
      const before = run.calls[j - 1];
      if (before && c.arr !== null)
        behinds.set(c.station, (behinds.get(c.station) ?? new Set).add(before.station));
    });
    lastStop.set(run, last);
  }
  const boarded = (level, station, at, behind) => {
    const list = departures.get(station);
    const tables = level?.get(station);
    const bounds = tables?.get(behind) ?? tables?.get(-1);
    if (!list || !bounds)
      return [Infinity, Infinity];
    let lo = 0, hi = list.length;
    while (lo < hi) {
      const mid = lo + hi >> 1;
      if (item(list, mid)[2] < at - missedBy)
        lo = mid + 1;
      else
        hi = mid;
    }
    return [bounds[0][lo] ?? Infinity, bounds[1][lo] ?? Infinity];
  };
  const from = (level, station, at, behind) => {
    let [arrival, step] = boarded(level, station, at, behind);
    if (station === destination)
      arrival = Math.min(arrival, at);
    step = Math.min(step, at);
    for (const [to, d] of walks.get(station) ?? []) {
      const [a, s] = boarded(level, to, at + d, -1);
      arrival = Math.min(arrival, a, to === destination ? at + d : Infinity);
      step = Math.min(step, s);
    }
    return [arrival, step];
  };
  const levels = [undefined];
  for (let b = 1;b <= maxBoardings; b++) {
    const prev = levels[b - 1];
    const level = new Map;
    for (const [station, list] of departures) {
      const tables = new Map;
      for (const behind of [-1, ...behinds.get(station) ?? []])
        tables.set(behind, [
          new Float64Array(list.length).fill(Infinity),
          new Float64Array(list.length).fill(Infinity)
        ]);
      level.set(station, tables);
    }
    for (const [run, at] of position) {
      const off = run.calls.map((c, j) => {
        if (c.arr === null)
          return [Infinity, Infinity];
        const [a, s] = from(prev, c.station, c.arr, run.calls[j - 1]?.station ?? -1);
        return [a, Math.min(s, c.dep ?? Infinity)];
      });
      const rest = [...off];
      for (let j = rest.length - 2;j >= 0; j--) {
        const [a, s] = item(rest, j), [na, ns] = item(rest, j + 1);
        rest[j] = [Math.min(a, na), Math.min(s, ns)];
      }
      const last = lastStop.get(run);
      run.calls.forEach((c, i) => {
        const p = at[i] ?? -1;
        if (p < 0 || c.dep === null)
          return;
        for (const [behind, bounds] of level.get(c.station) ?? []) {
          let [arrival, step] = rest[i + 1] ?? [Infinity, Infinity];
          if ((last?.get(behind) ?? -1) > i) {
            arrival = step = Infinity;
            for (let j = i + 1;item(run.calls, j).station !== behind; j++) {
              const [a, s] = item(off, j);
              arrival = Math.min(arrival, a);
              step = Math.min(step, s);
            }
          }
          bounds[0][p] = arrival;
          bounds[1][p] = Math.min(step, c.dep);
        }
      });
    }
    let same = prev !== undefined;
    for (const [station, tables] of level)
      for (const [behind, [a, s]] of tables) {
        for (let i = a.length - 2;i >= 0; i--) {
          a[i] = Math.min(a[i] ?? Infinity, a[i + 1] ?? Infinity);
          s[i] = Math.min(s[i] ?? Infinity, s[i + 1] ?? Infinity);
        }
        const p = prev?.get(station)?.get(behind);
        same &&= p !== undefined && a.every((x, i) => x === p[0][i]) && s.every((x, i) => x === p[1][i]);
      }
    if (same)
      break;
    levels.push(level);
  }
  return (station, at, behind, boardings) => from(levels[Math.min(boardings, levels.length - 1)], station, at, behind);
}
function bestThrough(pieces, network, stations, limits, needs, maxNodes = 400000) {
  return search(pieces, network, stations, limits, needs, maxNodes, false);
}
function everyConnection(pieces, network, stations, limits, maxNodes = 400000) {
  return search(pieces, network, stations, limits, [], maxNodes, true).found;
}
function search(pieces, network, stations, limits, needs, maxNodes, every) {
  const runs = [];
  const walks = new Map;
  for (const p of network.map((pi) => item(pieces, pi))) {
    if (p.trip !== null) {
      runs.push({
        trip: p.trip,
        calls: callsOf(p.raw),
        skips: skippedCalls(p.raw, p.skips),
        setdowns: skippedCalls(p.raw, p.setdowns),
        span: p.span
      });
      continue;
    }
    if (p.kind !== "walk")
      continue;
    const [a, b] = [item(p.raw, 0), item(p.raw, p.raw.length - 1)];
    const from = walks.get(a[1]) ?? new Map;
    walks.set(a[1], from);
    from.set(b[1], Math.min(from.get(b[1]) ?? Infinity, b[0] - a[0]));
  }
  const resumed = new Set(runs.flatMap((r) => r.span ? [`${String(r.trip)}:${String(r.span[0])}`] : []));
  const tripCalls = new Map;
  for (const run of runs) {
    const split = run.span !== null && resumed.has(`${String(run.trip)}:${String(run.span[1])}`);
    const kept = split ? run.calls.slice(0, run.calls.length - 1) : run.calls;
    const calls = kept.map((c, k) => run.setdowns.has(k) || run.skips.has(k) ? { ...c, dep: null } : c);
    tripCalls.set(run.trip, [...tripCalls.get(run.trip) ?? [], ...calls]);
  }
  for (const calls of tripCalls.values())
    calls.sort((a, b) => (a.dep ?? a.arr ?? 0) - (b.dep ?? b.arr ?? 0));
  const departures = new Map;
  for (const run of runs)
    run.calls.forEach((c, k) => {
      if (c.dep === null || run.skips.has(k) || run.setdowns.has(k))
        return;
      const list = departures.get(c.station) ?? [];
      departures.set(c.station, list);
      list.push([run, k, c.dep]);
    });
  for (const list of departures.values())
    list.sort((a, b) => a[2] - b[2]);
  const visited = new Int32Array(stations);
  const reached = (s) => {
    const v = visited[s] ?? 0;
    return v ? v - 1 : null;
  };
  const presence2 = [];
  const used = new Set;
  const steps = [];
  const deferred = [];
  let found = [];
  let nodes = 0;
  let complete = true;
  let rides = 0;
  let leave = 0;
  let slack = null;
  const record2 = (arrival) => {
    const lb = limits.lowerBound;
    const detour = ([left, unless]) => {
      const latest = Math.max(...presence2.slice(left).map((p) => p.latest ?? -Infinity));
      const remaining = lb?.[item(presence2, left).station] ?? Infinity;
      return unless.some((u) => latest <= u.by && (u.remaining === null || remaining < u.remaining) && !u.stations.some((s) => visited[s]));
    };
    if (deferred.some(detour))
      return;
    if (!needs.every((n) => meets(steps, n)))
      return;
    const c = { steps: [...steps], departure: leave, arrival, changes: rides - 1, slack };
    const k = keyOf(c);
    if (every)
      found.push(c);
    else if (!found.some((f) => beats(keyOf(f), k)))
      found = [...found.filter((f) => !beats(k, keyOf(f))), c];
  };
  const places = new Set([limits.origin, ...runs.flatMap((r) => r.calls.map((c) => c.station))]);
  for (const [a, to] of walks)
    for (const b of [a, ...to.keys()])
      places.add(b);
  const bounds = every && needs.length === 0 ? null : reach(departures, walks, limits.destination, limits.missedBy, Math.min(limits.maxChanges + 1, places.size));
  const hopeless = (station, ready) => {
    if (rides === 0 || !bounds)
      return false;
    const last = steps[steps.length - 1];
    const behind = last?.kind === "ride" ? item(last.calls, last.calls.length - 2).station : -1;
    const seen = steps.reduce((n, s) => n + (s.kind === "walk" ? 1 : s.calls.length - 1), 1);
    const [arrival, step] = bounds(station, ready, behind, Math.min(limits.maxChanges + 1 - rides, places.size - seen));
    const bound = {
      dep: leave,
      arr: arrival,
      changes: rides - 1,
      slack: Math.min(slack ?? ENOUGH_BUFFER, ENOUGH_BUFFER)
    };
    if (!every && found.some((f) => beats(keyOf(f), bound)))
      return true;
    return needs.some((n) => (needTime(n) ?? Infinity) < step && !meets(steps, n));
  };
  const explore = (station, ready, deadline, walked, lead) => {
    if (++nodes > maxNodes) {
      complete = false;
      return;
    }
    if (station === limits.destination) {
      record2(ready);
      return;
    }
    if (hopeless(station, ready))
      return;
    if (!walked)
      for (const [to, d] of walks.get(station) ?? []) {
        if (visited[to])
          continue;
        let start;
        if (deadline === null) {
          if (to === limits.destination)
            continue;
          start = limits.from;
        } else {
          start = ready;
          if (start + d > deadline)
            continue;
        }
        const end = start + d;
        steps.push({ kind: "walk", from: station, to, start, end });
        const marks = deadline === null ? [{ station, arrival: null, since: limits.from, slackOut: null, starts: 0, latest: null }] : [];
        marks.push({
          station: to,
          arrival: end,
          since: end,
          slackOut: null,
          starts: deadline === null ? d : null,
          latest: end
        });
        presence2.push(...marks);
        visited[to] = presence2.length;
        explore(to, end, deadline, true, d);
        presence2.length -= marks.length;
        steps.pop();
        visited[to] = 0;
      }
    if (rides > limits.maxChanges)
      return;
    for (const [run, k, dep] of departures.get(station) ?? []) {
      if (used.has(run.trip))
        continue;
      let limit;
      if (deadline === null) {
        const out = dep - lead;
        if (out < limits.from)
          continue;
        if (out > limits.until)
          break;
        limit = out + limits.maxDuration;
      } else {
        if (dep > deadline)
          break;
        if (dep < ready - limits.missedBy)
          continue;
        limit = deadline;
      }
      const all = tripCalls.get(run.trip) ?? [];
      const before = all.slice(0, all.indexOf(item(run.calls, k)));
      let unless = [];
      if (!limits.keepDetours) {
        const u = detourUnless(presence2, before, dep, limit, limits, reached);
        if (u === null)
          continue;
        unless = u;
      }
      const saved = { leave, slack };
      const here = presence2[presence2.length - 1];
      const first = rides === 0;
      if (first || !here)
        presence2.push({ station, arrival: null, since: dep, slackOut: null, starts: lead, latest: null });
      else
        here.slackOut = here.arrival === null ? null : dep - here.arrival;
      if (first) {
        leave = dep - lead;
        const walk = steps[0];
        if (walk?.kind === "walk")
          steps[0] = { ...walk, start: leave, end: leave + walk.end - walk.start };
      } else
        slack = Math.min(slack ?? Infinity, dep - ready);
      used.add(run.trip);
      rides++;
      const stop = presence2.length;
      deferred.push([stop, unless]);
      let latest = dep;
      const passed = [], passedAt = [], through = [], exits = [];
      for (let j = k + 1;j < run.calls.length; j++) {
        const c = item(run.calls, j);
        if (visited[c.station] || c.arr === null || c.arr > limit || c.arr < dep)
          break;
        visited[c.station] = stop + 1;
        latest = Math.max(latest, c.arr);
        passed.push(c.station);
        passedAt.push(j);
        if (run.skips.has(j)) {
          through.push(j - k);
          continue;
        }
        const lb = limits.lowerBound;
        if (lb && !((lb[c.station] ?? Infinity) < (lb[station] ?? -Infinity)))
          continue;
        exits.push({ j, arr: c.arr, latest, through: [...through] });
      }
      let marked = passed.length;
      for (let e = exits.length - 1;e >= 0; e--) {
        const { j, arr, latest: last, through: skipped } = item(exits, e);
        while (item(passedAt, marked - 1) > j)
          visited[item(passed, --marked)] = 0;
        const at = item(run.calls, j).station;
        steps.push({ kind: "ride", trip: run.trip, calls: run.calls.slice(k, j + 1), passes: skipped });
        presence2.push({ station: at, arrival: arr, since: arr, slackOut: null, starts: null, latest: last });
        explore(at, arr, limit, false, 0);
        presence2.pop();
        steps.pop();
      }
      for (const s of passed)
        visited[s] = 0;
      if (first || !here)
        presence2.pop();
      else
        here.slackOut = null;
      deferred.pop();
      rides--;
      used.delete(run.trip);
      ({ leave, slack } = saved);
    }
  };
  visited[limits.origin] = 1;
  explore(limits.origin, limits.from, null, false, 0);
  found.sort((a, b) => b.departure - a.departure || a.arrival - b.arrival);
  return { found, complete };
}

// fallback.ts
var WINDOW = 2 * 60 * 60000;
var EXTRA = 60 * 60000;
var CHANGES = 3;
var SHOWN = 3;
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
  candidates(station, missed, ready) {
    const after = Math.max(missed + 60000, ready);
    const key = `${String(station)}@${String(after)}`;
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
      maxChanges: CHANGES,
      missedBy: 0,
      keepDetours: true,
      lowerBound: null
    };
    const best = bestThrough(g.pieces, g.network, g.names.length, { ...limits, maxChanges: Infinity }, []).found;
    const fastest = Math.min(...best.map((c) => c.arrival - c.departure));
    const bounded = { ...limits, maxDuration: fastest + EXTRA, keepDetours: false };
    const found = everyConnection(g.pieces, g.network, g.names.length, bounded);
    this.cache.set(key, found);
    return found;
  }
  forChange(plan, change) {
    const g = this.ground;
    const t = item(transfers(plan), change);
    const rejoin = rejoins(plan);
    let candidates = this.candidates(t.station, t.departure, t.arrival);
    const rides = plan.steps.filter((s) => s.kind === "ride");
    const boardsAt = item(item(rides, change + 1).calls, 0).station;
    if (boardsAt !== t.station) {
      const listed = new Set(candidates.map((c) => way(c.steps)));
      const fromBoarding = this.candidates(boardsAt, t.departure, t.ready).filter((c) => c.steps[0]?.kind === "ride" && !ridesBack(c, listed));
      candidates = once([...candidates, ...fromBoarding]);
    }
    const ranked = candidates.map((c) => {
      const { back, changes, slack, lands } = standing(c, rejoin, plan.arrival);
      const line = route(c, g.names, g.trips, g.limits.minTransfer, g.clock, back, t.station);
      return { c, back, changes, slack, lands, line };
    });
    ranked.sort((a, b) => a.lands - b.lands || a.changes - b.changes || b.slack - a.slack || byText(a.line, b.line));
    const seen = new Set;
    const shown = ranked.filter((r) => !seen.has(r.line) && seen.add(r.line)).slice(0, SHOWN);
    return shown.map((r) => {
      const first = r.c.steps[0];
      const there = first?.kind === "ride" && item(first.calls, 0).station !== t.station ? t.ready : t.arrival;
      const since = Math.max(t.departure, there);
      return {
        station: t.station,
        line: r.line,
        lands: r.lands,
        pieces: piecesOf(r.c, g.names, g.trips, g.limits.minTransfer, g.clock, {
          start: [t.station, since],
          until: r.back
        })
      };
    });
  }
}
var way = (steps) => signature(steps.map((s) => ({ ...s, start: 0, end: 0 })));
function ridesBack(c, listed) {
  const listedOn = (steps) => listed.has(way(steps));
  let changed = false;
  for (const [i, s] of c.steps.entries()) {
    const rest = c.steps.slice(i + 1);
    if (s.kind === "ride") {
      const through = s.calls.slice(1, -1);
      if (changed && through.some((_, k) => listedOn([{ ...s, calls: s.calls.slice(k + 1) }, ...rest])))
        return true;
      changed = true;
    }
    if (listedOn(rest))
      return true;
  }
  return false;
}
function once(found) {
  const copies = found.flatMap((c) => {
    const first = c.steps.findIndex((s) => s.kind === "ride");
    const ride = c.steps[first];
    if (ride?.kind !== "ride")
      return [];
    const end = item(ride.calls, ride.calls.length - 1);
    const key = `${String(ride.trip)}>${String(end.station)}@${String(end.arr)} ${way(c.steps.slice(first + 1))}`;
    return [{ c, key, board: ride.calls.length, walked: first > 0 }];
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
function rejoins(plan) {
  return new Map(plan.steps.flatMap((s) => s.kind === "ride" ? [[s.trip, alightAt(s)]] : []));
}
function standing(c, rejoin, planned) {
  const rides = c.steps.flatMap((s) => s.kind === "ride" ? [s] : []);
  const at = rides.findIndex((r) => boardAt(r) < (rejoin.get(r.trip) ?? -Infinity));
  const back = at < 0 ? null : at;
  const changes = back ?? rides.length - 1;
  const slack = Math.min(...transfers(c).slice(0, changes).map((x) => x.departure - x.ready));
  return { back, changes, slack, lands: back === null ? c.arrival : planned };
}
var byText = (a, b) => a < b ? -1 : a > b ? 1 : 0;
var arrive = (lands, planned, clock) => `${clock(lands)} (+${duration(Math.max(0, lands - planned))})`;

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
function covers(segments, lines, spot) {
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
    } else
      walks.set(pi, new Set);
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
      } else
        walks.get(pi)?.add(i);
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
  const reach2 = (src) => {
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
          const since = boarded.get(r.trip);
          if (ahead.has(r) || !(since !== undefined && a[0] >= since || r.stops[0] && atMost(ea.get(a[2]), a[0])))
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
  return { rides: all, stays, waits, walks, chainsAt, touching, reach: reach2, moment };
}

// picks.ts
function narrow(picks) {
  if (picks.length === 0)
    return null;
  const reaches = picks.map((p) => p.reach).filter((r) => r !== null);
  const reach2 = reaches.length ? {
    key: picks.map((p) => p.reach?.key ?? p.id).join("|"),
    segments: intersectReach(reaches.map((r) => r.segments))
  } : null;
  const needs = picks.flatMap((p) => p.need === null ? [] : [p.need]);
  return { info: picks.map((p) => p.info).join(" + "), needs, reach: reach2 };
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

// raptor.ts
var capped = (slack) => Math.min(slack ?? ENOUGH_BUFFER, ENOUGH_BUFFER);
var covers2 = (a, b) => (a & b) === b;
function dominates(a, b, timed, origin) {
  return a.dep >= b.dep && (covers2(b.met, timed) ? a.arr <= b.arr : a.arr === b.arr) && a.now <= b.now && a.rides <= b.rides && capped(a.slack) >= capped(b.slack) && covers2(a.met, b.met) && (!a.walked || b.walked) && (a.first === origin || a.first === b.first);
}
var same = (a, b) => a.dep === b.dep && a.arr === b.arr && a.now === b.now && a.rides === b.rides && capped(a.slack) === capped(b.slack) && a.met === b.met && a.walked === b.walked && a.first === b.first;
function joinedRuns(pieces, network2) {
  const byTrip = new Map;
  for (const p of network2.map((pi) => item(pieces, pi))) {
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
function bestConnections(pieces, network2, limits, needs) {
  const runs = joinedRuns(pieces, network2);
  const walks = new Map;
  for (const p of network2.map((pi) => item(pieces, pi))) {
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
  const stretch2 = (trip, a, b) => needs.reduce((m, n, k) => n.kind === "ride" && n.trip === trip && n.from === a.station && n.at === a.dep && n.to === b.station && n.until === b.arr ? m | bit(k) : m, 0);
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
    if (bag.some((o) => dominates(o, l, timedFor(l), origin) && !same(o, l)))
      return false;
    bags.set(l.station, bag.filter((o) => !(dominates(l, o, timedFor(o), origin) && !same(l, o))));
    bags.get(l.station)?.push(l);
    return true;
  };
  const arrived = [];
  const start = {
    dep: 0,
    arr: 0,
    now: 0,
    rides: 0,
    slack: null,
    met: atStation(origin),
    walked: false,
    station: origin,
    first: origin,
    step: null,
    prev: null
  };
  let fresh = [start];
  for (const [to, d] of walks.get(origin) ?? []) {
    if (to === destination)
      continue;
    fresh.push({
      ...start,
      arr: d,
      met: start.met | atStation(to),
      walked: true,
      station: to,
      first: to,
      step: { kind: "walk", from: origin, to, start: 0, end: d },
      prev: start
    });
  }
  for (let round = 1;round <= maxChanges + 1 && fresh.length > 0; round++) {
    const boarding = new Map;
    for (const l of fresh)
      (boarding.get(l.station) ?? boarding.set(l.station, []).get(l.station))?.push(l);
    const next = [];
    for (const run of runs) {
      let aboard = [];
      run.calls.forEach((c, j) => {
        if (aboard.length) {
          const prev = item(run.calls, j - 1);
          const arr = c.arr;
          if (arr === null || c.station === origin)
            aboard = [];
          else
            aboard = aboard.filter((a) => arr >= a.boarded && arr <= a.dep + maxDuration && c.station !== a.from.first);
          const passed = run.skips.has(j);
          for (const a of aboard) {
            a.met |= stretch2(run.trip, prev, c);
            if (!passed)
              a.met |= atStation(c.station);
          }
          for (const a of aboard) {
            if (passed || arr === null)
              continue;
            if (lb !== null && !((lb[c.station] ?? Infinity) < a.bound))
              continue;
            const calls = run.calls.slice(a.board, j + 1);
            const step = {
              kind: "ride",
              trip: run.trip,
              calls,
              passes: calls.flatMap((_, k) => run.skips.has(a.board + k) ? [k] : [])
            };
            const label = {
              dep: a.dep,
              arr,
              now: Math.max(a.now, arr),
              rides: round,
              slack: a.slack,
              met: a.met,
              walked: false,
              station: c.station,
              first: a.from.first,
              step,
              prev: a.from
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
          let dep, now, slack, met;
          if (l.rides === 0) {
            const out = boarded - (l.walked ? l.arr : 0);
            if (out < limits.from || out > limits.until)
              continue;
            dep = out;
            now = boarded;
            slack = null;
            met = l.walked ? l.met | walking(origin, l.station, out) | staying(l.station, boarded, boarded) : l.met;
          } else {
            if (boarded < l.now - missedBy)
              continue;
            dep = l.dep;
            now = l.now;
            slack = Math.min(l.slack ?? Infinity, boarded - l.now);
            met = l.met | staying(l.station, Math.min(l.arr, boarded), Math.max(l.arr, boarded));
          }
          met |= atStation(c.station);
          const bound = lb === null ? Infinity : lb[c.station] ?? -Infinity;
          aboard.push({ from: l, board: j, boarded, dep, now, slack, met, bound });
        }
      });
    }
    const walked = [];
    for (const l of next) {
      for (const [to, d] of walks.get(l.station) ?? []) {
        const end = l.arr + d;
        if (end > l.dep + maxDuration || to === origin || to === l.first)
          continue;
        const label = {
          dep: l.dep,
          arr: end,
          now: Math.max(l.now, end),
          rides: l.rides,
          slack: l.slack,
          met: l.met | staying(l.station, l.arr, l.arr) | walking(l.station, to, l.arr) | atStation(to),
          walked: true,
          station: to,
          first: l.first,
          step: { kind: "walk", from: l.station, to, start: l.arr, end },
          prev: l
        };
        if (to === destination) {
          if (keep(label))
            arrived.push(label);
        } else if (keep(label))
          walked.push(label);
      }
    }
    fresh = [...next, ...walked].filter((l) => bags.get(l.station)?.includes(l));
  }
  const done = (bags.get(destination) ?? []).filter((l) => arrived.includes(l) && covers2(l.met, all));
  const key = (l) => [l.dep, l.arr, l.rides, capped(l.slack)];
  const beaten = (b) => done.some((a) => {
    const [x, y] = [key(a), key(b)];
    return x.some((v, k) => v !== y[k]) && x[0] >= y[0] && x[1] <= y[1] && x[2] <= y[2] && x[3] >= y[3];
  });
  const found = done.filter((l) => !beaten(l)).map((l) => connection(l));
  found.sort((a, b) => b.departure - a.departure || a.arrival - b.arrival);
  return found;
  function connection(l) {
    const steps = [];
    for (let at = l;at?.step; at = at.prev)
      steps.unshift(at.step);
    const first = steps[0];
    if (first?.kind === "walk")
      steps[0] = { ...first, start: l.dep, end: l.dep + first.end };
    return { steps, departure: l.dep, arrival: l.arr, changes: l.rides - 1, slack: l.slack };
  }
}

// plot.ts
var D = load(decodeData(parseJson(byId("data", HTMLScriptElement).text), "data"));
var LISTED = D.chains.length;
var listed = Array.from({ length: LISTED }, (_, i) => i);
var listedBySignature = new Map(D.chains.map((c, i) => [signatureOfPieces(c.pieces.map((pi) => item(D.pieces, pi))), i]));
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
var DETAILS_AT_ONCE = 500;
var MAX_LISTED = 200;
var TIP_LISTED = 8;
var asked = new Set;
var lost = new Set;
var routeOf = (i) => D.details.get(i)?.route ?? (lost.has(i) ? "(details gone: the search has expired, run it again)" : "…");
function detailOf(i) {
  const known = D.details.get(i);
  if (known === undefined)
    want([i]);
  return known;
}
function want(chains) {
  const missing = chains.filter((i) => !D.details.has(i) && !asked.has(i));
  for (let at = 0;at < missing.length; at += DETAILS_AT_ONCE) {
    const ids = missing.slice(at, at + DETAILS_AT_ONCE);
    for (const i of ids)
      asked.add(i);
    (async () => {
      try {
        const response = await fetch(`${D.details_url}?ids=${ids.join(",")}`);
        if (!response.ok && response.status !== 400 && response.status !== 404)
          throw new Error(`status ${String(response.status)}`);
        if (response.ok) {
          const got = decodeDetails(parseJson(await response.text()), "details");
          addDetails(D, got.map((d, k) => [item(ids, k), d]));
        } else
          for (const i of ids)
            lost.add(i);
      } catch {
        for (const i of ids)
          asked.delete(i);
        return;
      }
      panelKey = null;
      if (view)
        view.fbKey = undefined;
      refresh();
    })();
  }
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
  const net = network(D.pieces, D.network, D.chains.slice(0, LISTED));
  const { stays, walks, touching, chainsAt, reach: closure, moment } = net;
  picks = reachedOver(picks, net);
  const edges = net.rides.map((r) => {
    const [a, b] = r.pts;
    const info2 = `${item(D.trips, r.trip)} · ${timeFmt.format(a[0])} ${item(D.names, a[2])} → ${timeFmt.format(b[0])} ${item(D.names, b[2])}`;
    return { ...r, info: info2 };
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
    let reach2 = null;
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
          const r = reach2?.key === key ? reach2 : { key, segments: closure(src) };
          reach2 = r;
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
    const found = [];
    for (const h of document.elementsFromPoint(e.clientX, e.clientY)) {
      if (!(h instanceof SVGPolylineElement))
        continue;
      const i = h.dataset[key];
      if (i !== undefined)
        found.push([distanceToLine(px, py, [...h.points]), Number(i)]);
    }
    return found.sort((a, b) => a[0] - b[0]).map(([, i]) => i);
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
  applyPicks();
  refresh();
}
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
  candidates = withBest(narrow(picks));
  if (candidates)
    pinned = pinAfter(candidates.chains, pinned);
  else if (pinned !== null && pinned >= LISTED)
    pinned = null;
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
  const listed2 = listedBySignature.get(signature(c.steps));
  if (listed2 !== undefined)
    return listed2;
  const add = (p) => {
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
  const changes = [];
  const fallbacks = transfers(c).flatMap((t, change) => {
    const found = alternatives.forChange(c, change).map((a) => ({
      at: item(D.names, a.station),
      line: a.line,
      pieces: a.pieces.map(add),
      arrive: arrive(a.lands, c.arrival, clock)
    }));
    changes.push({ at: item(D.names, t.station), fallbacks: found.length });
    return found;
  });
  D.details.set(i, { route: route(c, D.names, D.trips, D.limits.minTransfer, clock), fallbacks, changes });
  listedBySignature.set(signature(c.steps), i);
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
  return covers(segments, D.pieces, t.spot);
}
function liveStation(s) {
  const segments = candidates?.reach?.segments;
  if (segments === undefined || picks.some((p) => p.id === `station:${String(s)}`))
    return true;
  return touchedBy(segments).has(s);
}
var touchedCache = new WeakMap;
function touchedBy(segments) {
  let found = touchedCache.get(segments);
  if (found === undefined) {
    found = stationsOf(segments, D.pieces);
    touchedCache.set(segments, found);
  }
  return found;
}
var hoverPick = null;
function previewOf(h) {
  if (h === null || !("id" in h) || typeof h.id !== "string" || picks.length === 0)
    return null;
  const target = asPick({ ...h, id: h.id });
  const key = JSON.stringify([target.id, target.reach?.key, picks.map((p) => p.id), metricIndex]);
  if (hoverPick?.key !== key)
    hoverPick = { key, result: withBest(narrow(toggle(picks, target))) };
  return hoverPick.result;
}
function refresh() {
  if (!view)
    return;
  const { svg, x, y, pts, overlay, hoverLayer, fbLayer, labels } = view;
  const strong = [pinned, preview].filter((i) => i !== null);
  const soft = new Set, faded = new Set;
  const pv = previewOf(hoverTarget);
  const reach2 = pv ? pv.reach : hoverTarget?.reach ?? candidates?.reach ?? null;
  const reachFaded = !hoverTarget?.reach && strong.length > 0;
  if (pv)
    pv.chains.forEach((i) => soft.add(i));
  else if (hoverTarget && !hoverTarget.reach)
    hoverTarget.chains.forEach((i) => soft.add(i));
  else if (hoverTarget?.reach?.with)
    hoverTarget.reach.with.forEach((i) => soft.add(i));
  if (candidates)
    candidates.chains.forEach((i) => {
      if (!soft.has(i))
        (strong.length || pv ? faded : soft).add(i);
    });
  svg.classList.toggle("focus", strong.length > 0 || soft.size > 0 || faded.size > 0 || reach2 !== null);
  const key = JSON.stringify([
    strong,
    [...soft].sort((a, b) => a - b),
    [...faded].sort((a, b) => a - b),
    reach2?.key,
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
    if (reach2 && reachFaded) {
      for (const [pi, ...cut] of reach2.segments)
        if (!shown.has(pi))
          draw(pi, "soft faded", ...cut);
    }
    for (const pi of pieces(faded))
      draw(pi, "soft faded");
    for (const pi of bright)
      draw(pi, "soft");
    if (reach2 && !reachFaded) {
      for (const [pi, ...cut] of reach2.segments)
        if (!shown.has(pi))
          draw(pi, "soft", ...cut);
    }
    for (const pi of mine)
      draw(pi, "strong");
    const touched = reach2 ? touchedBy(reach2.segments) : null;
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
  const fbDetail = ((k) => k === null ? undefined : detailOf(k))(fbKey(focus));
  const fk = fbDetail === undefined ? null : fbKey(focus);
  if (fk !== view.fbKey) {
    view.fbKey = fk;
    fbLayer.replaceChildren();
    const fbTargets = [];
    view.fbTargets = fbTargets;
    if (fbDetail !== undefined) {
      const byPiece = new Map, waits = new Map;
      for (const f of fbDetail.fallbacks) {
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
        const t = {
          info: p.info,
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
    const { info: info2, trip } = hoverTarget;
    const swatch2 = trip === undefined ? "" : `<span style="color:${trainColor(trip)}">■</span> `;
    const who = whoAt(hoverTarget, pv);
    tip.innerHTML = `<b>${swatch2}${esc(info2)}</b>${who}`;
    tip.style.display = "block";
  } else {
    tip.style.display = "none";
  }
  renderPanel();
}
var muted = (html) => `<br><span style="color:var(--muted)">${html}</span>`;
function whoAt(h, pv) {
  if (h.fallbacks) {
    const at = [...new Set(h.fallbacks.map((f) => f.at))];
    return `<br><span style="color:var(--accent)">If the change at ${esc(at.join(" / "))} is missed:</span>` + h.fallbacks.map((f) => muted(`• ${esc(f.line)} · arrive ${esc(f.arrive)}`)).join("");
  }
  const chains = pv ? pv.chains : h.chains;
  const k = String(chains.length);
  let note;
  const picked = "id" in h && picks.some((p) => p.id === h.id);
  if (picked)
    note = pv ? `picked · click to remove it: ${k} best connections pass the others` : "picked · click to remove it";
  else if (pv === null)
    note = chains.length ? `${k} of the listed connections · click for the best through it` : "none of the listed connections · click for the best through it";
  else
    note = chains.length ? `${k} best connection${chains.length > 1 ? "s pass" : " passes"} your picks and this · click to narrow to ${chains.length > 1 ? "them" : "it"}` : "no connection passes your picks and this";
  const only = chains.length === 1 ? chains[0] : undefined;
  if (only !== undefined) {
    want([only]);
    const one = `<br><b>${esc(item(D.chains, only).header)}</b><span style="color:var(--muted)">${esc(routeOf(only))}</span>`;
    return pv === null && !picked ? one : muted(note) + one;
  }
  const shown = inListOrder(chains, listKey).slice(0, TIP_LISTED);
  const list = shown.map((i) => `• ${esc(item(D.chains, i).header)}`);
  if (chains.length > shown.length)
    list.push(`… and ${String(chains.length - shown.length)} more`);
  return muted(note) + (list.length ? `<br>${list.join("<br>")}` : "");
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
    const route2 = routeOf(pinned);
    html += `<b>${esc(c.header)}</b>
${esc(route2).replaceAll(" ‖", `
‖`).replaceAll("‖ ", `‖
`)}`;
    let next = 0;
    for (const ch of d?.changes ?? []) {
      html += `

<span class="fb">If the change at ${esc(ch.at)} is missed:</span>`;
      if (ch.fallbacks === 0)
        html += `
<span class="fb">nothing within ${esc(duration(WINDOW))}</span>`;
      for (const f of (d?.fallbacks ?? []).slice(next, next + ch.fallbacks))
        html += `
<span class="fb">• ${esc(f.line)} · arrive ${esc(f.arrive)}</span>`;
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
  panelTitle.textContent = candidates ? picks.length > 1 ? `${n} best connections pass all ${String(picks.length)}` : `${n} best connections pass it` : `${n} best connections`;
  details.replaceChildren();
  const shown = list.slice(0, MAX_LISTED);
  want(shown);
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
    const route2 = routeOf(i);
    const note = i < LISTED ? "" : ` <span class="unlisted">· beaten overall</span>`;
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

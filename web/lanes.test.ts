// The worker's lanes: what a burst of clicks on the plot page does (each
// pick asks for the best connections through the picks, each selection for
// its fallbacks; only the latest of each counts), and what a failed search
// does (review of PR #155, finding 2: one failure stuck for the whole visit).
import { describe, expect, test } from "vitest";
import { Desk, Lanes, type Reply, type Request } from "./lanes";

/** A desk whose tasks run when the test says, recording what it handled and sent; an ask "!why" throws `why`. */
function desk(): { desk: Desk<string, string>; handled: string[]; sent: Reply<string>[]; tasks: (() => void)[] } {
  const handled: string[] = [],
    sent: Reply<string>[] = [],
    tasks: (() => void)[] = [];
  const d = new Desk<string, string>(
    (ask) => {
      handled.push(ask);
      if (ask.startsWith("!")) throw new Error(ask.slice(1));
      return ask.toUpperCase();
    },
    (reply) => sent.push(reply),
    (run) => tasks.push(run),
  );
  return { desk: d, handled, sent, tasks };
}
/** Runs the scheduled tasks, and those they schedule, until none is left. */
function drain(tasks: (() => void)[]): void {
  for (let run = tasks.shift(); run; run = tasks.shift()) run();
}

describe("Desk", () => {
  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("a request replaced on its lane before it started never runs; each lane's latest is answered once", () => {
    const { desk: d, handled, sent, tasks } = desk();
    d.receive({ id: 1, lane: "picks", ask: "ice 593" });
    d.receive({ id: 2, lane: "picks", ask: "ice 593 + ice 374" });
    d.receive({ id: 3, lane: "detail", ask: "09:21" });
    drain(tasks);
    expect(handled).toEqual(["ice 593 + ice 374", "09:21"]);
    expect(sent).toEqual([
      { id: 2, lane: "picks", answer: "ICE 593 + ICE 374" },
      { id: 3, lane: "detail", answer: "09:21" },
    ]);
  });

  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("lanes run in the order they were last asked", () => {
    const { desk: d, handled, tasks } = desk();
    d.receive({ id: 1, lane: "picks", ask: "a" });
    d.receive({ id: 2, lane: "detail", ask: "b" });
    d.receive({ id: 3, lane: "picks", ask: "c" });
    drain(tasks);
    expect(handled).toEqual(["b", "c"]);
  });

  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("one request per task, so one arriving meanwhile still replaces a waiting one", () => {
    const { desk: d, handled, tasks } = desk();
    d.receive({ id: 1, lane: "list", ask: "list" });
    d.receive({ id: 2, lane: "picks", ask: "first pick" });
    // One task scheduled for both.
    expect(tasks).toHaveLength(1);
    tasks.shift()?.();
    expect(handled).toEqual(["list"]);
    d.receive({ id: 3, lane: "picks", ask: "second pick" });
    expect(tasks).toHaveLength(1);
    drain(tasks);
    expect(handled).toEqual(["list", "second pick"]);
    // Nothing waits: nothing more is scheduled until asked.
    expect(tasks).toHaveLength(0);
    d.receive({ id: 4, lane: "picks", ask: "third pick" });
    expect(tasks).toHaveLength(1);
  });

  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("a search that throws is answered with why; the requests waiting still run", () => {
    const { desk: d, handled, sent, tasks } = desk();
    d.receive({ id: 1, lane: "picks", ask: "!out of memory" });
    d.receive({ id: 2, lane: "detail", ask: "09:21" });
    drain(tasks);
    expect(handled).toEqual(["!out of memory", "09:21"]);
    expect(sent).toEqual([
      { id: 1, lane: "picks", failed: "out of memory" },
      { id: 2, lane: "detail", answer: "09:21" },
    ]);
  });
});

describe("Lanes", () => {
  function lanes(): { lanes: Lanes<string, string>; posted: Request<string>[] } {
    const posted: Request<string>[] = [];
    return { lanes: new Lanes<string, string>((r) => posted.push(r)), posted };
  }

  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("only the answer to a lane's latest request is handed on", () => {
    const { lanes: l, posted } = lanes();
    const got: string[] = [];
    l.ask(
      "picks",
      "ice 593",
      (a) => got.push(`first ${a}`),
      (why) => got.push(`first failed: ${why}`),
    );
    l.ask(
      "picks",
      "ice 593 + ice 374",
      (a) => got.push(`second ${a}`),
      (why) => got.push(`second failed: ${why}`),
    );
    expect(posted).toEqual([
      { id: 1, lane: "picks", ask: "ice 593" },
      { id: 2, lane: "picks", ask: "ice 593 + ice 374" },
    ]);
    expect(l.pending("picks")).toBe(true);
    // A worker that answers both (the first had started, and failed or not) or only the second.
    l.receive({ id: 1, lane: "picks", failed: "out of memory" });
    l.receive({ id: 1, lane: "picks", answer: "old" });
    expect(got).toEqual([]);
    expect(l.pending("picks")).toBe(true);
    l.receive({ id: 2, lane: "picks", answer: "new" });
    expect(got).toEqual(["second new"]);
    expect(l.pending("picks")).toBe(false);
    // Once, however often it comes.
    l.receive({ id: 2, lane: "picks", answer: "new" });
    expect(got).toEqual(["second new"]);
  });

  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("a dropped lane's answer is not handed on; other lanes keep theirs", () => {
    const { lanes: l } = lanes();
    const got: string[] = [];
    l.ask(
      "picks",
      "ice 593",
      (a) => got.push(`picks ${a}`),
      (why) => got.push(`picks failed: ${why}`),
    );
    l.ask(
      "detail",
      "09:21",
      (a) => got.push(`detail ${a}`),
      (why) => got.push(`detail failed: ${why}`),
    );
    // Esc clears the picks: their search is of no use any more.
    l.drop("picks");
    expect(l.pending("picks")).toBe(false);
    expect(l.pending("detail")).toBe(true);
    l.receive({ id: 1, lane: "picks", answer: "found" });
    l.receive({ id: 2, lane: "detail", answer: "fallbacks" });
    expect(got).toEqual(["detail fallbacks"]);
  });

  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("a failed request hands on why, closing its lane: asked again, the lane takes the new answer", () => {
    const { lanes: l, posted } = lanes();
    const got: string[] = [];
    const ask = (): void => {
      l.ask(
        "detail",
        "09:21",
        (a) => got.push(`fallbacks ${a}`),
        (why) => got.push(`failed: ${why}`),
      );
    };
    ask();
    l.receive({ id: 1, lane: "detail", failed: "out of memory" });
    expect(got).toEqual(["failed: out of memory"]);
    expect(l.pending("detail")).toBe(false);
    // Once, however often it comes.
    l.receive({ id: 1, lane: "detail", failed: "out of memory" });
    expect(got).toEqual(["failed: out of memory"]);
    ask();
    expect(posted.map((r) => r.id)).toEqual([1, 2]);
    l.receive({ id: 2, lane: "detail", answer: "RE 4711" });
    expect(got).toEqual(["failed: out of memory", "fallbacks RE 4711"]);
  });

  // Origin: feature — computations in a worker, one lane per kind of request, c07965b (PR #155); data invented
  test("the worker failing outside a search fails every request awaited, once, and closes their lanes", () => {
    const { lanes: l } = lanes();
    const got: string[] = [];
    for (const [lane, ask] of [
      ["list", "best"],
      ["detail", "09:21"],
    ] as const)
      l.ask(
        lane,
        ask,
        (a) => got.push(`${lane} ${a}`),
        (why) => got.push(`${lane} failed: ${why}`),
      );
    l.failAll("the worker did not start");
    l.failAll("the worker did not start");
    expect(got).toEqual(["list failed: the worker did not start", "detail failed: the worker did not start"]);
    expect(l.pending("list")).toBe(false);
    expect(l.pending("detail")).toBe(false);
  });

  // Origin: review — c07965b (PR #155, hunter): once the worker could not start,
  // a later pick asked the dead worker and the panel said "Finding
  // connections…" for good.
  test("once the worker failed outside a search, every later request fails with why, after the ask returns, posting nothing", async () => {
    const { lanes: l, posted } = lanes();
    const got: string[] = [];
    const ask = (lane: string): void => {
      l.ask(
        lane,
        "ice 593",
        (a) => got.push(`${lane} ${a}`),
        (why) => got.push(`${lane} failed: ${why}`),
      );
    };
    ask("list");
    l.failAll("the worker did not start");
    l.failAll("Uncaught out of memory");
    got.length = 0;
    ask("picks");
    // Not yet: the asker sees its request pending first, as with a living worker.
    expect(got).toEqual([]);
    expect(l.pending("picks")).toBe(true);
    // Replaced or dropped meanwhile, it is not handed on.
    ask("detail");
    ask("detail");
    ask("list");
    l.drop("list");
    await Promise.resolve();
    expect(got).toEqual(["picks failed: the worker did not start", "detail failed: the worker did not start"]);
    expect(l.pending("picks")).toBe(false);
    expect(l.pending("detail")).toBe(false);
    expect(posted.map((r) => r.lane)).toEqual(["list"]);
  });
});

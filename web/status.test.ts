import { describe, expect, test } from "vitest";
import { parseJson } from "./decode";
import { type Status, decodeProgress, decodeStatus, next } from "./status";

const status = (text: string): Status => decodeStatus(parseJson(text), "status");

describe("decodeStatus", () => {
  // Origin: feature — written with the exhaustive Rust and web tests, aac781a (no PR); data invented
  test("a running search", () => {
    expect(
      status(
        '{"log": ["rough routes"], "now": "3 requests to DB", "done": false, "error": null, "no_connection": null, "back": "/?from=A", "sketch": [{"kind": "asked_train", "trip": 2}]}',
      ),
    ).toEqual({
      log: ["rough routes"],
      now: "3 requests to DB",
      done: false,
      error: null,
      no_connection: null,
      back: "/?from=A",
      sketch: [{ kind: "asked_train", trip: 2 }],
    });
  });

  // Origin: feature — written with the exhaustive Rust and web tests, aac781a (no PR); data invented
  test("rejects malformed status by path", () => {
    const cases: [string, string][] = [
      [
        '{"log": "x", "now": null, "done": false, "error": null, "no_connection": null, "back": ""}',
        "status.log: expected an array",
      ],
      [
        '{"log": [1], "now": null, "done": false, "error": null, "no_connection": null, "back": ""}',
        "status.log[0]: expected a string",
      ],
      [
        '{"log": [], "now": null, "done": "yes", "error": null, "no_connection": null, "back": ""}',
        "status.done: expected a boolean",
      ],
      [
        '{"log": [], "now": 3, "done": false, "error": null, "no_connection": null, "back": ""}',
        "status.now: expected a string",
      ],
      [
        '{"log": [], "now": null, "done": true, "error": 5, "no_connection": null, "back": ""}',
        "status.error: expected a string",
      ],
      [
        '{"log": [], "now": null, "done": true, "error": null, "no_connection": 1, "back": ""}',
        "status.no_connection: expected a string",
      ],
      ['{"log": [], "now": null, "done": true, "error": null, "no_connection": null}', "status.back: expected a value"],
      [
        '{"log": [], "now": null, "done": true, "error": null, "no_connection": null, "back": "", "sketch": [{}]}',
        "status.sketch[0].kind: expected a value",
      ],
      ["[]", "status: expected an object"],
    ];
    for (const [text, message] of cases) expect(() => status(text)).toThrow(message);
  });
});

describe("next", () => {
  const at = (s: Pick<Status, "done" | "error" | "no_connection">): Status => ({
    log: [],
    now: null,
    back: "",
    sketch: [],
    ...s,
  });
  // Origin: feature — written with the exhaustive Rust and web tests, aac781a (no PR); data invented
  test("polls while running, even with an error already set", () => {
    expect(next(at({ done: false, error: null, no_connection: null }))).toEqual({ poll: true });
    expect(next(at({ done: false, error: "late", no_connection: null }))).toEqual({ poll: true });
  });

  // Origin: feature — written with the exhaustive Rust and web tests, aac781a (no PR); data invented
  test("opens the plot when done without error", () => {
    expect(next(at({ done: true, error: null, no_connection: null }))).toEqual({ plot: true });
  });

  // Origin: feature — written with the exhaustive Rust and web tests, aac781a (no PR); data invented
  test("shows why there is no plot, even an empty reason", () => {
    expect(next(at({ done: true, error: "no stop named like A", no_connection: null }))).toEqual({
      error: "no stop named like A",
    });
    expect(next(at({ done: true, error: "", no_connection: null }))).toEqual({ error: "" });
  });

  // Origin: feature — a search that found no connection told apart from a failed one, 14e4e3f (PR #25, Flourish finding 6064); data invented
  test("shows the report of a search that found no connection, apart from failures", () => {
    const report = "rough routes via B\n\nNo connection found.\n";
    expect(next(at({ done: true, error: null, no_connection: report }))).toEqual({ noConnection: report });
    expect(next(at({ done: true, error: null, no_connection: "" }))).toEqual({ noConnection: "" });
  });
});

// Origin: feature — the search's link is its permalink, bdaf82f (no PR); data invented
test("the progress page is told where to poll", () => {
  expect(decodeProgress(parseJson('{"status": "/job/7/status"}'), "data")).toEqual({ status: "/job/7/status" });
  expect(() => decodeProgress(parseJson("{}"), "data")).toThrow("data.status");
});

// The page's searches as its worker (search.worker.ts) runs them, off the
// page's thread: McRAPTOR for the list and for picks (raptor.ts), and a
// connection's fallbacks (fallback.ts). Messages carry plain data only.

import type { Clock } from "./connections";
import { type Alternative, Fallbacks, transfers } from "./fallback";
import type { Connection, Limits, Need, Stretch } from "./model";
import { bestConnections } from "./raptor";
import type { Request } from "./lanes";

/** What the searches run over, sent to the worker once. */
export interface Ground {
  /** The pieces as the search reads them; the network refers to them by index. */
  pieces: Stretch[];
  network: number[];
  limits: Limits;
  names: string[];
  trips: string[];
  /** The zone times in fallbacks' texts are written in. */
  tz: string;
}

export type Ask = { kind: "best"; needs: Need[] } | { kind: "fallbacks"; plan: Connection };
export type Answer = { kind: "best"; found: Connection[] } | { kind: "fallbacks"; changes: Alternative[][] };

/** A message to the worker: the ground first, then requests. */
export type ToWorker = { kind: "ground"; ground: Ground } | ({ kind: "ask" } & Request<Ask>);

/** Times as the page's texts write them ("08:10 CET"), in zone `tz`. */
export function clockIn(tz: string): Clock {
  const format = new Intl.DateTimeFormat("en-GB", {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
    timeZone: tz,
    timeZoneName: "short",
  });
  return (ms) => format.format(ms);
}

/** The searches over one ground, fallbacks kept per change as found. */
export class Searches {
  private readonly fallbacks: Fallbacks;
  constructor(private readonly ground: Ground) {
    this.fallbacks = new Fallbacks({ ...ground, clock: clockIn(ground.tz) });
  }

  answer(ask: Ask): Answer {
    switch (ask.kind) {
      case "best": {
        const { pieces, network, limits } = this.ground;
        return { kind: "best", found: bestConnections(pieces, network, limits, ask.needs) };
      }
      case "fallbacks":
        return {
          kind: "fallbacks",
          changes: transfers(ask.plan).map((_, change) => this.fallbacks.forChange(ask.plan, change)),
        };
    }
  }
}

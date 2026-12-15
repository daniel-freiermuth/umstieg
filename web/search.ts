// The page's searches as its worker (search.worker.ts) runs them, off the
// page's thread: McRAPTOR for the list and for picks (raptor.ts), and a
// connection's fallbacks (fallback.ts). Messages carry plain data only.

import type { Clock } from "./connections";
import { type Alternative, Fallbacks, transfers } from "./fallback";
import type { Connection, Limits, Need, Stretch } from "./model";
import { bestConnections } from "./raptor";
import type { Request } from "./lanes";
import { entry } from "./util";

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

/**
 * A request, with the panel's settings when asked: `restricted`, keeping to boarding and
 * alighting restrictions (the switch), and `minTransfer`, the time needed to change trains.
 * Fallbacks: of each of `plans`, per change, in order.
 */
export type Ask =
  | { kind: "best"; needs: Need[]; restricted: boolean; minTransfer: number }
  | { kind: "fallbacks"; plans: Connection[]; restricted: boolean; minTransfer: number };
export type Answer = { kind: "best"; found: Connection[] } | { kind: "fallbacks"; fallbacks: Alternative[][][] };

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

/** The searches over one ground, fallbacks kept per change as found (per setting of the panel's). */
export class Searches {
  private readonly fallbacks = new Map<string, Fallbacks>();
  constructor(private readonly ground: Ground) {}

  answer(ask: Ask): Answer {
    const { restricted, minTransfer } = ask;
    const limits = { ...this.ground.limits, restricted, minTransfer };
    switch (ask.kind) {
      case "best": {
        const { pieces, network } = this.ground;
        return { kind: "best", found: bestConnections(pieces, network, limits, ask.needs) };
      }
      case "fallbacks": {
        const fallbacks = entry(
          this.fallbacks,
          JSON.stringify([restricted, minTransfer]),
          () => new Fallbacks({ ...this.ground, limits, clock: clockIn(this.ground.tz) }),
        );
        return {
          kind: "fallbacks",
          fallbacks: ask.plans.map((plan) => transfers(plan).map((_, change) => fallbacks.forChange(plan, change))),
        };
      }
    }
  }
}

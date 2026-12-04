// Requests to a worker in lanes: per lane only the latest request counts.
// The worker skips a request that a newer one on its lane replaced before it
// started (`Desk`); the page drops an answer whose request was replaced
// meanwhile, or whose lane it dropped (`Lanes`). So a burst of clicks runs
// one search, and a slow answer never overwrites a newer state. A search
// that fails is answered with why, closing its lane like an answer does; a
// worker that failed outside any search fails every request from then on.

/** A request as sent to the worker. */
export interface Request<A> {
  id: number;
  lane: string;
  ask: A;
}
/** The worker's answer to request `id`, or why its search failed. */
export type Reply<R> = { id: number; lane: string } & ({ answer: R } | { failed: string });

/**
 * The worker's side: requests waiting, the latest per lane, run one at a
 * time in the order their lanes were last asked, each in a task of its own
 * (`schedule`), so requests arriving meanwhile can replace waiting ones.
 */
export class Desk<A, R> {
  private readonly waiting = new Map<string, Request<A>>();
  private scheduled = false;
  constructor(
    private readonly handle: (ask: A) => R,
    private readonly send: (reply: Reply<R>) => void,
    private readonly schedule: (run: () => void) => void,
  ) {}

  receive(request: Request<A>): void {
    // Deleted first, so the lane moves to the end: lanes go in the order last asked.
    this.waiting.delete(request.lane);
    this.waiting.set(request.lane, request);
    this.wake();
  }

  private wake(): void {
    if (this.scheduled || this.waiting.size === 0) return;
    this.scheduled = true;
    this.schedule(() => {
      this.scheduled = false;
      this.next();
    });
  }

  /** Runs the first request waiting (one is: `wake` schedules only then), then wakes for the next. */
  private next(): void {
    for (const { id, lane, ask } of this.waiting.values()) {
      this.waiting.delete(lane);
      let reply: Reply<R>;
      try {
        reply = { id, lane, answer: this.handle(ask) };
      } catch (e) {
        reply = { id, lane, failed: e instanceof Error ? e.message : String(e) };
      }
      this.send(reply);
      break;
    }
    this.wake();
  }
}

/** What becomes of a request: its answer, or why it failed. */
interface Open<R> {
  id: number;
  done: (answer: R) => void;
  failed: (why: string) => void;
}

/** The page's side: asks on a lane, and hands on only the answer to the lane's latest request, or its failure. */
export class Lanes<A, R> {
  private last = 0;
  private readonly open = new Map<string, Open<R>>();
  /** Why the worker failed outside any search, if it did: nothing asked of it will be answered. */
  private dead: string | null = null;
  constructor(private readonly post: (request: Request<A>) => void) {}

  /**
   * Asks on `lane`, replacing what was asked there: `done` gets the answer, `failed` why there is none, unless replaced or dropped first.
   * Never before this returns: with the worker failed (`failAll`), the request fails with its why in a microtask, as if it had answered so.
   */
  ask(lane: string, ask: A, done: (answer: R) => void, failed: (why: string) => void): void {
    const id = ++this.last;
    this.open.set(lane, { id, done, failed });
    const dead = this.dead;
    if (dead === null) this.post({ id, lane, ask });
    else
      queueMicrotask(() => {
        this.receive({ id, lane, failed: dead });
      });
  }

  /** Whether an answer on `lane` is awaited. */
  pending(lane: string): boolean {
    return this.open.has(lane);
  }

  /** No answer on `lane` is wanted any more. */
  drop(lane: string): void {
    this.open.delete(lane);
  }

  /** An answer from the worker, or a failure: handed on if its request is still the lane's latest, closing the lane. */
  receive(reply: Reply<R>): void {
    const open = this.open.get(reply.lane);
    if (open?.id !== reply.id) return;
    this.open.delete(reply.lane);
    if ("failed" in reply) open.failed(reply.failed);
    else open.done(reply.answer);
  }

  /** The worker failed outside any search (it could not start, say): every request awaited fails, its lane closed, and so does every later one (the first why kept). */
  failAll(why: string): void {
    this.dead ??= why;
    const open = [...this.open.values()];
    this.open.clear();
    for (const o of open) o.failed(why);
  }
}

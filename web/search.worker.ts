// The plot page's worker: its searches (search.ts) off the page's thread,
// only the latest request per lane (lanes.ts). Bundled into the page's
// script and started from a Blob (`?worker&inline`): the server embeds one
// script per page.
import { Desk } from "./lanes";
import { type Answer, type Ask, Searches, type ToWorker } from "./search";

let searches: Searches | null = null;
const desk = new Desk<Ask, Answer>(
  (ask) => {
    if (searches === null) throw new Error("asked before the ground came");
    return searches.answer(ask);
  },
  (reply) => {
    postMessage(reply);
  },
  (run) => {
    setTimeout(run, 0);
  },
);
addEventListener("message", (e: MessageEvent<ToWorker>) => {
  if (e.data.kind === "ground") searches = new Searches(e.data.ground);
  else desk.receive(e.data);
});

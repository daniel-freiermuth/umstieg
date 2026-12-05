// Vite: Svelte for the pages' components (build.ts bundles them with this
// config), and the dev server (`npm run dev`).
//
// The pages are templates umstieg fills in, their data included, so the dev
// server has no pages of its own: it asks a running `umstieg serve` (at
// $UMSTIEG, default http://127.0.0.1:8080) for every page request and swaps
// the bundle inlined into the page (`<script type="module" data-entry="plot">`)
// for the entry module served live (`/plot.ts`), with Vite's client for
// reloading. Everything else the pages fetch (stop suggestions, a search's
// status) is passed through as it comes.
import type { IncomingMessage, ServerResponse } from "node:http";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { type Plugin, type ViteDevServer, defineConfig } from "vite";

/** The paths umstieg answers: the form, stop suggestions, a search's page and its status. */
const isUmstieg = (path: string): boolean =>
  path === "/" || path === "/stops" || path === "/search" || path.startsWith("/job/");

/** The page with its inlined bundle replaced by the live entry module. */
const withLiveEntry = (html: string): string =>
  html.replace(
    /<script type="module" data-entry="(\w+)">[\s\S]*?<\/script>/,
    (_, entry: string) => `<script type="module" src="/${entry}.ts"></script>`,
  );

async function proxy(
  server: ViteDevServer,
  upstream: string,
  req: IncomingMessage,
  res: ServerResponse,
): Promise<void> {
  const url = req.url ?? "/";
  const answer = await fetch(new URL(url, upstream), {
    headers: { accept: req.headers.accept ?? "*/*" },
    redirect: "manual",
  });
  res.statusCode = answer.status;
  for (const name of ["content-type", "location", "cache-control"]) {
    const value = answer.headers.get(name);
    if (value !== null) res.setHeader(name, value);
  }
  if (answer.headers.get("content-type")?.startsWith("text/html")) {
    res.end(await server.transformIndexHtml(url, withLiveEntry(await answer.text())));
  } else {
    res.end(Buffer.from(await answer.arrayBuffer()));
  }
}

function umstiegPages(): Plugin {
  const upstream = process.env["UMSTIEG"] ?? "http://127.0.0.1:8080";
  return {
    name: "umstieg-pages",
    apply: "serve",
    configureServer(server) {
      server.config.logger.info(`  pages from umstieg at ${upstream} (UMSTIEG)`);
      server.middlewares.use((req, res, next) => {
        if (!isUmstieg(new URL(req.url ?? "/", "http://dev").pathname)) {
          next();
          return;
        }
        proxy(server, upstream, req, res).catch(next);
      });
    },
  };
}

export default defineConfig({
  plugins: [svelte(), umstiegPages()],
  // No index.html of its own: every page comes from umstieg.
  appType: "custom",
});

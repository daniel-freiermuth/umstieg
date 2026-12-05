// Bundles each page script into one self-contained, minified ES module in
// dist/ (or the directory given as the first argument), which src/page.rs
// inlines into a <script type="module">, its Svelte components compiled in
// (vite.config.ts). One Vite build per entry: a multi-entry build would
// split the shared modules into chunks imported at runtime. Source maps go
// next to the bundles ("hidden": no sourceMappingURL comment, as an inlined
// script has no URL to resolve it against); the binary embeds only the
// bundles.
import { build } from "vite";

const outDir = process.argv[2] ?? "dist";
for (const name of ["plot", "form", "progress"]) {
  await build({
    configFile: "vite.config.ts",
    logLevel: "warn",
    build: {
      outDir,
      emptyOutDir: false,
      copyPublicDir: false,
      minify: true,
      sourcemap: "hidden",
      target: "es2022",
      lib: { entry: `${name}.ts`, formats: ["es"], fileName: () => `${name}.js` },
      // Whitespace too: for an ES library Vite keeps it (and its pure
      // annotations) for the library's users to tree-shake; a page has none.
      rolldownOptions: { output: { minify: true } },
    },
  });
}

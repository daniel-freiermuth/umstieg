// Bundles each page script into one self-contained ES module in dist/ (or the
// directory given as the first argument), which src/page.rs inlines into a
// <script type="module">. One Vite build per entry: a multi-entry build would
// split the shared modules into chunks imported at runtime.
import { build } from "vite";

const outDir = process.argv[2] ?? "dist";
for (const name of ["plot", "form", "progress"]) {
  await build({
    configFile: false,
    logLevel: "warn",
    build: {
      outDir,
      emptyOutDir: false,
      copyPublicDir: false,
      minify: false,
      target: "es2022",
      lib: { entry: `${name}.ts`, formats: ["es"], fileName: () => `${name}.js` },
    },
  });
}

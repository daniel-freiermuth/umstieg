// Svelte, for the Vite plugin, svelte-check and ESLint alike: components in
// Svelte 5's runes mode only, their styles injected by their script (the
// server inlines one script per page and no stylesheet).
import type { SvelteConfig } from "@sveltejs/vite-plugin-svelte";

const config: SvelteConfig = { compilerOptions: { runes: true, css: "injected" } };
export default config;

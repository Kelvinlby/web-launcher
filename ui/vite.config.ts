import { defineConfig } from "vite";

// The minifier drops comments, so what the licenses ask for is put in front afterwards.
const notice = `/*!
 * Contains icons from Lucide (https://lucide.dev), ISC License, Copyright (c) 2026 Lucide Icons and Contributors.
 * Some of them come from Feather, MIT License, Copyright (c) 2013-present Cole Bemis.
 * Both licenses in full: ui/THIRD_PARTY.md in the source of Web Launcher.
 */`;

// The daemon embeds these files by name, so the names carry no hash.
export default defineConfig({
  build: {
    target: "es2022",
    modulePreload: false,
    cssCodeSplit: false,
    assetsInlineLimit: 0,
    rollupOptions: { output: { entryFileNames: "app.js", assetFileNames: "app[extname]", codeSplitting: false, postBanner: notice } },
  },
});

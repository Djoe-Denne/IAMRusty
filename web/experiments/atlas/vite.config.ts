import { defineConfig } from "vite";

export default defineConfig({
  base: "./",
  build: { cssCodeSplit: false, modulePreload: false, license: { fileName: "THIRD-PARTY-NOTICES.md" } },
});

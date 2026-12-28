import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { importBoundaries } from "./tooling/import-boundaries.ts";

const backend = process.env.AIFORALL_DEV_API ?? "http://127.0.0.1:8080";

export default defineConfig({
  plugins: [importBoundaries(), react()],
  build: {
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: "vendor-react",
              test: /node_modules[\\/](?:react|react-dom|react-router|scheduler)[\\/]/,
              priority: 20,
            },
            {
              name: "vendor-mui",
              test: /node_modules[\\/](?:@mui|@emotion)[\\/]/,
              priority: 15,
            },
          ],
        },
      },
    },
  },
  server: {
    host: "127.0.0.1",
    strictPort: true,
    proxy: {
      "^/(iam|manifesto|hive|telegraph|lazaret)(/|$)": backend,
    },
  },
});

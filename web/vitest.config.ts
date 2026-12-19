import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

const sonarProjectRoot = process.env.AIFORALL_SONAR_PROJECT_ROOT;

export default defineConfig({
  plugins: [react()],
  test: {
    include: ["src/**/*.test.{ts,tsx}", "tooling/**/*.test.ts"],
    coverage: {
      include: ["src/**/*.{ts,tsx}"],
      exclude: ["**/*.test.{ts,tsx}"],
      reporter: ["text", "json", ["lcov", sonarProjectRoot ? { projectRoot: sonarProjectRoot } : {}]],
    },
  },
});

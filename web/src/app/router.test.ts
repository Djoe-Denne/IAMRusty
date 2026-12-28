import type { RouteObject } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const createBrowserRouter = vi.hoisted(() => vi.fn<(routes: RouteObject[]) => void>());

vi.mock("react-router", async (importOriginal) => ({
  ...await importOriginal<typeof import("react-router")>(),
  createBrowserRouter,
}));

beforeEach(() => {
  vi.resetModules();
  createBrowserRouter.mockClear();
});

afterEach(() => {
  vi.unstubAllEnvs();
});

describe("Web routes", () => {
  it("registers the reference as a lazy development route", async () => {
    vi.stubEnv("DEV", true);
    await import("./router");

    const routes = createBrowserRouter.mock.calls[0]?.[0];
    expect(routes?.find((route) => route.path === "/account/settings")?.lazy).toBeTypeOf("function");
    expect(routes?.find((route) => route.path === "/ui-reference")?.lazy).toBeTypeOf("function");
    expect(routes?.find((route) => route.path === "/ui-security")?.lazy).toBeTypeOf("function");
  });

  it("omits the reference from the production router", async () => {
    vi.stubEnv("DEV", false);
    await import("./router");

    const paths = createBrowserRouter.mock.calls[0]?.[0].map((route) => route.path);
    expect(paths).toContain("/");
    expect(paths).not.toContain("/ui-reference");
    expect(paths).not.toContain("/ui-security");
  });
});

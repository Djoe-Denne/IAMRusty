import { RouterContextProvider, type LoaderFunctionArgs } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { backendStatusLoader } from "./BackendStatusPage";

const request = new Request("https://aiforall.example/status");
const args: LoaderFunctionArgs = {
  request,
  params: {},
  context: new RouterContextProvider(),
  url: new URL(request.url),
  pattern: "/status",
};

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("backend status loader", () => {
  it("requests only the public key set and keeps the router's cancellation signal", async () => {
    const fetch = vi.fn().mockResolvedValue(Response.json({ keys: [] }));
    vi.stubGlobal("fetch", fetch);

    await expect(backendStatusLoader(args)).resolves.toBe(true);
    expect(fetch).toHaveBeenCalledExactlyOnceWith("/iam/.well-known/jwks.json", {
      mode: "same-origin",
      credentials: "omit",
      cache: "no-store",
      redirect: "error",
      referrerPolicy: "no-referrer",
      headers: { Accept: "application/json" },
      signal: request.signal,
    });
  });

  it.each([null, {}, "unexpected", { keys: "unexpected" }])(
    "does not report success for a response without a key array (%j)",
    async (data) => {
      vi.stubGlobal("fetch", vi.fn().mockResolvedValue(Response.json(data)));
      await expect(backendStatusLoader(args)).resolves.toBe(false);
    },
  );

  it("does not report success when the API returns an error", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(Response.json({ keys: [] }, { status: 503 })));
    await expect(backendStatusLoader(args)).resolves.toBe(false);
  });

  it("does not report success when the API returns a non-JSON content type", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(new Response("<html>error</html>", { status: 200, headers: { "content-type": "text/html" } })),
    );
    await expect(backendStatusLoader(args)).resolves.toBe(false);
  });
});

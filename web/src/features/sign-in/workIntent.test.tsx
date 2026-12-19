// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BindingUnavailable } from "./browserKey";
import { forgetWork, readWork, rememberWork, useWorkChoices, workContext } from "./workIntent";

const VALID_ID = "A".repeat(43);
const VALID_KEY = "B".repeat(43);
const CONN_ID = "11111111-2222-4333-8444-555555555555";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

afterEach(() => {
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("workContext and sessionStorage persistence", () => {
  it("parses valid work contexts and normalizes returnTo", () => {
    expect(workContext(null)).toBeUndefined();
    expect(workContext({ entry: "short", returnTo: "/" })).toBeUndefined();
    expect(workContext({ entry: VALID_ID })).toBeUndefined();
    expect(workContext({ entry: VALID_ID, returnTo: "https://evil.example", guided: true })).toEqual({
      entry: VALID_ID,
      returnTo: "/",
      guided: true,
    });
    expect(workContext({ entry: VALID_ID, returnTo: "/account/settings" })).toEqual({
      entry: VALID_ID,
      returnTo: "/account/settings",
      guided: false,
    });
  });

  it("remembers, reads, expires, and forgets work contexts safely", () => {
    rememberWork("login", { entry: VALID_ID, returnTo: "/account/settings", guided: true }, VALID_KEY);
    expect(readWork("login")).toEqual({
      entry: VALID_ID,
      returnTo: "/account/settings",
      guided: true,
      keyId: VALID_KEY,
    });

    forgetWork("login", "C".repeat(43));
    expect(readWork("login")?.keyId).toBe(VALID_KEY);
    forgetWork("login", VALID_KEY);
    expect(readWork("login")).toBeUndefined();

    window.sessionStorage.setItem("oodhive-work-signup", "{bad");
    expect(readWork("signup")).toBeUndefined();
    window.sessionStorage.setItem("oodhive-work-signup", JSON.stringify({ entry: VALID_ID, returnTo: "/", expires: "nope" }));
    expect(readWork("signup")).toBeUndefined();

    const expired = JSON.stringify({ entry: VALID_ID, returnTo: "/", expires: Date.now() - 1000, keyId: "bad" });
    window.sessionStorage.setItem("oodhive-work-login", expired);
    expect(readWork("login")).toBeUndefined();
    expect(window.sessionStorage.getItem("oodhive-work-login")).toBeNull();

    window.sessionStorage.setItem("oodhive-work-link", expired);
    expect(readWork("link")).toBeUndefined();
    expect(window.sessionStorage.getItem("oodhive-work-link")).toBe(expired);

    window.sessionStorage.setItem(
      "oodhive-work-pending-link",
      JSON.stringify({ entry: VALID_ID, returnTo: "/status", expires: Date.now() + 60_000, keyId: "invalid" }),
    );
    expect(readWork("pending-link")).toEqual({
      entry: VALID_ID,
      returnTo: "/status",
      guided: false,
      keyId: undefined,
    });
    forgetWork("pending-link");
    expect(readWork("pending-link")).toBeUndefined();
  });

  it("maps storage errors on rememberWork to BindingUnavailable and tolerates forgetWork errors", () => {
    vi.spyOn(window.sessionStorage, "setItem").mockImplementation(() => { throw new Error("quota"); });
    expect(() => { rememberWork("login", { entry: VALID_ID, returnTo: "/" }); }).toThrow(BindingUnavailable);

    vi.spyOn(window.sessionStorage, "removeItem").mockImplementation(() => { throw new Error("denied"); });
    expect(() => { forgetWork("login"); }).not.toThrow();
  });
});

describe("useWorkChoices", () => {
  it("discovers choices for an entry and clears on failure or undefined entry", async () => {
    const fetchMock = vi.spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(new Response(JSON.stringify({
        connections: [{ connection_id: CONN_ID, label: "Orion", signup_available: true }],
      }), { status: 200, headers: { "content-type": "application/json" } }))
      .mockRejectedValueOnce(new Error("offline"));

    let observed: ReturnType<typeof useWorkChoices>;
    function Probe({ entry }: Readonly<{ entry: string | undefined }>) {
      observed = useWorkChoices(entry);
      return <div>{observed?.length ?? "none"}</div>;
    }

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<Probe entry={undefined} />);
      });
      expect(observed).toBeUndefined();

      await flush(() => { root?.render(<Probe entry={VALID_ID} />); });
      expect(observed).toEqual([{ connection_id: CONN_ID, label: "Orion", signup_available: true }]);
      expect(fetchMock).toHaveBeenCalledTimes(1);

      const otherEntry = "D".repeat(43);
      await flush(() => { root?.render(<Probe entry={otherEntry} />); });
      expect(observed).toBeUndefined();
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

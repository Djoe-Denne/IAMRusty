// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { createMemoryRouter, MemoryRouter, RouterContextProvider, RouterProvider, type LoaderFunctionArgs } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiAppearanceProvider } from "../../shared/ui/UiAppearanceProvider";
import * as browserClient from "./browserClient";
import { emailVerificationLoader, EmailVerificationPage } from "./EmailVerificationPage";
import { ProtectionNotice } from "./ProtectionNotice";
import { VerificationResend } from "./VerificationResend";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

function loaderArgs(url: string, signal?: AbortSignal): LoaderFunctionArgs {
  return {
    request: new Request(url, signal ? { signal } : undefined),
    params: {},
    context: new RouterContextProvider(),
    url: new URL(url),
    pattern: "/verify-email",
  };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("emailVerificationLoader and EmailVerificationPage", () => {
  it("validates query parameters and maps backend outcomes", async () => {
    expect(await emailVerificationLoader(loaderArgs("https://app.test/verify-email"))).toEqual({ kind: "invalid" });
    expect(await emailVerificationLoader(loaderArgs("https://app.test/verify-email?email=a&email=b&token=t"))).toEqual({ kind: "invalid" });

    const fetchSpy = vi.spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(new Response(JSON.stringify({ message: "verified" }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: { error_code: "verification_token_expired" } }), { status: 400 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: { error_code: "invalid_token" } }), { status: 400 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: "boom" }), { status: 500 }))
      .mockRejectedValueOnce(new Error("network"));

    const validFragmentUrl = "https://app.test/verify-email#email=alice%40example.test&token=tok123";
    expect(await emailVerificationLoader(loaderArgs(validFragmentUrl))).toEqual({ kind: "confirmed" });
    expect(fetchSpy).toHaveBeenCalledWith(
      "/iam/api/auth/verify",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ email: "alice@example.test", token: "tok123" }),
      }),
    );
    const validLegacyUrl = "https://app.test/verify-email?email=alice%40example.test&token=tok123";
    expect(await emailVerificationLoader(loaderArgs(validLegacyUrl))).toEqual({ kind: "expired", email: "alice@example.test" });
    expect(await emailVerificationLoader(loaderArgs(validFragmentUrl))).toEqual({ kind: "invalid" });
    expect(await emailVerificationLoader(loaderArgs(validFragmentUrl))).toEqual({ kind: "unavailable" });
    expect(await emailVerificationLoader(loaderArgs(validFragmentUrl))).toEqual({ kind: "unavailable" });
  });

  it("renders confirmed, expired, invalid, and unavailable views", async () => {
    const cases = [
      [{ kind: "confirmed" as const }, "L’adresse e-mail est confirmée"],
      [{ kind: "expired" as const, email: "alice@example.test" }, "Ce lien de confirmation a expiré"],
      [{ kind: "invalid" as const }, "Ce lien de confirmation n’est pas valide"],
      [{ kind: "unavailable" as const }, "momentanément indisponible"],
    ] as const;

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      root = createRoot(container);
      for (const [data, expectedText] of cases) {
        const router = createMemoryRouter(
          [{ path: "/verify-email", loader: () => data, element: <EmailVerificationPage /> }],
          { initialEntries: ["/verify-email"] },
        );
        await flush(() => {
          root?.render(<UiAppearanceProvider><RouterProvider router={router} /></UiAppearanceProvider>);
        });
        expect(container.textContent).toContain(expectedText);
      }

      window.history.replaceState(null, "", "/verify-email#email=alice%40example.test&token=secret-token");
      const router = createMemoryRouter(
        [{ path: "/verify-email", loader: () => ({ kind: "confirmed" as const }), element: <EmailVerificationPage /> }],
        { initialEntries: ["/verify-email"] },
      );
      await flush(() => {
        root?.render(<UiAppearanceProvider><RouterProvider router={router} /></UiAppearanceProvider>);
      });
      expect(window.location.search).toBe("");
      expect(window.location.hash).toBe("");
      expect(window.location.pathname).toBe("/verify-email");
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

describe("VerificationResend", () => {
  it("sends verification email and surfaces sent and unavailable states", async () => {
    const spy = vi.spyOn(browserClient, "resendVerification")
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error("unavailable"));

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<VerificationResend email="alice@example.test" primary />);
      });
      const button = container.querySelector("button");
      if (!(button instanceof HTMLButtonElement)) throw new Error("Missing resend button");
      await flush(() => { button.click(); });
      expect(spy).toHaveBeenCalledTimes(1);
      expect(container.textContent).toContain("un e-mail de confirmation a été envoyé");

      await flush(() => { button.click(); });
      expect(container.textContent).toContain("L’envoi est momentanément indisponible");
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

describe("ProtectionNotice", () => {
  it("hides when no recommendation exists and dismisses when shown", async () => {
    vi.spyOn(browserClient, "hasRecommendation").mockReturnValueOnce(false).mockReturnValueOnce(true);
    const consumeSpy = vi.spyOn(browserClient, "consumeRecommendation").mockImplementation(() => {});
    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<MemoryRouter><ProtectionNotice key="none" bindingKeyId="k1" /></MemoryRouter>);
      });
      expect(container.textContent).toBe("");
      expect(consumeSpy).toHaveBeenCalledWith("k1");

      await flush(() => {
        root?.render(<MemoryRouter><ProtectionNotice key="shown" bindingKeyId="k2" /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Renforce la protection de ton compte");
      const dismiss = Array.from(container.querySelectorAll("button")).find(b => b.textContent.includes("Pas maintenant"));
      await flush(() => { dismiss?.click(); });
      expect(container.textContent).toBe("");
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

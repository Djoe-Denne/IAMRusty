// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as browserClient from "../features/sign-in/browserClient";
import * as admin from "../features/work-admin/administration";
import { UiAppearanceProvider } from "../shared/ui/UiAppearanceProvider";
import { testReturnLoader, WorkAdminRoute } from "./WorkAdminRoute";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

const USER_ID = "77777777-8888-4999-8aaa-bbbbbbbbbbbb";
const KEY_ID = "K".repeat(43);

function clickButton(container: HTMLElement, text: string) {
  const button = Array.from(container.querySelectorAll("button")).find(b => b.textContent.trim() === text);
  if (!button) throw new Error(`Button not found: ${text}`);
  button.click();
}

afterEach(() => {
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("WorkAdminRoute and testReturnLoader", () => {
  it("guards testReturnLoader and renders WorkAdminRoute unavailable and verified states", async () => {
    expect(testReturnLoader()).toBeInstanceOf(Response);
    window.sessionStorage.setItem(admin.testKey, "{}");
    expect(testReturnLoader()).toBeNull();

    vi.spyOn(browserClient, "browserAccount")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("session_unavailable"))
      .mockResolvedValueOnce({
        id: USER_ID, username: "alice", email: "a@example.test", avatar_url: null, bindingKeyId: KEY_ID, github_linked: false,
      });

    const router = createMemoryRouter([
      { path: "/work-connections", element: <WorkAdminRoute /> },
    ], { initialEntries: ["/work-connections"] });

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<UiAppearanceProvider><RouterProvider router={router} /></UiAppearanceProvider>);
      });
      expect(container.textContent).toContain("Session indisponible");
      await flush(() => { clickButton(container, "Réessayer"); });
      expect(container.textContent).toContain("Indiquez l’organisation");
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

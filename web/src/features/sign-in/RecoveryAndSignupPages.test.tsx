// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { createMemoryRouter, MemoryRouter, RouterContextProvider, RouterProvider, type LoaderFunctionArgs } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiAppearanceProvider } from "../../shared/ui/UiAppearanceProvider";
import * as browserClient from "./browserClient";
import { githubSignupLoader, GithubSignupPage } from "./GithubSignupPage";
import * as recoveryClient from "./passwordRecoveryClient";
import { PasswordRecoveryPage } from "./PasswordRecoveryPage";
import { rememberWork } from "./workIntent";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

const ENTRY = "E".repeat(43);
const KEY_ID = "K".repeat(43);
const USER_ID = "33333333-4444-4555-8666-777777777777";

function getInput(container: HTMLElement, name: string): HTMLInputElement {
  const el = container.querySelector(`input[name="${name}"]`);
  if (!(el instanceof HTMLInputElement)) throw new Error(`Missing input: ${name}`);
  return el;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
  if (typeof setter === "function") Reflect.apply(setter, input, [value]);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function clickButton(container: HTMLElement, text: string) {
  const button = Array.from(container.querySelectorAll("button")).find(b => b.textContent.trim() === text);
  if (!button) throw new Error(`Button not found: ${text}`);
  button.click();
}

function loaderArgs(url: string): LoaderFunctionArgs {
  return {
    request: new Request(url),
    params: {},
    context: new RouterContextProvider(),
    url: new URL(url),
    pattern: "/signup/complete",
  };
}

afterEach(() => {
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("PasswordRecoveryPage", () => {
  it("handles request submission, invalid hash, validation retry, and password confirmation", async () => {
    const spy = vi.spyOn(recoveryClient, "recoverPassword")
      .mockResolvedValueOnce("invalid-input")
      .mockResolvedValueOnce("ok")
      .mockResolvedValueOnce("unavailable")
      .mockResolvedValueOnce("ok")
      .mockResolvedValueOnce("invalid-input")
      .mockResolvedValueOnce("ok");

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(
          <UiAppearanceProvider>
            <MemoryRouter initialEntries={["/reset-password"]}>
              <PasswordRecoveryPage />
            </MemoryRouter>
          </UiAppearanceProvider>,
        );
      });
      await flush(() => {
        setInputValue(getInput(container, "email"), "alice@example.test");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Vérifie les informations");

      await flush(() => {
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("un lien de réinitialisation lui sera envoyé");

      await flush(() => {
        root?.render(
          <UiAppearanceProvider>
            <MemoryRouter key="bad-hash" initialEntries={["/reset-password#bad"]}>
              <PasswordRecoveryPage />
            </MemoryRouter>
          </UiAppearanceProvider>,
        );
      });
      expect(container.textContent).toContain("Ce lien est invalide");

      await flush(() => {
        root?.render(
          <UiAppearanceProvider>
            <MemoryRouter key="valid-hash" initialEntries={["/reset-password#token=abc123"]}>
              <PasswordRecoveryPage />
            </MemoryRouter>
          </UiAppearanceProvider>,
        );
      });
      expect(container.textContent).toContain("momentanément indisponible");

      await flush(() => { clickButton(container, "Réessayer"); });
      expect(container.querySelector('input[name="new-password"]')).not.toBeNull();

      await flush(() => {
        setInputValue(getInput(container, "new-password"), "weak");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("ne respecte pas les critères");

      await flush(() => {
        setInputValue(getInput(container, "new-password"), "StrongPass123!");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Mot de passe réinitialisé");
      expect(spy).toHaveBeenCalledTimes(6);
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

describe("GithubSignupPage and githubSignupLoader", () => {
  it("loads GitHub and enterprise preparations and maps terminal problems", async () => {
    vi.spyOn(browserClient, "readProviderSignup")
      .mockResolvedValueOnce({ bindingKeyId: KEY_ID, username: "alice", email: "alice@example.test" })
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("existing_account"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("provider_sign_in_required"));

    expect(await githubSignupLoader(loaderArgs("https://app.test/signup/complete"))).toMatchObject({
      enterprise: false,
      preparation: { bindingKeyId: KEY_ID, username: "alice", email: "alice@example.test" },
    });
    expect(await githubSignupLoader(loaderArgs("https://app.test/signup/complete"))).toMatchObject({
      enterprise: false,
      problem: { signInPath: browserClient.guidedExistingSignInPath },
    });

    expect(await githubSignupLoader(loaderArgs("https://app.test/signup/complete?method=work"))).toMatchObject({
      enterprise: true,
      problem: { terminal: true },
    });

    rememberWork("signup", { entry: ENTRY, returnTo: "/account/settings" }, KEY_ID);
    const linked = await githubSignupLoader(loaderArgs("https://app.test/signup/complete?method=work"));
    expect(linked).toMatchObject({ enterprise: true, problem: { linked: true, terminal: true } });
    expect(window.sessionStorage.getItem("oodhive-work-signup")).toBeNull();
  });

  it("submits provider signup, retries session verification, and cancels enterprise signup", async () => {
    vi.spyOn(browserClient, "confirmProviderSignup")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("username_taken"))
      .mockResolvedValueOnce({ kind: "authenticated", userId: USER_ID, returnTo: "/account/settings" });
    vi.spyOn(browserClient, "browserAccount")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("authentication_unavailable"))
      .mockResolvedValueOnce({
        id: USER_ID, username: "alice_ok", email: "a@example.test", avatar_url: null, bindingKeyId: KEY_ID, github_linked: false,
      });
    const cancelSpy = vi.spyOn(browserClient, "cancelWorkSignup").mockResolvedValueOnce(undefined);

    rememberWork("signup", { entry: ENTRY, returnTo: "/account/settings" }, KEY_ID);
    const router = createMemoryRouter([
      {
        path: "/signup/complete",
        loader: () => ({
          enterprise: true,
          work: { entry: ENTRY, returnTo: "/account/settings" },
          preparation: { bindingKeyId: KEY_ID, username: "alice", email: null },
        }),
        element: <GithubSignupPage />,
      },
      { path: "/account/settings", element: <div>SETTINGS_OK</div> },
      { path: "/signup", element: <div>SIGNUP_RETURN</div> },
    ], { initialEntries: ["/signup/complete?method=work"] });

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<UiAppearanceProvider><RouterProvider router={router} /></UiAppearanceProvider>);
      });
      await flush(() => {
        setInputValue(getInput(container, "username"), "taken");
        setInputValue(getInput(container, "email"), "alice@example.test");
      });
      await flush(() => {
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("déjà pris");

      await flush(() => { setInputValue(getInput(container, "username"), "alice_ok"); });
      await flush(() => {
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Vérifier la session");

      await flush(() => { clickButton(container, "Vérifier la session"); });
      expect(container.textContent).toContain("SETTINGS_OK");

      rememberWork("signup", { entry: ENTRY, returnTo: "/account/settings" }, KEY_ID);
      const cancelRouter = createMemoryRouter([
        {
          path: "/signup/complete",
          loader: () => ({
            enterprise: true,
            work: { entry: ENTRY, returnTo: "/account/settings" },
            preparation: { bindingKeyId: KEY_ID, username: "alice", email: "alice@example.test" },
          }),
          element: <GithubSignupPage />,
        },
        { path: "/signup", element: <div>SIGNUP_RETURN</div> },
      ], { initialEntries: ["/signup/complete?method=work"] });
      await flush(() => {
        root?.render(<UiAppearanceProvider><RouterProvider router={cancelRouter} /></UiAppearanceProvider>);
      });
      await flush(() => { clickButton(container, "Annuler l’inscription"); });
      expect(cancelSpy).toHaveBeenCalledTimes(1);
      expect(container.textContent).toContain("SIGNUP_RETURN");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

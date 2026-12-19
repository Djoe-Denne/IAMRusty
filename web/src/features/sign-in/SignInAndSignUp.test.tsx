// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { createMemoryRouter, MemoryRouter, RouterContextProvider, RouterProvider, type LoaderFunctionArgs } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiAppearanceProvider } from "../../shared/ui/UiAppearanceProvider";
import * as browserClient from "./browserClient";
import * as browserKey from "./browserKey";
import { SignInPage, signInLoader } from "./SignInPage";
import { SignUpPage } from "./SignUpPage";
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
const CONN_ID = "11111111-2222-4333-8444-555555555555";
const USER_ID = "22222222-3333-4444-8555-666666666666";

function loaderArgs(url: string): LoaderFunctionArgs {
  return {
    request: new Request(url),
    params: {},
    context: new RouterContextProvider(),
    url: new URL(url),
    pattern: "/login",
  };
}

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

afterEach(() => {
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("signInLoader", () => {
  it("loads initial work choices and handles discovery failures", async () => {
    expect(await signInLoader(loaderArgs("https://app.test/login"))).toEqual({ state: { kind: "credentials" } });
    expect(await signInLoader(loaderArgs("https://app.test/login?entry=a&entry=b"))).toEqual({ state: { kind: "credentials" } });

    vi.spyOn(browserClient, "browserWorkConnections")
      .mockResolvedValueOnce([{ connection_id: CONN_ID, label: "Annuaire Orion", signup_available: true }])
      .mockRejectedValueOnce(new Error("down"));

    const loaded = await signInLoader(loaderArgs(`https://app.test/login?entry=${ENTRY}`));
    expect(loaded).toEqual({
      state: { kind: "credentials" },
      work: { entry: ENTRY, connections: [{ connection_id: CONN_ID, label: "Annuaire Orion", signup_available: true }] },
    });
    expect(await signInLoader(loaderArgs(`https://app.test/login?entry=${ENTRY}`))).toEqual({ state: { kind: "credentials" } });
  });

  it("completes GitHub and enterprise sign-in callbacks including verification, redirect, and error paths", async () => {
    vi.spyOn(browserKey, "selectedWorkLogin").mockReturnValueOnce(undefined);
    expect(await signInLoader(loaderArgs("https://app.test/login/complete?method=work"))).toEqual({
      state: { kind: "credentials", error: "expired" },
    });

    rememberWork("login", { entry: ENTRY, returnTo: "/account/settings" }, KEY_ID);
    vi.spyOn(browserKey, "selectedWorkLogin").mockReturnValueOnce(KEY_ID);
    const clearSpy = vi.spyOn(browserKey, "clearWorkLogin").mockImplementation(() => {});
    vi.spyOn(browserClient, "browserSignIn")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("provider_authentication_failed"))
      .mockResolvedValueOnce({ kind: "verification" })
      .mockResolvedValueOnce({ kind: "authenticated", userId: USER_ID, returnTo: "/account/settings" })
      .mockResolvedValueOnce({ kind: "authenticated", userId: USER_ID, returnTo: "/" });

    const unlinked = await signInLoader(loaderArgs("https://app.test/login/complete?method=work"));
    expect(unlinked).toMatchObject({
      state: { kind: "credentials", error: "work-unlinked" },
      retryWork: { entry: ENTRY, returnTo: "/account/settings" },
    });
    expect(clearSpy).toHaveBeenCalledWith(KEY_ID);

    expect(await signInLoader(loaderArgs("https://app.test/login/complete"))).toEqual({
      state: { kind: "verification", source: "github" },
    });

    rememberWork("pending-link", { entry: ENTRY, returnTo: "/account/settings" });
    vi.spyOn(browserClient, "browserAccount")
      .mockResolvedValueOnce({ id: USER_ID, username: "alice", email: "a@example.test", avatar_url: null, bindingKeyId: KEY_ID, github_linked: true })
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("authentication_unavailable"));

    const redirected = await signInLoader(loaderArgs("https://app.test/login/complete"));
    expect(redirected).toBeInstanceOf(Response);
    if (redirected instanceof Response) {
      expect(redirected.headers.get("location")).toBe("/account/settings");
    }

    const confirm = await signInLoader(loaderArgs("https://app.test/login/complete"));
    expect(confirm).toMatchObject({
      state: { kind: "confirmation", error: "unavailable" },
      finalized: { kind: "authenticated", userId: USER_ID, returnTo: "/" },
    });
  });
});

describe("SignInPage and SignInView journeys", () => {
  it("handles password errors, verification, recovery back, provider start, confirmation retry, and restart", async () => {
    const assignSpy = vi.spyOn(window.location, "assign").mockImplementation(() => {});
    const signInSpy = vi.spyOn(browserClient, "browserSignIn")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("email_not_verified"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("too_many_attempts"))
      .mockResolvedValueOnce({ kind: "verification" })
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("invalid_code"))
      .mockResolvedValueOnce({ kind: "authenticated", userId: USER_ID, returnTo: "/status" })
      .mockResolvedValueOnce({ kind: "provider", authorizationUrl: "https://idp.example.test/authorize?x=1" });
    vi.spyOn(browserClient, "browserAccount")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("authentication_unavailable"))
      .mockResolvedValueOnce({ id: USER_ID, username: "alice", email: "a@example.test", avatar_url: null, bindingKeyId: KEY_ID, github_linked: false });

    const router = createMemoryRouter([
      {
        path: "/login",
        loader: () => ({
          state: { kind: "credentials" },
          work: { entry: ENTRY, connections: [{ connection_id: CONN_ID, label: "Annuaire Orion", signup_available: true }] },
        }),
        element: <SignInPage />,
      },
      { path: "/status", element: <div>STATUS_OK</div> },
    ], { initialEntries: ["/login?return_to=%2Fstatus"] });

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<UiAppearanceProvider><RouterProvider router={router} /></UiAppearanceProvider>);
      });

      const submitCreds = () => {
        setInputValue(getInput(container, "email"), "alice@example.test");
        setInputValue(getInput(container, "password"), "Password123!");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      };

      await flush(submitCreds);
      expect(container.textContent).toContain("Confirmez votre adresse e-mail");
      expect(container.textContent).toContain("Renvoyer l’e-mail");

      await flush(submitCreds);
      expect(container.textContent).toContain("Trop de tentatives");

      await flush(submitCreds);
      expect(container.querySelector('input[name="code"]')).not.toBeNull();

      await flush(() => { clickButton(container, "Je n’ai plus accès à mon application"); });
      expect(container.textContent).toContain("Récupérer l’accès à mon compte");
      await flush(() => { clickButton(container, "Annuler"); });
      expect(container.querySelector('input[name="code"]')).not.toBeNull();

      await flush(() => {
        setInputValue(getInput(container, "code"), "000000");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Vérifiez votre code");

      await flush(() => {
        setInputValue(getInput(container, "code"), "123456");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Session non confirmée");

      await flush(() => { clickButton(container, "Vérifier la session"); });
      expect(container.textContent).toContain("STATUS_OK");
      expect(signInSpy).toHaveBeenCalledTimes(5);

      const workRouter = createMemoryRouter([
        {
          path: "/login",
          loader: () => ({
            state: { kind: "credentials" },
            work: { entry: ENTRY, connections: [{ connection_id: CONN_ID, label: "Annuaire Orion" }] },
          }),
          element: <SignInPage />,
        },
      ], { initialEntries: ["/login"] });
      vi.spyOn(browserKey, "selectedWorkLogin").mockReturnValue(KEY_ID);
      await flush(() => {
        root?.render(<UiAppearanceProvider><RouterProvider router={workRouter} /></UiAppearanceProvider>);
      });
      await flush(() => { clickButton(container, "Annuaire Orion"); });
      expect(assignSpy).toHaveBeenCalledWith("https://idp.example.test/authorize?x=1");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

describe("SignUpPage and SignUpView journeys", () => {
  it("completes email signup, handles errors and restart, and starts GitHub/work signup", async () => {
    const assignSpy = vi.spyOn(window.location, "assign").mockImplementation(() => {});
    vi.spyOn(browserClient, "browserWorkConnections").mockResolvedValue([
      { connection_id: CONN_ID, label: "Annuaire Nova", signup_available: true },
    ]);
    vi.spyOn(browserClient, "browserSignup")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("invalid_request"))
      .mockResolvedValueOnce({ kind: "username_required", bindingKeyId: KEY_ID })
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("username_taken"))
      .mockResolvedValueOnce({ kind: "verification_required", bindingKeyId: KEY_ID });
    vi.spyOn(browserClient, "resendVerification").mockResolvedValueOnce(undefined);
    vi.spyOn(browserClient, "startGithubSignup").mockResolvedValueOnce("https://idp.example.test/gh");
    vi.spyOn(browserClient, "startWorkSignup").mockResolvedValueOnce({
      authorizationUrl: "https://idp.example.test/work",
      bindingKeyId: KEY_ID,
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(
          <UiAppearanceProvider>
            <MemoryRouter initialEntries={[{ pathname: "/signup", state: { entry: ENTRY, returnTo: "/account/settings" } }]}>
              <SignUpPage />
            </MemoryRouter>
          </UiAppearanceProvider>,
        );
      });

      await flush(() => { clickButton(container, "Créer un compte avec GitHub"); });
      expect(assignSpy).toHaveBeenCalledWith("https://idp.example.test/gh");

      await flush(() => {
        root?.render(
          <UiAppearanceProvider>
            <MemoryRouter key="work" initialEntries={[{ pathname: "/signup", state: { entry: ENTRY, returnTo: "/account/settings" } }]}>
              <SignUpPage />
            </MemoryRouter>
          </UiAppearanceProvider>,
        );
      });
      await flush(() => { clickButton(container, "Créer un compte avec Annuaire Nova"); });
      expect(assignSpy).toHaveBeenCalledWith("https://idp.example.test/work");

      await flush(() => {
        root?.render(
          <UiAppearanceProvider>
            <MemoryRouter key="email" initialEntries={[{ pathname: "/signup", state: { entry: ENTRY, returnTo: "/account/settings" } }]}>
              <SignUpPage />
            </MemoryRouter>
          </UiAppearanceProvider>,
        );
      });
      await flush(() => { clickButton(container, "Créer un compte avec une adresse e-mail"); });
      const submitEmail = () => {
        setInputValue(getInput(container, "email"), "bob@example.test");
        setInputValue(getInput(container, "password"), "Password123!");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      };
      await flush(submitEmail);
      expect(container.textContent).toContain("Ces informations n’ont pas été acceptées");

      await flush(submitEmail);
      expect(container.textContent).toContain("Choisissez votre nom d’utilisateur");

      await flush(() => {
        setInputValue(getInput(container, "username"), "taken");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("déjà pris");

      await flush(() => {
        setInputValue(getInput(container, "username"), "bob_ok");
        container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      expect(container.textContent).toContain("Consultez votre boîte mail");

      await flush(() => { clickButton(container, "Renvoyer l’e-mail"); });
      expect(container.textContent).toContain("un e-mail de confirmation a été envoyé");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

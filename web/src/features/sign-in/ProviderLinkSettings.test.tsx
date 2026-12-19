// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as browserClient from "./browserClient";
import { GithubLinkSettings } from "./GithubLinkSettings";
import { WorkLinkSettings } from "./WorkLinkSettings";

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
const ATTEMPT_ID = "22222222-3333-4444-8555-666666666666";

function clickButton(container: HTMLElement, text: string) {
  const button = Array.from(container.querySelectorAll("button")).find(b => b.textContent.trim() === text);
  if (!button) throw new Error(`Button not found: ${text}`);
  button.click();
}

afterEach(() => {
  window.sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("WorkLinkSettings", () => {
  it("renders nothing when inactive, discovers choices, starts linking, confirms, cancels, and maps errors", async () => {
    const assignSpy = vi.spyOn(window.location, "assign").mockImplementation(() => {});
    vi.spyOn(browserClient, "browserWorkConnections")
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([{ connection_id: CONN_ID, label: "Annuaire Orion" }])
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("reauthentication_required"));
    vi.spyOn(browserClient, "startWorkLink").mockResolvedValueOnce("https://idp.example.test/work-link");
    vi.spyOn(browserClient, "previewWorkLink")
      .mockResolvedValueOnce({ attemptId: ATTEMPT_ID, connection: CONN_ID, label: "Annuaire Orion" })
      .mockResolvedValueOnce({ attemptId: ATTEMPT_ID, connection: CONN_ID, label: "Annuaire Orion" })
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("provider_already_linked"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("provider_email_conflict"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("verified_address_required"));
    const confirmSpy = vi.spyOn(browserClient, "confirmWorkLink").mockResolvedValueOnce(undefined);
    const cancelSpy = vi.spyOn(browserClient, "cancelWorkLink").mockResolvedValueOnce(undefined);
    const onLinked = vi.fn();

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<MemoryRouter initialEntries={["/account/settings"]}><WorkLinkSettings bindingKeyId={KEY_ID} onLinked={onLinked} /></MemoryRouter>);
      });
      expect(container.textContent).toBe("");

      await flush(() => {
        root?.render(<MemoryRouter key="empty" initialEntries={[`/account/settings#work=${ENTRY}`]}><WorkLinkSettings bindingKeyId={KEY_ID} onLinked={onLinked} /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Aucune connexion disponible");

      await flush(() => {
        root?.render(<MemoryRouter key="choices" initialEntries={[`/account/settings#work=${ENTRY}`]}><WorkLinkSettings bindingKeyId={KEY_ID} onLinked={onLinked} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Lier Annuaire Orion"); });
      expect(assignSpy).toHaveBeenCalledWith("https://idp.example.test/work-link");

      await flush(() => {
        root?.render(<MemoryRouter key="reauth" initialEntries={[`/account/settings#work=${ENTRY}`]}><WorkLinkSettings bindingKeyId={KEY_ID} onLinked={onLinked} /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Se reconnecter pour lier ce compte");

      await flush(() => {
        root?.render(<MemoryRouter key="confirm" initialEntries={["/account/settings?link=work"]}><WorkLinkSettings bindingKeyId={KEY_ID} onLinked={onLinked} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Confirmer la liaison"); });
      expect(confirmSpy).toHaveBeenCalledTimes(1);
      expect(onLinked).toHaveBeenCalledTimes(1);
      expect(container.textContent).toContain("Compte professionnel lié.");

      await flush(() => {
        root?.render(<MemoryRouter key="cancel" initialEntries={["/account/settings?link=work"]}><WorkLinkSettings bindingKeyId={KEY_ID} onLinked={onLinked} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Annuler"); });
      expect(cancelSpy).toHaveBeenCalledTimes(1);

      for (const [k, expected] of [
        ["err1", "déjà lié"],
        ["err2", "ne peut pas être utilisée"],
        ["err3", "Vérifiez d’abord une adresse"],
      ] as const) {
        await flush(() => {
          root?.render(<MemoryRouter key={k} initialEntries={["/account/settings?link=work"]}><WorkLinkSettings bindingKeyId={KEY_ID} onLinked={onLinked} /></MemoryRouter>);
        });
        expect(container.textContent).toContain(expected);
      }
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

describe("GithubLinkSettings", () => {
  it("starts linking, previews with retry, confirms, cancels, and renders all refusal states", async () => {
    const assignSpy = vi.spyOn(window.location, "assign").mockImplementation(() => {});
    vi.spyOn(browserClient, "startGithubLink")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("reauthentication_required"))
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("verified_address_required"))
      .mockResolvedValueOnce("https://idp.example.test/gh-link");
    vi.spyOn(browserClient, "readGithubLink")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("authentication_unavailable"))
      .mockResolvedValueOnce({ login: "octocat", email: "octo@example.test" })
      .mockResolvedValueOnce({ login: null, email: null });
    vi.spyOn(browserClient, "confirmGithubLink")
      .mockRejectedValueOnce(new browserClient.BrowserSignInError("provider_email_conflict"))
      .mockResolvedValueOnce(undefined);

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<MemoryRouter><GithubLinkSettings bindingKeyId={KEY_ID} githubLinked /></MemoryRouter>);
      });
      expect(container.textContent).toContain("GitHub est lié");

      await flush(() => {
        root?.render(<MemoryRouter><GithubLinkSettings key="s1" bindingKeyId={KEY_ID} githubLinked={false} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Lier GitHub"); });
      expect(container.textContent).toContain("Se connecter à nouveau");

      await flush(() => {
        root?.render(<MemoryRouter><GithubLinkSettings key="s2" bindingKeyId={KEY_ID} githubLinked={false} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Lier GitHub"); });
      expect(container.textContent).toContain("Vérifiez d’abord une adresse e-mail");

      await flush(() => {
        root?.render(<MemoryRouter><GithubLinkSettings key="s3" bindingKeyId={KEY_ID} githubLinked={false} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Lier GitHub"); });
      expect(assignSpy).toHaveBeenCalledWith("https://idp.example.test/gh-link");
      expect(window.sessionStorage.getItem("oodhive-github-link-return")).toBe(KEY_ID);

      await flush(() => {
        root?.render(<MemoryRouter><GithubLinkSettings key="ret" bindingKeyId={KEY_ID} githubLinked={false} /></MemoryRouter>);
      });
      expect(container.textContent).toContain("Réafficher le compte GitHub");

      await flush(() => { clickButton(container, "Réafficher le compte GitHub"); });
      expect(container.textContent).toContain("octocat");
      expect(container.textContent).toContain("octo@example.test");

      await flush(() => { clickButton(container, "Confirmer la liaison"); });
      expect(container.textContent).toContain("ne peut pas être utilisée");

      window.sessionStorage.setItem("oodhive-github-link-return", KEY_ID);
      await flush(() => {
        root?.render(<MemoryRouter><GithubLinkSettings key="ret2" bindingKeyId={KEY_ID} githubLinked={false} /></MemoryRouter>);
      });
      await flush(() => { clickButton(container, "Confirmer la liaison"); });
      expect(container.textContent).toContain("GitHub est lié");
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });
});

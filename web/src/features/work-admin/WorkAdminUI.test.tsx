// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as admin from "./administration";
import { ConnectionPanel, CreateConnection } from "./Connections";
import type { Catalogue, Detail } from "./contract";
import { References } from "./References";
import { WorkAdminPage } from "./WorkAdminPage";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

const ORG_ID = "11111111-2222-4333-8444-555555555555";
const CONN_ID = "22222222-3333-4444-8555-666666666666";
const CONN_ID_2 = "33333333-4444-4555-8666-777777777777";
const REG_ID = "44444444-5555-4666-8777-888888888888";
const REF_ID = "55555555-6666-4777-8888-999999999999";
const TEST_ID = "66666666-7777-4888-8999-aaaaaaaaaaaa";
const USER_ID = "77777777-8888-4999-8aaa-bbbbbbbbbbbb";
const KEY_ID = "K".repeat(43);
const ENTRY = "E".repeat(43);

const ACTOR: admin.Actor = { id: USER_ID, bindingKeyId: KEY_ID };

const BASE_DETAIL: Detail = {
  connection_id: CONN_ID,
  registration_id: REG_ID,
  label: "Annuaire Orion",
  state: "inactive",
  version: 2,
  generation: 1,
  revision: 2,
  active_revision: 1,
  configuration_version: 1,
  configuration_versions: [1, 2],
  test_status: "verified",
  history: [
    { version: 1, generation: 1, at: 1_700_000_000, revision: 1, active_revision: 1, configuration_version: 1, state: "enabled", test_status: "verified" },
    { version: 2, generation: 1, at: 1_700_000_100, revision: 2, active_revision: 1, configuration_version: 1, state: "inactive", test_status: "verified" },
  ],
};

const BASE_CATALOGUE: Catalogue = {
  registrations: [{ registration_id: REG_ID, protocol: "ldap", default_version: 1 }],
  connections: [
    {
      connection_id: CONN_ID, registration_id: REG_ID, label: "Annuaire Orion", state: "enabled",
      version: 2, generation: 1, revision: 2, configuration_version: 1, active_revision: 1, test_status: "verified",
    },
    {
      connection_id: CONN_ID_2, registration_id: REG_ID, label: "Annuaire Nova", state: "suspended",
      version: 1, generation: 1, revision: 1, configuration_version: 1, active_revision: null, test_status: "untested",
    },
  ],
};

function getInput(root: ParentNode, name: string): HTMLInputElement {
  const el = root.querySelector(`input[name="${name}"]`);
  if (!(el instanceof HTMLInputElement)) throw new Error(`Missing input: ${name}`);
  return el;
}

function getForm(container: HTMLElement, ariaLabel: string): HTMLFormElement {
  const el = container.querySelector(`form[aria-label="${ariaLabel}"]`);
  if (!(el instanceof HTMLFormElement)) throw new Error(`Missing form: ${ariaLabel}`);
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

describe("Connections and References components", () => {
  it("renders CreateConnection and ConnectionPanel across inactive, enabled, suspended, and revoked states", async () => {
    const submitted: admin.Change[] = [];
    const submit = (c: admin.Change) => { submitted.push(c); };
    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(
          <>
            <CreateConnection registrations={[]} submit={submit} />
            <CreateConnection registrations={BASE_CATALOGUE.registrations} submit={submit} />
            <ConnectionPanel item={BASE_DETAIL} submit={submit} />
          </>,
        );
      });
      expect(container.textContent).toContain("Aucun autre annuaire approuvé");

      const createForm = getForm(container, "Nouvelle connexion");
      await flush(() => { setInputValue(getInput(createForm, "label"), "Mon Annuaire"); });
      await flush(() => { createForm.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(submitted[0]).toEqual({ fact: "created", registration: REG_ID, label: "Mon Annuaire" });

      await flush(() => { clickButton(container, "Relancer le test"); });
      await flush(() => { clickButton(container, "Activer la révision 2"); });
      await flush(() => {
        getForm(container, "Modifier le brouillon").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      await flush(() => { clickButton(container, "Restaurer la révision 1"); });

      await flush(() => { clickButton(container, "Révoquer la connexion"); });
      await flush(() => { clickButton(container, "Annuler"); });
      await flush(() => { clickButton(container, "Révoquer la connexion"); });
      await flush(() => { clickButton(container, "Confirmer la révocation"); });

      expect(submitted.map(s => s.fact)).toEqual(["created", "test_started", "enabled", "drafted", "rolled_back", "revoked"]);

      const enabledItem: Detail = { ...BASE_DETAIL, state: "enabled", revision: 1, active_revision: 1, test_status: "untested" };
      await flush(() => { root?.render(<ConnectionPanel item={enabledItem} submit={submit} />); });
      await flush(() => { clickButton(container, "Suspendre la connexion"); });
      expect(submitted.at(-1)?.fact).toBe("suspended");

      const suspendedItem: Detail = { ...BASE_DETAIL, state: "suspended", active_revision: null, test_status: "untested", configuration_versions: [99] };
      await flush(() => { root?.render(<ConnectionPanel item={suspendedItem} submit={submit} />); });
      expect(container.textContent).toContain("Configuration indisponible");
      expect(container.textContent).toContain("Nouveau test obligatoire");

      const revokedItem: Detail = { ...BASE_DETAIL, state: "revoked" };
      await flush(() => { root?.render(<ConnectionPanel item={revokedItem} submit={submit} />); });
      expect(container.textContent).toContain("Cette révocation est définitive");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });

  it("issues, copies, forgets, and withdraws organization references", async () => {
    const submitted: admin.Change[] = [];
    const forget = vi.fn();
    const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<References issued={undefined} enabled submit={c => { submitted.push(c); }} forget={forget} />);
      });
      await flush(() => { clickButton(container, "Créer une référence de 10 minutes"); });
      expect(submitted[0]?.fact).toBe("issue");

      await flush(() => {
        root?.render(
          <References
            issued={{ id: REF_ID, expires: admin.now() + 600, entry: ENTRY }}
            enabled={false}
            submit={c => { submitted.push(c); }}
            forget={forget}
          />,
        );
      });
      await flush(() => { clickButton(container, "Copier le lien de connexion"); });
      expect(container.textContent).toContain("Lien de connexion copié");
      await flush(() => { clickButton(container, "Copier le lien d’association"); });
      expect(container.textContent).toContain("Copie impossible");
      await flush(() => { clickButton(container, "Masquer et oublier les liens"); });
      expect(forget).toHaveBeenCalledTimes(1);

      await flush(() => { setInputValue(getInput(container, "reference_id"), REF_ID); });
      await flush(() => { clickButton(container, "Révoquer la référence"); });
      await flush(() => { clickButton(container, "Annuler"); });
      await flush(() => { clickButton(container, "Révoquer la référence"); });
      await flush(() => { clickButton(container, "Confirmer le retrait"); });
      expect(submitted.at(-1)).toEqual({ fact: "withdraw", id: REF_ID, expires: 0 });
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

describe("WorkAdminPage", () => {
  it("handles picker, invalid org id, workspace loading, mutations, test start failure, recovery, and completion", async () => {
    const transport: admin.Transport = {
      directory: vi.fn(),
      request: vi.fn(),
      start: vi.fn().mockRejectedValueOnce(new Error("start_failed")),
    };
    vi.spyOn(admin, "catalogue").mockResolvedValue(BASE_CATALOGUE);
    vi.spyOn(admin, "detail").mockResolvedValue(BASE_DETAIL);
    vi.spyOn(admin, "mutate")
      .mockResolvedValueOnce({ message: "Test démarré", test: { id: USER_ID, bindingKeyId: KEY_ID, organization: ORG_ID, connection: CONN_ID, test: TEST_ID, version: 2, expires: admin.now() + 600 } })
      .mockResolvedValueOnce({ message: "Connexion activée", connection: CONN_ID })
      .mockResolvedValueOnce({ message: "Test réussi", connection: CONN_ID });
    vi.spyOn(admin, "recover")
      .mockRejectedValueOnce(new admin.Problem("Introuvable", 404))
      .mockResolvedValueOnce({ message: "Reçu confirmé", connection: CONN_ID });

    const container = document.createElement("div");
    document.body.appendChild(container);
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(
          <MemoryRouter>
            <WorkAdminPage actor={ACTOR} transport={transport} organization={undefined} callback={false} selection={undefined} />
          </MemoryRouter>,
        );
      });
      await flush(() => { setInputValue(getInput(container, "organization_id"), "not-a-uuid"); });
      expect(container.textContent).toContain("Format invalide");
      await flush(() => { setInputValue(getInput(container, "organization_id"), ORG_ID); });
      await flush(() => { container.querySelector("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });

      await flush(() => {
        root?.render(
          <MemoryRouter>
            <WorkAdminPage key="invalid" actor={ACTOR} transport={transport} organization="bad" callback={false} selection={undefined} />
          </MemoryRouter>,
        );
      });
      expect(container.textContent).toContain("Identifiant d’organisation invalide");

      await flush(() => {
        root?.render(
          <MemoryRouter>
            <WorkAdminPage key="ws" actor={ACTOR} transport={transport} organization={ORG_ID} callback={false} selection={undefined} />
          </MemoryRouter>,
        );
      });
      expect(container.textContent).toContain("Annuaire Orion");
      await flush(() => { clickButton(container, "Relancer le test"); });
      expect(container.textContent).toContain("Le test n’a pas pu démarrer");

      await flush(() => { clickButton(container, "Actualiser"); });
      await flush(() => { clickButton(container, "Activer la révision 2"); });
      expect(container.textContent).toContain("Connexion activée");

      const pending: admin.Pending = { id: REF_ID, fact: "enabled", connection: CONN_ID, version: 2 };
      vi.spyOn(admin, "outstanding").mockReturnValue(pending);
      await flush(() => {
        root?.render(
          <MemoryRouter>
            <WorkAdminPage key="rec" actor={ACTOR} transport={transport} organization={ORG_ID} callback={false} selection={undefined} />
          </MemoryRouter>,
        );
      });
      await flush(() => { clickButton(container, "Vérifier le reçu"); });
      expect(container.textContent).toContain("Aucun reçu disponible");
      vi.spyOn(admin, "outstanding").mockReturnValue(null);
      await flush(() => { clickButton(container, "Actualiser sans conclure"); });

      const completion: admin.PendingTest = {
        id: USER_ID, bindingKeyId: KEY_ID, organization: ORG_ID, connection: CONN_ID, test: TEST_ID, version: 2,
        expires: admin.now() + 600,
      };
      window.sessionStorage.setItem(admin.testKey, JSON.stringify(completion));
      await flush(() => {
        root?.render(
          <MemoryRouter>
            <WorkAdminPage key="cb" actor={ACTOR} transport={transport} organization={undefined} callback selection={undefined} />
          </MemoryRouter>,
        );
      });
      await flush(() => { clickButton(container, "Terminer le test"); });
      expect(container.textContent).toContain("Test réussi");
    } finally {
      await flush(() => { root?.unmount(); });
      container.remove();
    }
  });
});

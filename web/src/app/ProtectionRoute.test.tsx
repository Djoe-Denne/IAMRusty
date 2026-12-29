// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as client from "../features/sign-in/browserClient";
import { UiAppearanceProvider } from "../shared/ui/UiAppearanceProvider";
import { ProtectionRoute } from "./ProtectionRoute";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);
const org = "7f078991-da14-4361-a6ee-aef89875b287";
const second = "ba18b4cb-8288-4a14-9ae0-cab777a1d208";
const reference = "177cd54d-f7ac-41dd-90cc-bfd0bba24254";
const snapshot = "42d3c9b5-ca7b-460c-9e48-a7e93de6fecb";
const at = "2026-12-19T13:00:00Z";
const account = {
  id: "61cf918a-419e-48dd-9b25-2c8321f06e90", username: "camille", email: "camille@example.invalid",
  avatar_url: null, github_linked: false, bindingKeyId: "K".repeat(43),
};
const created = {
  id: org, name: "Atelier", slug: "atelier", settings: { visibility: "Private", protection: "enterprise" },
  owner_user_id: account.id, is_owner: true, archived: false, description: null, avatar_url: null, member_count: 0,
  role_count: 0, user_role: null, created_at: at, updated_at: at,
};
const reply = (value: unknown, status = 200) => ({ status, etag: null, value });
const event = { at, operation: "verify", outcome: "passed", version: 1, reference };
const dependency = { version: 1, live: 2, historical: 1, backups: 4, destroyed: false };
const copy = { id: snapshot, records: 3, created_at: at, verified_at: at, remaining: 0, lost: 0 };
const ready = {
  organization: org, mode: "enterprise", generation: 2, phase: "ready", reference, version: 1,
  verified_at: at, last_outcome: "passed", dependencies: [dependency], snapshots: [copy], history: [event],
};
const setup = {
  ...ready, generation: 1, phase: "setup_required", reference: null, version: null,
  verified_at: null, last_outcome: "setup_required", dependencies: [], snapshots: [],
  history: [{ at, operation: "created", outcome: "setup_required", reference: null, version: null }],
};
const request = vi.fn<typeof client.browserProtectionRequest>();
let host: HTMLDivElement;
let root: Root;

async function flush(action: () => void) {
  await act(async () => { action(); await Promise.resolve(); });
}

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  request.mockReset();
  vi.spyOn(client, "browserAccount").mockResolvedValue(account);
  vi.spyOn(client, "browserProtectionRequest").mockImplementation(request);
  vi.spyOn(client, "browserLifecycleRequest").mockResolvedValue({
    status: 200,
    value: { service: "hive", status: "ready", blocking_count: 0, organizations: [] },
  });
});

afterEach(async () => {
  await flush(() => { root.unmount(); });
  host.remove();
  vi.restoreAllMocks();
});

async function show(path = `/organizations/${org}`) {
  const router = createMemoryRouter([{ path: "/organizations/:organizationId?", element: <ProtectionRoute /> }],
    { initialEntries: [path] });
  await flush(() => { root.render(<UiAppearanceProvider><RouterProvider router={router} /></UiAppearanceProvider>); });
  return router;
}

function button(text: string) {
  const found = Array.from(host.querySelectorAll("button")).find(item => item.textContent.trim() === text);
  if (!found) throw new Error(`Missing button: ${text}`);
  return found;
}

async function fill(label: string, value: string) {
  const id = Array.from(host.querySelectorAll("label")).find(item => item.textContent === label)?.htmlFor;
  const input = id && document.getElementById(id);
  if (!(input instanceof HTMLInputElement)) throw new Error(`Missing input: ${label}`);
  await flush(() => {
    const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    const setter: unknown = descriptor && Reflect.get(descriptor, "set");
    if (typeof setter !== "function") throw new Error("Missing input setter");
    Reflect.apply(setter, input, [value]);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function click(label: string) {
  await flush(() => { button(label).click(); });
}

async function submit(label: string) {
  const form = button(label).closest("form");
  if (!form) throw new Error("Missing form");
  await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
}

const last = () => request.mock.calls.at(-1)?.[3];

it("keeps a single intent through errors and verifies the owner and selected mode before navigation", async () => {
  const router = await show("/organizations");
  await fill("Nom public", "Atelier");
  await fill("Identifiant public", "-");
  await submit("Vérifier mes choix");
  await fill("Identifiant public", "atelier");
  expect(button("Vérifier mes choix").disabled).toBe(true);
  await flush(() => { host.querySelector<HTMLInputElement>("input[value=enterprise]")?.click(); });
  await submit("Vérifier mes choix");
  await click("Modifier mes choix");
  await fill("Nom public", " Atelier");
  expect(button("Vérifier mes choix").disabled).toBe(true);
  await fill("Nom public", "Atelier");
  await submit("Vérifier mes choix");
  expect(host.textContent).toContain("perte définitive de la clé");
  expect(request).not.toHaveBeenCalled();
  for (const [status, message] of [
    [409, "Création en conflit"], [403, "Création refusée"], [400, "Vérifiez le nom"],
    [503, "Création non confirmée"], [200, "Création non confirmée"],
  ] as const) {
    request.mockResolvedValueOnce(reply({ ...created, owner_user_id: second }, status));
    await click("Créer l’organisation");
    expect(host.textContent).toContain(message);
    expect(router.state.location.pathname).toBe("/organizations");
    expect(last()).toBe(request.mock.calls[0]?.[3]);
  }
  request.mockResolvedValueOnce(reply(created)).mockResolvedValueOnce(reply(setup));
  await click("Créer l’organisation");
  expect(request.mock.calls[0]?.[3]).toMatchObject({ name: "Atelier", slug: "atelier", protection: { mode: "enterprise" } });
  expect(router.state.location.pathname).toBe(`/organizations/${org}`);
  expect(host.textContent).toContain("Configuration à terminer");
  await fill("Référence de clé", "invalid");
  expect(button("Vérifier la clé").disabled).toBe(true);
  await fill("Référence de clé", reference);
  request.mockResolvedValueOnce(reply(ready));
  await click("Vérifier la clé");
  expect(last()).toEqual({ action: "verify", reference, generation: 1 });
  expect(host.textContent).toContain("Protection active");
});

it("ignores an old organization's report and revalidates the account after a restored document", async () => {
  let release: ((response: ReturnType<typeof reply>) => void) | undefined;
  request.mockImplementationOnce(() => new Promise(resolve => { release = resolve; }));
  const router = await show();
  const pending = request.mock.calls[0]?.[2];
  request.mockResolvedValueOnce(reply(undefined, 403));
  await act(async () => { await router.navigate(`/organizations/${second}`); });
  expect(pending?.aborted).toBe(true);
  await flush(() => { release?.(reply(ready)); });
  expect(host.textContent).toContain("Administration refusée");
  expect(host.textContent).not.toContain(reference);
  await flush(() => { window.dispatchEvent(new Event("pagehide")); });
  expect(host.textContent).not.toContain(second);
  vi.mocked(client.browserAccount).mockRejectedValueOnce(new client.BrowserSignInError("session_unavailable"));
  await flush(() => { window.dispatchEvent(Object.assign(new Event("pageshow"), { persisted: true })); });
  expect(host.textContent).toContain("Session indisponible");
  request.mockResolvedValueOnce(reply({ ...setup, organization: second, mode: "shared" }));
  await click("Réessayer");
  expect(host.textContent).toContain("Clé partagée");
  request.mockResolvedValueOnce(reply({ ...ready, organization: second, mode: "shared" }));
  await click("Vérifier la clé");
  expect(last()).toEqual({ action: "verify", generation: 1 });
});

it("keeps destructive changes explicit and hides the old report after a conflict or rejected request", async () => {
  request.mockResolvedValueOnce(reply(ready));
  await show();
  await click("Retirer l’accès");
  await click("Annuler");
  expect(request).toHaveBeenCalledTimes(1);
  await click("Retirer l’accès");
  request.mockResolvedValueOnce(reply(undefined, 409));
  await click("Confirmer le retrait");
  expect(last()).toEqual({ action: "withdraw", generation: 2 });
  expect(host.textContent).toContain("L’état a changé");
  expect(host.textContent).not.toContain(reference);
  for (const status of [401, 404, 503]) {
    request.mockResolvedValueOnce(reply(undefined, status));
    await click("Actualiser");
    expect(host.querySelector("[role=alert]")).toBeTruthy();
    expect(host.textContent).not.toContain(reference);
  }
  request.mockResolvedValueOnce(reply({ ...ready, phase: "withdrawn" }));
  await click("Actualiser");
  expect(host.textContent).not.toContain("Créer une sauvegarde");
  request.mockRejectedValueOnce(new Error("synthetic transport failure"));
  await click("Vérifier et rétablir");
  expect(last()).toEqual({ action: "restore", generation: 2 });
  expect(host.textContent).toContain("Résultat non confirmé");
  expect(host.textContent).not.toContain("synthetic");
});

it("distinguishes changing the write version, advancing old records, and checking each backup", async () => {
  request.mockResolvedValueOnce(reply(ready));
  await show();
  await fill("Nouvelle version", "1");
  expect(button("Vérifier et activer").disabled).toBe(true);
  await fill("Nouvelle version", "2");
  const rotated = { ...ready, generation: 3, version: 2, snapshots: [{ ...copy, remaining: 4 }],
    history: [{ ...event, version: 2, operation: "rotate" }] };
  request.mockResolvedValueOnce(reply(rotated));
  await click("Vérifier et activer");
  expect(last()).toEqual({ action: "rotate", version: 2, generation: 2 });
  expect(host.textContent).toContain("rotation des contenus reste incomplète");
  const advanced = { ...rotated, generation: 4, history: [{ ...event, version: 2, operation: "advance" }],
    dependencies: [{ ...dependency, live: 0, historical: 0 }, { ...dependency, backups: 0, version: 2 }] };
  request.mockResolvedValueOnce(reply(advanced));
  await click("Poursuivre la rotation");
  expect(last()).toEqual({ action: "advance", generation: 3 });
  expect(host.textContent).not.toContain("rotation des contenus reste incomplète");
  expect(host.textContent).toContain("Des sauvegardes dépendent encore");
  const moved = { ...advanced, dependencies: [{ ...dependency, version: 2 }], generation: 5,
    history: [{ ...event, version: 2, operation: "rewrap_backup" }], snapshots: [{ ...copy, verified_at: null }] };
  request.mockResolvedValueOnce(reply(moved));
  await click("Poursuivre la rotation de cette sauvegarde");
  expect(last()).toEqual({ action: "rewrap_backup", snapshot, generation: 4 });
  expect(host.textContent).toContain("Restauration à vérifier");
  request.mockResolvedValueOnce(reply({ ...moved, generation: 6, snapshots: [copy],
    history: [{ ...event, version: 2, operation: "check_backup" }] }));
  await click("Vérifier la restauration");
  expect(last()).toEqual({ action: "check_backup", snapshot, generation: 5 });
  expect(host.textContent).toContain("Restauration vérifiée");
  request.mockResolvedValueOnce(reply({ ...moved, generation: 7, snapshots: [copy],
    history: [{ ...event, version: 2, operation: "backup" }] }));
  await click("Créer une sauvegarde");
  expect(last()).toMatchObject({ action: "backup", generation: 6 });
  expect(host.textContent).toContain("Résultat non confirmé");
});

it("keeps surviving data rotatable and scopes each backup action after partial loss", async () => {
  const partial = { ...ready, version: 3, history: [{ ...event, version: 3 }],
    dependencies: [
      { ...dependency, destroyed: true, backups: 2 },
      { ...dependency, version: 2, backups: 2 },
      { ...dependency, version: 3, backups: 4 },
    ],
    snapshots: [{ ...copy, remaining: 2, lost: 2, verified_at: null }, { ...copy, id: second }],
  };
  request.mockResolvedValueOnce(reply(partial));
  await show();
  expect(host.textContent).toContain("Version détruite");
  expect(host.textContent).toContain("Restauration complète impossible");
  expect(button("Créer une sauvegarde").disabled).toBe(true);
  expect(button("Poursuivre la rotation").disabled).toBe(false);
  expect(host.textContent.match(/Poursuivre la rotation de cette sauvegarde/g)).toHaveLength(1);
  expect(host.textContent.match(/Vérifier la restauration/g)).toHaveLength(1);
  request.mockResolvedValueOnce(reply({ ...partial, generation: 3, history: [{ ...event, version: 3, operation: "advance" }],
    dependencies: [partial.dependencies[0], { ...dependency, version: 2, live: 0, historical: 0, backups: 2 },
      { ...dependency, version: 3, backups: 4 }]}));
  await click("Poursuivre la rotation");
  expect(last()).toEqual({ action: "advance", generation: 2 });
  expect(() => button("Poursuivre la rotation")).toThrow();
  expect(host.textContent).toContain("Version détruite");
  request.mockResolvedValueOnce(reply(undefined, 409));
  await click("Poursuivre la rotation de cette sauvegarde");
  expect(last()).toEqual({ action: "rewrap_backup", snapshot, generation: 3 });
});

it("loads an existing organization by canonical ID and keeps destruction separate from an outage", async () => {
  const router = await show("/organizations");
  await fill("Identifiant de l’organisation", "invalid");
  await submit("Consulter la protection");
  expect(request).not.toHaveBeenCalled();
  await fill("Identifiant de l’organisation", org.toUpperCase());
  request.mockResolvedValueOnce(reply({ ...ready, phase: "lost", dependencies: [{ ...dependency, destroyed: true }],
    snapshots: [{ ...copy, lost: 4, verified_at: null }],
    last_outcome: "version_destroyed", history: [{ ...event, outcome: "version_destroyed" }] }));
  await submit("Consulter la protection");
  expect(host.textContent).toContain("irrécupérables");
  expect(host.textContent).not.toContain("Vérifier et rétablir");
  request.mockResolvedValueOnce(reply({ ...ready, phase: "unavailable", last_outcome: "provider_unavailable",
    history: [{ ...event, outcome: "provider_unavailable" }] }));
  await click("Actualiser");
  expect(host.textContent).toContain("Vérifier et rétablir");
  expect(host.textContent).not.toContain("Vérifier la restauration");
  await act(async () => { await router.navigate("/organizations/invalide"); });
  expect(host.textContent).toContain("Identifiant d’organisation invalide");
});

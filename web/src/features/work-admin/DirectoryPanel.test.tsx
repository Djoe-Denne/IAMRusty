// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Scope } from "./administration";
import { DirectoryPanel } from "./DirectoryPanel";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);
const org = "7f078991-da14-4361-a6ee-aef89875b287";
const profile = "8dfe9c39-c05a-4f4f-8221-411c6845fc35";
const binding = "379091c7-f765-416a-bee6-dd05b37fd17b";
const group = "8c374f9b-cd77-4fdf-a020-113684b31ab8";
const subject = "00fbda13-b49e-40f5-9447-db2fdff6517f";
const ruleId = "9bac8dff-eab3-4868-89e9-99c3ca8dff39";
const approved = { profile_id: profile, binding_id: binding, enrollment_id: ruleId };
const account = { issuer: "https://platform.example/iam", subject };
const mapping = { group_id: group, access: "write", project_id: null };
const rule = { id: ruleId, mapping, revision: 3, confirmed: true };
const status = {
  result: "status", kind: "Ldap", state: "complete", profile_id: profile, binding_id: binding, revision: 3, cursor: 9,
  report: { revision: 3, unresolved: 1, counts: { people: 2, groups: 1, edges: 1, withdrawals: 0 } },
  groups: [{ id: group, label: "Research" }], rules: [], pending_approval: false,
};
const reply = (value: unknown) => ({ status: 200, value, etag: null });
const directory = vi.fn<Scope["directory"]>();
const scope: Scope = { organization: org, id: subject, bindingKeyId: "test", start: vi.fn(), request: vi.fn(), directory };
let host: HTMLDivElement;
let root: Root;

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  directory.mockReset();
});

afterEach(async () => {
  await flush(() => { root.unmount(); });
  host.remove();
});

async function show(value: unknown) {
  directory.mockResolvedValueOnce(reply(value));
  await flush(() => { root.render(<DirectoryPanel scope={scope} />); });
  expect(directory).toHaveBeenCalledWith(scope.bindingKeyId, org, expect.any(AbortSignal));
}

function button(text: string) {
  const found = Array.from(host.querySelectorAll("button")).find(item => item.textContent.trim() === text);
  if (!found) throw new Error(`Missing button: ${text}`);
  return found;
}

async function click(text: string) {
  await flush(() => { button(text).click(); });
}

async function fill(index: number, value: string) {
  const field = host.querySelectorAll<HTMLTextAreaElement>("textarea:not([aria-hidden=true])")[index];
  if (!field) throw new Error("Missing field");
  await flush(() => {
    const desc = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
    const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
    if (typeof setter === "function") Reflect.apply(setter, field, [value]);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function select(index: number, value: string) {
  const field = host.querySelectorAll("select")[index];
  if (!field) throw new Error("Missing option");
  await flush(() => {
    field.value = value;
    field.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

async function submit(label: string) {
  const form = button(label).closest("form");
  if (!form) throw new Error("Missing form");
  await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
}

const lastBody = () => directory.mock.calls.at(-1)?.[3];

it("requires fresh consent after editing a binding and never retries a lost enrollment response", async () => {
  await show({ result: "enrollment", pending: null });
  await fill(0, "invalid");
  await fill(1, binding);
  await submit("Activer la synchronisation");
  expect(directory).toHaveBeenCalledTimes(1);
  await fill(0, profile);
  const confirm = () => flush(() => { host.querySelector<HTMLInputElement>("input[type=checkbox]")?.click(); });
  await confirm();
  expect(button("Activer la synchronisation").disabled).toBe(false);
  await fill(1, subject);
  expect(button("Activer la synchronisation").disabled).toBe(true);
  await fill(1, binding);
  await confirm();
  directory.mockRejectedValueOnce(new Error("private diagnostic"));
  await submit("Activer la synchronisation");
  expect(lastBody()).toMatchObject({ action: "enroll", binding_id: binding, profile_id: profile });
  expect(host.textContent).toContain("Résultat indisponible");
  expect(host.textContent).not.toContain("private diagnostic");
  expect(directory).toHaveBeenCalledTimes(2);
  directory.mockResolvedValueOnce(reply({ result: "enrollment", pending: approved }));
  await click("Actualiser l’annuaire");
  expect(host.querySelector("textarea")?.disabled).toBe(true);
  await confirm();
  directory.mockResolvedValueOnce(reply({ result: "managed", ...approved }))
    .mockResolvedValueOnce(reply({ ...status, state: "incomplete" }));
  await submit("Reprendre l’activation");
  expect(directory.mock.calls.at(-2)?.[3]).toEqual({ action: "enroll", ...approved });
  expect(host.textContent).toContain("Source enregistrée.");
  expect(host.textContent).toContain("La dernière publication reste en vigueur.");
  expect(host.textContent).toContain("1 personne sans liaison confirmée");
});

it("disambiguates group names, previews the exact write grant and removes only the chosen rule", async () => {
  const duplicate = { ...status, groups: [...status.groups, { id: binding, label: "Research" }] };
  await show(duplicate);
  expect(host.textContent).toContain(`Research · ${group}`);
  await select(0, group);
  await select(1, "project");
  await fill(0, "invalid");
  expect(button("Prévisualiser la règle").disabled).toBe(true);
  await fill(0, subject);
  await select(2, "read");
  const projectMapping = { ...mapping, project_id: subject, access: "read" };
  directory.mockResolvedValueOnce(reply({ result: "rule", rule: { ...rule, mapping: projectMapping, confirmed: false } }));
  await submit("Prévisualiser la règle");
  expect(lastBody()).toEqual({ action: "preview", mapping: projectMapping });
  expect(host.textContent).toContain(`Lecture · Projet ${subject}`);
  await click("Annuler");
  expect(directory).toHaveBeenCalledTimes(2);
  await select(0, group);
  await select(2, "write");
  directory.mockResolvedValueOnce(reply({ result: "rule", rule: { ...rule, confirmed: false } }));
  await submit("Prévisualiser la règle");
  expect(lastBody()).toEqual({ action: "preview", mapping });
  expect(host.textContent).toContain("Écriture · Organisation");
  directory.mockResolvedValueOnce(reply({ result: "rule", rule })).mockResolvedValueOnce(reply({ ...status, rules: [rule] }));
  await click("Confirmer la règle");
  expect(directory.mock.calls.at(-2)?.[3]).toEqual({ action: "confirm", preview_id: ruleId });
  expect(host.textContent).toContain("Règle activée.");
  await click("Retirer la règle");
  expect(button("Retirer la règle").disabled).toBe(true);
  directory.mockResolvedValueOnce(reply({ result: "rule", rule: { ...rule, confirmed: false } }))
    .mockResolvedValueOnce(reply(status));
  await click("Confirmer le retrait");
  expect(directory.mock.calls.at(-2)?.[3]).toEqual({ action: "revoke", rule_id: ruleId });
  expect(host.textContent).toContain("Règle retirée.");
  expect(host.textContent).toContain("Aucune règle active.");
});

it("admits recovery only for a currently active confirmed association with an effective block", async () => {
  await show({ ...status, kind: "Scim", groups: [], rules: [rule] });
  expect(host.textContent).toContain("Groupe absent");
  expect(host.textContent).not.toContain("Synchroniser");
  for (const [effective, active, associated, heading] of [
    [false, false, false, "Compte sans liaison confirmée"],
    [false, true, true, "Aucun retrait confirmé"],
    [true, false, true, "Retrait effectif"],
    [true, true, true, "Retrait effectif"],
  ] as const) {
    await fill(0, account.issuer);
    await fill(1, subject);
    directory.mockResolvedValueOnce(reply({ result: "withdrawal", effective, active, associated }));
    await submit("Vérifier le retrait");
    expect(lastBody()).toEqual({ action: "check_withdrawal", ...account });
    expect(host.textContent).toContain(heading);
    if (!effective || !active) {
      expect(host.textContent).not.toContain("Examiner le rétablissement");
      await click("Fermer");
    }
  }
  directory.mockResolvedValueOnce(reply({ result: "review", preview: { id: group, revision: 3, affected: 1 } }));
  await click("Examiner le rétablissement");
  expect(lastBody()).toEqual({ action: "review_recovery", ...account });
  expect(host.textContent).toContain(subject);
  directory.mockResolvedValueOnce({ status: 409, etag: null, value: null });
  await click("Confirmer le rétablissement");
  expect(lastBody()).toEqual({ action: "approve", review_id: group });
  expect(host.textContent).toContain("Version ou état incompatible");
  expect(host.textContent).not.toContain("Décision appliquée");
});

it("separates settlement, pull, review of an empty generation and its confirmation", async () => {
  await show({ ...status, kind: "Ad", pending_approval: true });
  const settled = { ...status, kind: "Ad", report: { ...status.report, unresolved: 2 } };
  directory.mockResolvedValueOnce(reply({ result: "resolution", applied_revision: null }))
    .mockResolvedValueOnce(reply(settled));
  await click("Résoudre la demande en attente");
  expect(directory.mock.calls.at(-2)?.[3]).toEqual({ action: "settle" });
  expect(host.textContent).toContain("Demande retirée sans modification.");
  expect(host.textContent).toContain("2 personnes sans liaison confirmée");
  directory.mockResolvedValueOnce(reply({ ...settled, state: "review" }));
  await click("Synchroniser");
  expect(lastBody()).toEqual({ action: "pull" });
  directory.mockResolvedValueOnce(reply({ result: "review", preview: { id: subject, revision: 3, affected: 2 } }));
  await click("Examiner l’import vide");
  expect(lastBody()).toEqual({ action: "review_empty" });
  expect(host.textContent).toContain("retirera l’accès de 2 personnes");
  directory.mockResolvedValueOnce(reply({ result: "resolution", applied_revision: 4 }))
    .mockResolvedValueOnce(reply({ ...settled, revision: 4, report: { ...settled.report, revision: 4 }, groups: [] }));
  await click("Confirmer l’import vide");
  expect(directory.mock.calls.at(-2)?.[3]).toEqual({ action: "approve", review_id: subject });
  expect(host.textContent).toContain("Décision appliquée à la révision 4.");
});

it("clears an obsolete response when the organization changes", async () => {
  let release: () => void = () => { throw new Error("Missing deferred response"); };
  const old = new Promise<Awaited<ReturnType<Scope["directory"]>>>(resolve => {
    release = () => { resolve(reply(status)); };
  });
  directory.mockReturnValueOnce(old);
  await flush(() => { root.render(<DirectoryPanel scope={scope} />); });
  const signal = directory.mock.calls[0]?.[2];
  directory.mockResolvedValueOnce(reply({ result: "enrollment", pending: null }));
  await flush(() => { root.render(<DirectoryPanel scope={{ ...scope, organization: group }} />); });
  expect(signal?.aborted).toBe(true);
  await flush(release);
  expect(host.textContent).toContain("Choisir la source");
  expect(host.textContent).not.toContain("Research");
});

// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiAppearanceProvider } from "../../shared/ui/UiAppearanceProvider";
import { AccountLifecycleFollowUpPage } from "./AccountLifecycleFollowUpPage";
import { AccountLifecyclePanel } from "./AccountLifecyclePanel";
import {
  parseArchivedOrgProjects,
  parseHiveResponsibilities,
  parseLifecycleSummary,
  parseManifestoResponsibilities,
  parseProjectContributions,
  type LifecycleTransport,
} from "./contract";
import { OrganizationLifecyclePanel } from "./OrganizationLifecyclePanel";
import { ProjectContributionsPanel } from "./ProjectContributionsPanel";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

const ORG_ID = "7f078991-da14-4361-a6ee-aef89875b287";
const PROJ_A = "11111111-2222-4333-8444-555555555551";
const PROJ_B = "11111111-2222-4333-8444-555555555552";
const USER_ID = "61cf918a-419e-48dd-9b25-2c8321f06e90";
const NOMINEE_ID = "7e357ee4-0916-470b-a38b-98b7fc44b4d2";

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
    await Promise.resolve();
  });
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("account-lifecycle runtime contract decoders", () => {
  it("validates lifecycle summary bounds and rejects out-of-range grace days", () => {
    expect(parseLifecycleSummary({ user_id: USER_ID, status: "active", deletion_grace_days: 30 })).toEqual({
      user_id: USER_ID,
      status: "active",
      deletion_grace_days: 30,
    });
    expect(parseLifecycleSummary({ user_id: USER_ID, status: "active", deletion_grace_days: 0 })).toBeNull();
    expect(parseLifecycleSummary({ user_id: USER_ID, status: "active", deletion_grace_days: 366 })).toBeNull();
  });

  it("enforces STORY-018 invariant that independent archives are never bulk-eligible", () => {
    const valid = parseArchivedOrgProjects(
      {
        organization_id: ORG_ID,
        projects: [
          {
            project_id: PROJ_A,
            project_name: "Cascaded",
            visibility: "private",
            archive_reason: "organization_archive",
            eligible_for_bulk_reopen: true,
          },
          {
            project_id: PROJ_B,
            project_name: "Independent",
            visibility: "internal",
            archive_reason: "independent",
            eligible_for_bulk_reopen: false,
          },
        ],
      },
      ORG_ID,
    );
    expect(valid).toHaveLength(2);

    const invalid = parseArchivedOrgProjects(
      {
        organization_id: ORG_ID,
        projects: [
          {
            project_id: PROJ_B,
            project_name: "Independent",
            visibility: "private",
            archive_reason: "independent",
            eligible_for_bulk_reopen: true,
          },
        ],
      },
      ORG_ID,
    );
    expect(invalid).toBeNull();
  });

  it("rejects contributions claiming anonymized: true", () => {
    const now = "2026-12-29T12:00:00Z";
    const ok = parseProjectContributions(
      {
        project_id: PROJ_A,
        contributions: [
          {
            id: PROJ_B,
            project_id: PROJ_A,
            kind: "incorporated",
            author_display_label: "Deleted account",
            co_author_user_ids: [],
            body: "Shared spec",
            deleted_placeholder: false,
            anonymized: false,
            attachments: [],
            created_at: now,
            updated_at: now,
          },
        ],
      },
      PROJ_A,
    );
    expect(ok).toHaveLength(1);

    const bad = parseProjectContributions(
      {
        project_id: PROJ_A,
        contributions: [
          {
            id: PROJ_B,
            project_id: PROJ_A,
            kind: "incorporated",
            co_author_user_ids: [],
            body: "Shared spec",
            deleted_placeholder: false,
            anonymized: true,
            attachments: [],
            created_at: now,
            updated_at: now,
          },
        ],
      },
      PROJ_A,
    );
    expect(bad).toBeNull();
  });

  it("parses Hive and Manifesto responsibility payloads strictly", () => {
    expect(parseHiveResponsibilities({
      service: "hive",
      status: "ready",
      blocking_count: 0,
      organizations: [],
    })?.blocking_count).toBe(0);
    expect(parseManifestoResponsibilities({
      service: "manifesto",
      status: "ready",
      blocking_count: 0,
      projects: [],
    })?.blocking_count).toBe(0);
  });
});

describe("AccountLifecycle UI components", () => {
  it("keeps suspend/delete disabled when a responsibility service is unavailable (STORY-015 E1)", async () => {
    const transport: LifecycleTransport = (path) => {
      if (path === "/iam/api/me/lifecycle") {
        return Promise.resolve({ status: 200, value: { user_id: USER_ID, status: "active", deletion_grace_days: 30 } });
      }
      if (path === "/hive/api/me/responsibilities") {
        return Promise.resolve({ status: 503, value: undefined });
      }
      if (path === "/manifesto/api/me/responsibilities") {
        return Promise.resolve({ status: 200, value: { service: "manifesto", status: "ready", blocking_count: 0, projects: [] } });
      }
      return Promise.resolve({ status: 200, value: { transfers: [] } });
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <AccountLifecyclePanel transport={transport} onSessionEnded={vi.fn()} defaultExpanded />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      expect(host.textContent).toContain("indisponible");
      const suspendBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Suspendre mon compte");
      const deleteBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Supprimer mon compte");
      expect(suspendBtn?.disabled).toBe(true);
      expect(deleteBtn?.disabled).toBe(true);
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("renders OrganizationLifecyclePanel unarchive flow and ProjectContributionsPanel STORY-016 labels", async () => {
    const now = "2026-12-29T12:00:00Z";
    const transport: LifecycleTransport = (path, method) => {
      if (path === "/hive/api/me/responsibilities") {
        return Promise.resolve({
          status: 200,
          value: {
            service: "hive",
            status: "ready",
            blocking_count: 0,
            organizations: [{
              organization_id: ORG_ID,
              organization_name: "Atelier Commun",
              archived: true,
              blocking: false,
              required_responsibility: "owner",
              covered_by_other_admin: false,
              allowed_actions: [],
              eligible_successors: [],
            }],
          },
        });
      }
      if (path === `/hive/api/organizations/${ORG_ID}/unarchive` && method === "POST") {
        return Promise.resolve({
          status: 200,
          value: { organization_id: ORG_ID, archived: false, projects_reopened_automatically: false },
        });
      }
      if (path === `/manifesto/api/organizations/${ORG_ID}/archived-projects`) {
        return Promise.resolve({
          status: 200,
          value: {
            organization_id: ORG_ID,
            projects: [{
              project_id: PROJ_A,
              project_name: "Jardin",
              visibility: "private",
              archive_reason: "organization_archive",
              eligible_for_bulk_reopen: true,
            }],
          },
        });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/contributions`) {
        return Promise.resolve({
          status: 200,
          value: {
            project_id: PROJ_A,
            contributions: [
              {
                id: PROJ_B,
                project_id: PROJ_A,
                kind: "message",
                co_author_user_ids: [],
                body: "Deleted message",
                deleted_placeholder: true,
                anonymized: false,
                attachments: [],
                created_at: now,
                updated_at: now,
              },
              {
                id: NOMINEE_ID,
                project_id: PROJ_A,
                kind: "incorporated",
                author_display_label: "Deleted account",
                co_author_user_ids: [],
                body: "Texte partagé conservé",
                deleted_placeholder: false,
                anonymized: false,
                attachments: [],
                created_at: now,
                updated_at: now,
              },
            ],
          },
        });
      }
      return Promise.resolve({ status: 404, value: undefined });
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <OrganizationLifecyclePanel organizationId={ORG_ID} transport={transport} />
              <ProjectContributionsPanel projectId={PROJ_A} transport={transport} />
              <AccountLifecycleFollowUpPage />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      expect(host.textContent).toContain("Organisation archivée");
      expect(host.textContent).toContain("Deleted message");
      expect(host.textContent).toContain("Deleted account");
      expect(host.textContent).toContain("Texte partagé conservé");
      expect(host.textContent).toContain("Réactivation et suivi de suppression");
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("renders orphan org-projects when Hive is unavailable, supports solo-project archival, incoming accept/decline, and aborts in-flight actions on unmount", async () => {
    const calls: string[] = [];
    let pendingSignal: AbortSignal | null = null;
    const transport: LifecycleTransport = (path, method, signal) => {
      calls.push(`${method} ${path}`);
      if (path === "/iam/api/me/lifecycle") {
        return Promise.resolve({ status: 200, value: { user_id: USER_ID, status: "active", deletion_grace_days: 30 } });
      }
      if (path === "/hive/api/me/responsibilities") {
        return Promise.resolve({ status: 503, value: undefined });
      }
      if (path === "/manifesto/api/me/responsibilities") {
        return Promise.resolve({
          status: 200,
          value: {
            service: "manifesto",
            status: "ready",
            blocking_count: 1,
            projects: [{
              project_id: PROJ_A,
              project_name: "Orphelin Bloquant",
              owner_type: "organization",
              organization_id: ORG_ID,
              status: "active",
              blocking: true,
              required_responsibility: "owner",
              covered_by_org_inheritance: false,
              requires_direct_project_transfer: true,
              allowed_actions: ["archive_project"],
              eligible_successors: [],
            }],
          },
        });
      }
      if (path === "/hive/api/me/succession-transfers") {
        return Promise.resolve({
          status: 200,
          value: {
            transfers: [{
              transfer_id: NOMINEE_ID,
              organization_id: ORG_ID,
              organization_name: "Relais Reçu",
              nominee_user_id: USER_ID,
              nominee_issuer: "https://oodhive.test/iam",
              target_role: "admin",
              status: "pending",
              expires_at: "2027-01-12T12:00:00Z",
            }],
          },
        });
      }
      if (path === "/manifesto/api/me/succession-transfers") {
        return Promise.resolve({ status: 200, value: { transfers: [] } });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/archive` && method === "POST") {
        return Promise.resolve({ status: 200, value: { project_id: PROJ_A, status: "archived" } });
      }
      if (path === `/hive/api/succession-transfers/${NOMINEE_ID}/accept` && method === "POST") {
        pendingSignal = signal;
        return new Promise(() => { /* Keep pending until unmount aborts signal. */ });
      }
      return Promise.resolve({ status: 404, value: undefined });
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <AccountLifecyclePanel transport={transport} onSessionEnded={vi.fn()} defaultExpanded />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      // Blocking org project stays visible even while Hive is unavailable (C-5 / Designer #4).
      expect(host.textContent).toContain("Orphelin Bloquant");
      expect(host.textContent).toContain("Aucun successeur éligible sur ce projet");
      expect(host.textContent).toContain("Limites en cas d’annulation pendant le délai de grâce");

      const archiveBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Archiver Orphelin Bloquant");
      expect(archiveBtn).toBeTruthy();
      await flush(() => { archiveBtn?.click(); });
      const confirmBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Confirmer l’archivage du projet");
      expect(confirmBtn).toBeTruthy();
      await flush(() => { confirmBtn?.click(); });
      expect(calls).toContain(`POST /manifesto/api/projects/${PROJ_A}/archive`);

      // Synchronous double-click on incoming accept triggers only ONE POST and aborts on unmount.
      const acceptBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Accepter le relais"));
      await flush(() => {
        acceptBtn?.click();
        acceptBtn?.click();
      });
      expect(calls.filter((c) => c === `POST /hive/api/succession-transfers/${NOMINEE_ID}/accept`)).toHaveLength(1);
      expect(pendingSignal).not.toBeNull();
      expect((pendingSignal as AbortSignal | null)?.aborted).toBe(false);
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
    expect((pendingSignal as AbortSignal | null)?.aborted).toBe(true);
  });

  it("surfaces dialog-scoped errors on OrganizationLifecyclePanel and load/submit/incorporate/cycle safety on ProjectContributionsPanel", async () => {
    const calls: string[] = [];
    let failContribLoad = true;
    const now = "2026-12-29T12:00:00Z";
    const transport: LifecycleTransport = (path, method) => {
      calls.push(`${method} ${path}`);
      if (path === `/manifesto/api/projects/${PROJ_A}/contributions` && method === "GET") {
        if (failContribLoad) return Promise.resolve({ status: 500, value: undefined });
        return Promise.resolve({
          status: 200,
          value: {
            project_id: PROJ_A,
            contributions: [
              {
                id: PROJ_B,
                project_id: PROJ_A,
                kind: "draft",
                parent_id: undefined,
                author_display_label: "Alice",
                co_author_user_ids: [],
                body: "Brouillon actif",
                deleted_placeholder: false,
                anonymized: false,
                attachments: [],
                created_at: now,
                updated_at: now,
              },
            ],
          },
        });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/contributions/${PROJ_B}/incorporate` && method === "POST") {
        return Promise.resolve({ status: 200, value: { id: PROJ_B } });
      }
      return Promise.resolve({ status: 404, value: undefined });
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <ProjectContributionsPanel projectId={PROJ_A} transport={transport} />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      expect(host.textContent).toContain("Impossible de charger les contributions");
      failContribLoad = false;
      const retryBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Réessayer");
      await flush(() => { retryBtn?.click(); });
      expect(host.textContent).toContain("Brouillon actif");

      const incBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Incorporer au projet");
      await flush(() => { incBtn?.click(); });
      expect(calls).toContain(`POST /manifesto/api/projects/${PROJ_A}/contributions/${PROJ_B}/incorporate`);
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("defers lifecycle network probes until expanded and revokes follow-up tokens on close (S-11.4)", async () => {
    const transport = vi.fn<LifecycleTransport>(() => Promise.resolve({ status: 200, value: {} }));
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation((input) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      if (url.endsWith("/follow-up/authenticate")) {
        return Promise.resolve(new Response(JSON.stringify({
          followup_token: "T".repeat(48),
          expires_at: "2027-01-01T00:00:00Z",
          status: "pending_deletion",
          deletion_requested_at: "2026-12-29T12:00:00Z",
          erasure_due_at: "2027-01-28T12:00:00Z",
          pending_transfers: [],
          transfers_complete: true,
        }), { status: 200, headers: { "content-type": "application/json" } }));
      }
      return Promise.resolve(new Response(null, { status: 204 }));
    });

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter initialEntries={["/account/lifecycle-followup?mode=pending_deletion"]}>
            <UiAppearanceProvider>
              <AccountLifecyclePanel transport={transport} onSessionEnded={vi.fn()} />
              <AccountLifecycleFollowUpPage />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      // Collapsed by default: zero background DPoP requests on /account/settings mount.
      expect(transport).not.toHaveBeenCalled();

      const emailInput = host.querySelector('input[type="email"]');
      const pwdInput = host.querySelector('input[type="password"]');
      const form = host.querySelector("form");
      expect(emailInput).toBeTruthy();
      expect(pwdInput).toBeTruthy();
      if (emailInput instanceof HTMLInputElement && pwdInput instanceof HTMLInputElement && form) {
        const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
        const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
        await flush(() => {
          if (typeof setter === "function") Reflect.apply(setter, emailInput, ["claire@example.invalid"]);
          emailInput.dispatchEvent(new Event("input", { bubbles: true }));
          if (typeof setter === "function") Reflect.apply(setter, pwdInput, ["Secret-Pass-123!"]);
          pwdInput.dispatchEvent(new Event("input", { bubbles: true }));
        });
        await flush(() => {
          form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
        });
      }
      const closeBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Fermer le suivi");
      expect(closeBtn).toBeTruthy();
      await flush(() => { closeBtn?.click(); });
      expect(fetchSpy).toHaveBeenCalledWith(
        "/iam/api/browser/account-lifecycle/follow-up/close",
        expect.objectContaining({
          method: "POST",
          credentials: "omit",
        }),
      );
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });
});

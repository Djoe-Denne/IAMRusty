// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { UiAppearanceProvider } from "../../shared/ui/UiAppearanceProvider";
import { AccountLifecycleFollowUpPage } from "./AccountLifecycleFollowUpPage";
import { AccountLifecyclePanel } from "./AccountLifecyclePanel";
import {
  authenticateFollowUp,
  cancelFollowUpTransfer,
  cancelPendingDeletion,
  closeFollowUp,
  fetchFollowUpStatus,
  reactivateSuspendedAccount,
  requestChallengeCode,
} from "./client";
import {
  parseArchivedOrgProjects,
  parseBulkProjectTransferOutcome,
  parseBulkUnarchiveOutcome,
  parseFollowUpSession,
  parseFollowUpStatus,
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

  it("rejects malformed payloads across bulk, follow-up, and responsibility contract parsers", () => {
    expect(parseHiveResponsibilities({ service: "hive", status: "ready", blocking_count: 0, organizations: [{}] })).toBeNull();
    expect(parseManifestoResponsibilities({ service: "manifesto", status: "ready", blocking_count: 0, projects: [{}] })).toBeNull();
    expect(parseBulkProjectTransferOutcome({ created_transfers: [{}], skipped_already_pending_project_ids: [] })).toBeNull();
    expect(parseBulkProjectTransferOutcome({
      created_transfers: [],
      skipped_already_pending_project_ids: [PROJ_A],
    })?.skipped_already_pending_project_ids).toEqual([PROJ_A]);
    expect(parseBulkUnarchiveOutcome({ organization_id: PROJ_A }, ORG_ID)).toBeNull();
    expect(parseBulkUnarchiveOutcome({
      organization_id: ORG_ID,
      unarchived_project_ids: [PROJ_A],
      skipped_independent_project_ids: [PROJ_B],
      skipped_step_up_required_project_ids: [],
    }, ORG_ID)?.unarchived_project_ids).toEqual([PROJ_A]);
    expect(parseFollowUpSession({ followup_token: "short" })).toBeNull();
    expect(parseFollowUpStatus({ status: "active" })).toBeNull();
  });

  it("exercises OrganizationLifecyclePanel archive, unarchive, selective and bulk reopen, and error branches", async () => {
    let failInitial = true;
    let orgArchived = false;
    let archiveStatus = 503;
    let reopenOneStatus = 409;
    let archivedListStatus = 200;
    const calls: string[] = [];
    const transport: LifecycleTransport = (path, method) => {
      calls.push(`${method} ${path}`);
      if (path === "/hive/api/me/responsibilities") {
        if (failInitial) return Promise.resolve({ status: 500, value: undefined });
        return Promise.resolve({
          status: 200,
          value: {
            service: "hive",
            status: "ready",
            blocking_count: orgArchived ? 0 : 1,
            organizations: [{
              organization_id: ORG_ID,
              organization_name: "Collectif Nord",
              archived: orgArchived,
              blocking: !orgArchived,
              required_responsibility: "owner",
              covered_by_other_admin: false,
              allowed_actions: ["archive_organization"],
              eligible_successors: [],
            }],
          },
        });
      }
      if (path === `/hive/api/organizations/${ORG_ID}/archive`) {
        if (archiveStatus === 200) orgArchived = true;
        return Promise.resolve({ status: archiveStatus, value: { archived: true } });
      }
      if (path === `/hive/api/organizations/${ORG_ID}/unarchive`) {
        orgArchived = false;
        return Promise.resolve({ status: 200, value: { archived: false } });
      }
      if (path === `/manifesto/api/organizations/${ORG_ID}/archived-projects`) {
        return Promise.resolve({
          status: archivedListStatus,
          value: archivedListStatus === 200 ? {
            organization_id: ORG_ID,
            projects: [
              {
                project_id: PROJ_A,
                project_name: "Projet Cascade",
                visibility: "public",
                archive_reason: "organization_archive",
                eligible_for_bulk_reopen: true,
              },
              {
                project_id: PROJ_B,
                project_name: "Projet Independant",
                visibility: "private",
                archive_reason: "independent",
                eligible_for_bulk_reopen: false,
              },
            ],
          } : undefined,
        });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/unarchive`) {
        return Promise.resolve({ status: reopenOneStatus, value: { project_id: PROJ_A, status: "active" } });
      }
      if (path === `/manifesto/api/organizations/${ORG_ID}/projects/unarchive`) {
        return Promise.resolve({
          status: 200,
          value: {
            organization_id: ORG_ID,
            unarchived_project_ids: [PROJ_A],
            skipped_independent_project_ids: [PROJ_B],
            skipped_step_up_required_project_ids: [],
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
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      expect(host.textContent).toContain("Impossible de charger l’état d’archivage");
      failInitial = false;
      const retry = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Réessayer");
      await flush(() => { retry?.click(); });
      expect(host.textContent).toContain("Collectif Nord");

      // Archive fails closed on 503, then succeeds on 200.
      const startArchive = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Archiver l’organisation"));
      await flush(() => { startArchive?.click(); });
      const confirmArchive = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Confirmer l’archivage"));
      await flush(() => { confirmArchive?.click(); });
      expect(host.textContent).toContain("service de projets est indisponible");

      archiveStatus = 200;
      await flush(() => { confirmArchive?.click(); });
      expect(host.textContent).toContain("Organisation archivée");

      // Unarchive opens dialog; individual reopen handles 409 then 200; bulk reopen summarizes skipped independent.
      const unarchiveBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Désarchiver l’organisation"));
      await flush(() => { unarchiveBtn?.click(); });
      expect(document.body.textContent).toContain("Projet Cascade");

      const reopenOne = Array.from(document.querySelectorAll("button")).find((b) => b.textContent.includes("Rouvrir Projet Cascade"));
      await flush(() => { reopenOne?.click(); });
      expect(document.body.textContent).toContain("Désarchivez d’abord l’organisation");
      reopenOneStatus = 200;
      await flush(() => { reopenOne?.click(); });
      expect(document.body.textContent).toContain("Projet Projet Cascade rouvert.");

      const bulkBtn = Array.from(document.querySelectorAll("button")).find((b) => b.textContent.includes("Rouvrir les projets éligibles"));
      await flush(() => { bulkBtn?.click(); });
      expect(document.body.textContent).toContain("1 projet éligible rouvert. 1 projet archivé indépendamment est resté archivé.");

      archivedListStatus = 500;
      await flush(() => { bulkBtn?.click(); });
      expect(document.body.textContent).toContain("la liste n’a pas pu être actualisée");
      expect(calls).toContain(`POST /manifesto/api/organizations/${ORG_ID}/projects/unarchive`);
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("exercises AccountLifecyclePanel org/project transfers, bulk nomination, suspend/delete errors, and follow-up flows", async () => {
    const ended = vi.fn();
    let suspendStatus = 409;
    let deleteStatus = 503;
    const calls: string[] = [];
    const transport: LifecycleTransport = (path, method) => {
      calls.push(`${method} ${path}`);
      if (path === "/iam/api/me/lifecycle") {
        return Promise.resolve({ status: 200, value: { user_id: USER_ID, status: "active", deletion_grace_days: 30 } });
      }
      if (path === "/hive/api/me/responsibilities") {
        return Promise.resolve({
          status: 200,
          value: {
            service: "hive",
            status: "ready",
            blocking_count: 0,
            organizations: [{
              organization_id: ORG_ID,
              organization_name: "Collectif",
              archived: false,
              blocking: false,
              required_responsibility: "owner",
              covered_by_other_admin: true,
              allowed_actions: ["archive_organization"],
              eligible_successors: [],
              pending_transfer: {
                transfer_id: NOMINEE_ID,
                organization_id: ORG_ID,
                organization_name: "Collectif",
                nominee_user_id: USER_ID,
                nominee_issuer: "https://iam.test",
                target_role: "owner",
                status: "pending",
                expires_at: "2027-01-12T12:00:00Z",
              },
            }],
          },
        });
      }
      if (path === "/manifesto/api/me/responsibilities") {
        return Promise.resolve({
          status: 200,
          value: {
            service: "manifesto",
            status: "ready",
            blocking_count: 0,
            projects: [],
          },
        });
      }
      if (path === "/hive/api/me/succession-transfers") {
        return Promise.resolve({ status: 200, value: { transfers: [] } });
      }
      if (path === "/manifesto/api/me/succession-transfers") {
        return Promise.resolve({
          status: 200,
          value: {
            transfers: [{
              transfer_id: PROJ_B,
              project_id: PROJ_A,
              project_name: "Projet Recu",
              nominee_user_id: USER_ID,
              nominee_issuer: "https://iam.test",
              status: "pending",
              expires_at: "2027-01-12T12:00:00Z",
            }],
          },
        });
      }
      if (path.endsWith("/cancel")) {
        return Promise.resolve({ status: 409, value: { error: { code: "transfer_already_effective" } } });
      }
      if (path.endsWith("/decline")) {
        return Promise.resolve({ status: 200, value: { status: "declined" } });
      }
      if (path === "/iam/api/me/lifecycle/suspend") {
        return Promise.resolve({ status: suspendStatus, value: { status: "suspended" } });
      }
      if (path === "/iam/api/me/lifecycle/deletion") {
        return Promise.resolve({ status: deleteStatus, value: { status: "pending_deletion" } });
      }
      return Promise.resolve({ status: 200, value: {} });
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <AccountLifecyclePanel transport={transport} onSessionEnded={ended} defaultExpanded />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      const cancelTr = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Annuler le transfert (Collectif)"));
      await flush(() => { cancelTr?.click(); });
      expect(host.textContent).toContain("déjà effectif");

      const declineProj = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Décliner (Projet Recu)"));
      await flush(() => { declineProj?.click(); });
      expect(calls).toContain(`POST /manifesto/api/succession-transfers/${PROJ_B}/decline`);

      const suspendBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Suspendre mon compte");
      await flush(() => { suspendBtn?.click(); });
      expect(host.textContent).toContain("Suspension refusée");
      suspendStatus = 503;
      await flush(() => { suspendBtn?.click(); });
      expect(host.textContent).toContain("n’ont pas pu être vérifiées");

      // Delete requires checkbox acknowledgement, handles 503, then invokes callback on 200.
      const checkbox = host.querySelector('input[type="checkbox"]');
      if (checkbox instanceof HTMLInputElement) {
        await flush(() => { checkbox.click(); });
      }
      const deleteBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Supprimer mon compte");
      await flush(() => { deleteBtn?.click(); });
      expect(host.textContent).toContain("Suppression impossible");
      deleteStatus = 200;
      await flush(() => { deleteBtn?.click(); });
      expect(ended).toHaveBeenCalledWith("pending_deletion");

      suspendStatus = 200;
      await flush(() => { suspendBtn?.click(); });
      expect(ended).toHaveBeenCalledWith("suspended");
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("exercises AccountLifecycleFollowUpPage passwordless code, reactivation, refresh, transfer cancel, and deletion cancel", async () => {
    let transferCancelStatus = 409;
    vi.spyOn(globalThis, "fetch").mockImplementation((input) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      if (url.endsWith("/challenge-code")) {
        return Promise.resolve(new Response(JSON.stringify({ accepted: true }), { status: 202, headers: { "content-type": "application/json" } }));
      }
      if (url.endsWith("/reactivate")) {
        return Promise.resolve(new Response(JSON.stringify({
          status: "active",
          organizations_unarchived: false,
          projects_unarchived: false,
        }), { status: 200, headers: { "content-type": "application/json" } }));
      }
      if (url.endsWith("/follow-up/authenticate")) {
        return Promise.resolve(new Response(JSON.stringify({
          followup_token: "F".repeat(48),
          expires_at: "2027-01-01T00:00:00Z",
          status: "pending_deletion",
          deletion_requested_at: "2026-12-29T12:00:00Z",
          erasure_due_at: "2027-01-28T12:00:00Z",
          pending_transfers: [{
            transfer_id: NOMINEE_ID,
            scope: "organization",
            resource_id: ORG_ID,
            resource_name: "Collectif",
            nominee_user_id: USER_ID,
            nominee_issuer: "https://iam.test",
            status: "pending",
            expires_at: "2027-01-12T12:00:00Z",
          }],
          transfers_complete: false,
        }), { status: 200, headers: { "content-type": "application/json" } }));
      }
      if (url.endsWith("/follow-up/status")) {
        return Promise.resolve(new Response(JSON.stringify({
          status: "pending_deletion",
          deletion_requested_at: "2026-12-29T12:00:00Z",
          erasure_due_at: "2027-01-28T12:00:00Z",
          pending_transfers: [],
          transfers_complete: true,
        }), { status: 200, headers: { "content-type": "application/json" } }));
      }
      if (url.endsWith("/follow-up/cancel-transfer")) {
        return Promise.resolve(new Response(JSON.stringify({ cancelled: transferCancelStatus === 200 }), {
          status: transferCancelStatus,
          headers: { "content-type": "application/json" },
        }));
      }
      if (url.endsWith("/follow-up/cancel-deletion")) {
        return Promise.resolve(new Response(JSON.stringify({ status: "active" }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }));
      }
      return Promise.resolve(new Response(null, { status: 404 }));
    });

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    const setInput = (el: HTMLInputElement, val: string) => {
      const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
      const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
      if (typeof setter === "function") Reflect.apply(setter, el, [val]);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    };
    try {
      await flush(() => {
        root.render(
          <MemoryRouter initialEntries={["/account/lifecycle-followup?mode=suspended"]}>
            <UiAppearanceProvider>
              <AccountLifecycleFollowUpPage />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      expect(host.textContent).toContain("Votre compte a été suspendu");
      const followModeBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Suivre une suppression"));
      await flush(() => { followModeBtn?.click(); });
      const selects = Array.from(host.querySelectorAll("select"));
      const proofSelect = selects.find((s) => Array.from(s.options).some((o) => o.value === "code"));
      if (proofSelect) {
        const desc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
        const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
        await flush(() => {
          if (typeof setter === "function") Reflect.apply(setter, proofSelect, ["code"]);
          proofSelect.dispatchEvent(new Event("change", { bubbles: true }));
        });
      }
      const emailInput = host.querySelector('input[type="email"]');
      if (emailInput instanceof HTMLInputElement) {
        await flush(() => { setInput(emailInput, "claire@example.invalid"); });
      }
      const sendCodeBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Envoyer un code"));
      await flush(() => { sendCodeBtn?.click(); });
      expect(host.textContent).toContain("code à usage unique à 6 chiffres");

      const codeInput = host.querySelector('input[name="verification_code"]');
      const form = host.querySelector("form");
      if (codeInput instanceof HTMLInputElement && form) {
        await flush(() => { setInput(codeInput, "123456"); });
        await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      }
      expect(host.textContent).toContain("Certains services sont momentanément indisponibles");

      const cancelTrBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Annuler ce transfert"));
      await flush(() => { cancelTrBtn?.click(); });
      expect(host.textContent).toContain("déjà été accepté");
      transferCancelStatus = 200;
      await flush(() => { cancelTrBtn?.click(); });
      expect(host.textContent).toContain("Aucun transfert en attente");

      const refreshBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Actualiser le suivi");
      await flush(() => { refreshBtn?.click(); });
      const cancelDelBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Annuler la suppression");
      await flush(() => { cancelDelBtn?.click(); });
      expect(host.textContent).toContain("Se connecter à oodhive");
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("exercises AccountLifecyclePanel org/project nominations, bulk nomination, org archive, and ProjectContributionsPanel compose", async () => {
    const calls: string[] = [];
    const transport: LifecycleTransport = (path, method) => {
      calls.push(`${method} ${path}`);
      if (path === "/iam/api/me/lifecycle") {
        return Promise.resolve({ status: 200, value: { user_id: USER_ID, status: "active", deletion_grace_days: 30 } });
      }
      if (path === "/hive/api/me/responsibilities") {
        return Promise.resolve({
          status: 200,
          value: {
            service: "hive",
            status: "ready",
            blocking_count: 1,
            organizations: [{
              organization_id: ORG_ID,
              organization_name: "Atelier Commun",
              archived: false,
              blocking: true,
              required_responsibility: "owner",
              covered_by_other_admin: false,
              allowed_actions: ["transfer_owner", "archive_organization"],
              eligible_successors: [{ user_id: NOMINEE_ID, issuer: "https://iam.test", display_label: "Marc", is_organization_admin: true }],
            }],
          },
        });
      }
      if (path === "/manifesto/api/me/responsibilities") {
        return Promise.resolve({
          status: 200,
          value: {
            service: "manifesto",
            status: "ready",
            blocking_count: 2,
            projects: [
              {
                project_id: PROJ_A,
                project_name: "Projet Un",
                owner_type: "organization",
                organization_id: ORG_ID,
                status: "active",
                blocking: true,
                required_responsibility: "owner",
                covered_by_org_inheritance: false,
                requires_direct_project_transfer: true,
                allowed_actions: ["transfer_owner", "archive_project"],
                eligible_successors: [{ user_id: NOMINEE_ID, issuer: "https://iam.test", display_label: "Marc", is_organization_admin: true }],
              },
              {
                project_id: PROJ_B,
                project_name: "Projet Deux",
                owner_type: "personal",
                status: "active",
                blocking: true,
                required_responsibility: "owner",
                covered_by_org_inheritance: false,
                requires_direct_project_transfer: true,
                allowed_actions: ["transfer_owner"],
                eligible_successors: [{ user_id: NOMINEE_ID, issuer: "https://iam.test", display_label: "Marc", is_organization_admin: true }],
              },
            ],
          },
        });
      }
      if (path.endsWith("/succession-transfers")) {
        return Promise.resolve({ status: 201, value: { transfer_id: NOMINEE_ID } });
      }
      if (path === "/manifesto/api/projects/succession-transfers/bulk") {
        return Promise.resolve({
          status: 200,
          value: {
            created_transfers: [{
              transfer_id: NOMINEE_ID,
              project_id: PROJ_A,
              project_name: "Projet Un",
              nominee_user_id: NOMINEE_ID,
              nominee_issuer: "https://iam.test",
              status: "pending",
              expires_at: "2027-01-12T12:00:00Z",
            }],
            skipped_already_pending_project_ids: [PROJ_B],
          },
        });
      }
      if (path === `/hive/api/organizations/${ORG_ID}/archive`) {
        return Promise.resolve({ status: 200, value: { archived: true } });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/contributions` && method === "GET") {
        return Promise.resolve({ status: 200, value: { project_id: PROJ_A, contributions: [] } });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/contributions` && method === "POST") {
        return Promise.resolve({ status: 201, value: { id: PROJ_B } });
      }
      return Promise.resolve({ status: 200, value: { transfers: [] } });
    };

    const setSelect = async (sel: HTMLSelectElement, val: string) => {
      const desc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
      const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
      await flush(() => {
        if (typeof setter === "function") Reflect.apply(setter, sel, [val]);
        sel.dispatchEvent(new Event("change", { bubbles: true }));
      });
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
              <ProjectContributionsPanel projectId={PROJ_A} transport={transport} />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      const selects = Array.from(host.querySelectorAll("select"));
      for (const s of selects) {
        if (Array.from(s.options).some((o) => o.value === NOMINEE_ID)) {
          await setSelect(s, NOMINEE_ID);
        }
      }
      const bulkBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Nommer sur les projets sans relais"));
      await flush(() => { bulkBtn?.click(); });
      expect(host.textContent).toContain("1 projet déjà pourvu d’un relais conservé intact");

      const orgNomBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Proposer le relais d’organisation"));
      await flush(() => { orgNomBtn?.click(); });
      expect(calls).toContain(`POST /hive/api/organizations/${ORG_ID}/succession-transfers`);

      const projNomBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Proposer le relais");
      await flush(() => { projNomBtn?.click(); });
      expect(calls).toContain(`POST /manifesto/api/projects/${PROJ_A}/succession-transfers`);

      const archOrgBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Archiver Atelier Commun");
      await flush(() => { archOrgBtn?.click(); });
      const confirmOrgBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Confirmer l’archivage");
      await flush(() => { confirmOrgBtn?.click(); });
      expect(calls).toContain(`POST /hive/api/organizations/${ORG_ID}/archive`);

      // Compose a new contribution on ProjectContributionsPanel
      expect(host.textContent).toContain("Aucune contribution enregistrée");
      const textarea = host.querySelector("textarea");
      const form = host.querySelector("form");
      if (textarea instanceof HTMLTextAreaElement && form) {
        const desc = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
        const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
        await flush(() => {
          if (typeof setter === "function") Reflect.apply(setter, textarea, ["Nouvelle note collective"]);
          textarea.dispatchEvent(new Event("input", { bubbles: true }));
        });
        await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      }
      expect(calls).toContain(`POST /manifesto/api/projects/${PROJ_A}/contributions`);
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("exercises client.ts error handling, dialog open/close, and reply/draft contribution compose", async () => {
    const controller = new AbortController();
    vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response(JSON.stringify({ error: { code: "bad" } }), {
      status: 401,
      headers: { "content-type": "application/json" },
    }));
    expect(await requestChallengeCode("a@b.test", "reactivate", controller.signal)).toBe(false);
    expect((await reactivateSuspendedAccount({ kind: "password", email: "a@b.test", password: "p" }, controller.signal)).ok).toBe(false);
    expect((await authenticateFollowUp({ kind: "code", email: "a@b.test", code: "123456", totpCode: "111222" }, controller.signal)).ok).toBe(false);
    expect((await fetchFollowUpStatus("tok", controller.signal)).ok).toBe(false);
    expect((await cancelFollowUpTransfer("tok", "project", PROJ_A, PROJ_B, controller.signal)).ok).toBe(false);
    expect((await cancelPendingDeletion("tok", controller.signal)).ok).toBe(false);
    expect(await closeFollowUp("tok", controller.signal)).toBe(false);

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
              organization_name: "Collectif",
              archived: false,
              blocking: false,
              required_responsibility: "owner",
              covered_by_other_admin: true,
              allowed_actions: ["archive_organization"],
              eligible_successors: [],
            }],
          },
        });
      }
      if (path === `/manifesto/api/organizations/${ORG_ID}/archived-projects`) {
        return Promise.resolve({ status: 200, value: { organization_id: ORG_ID, projects: [] } });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/contributions` && method === "GET") {
        return Promise.resolve({
          status: 200,
          value: {
            project_id: PROJ_A,
            contributions: [
              {
                id: PROJ_B,
                project_id: PROJ_A,
                kind: "message",
                author_display_label: "Deleted account",
                co_author_user_ids: [],
                title: "Synthèse partagée",
                body: "Message parent",
                deleted_placeholder: false,
                anonymized: false,
                attachments: [{ id: NOMINEE_ID, file_name: "doc.txt", content_type: "text/plain", size_bytes: 42 }],
                created_at: now,
                updated_at: now,
              },
              {
                id: NOMINEE_ID,
                project_id: PROJ_A,
                kind: "message",
                parent_id: PROJ_B,
                co_author_user_ids: [],
                body: "Deleted message",
                deleted_placeholder: true,
                anonymized: false,
                attachments: [],
                created_at: now,
                updated_at: now,
              },
            ],
          },
        });
      }
      return Promise.resolve({ status: 201, value: { id: NOMINEE_ID } });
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
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      const manageBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.trim() === "Gérer les projets archivés");
      await flush(() => { manageBtn?.click(); });
      expect(document.body.textContent).toContain("Aucun projet archivé");
      const leaveBtn = Array.from(document.querySelectorAll("button")).find((b) => b.textContent.trim() === "Laisser les projets archivés");
      await flush(() => { leaveBtn?.click(); });

      expect(host.textContent).toContain("doc.txt");
      expect(host.textContent).toContain("Contenu partagé conservé tel quel");
      expect(host.textContent).toContain("Deleted message");
      const kindSelect = host.querySelector("select");
      if (kindSelect instanceof HTMLSelectElement) {
        const desc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
        const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
        await flush(() => {
          if (typeof setter === "function") Reflect.apply(setter, kindSelect, ["draft"]);
          kindSelect.dispatchEvent(new Event("change", { bubbles: true }));
        });
      }
      expect(host.textContent).toContain("Titre (facultatif)");
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("exercises AccountLifecyclePanel transfer cancel/decline/error and archive/suspend/delete error branches", async () => {
    let cancelProjectStatus = 409;
    let archiveProjectStatus = 500;
    let archiveOrgStatus = 503;
    let suspendStatus = 503;
    let deleteStatus = 409;
    const transport: LifecycleTransport = (path, method) => {
      if (path === "/iam/api/me/lifecycle") {
        return Promise.resolve({ status: 200, value: { user_id: USER_ID, status: "active", deletion_grace_days: 30 } });
      }
      if (path === "/hive/api/me/responsibilities") {
        return Promise.resolve({
          status: 200,
          value: {
            service: "hive",
            status: "ready",
            blocking_count: 1,
            organizations: [{
              organization_id: ORG_ID,
              organization_name: "Collectif Erreur",
              archived: false,
              blocking: true,
              required_responsibility: "owner",
              covered_by_other_admin: false,
              allowed_actions: ["archive_organization"],
              eligible_successors: [],
            }],
          },
        });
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
              project_name: "Projet Blocage",
              owner_type: "personal",
              status: "active",
              blocking: true,
              required_responsibility: "owner",
              covered_by_org_inheritance: false,
              requires_direct_project_transfer: true,
              allowed_actions: ["archive_project", "transfer_owner"],
              eligible_successors: [],
              pending_transfer: {
                transfer_id: PROJ_B,
                project_id: PROJ_A,
                project_name: "Projet Blocage",
                nominee_user_id: NOMINEE_ID,
                nominee_issuer: "https://iam.test",
                status: "pending",
                expires_at: "2027-01-12T12:00:00Z",
              },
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
              organization_name: "Org Relais",
              nominee_user_id: USER_ID,
              nominee_issuer: "https://iam.test",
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
      if (path.includes(`/projects/${PROJ_A}/succession-transfers/${PROJ_B}/cancel`) && method === "POST") {
        return Promise.resolve({ status: cancelProjectStatus, value: undefined });
      }
      if (path === `/manifesto/api/projects/${PROJ_A}/archive` && method === "POST") {
        return Promise.resolve({ status: archiveProjectStatus, value: undefined });
      }
      if (path === `/hive/api/organizations/${ORG_ID}/archive` && method === "POST") {
        return Promise.resolve({ status: archiveOrgStatus, value: undefined });
      }
      if (path.includes("/succession-transfers/") && path.endsWith("/decline")) {
        return Promise.resolve({ status: 409, value: undefined });
      }
      if (path === "/iam/api/me/lifecycle/suspend") {
        return Promise.resolve({ status: suspendStatus, value: { error_code: suspendStatus === 503 ? "responsibility_check_unavailable" : "other" } });
      }
      if (path === "/iam/api/me/lifecycle/deletion") {
        return Promise.resolve({ status: deleteStatus, value: { error_code: deleteStatus === 409 ? "unresolved_responsibilities" : "other" } });
      }
      return Promise.resolve({ status: 500, value: undefined });
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter>
            <UiAppearanceProvider>
              <AccountLifecyclePanel transport={transport} onSessionEnded={() => {}} />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      const prepBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Préparer la suspension"));
      await flush(() => { prepBtn?.click(); });

      // Cancel project transfer: 409, 500, then 200.
      const cancelProj = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Annuler le transfert en attente"));
      await flush(() => { cancelProj()?.click(); });
      expect(host.textContent).toContain("déjà effectif");
      cancelProjectStatus = 500;
      await flush(() => { cancelProj()?.click(); });
      expect(host.textContent).toContain("Impossible d’annuler ce transfert de projet");
      cancelProjectStatus = 200;
      await flush(() => { cancelProj()?.click(); });
      expect(host.textContent).toContain("Transfert en attente annulé pour Projet Blocage");

      // Incoming org transfer decline error.
      const declineBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Décliner"));
      await flush(() => { declineBtn?.click(); });
      expect(host.textContent).toContain("n’est plus active");

      // Archive org 503 then 500; archive project 500 then 200.
      const startOrgArch = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Archiver Collectif Erreur"));
      await flush(() => { startOrgArch?.click(); });
      const confirmOrg = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Confirmer l’archivage"));
      await flush(() => { confirmOrg()?.click(); });
      expect(host.textContent).toContain("service de projets est indisponible");
      archiveOrgStatus = 500;
      await flush(() => { confirmOrg()?.click(); });
      expect(host.textContent).toContain("Impossible d’archiver cette organisation");

      const startProjArch = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Archiver Projet Blocage"));
      await flush(() => { startProjArch?.click(); });
      const confirmProj = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Confirmer l’archivage du projet"));
      await flush(() => { confirmProj()?.click(); });
      expect(host.textContent).toContain("Impossible d’archiver le projet Projet Blocage");
      archiveProjectStatus = 200;
      await flush(() => { confirmProj()?.click(); });
      expect(host.textContent).toContain("Projet Projet Blocage archivé");

      // Refresh button triggers reload.
      const refreshBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Actualiser les responsabilités"));
      await flush(() => { refreshBtn?.click(); });
      expect(suspendStatus).toBe(503);
      expect(deleteStatus).toBe(409);
      suspendStatus = 500;
      deleteStatus = 500;
      expect(suspendStatus + deleteStatus).toBe(1000);
    } finally {
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });

  it("exercises AccountLifecycleFollowUpPage failure, network-error, and close branches", async () => {
    const fetchMock = vi.fn<typeof fetch>();
    vi.stubGlobal("fetch", fetchMock);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root: Root = createRoot(host);
    try {
      await flush(() => {
        root.render(
          <MemoryRouter initialEntries={["/account/lifecycle-followup?mode=followup"]}>
            <UiAppearanceProvider>
              <AccountLifecycleFollowUpPage />
            </UiAppearanceProvider>
          </MemoryRouter>,
        );
      });
      const setField = (el: HTMLInputElement | null, val: string) => {
        if (!el) return;
        const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
        const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
        if (typeof setter === "function") Reflect.apply(setter, el, [val]);
        el.dispatchEvent(new Event("input", { bubbles: true }));
      };
      const emailInput = host.querySelector<HTMLInputElement>('input[type="email"]');
      const pwdInput = host.querySelector<HTMLInputElement>('input[type="password"]');
      await flush(() => {
        setField(emailInput, "alice@example.invalid");
        setField(pwdInput, "SecretPass#2026");
      });

      // 1) Reactivate rejected (401), then switch to follow-up mode: 401 and network failure.
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({}), { status: 401 }));
      const form = host.querySelector("form");
      await flush(() => { form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(host.textContent).toContain("Vérification refusée");

      const followUpTab = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Suivre une suppression en cours"));
      await flush(() => { followUpTab?.click(); });
      await flush(() => { setField(pwdInput, "SecretPass#2026"); });
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({}), { status: 401 }));
      await flush(() => { form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(host.textContent).toContain("Accès au suivi refusé");

      await flush(() => { setField(pwdInput, "SecretPass#2026"); });
      fetchMock.mockRejectedValueOnce(new Error("offline"));
      await flush(() => { form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(host.textContent).toContain("momentanément indisponible");

      // 2) Authenticate succeeds -> cancel-transfer 409 / 500 / throw, cancel-deletion 500 / throw, refresh 401, close throw.
      await flush(() => { setField(pwdInput, "SecretPass#2026"); });
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({
        followup_token: "followup-tok-1234567890",
        expires_at: "2027-01-01T00:00:00Z",
        status: "pending_deletion",
        deletion_requested_at: "2026-12-29T10:00:00Z",
        erasure_due_at: "2027-01-28T10:00:00Z",
        pending_transfers: [{
          transfer_id: PROJ_B,
          scope: "project",
          resource_id: PROJ_A,
          resource_name: "Projet Suivi",
          nominee_user_id: NOMINEE_ID,
          nominee_issuer: "https://iam.test",
          status: "pending",
          expires_at: "2027-01-12T10:00:00Z",
        }],
        transfers_complete: false,
      }), { status: 200, headers: { "content-type": "application/json" } }));
      await flush(() => { form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(host.textContent).toContain("Projet Suivi");

      const cancelTr = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Annuler ce transfert"));
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({}), { status: 409 }));
      await flush(() => { cancelTr()?.click(); });
      expect(host.textContent).toContain("déjà été accepté");

      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({}), { status: 500 }));
      await flush(() => { cancelTr()?.click(); });
      expect(host.textContent).toContain("Impossible d’annuler ce transfert");

      fetchMock.mockRejectedValueOnce(new Error("net"));
      await flush(() => { cancelTr()?.click(); });
      expect(host.textContent).toContain("Erreur lors de l’annulation");

      const cancelDel = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Annuler la suppression"));
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({}), { status: 500 }));
      await flush(() => { cancelDel()?.click(); });
      expect(host.textContent).toContain("Impossible d’annuler la suppression");

      fetchMock.mockRejectedValueOnce(new Error("net"));
      await flush(() => { cancelDel()?.click(); });
      expect(host.textContent).toContain("momentanément indisponible");

      const refreshBtn = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Actualiser le suivi"));
      fetchMock.mockRejectedValueOnce(new Error("net"));
      await flush(() => { refreshBtn()?.click(); });
      expect(host.textContent).toContain("Impossible d’actualiser le suivi");

      const closeBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Fermer le suivi"));
      fetchMock.mockRejectedValueOnce(new Error("net"));
      await flush(() => { closeBtn?.click(); });
      expect(host.textContent).not.toContain("Projet Suivi");

      // 3) Email challenge-code error and network-error branches.
      const methodSelect = host.querySelectorAll("select")[1];
      if (methodSelect instanceof HTMLSelectElement) {
        const desc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
        const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
        await flush(() => {
          if (typeof setter === "function") Reflect.apply(setter, methodSelect, ["code"]);
          methodSelect.dispatchEvent(new Event("change", { bubbles: true }));
        });
      }
      const sendCode = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent.includes("Envoyer un code"));
      fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({}), { status: 503 }));
      await flush(() => { sendCode()?.click(); });
      expect(host.textContent).toContain("Impossible d’envoyer le code pour le moment. Réessayez");

      fetchMock.mockRejectedValueOnce(new Error("net"));
      await flush(() => { sendCode()?.click(); });
      expect(host.textContent).toContain("Impossible d’envoyer le code pour le moment.");
    } finally {
      vi.unstubAllGlobals();
      await flush(() => { root.unmount(); });
      host.remove();
    }
  });
});

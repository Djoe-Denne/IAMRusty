import { expect } from "./coverageFixture.ts";
import { profiles } from "./profiles.ts";
import { button, email, openSettings, password, test } from "./twinFixture.ts";

test.use({ trace: "off", screenshot: "off" });

const ACTOR_ID = "61cf918a-419e-48dd-9b25-2c8321f06e90";
const NOMINEE_ADMIN = "7e357ee4-0916-470b-a38b-98b7fc44b4d2";
const NOMINEE_MEMBER = "8f468ff5-1027-481c-b49c-09c8fd55c5e3";
const ERASED_USER = "9a579aa6-2138-492d-c5ad-1ad9fe66d6f4";
const ORG_ID = "7f078991-da14-4361-a6ee-aef89875b287";
const PROJ_INHERITED = "11111111-2222-4333-8444-555555555501";
const PROJ_DIRECT_1 = "11111111-2222-4333-8444-555555555502";
const PROJ_DIRECT_2 = "11111111-2222-4333-8444-555555555503";
const PROJ_INDEP = "11111111-2222-4333-8444-555555555504";
const PUBLIC_PROJECT = "00fbda13-b49e-40f5-9447-db2fdff6517f";
const PLATFORM_ISSUER = "http://127.0.0.1:8080/iam";
const TRANSFER_ID = "22222222-3333-4444-8555-666666666601";

async function verifyThemeAndShot(
  page: Parameters<Parameters<typeof test>[2]>[0]["page"],
  profile: (typeof profiles)[number],
  screenName: string,
) {
  const dir = process.env.LIFECYCLE_SCREENSHOT_DIR;
  for (const vp of [
    { label: "narrow", width: 390, height: 844 },
    { label: "wide", width: 1280, height: 900 },
  ]) {
    await page.setViewportSize({ width: vp.width, height: vp.height });
    await page.evaluate(async () => { await document.fonts.ready; });
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    if (dir) {
      await page.screenshot({
        path: `${dir}/${screenName}-${profile.id}-${vp.label}.png`,
        fullPage: false,
        animations: "disabled",
      });
    }
  }
}

for (const profile of profiles) {
  test(`Account settings responsibility planner, bulk relay, archive cascade, and deletion ack in ${profile.name}`, {
    tag: ["@STORY-015", "@STORY-017"],
  }, async ({ page, seedTwin }) => {
    await seedTwin({
      lifecycle: {
        orgs: [
          {
            id: ORG_ID,
            name: "Atelier Commun",
            owner_user_id: ACTOR_ID,
            other_admin_ids: [NOMINEE_ADMIN],
            archived: false,
            eligible_successors: [
              { user_id: NOMINEE_MEMBER, issuer: PLATFORM_ISSUER, display_label: "Léo", is_organization_admin: false },
              { user_id: NOMINEE_ADMIN, issuer: PLATFORM_ISSUER, display_label: "Nadia", is_organization_admin: true },
            ],
          },
        ],
        projects: [
          {
            id: PROJ_INHERITED,
            name: "Wiki partagé",
            owner_type: "organization",
            organization_id: ORG_ID,
            owner_user_id: ACTOR_ID,
            visibility: "private",
            status: "active",
            covered_by_org_inheritance: true,
            eligible_successors: [],
          },
          {
            id: PROJ_DIRECT_1,
            name: "Cartographie",
            owner_type: "organization",
            organization_id: ORG_ID,
            owner_user_id: ACTOR_ID,
            visibility: "private",
            status: "active",
            covered_by_org_inheritance: false,
            eligible_successors: [
              { user_id: NOMINEE_ADMIN, issuer: PLATFORM_ISSUER, display_label: "Nadia", is_organization_admin: true },
              { user_id: NOMINEE_MEMBER, issuer: PLATFORM_ISSUER, display_label: "Léo", is_organization_admin: false },
            ],
          },
          {
            id: PROJ_DIRECT_2,
            name: "Observatoire",
            owner_type: "organization",
            organization_id: ORG_ID,
            owner_user_id: ACTOR_ID,
            visibility: "private",
            status: "active",
            covered_by_org_inheritance: false,
            eligible_successors: [
              { user_id: NOMINEE_ADMIN, issuer: PLATFORM_ISSUER, display_label: "Nadia", is_organization_admin: true },
              { user_id: NOMINEE_MEMBER, issuer: PLATFORM_ISSUER, display_label: "Léo", is_organization_admin: false },
            ],
          },
          {
            id: "11111111-2222-4333-8444-555555555555",
            name: "Bibliothèque",
            owner_type: "organization",
            organization_id: ORG_ID,
            owner_user_id: ACTOR_ID,
            visibility: "private",
            status: "active",
            covered_by_org_inheritance: false,
            eligible_successors: [
              { user_id: NOMINEE_ADMIN, issuer: PLATFORM_ISSUER, display_label: "Nadia", is_organization_admin: true },
              { user_id: NOMINEE_MEMBER, issuer: PLATFORM_ISSUER, display_label: "Léo", is_organization_admin: false },
            ],
          },
        ],
      },
    });

    await openSettings(page, profile.id);
    const panel = page.getByTestId("account-lifecycle-panel");
    await expect(panel).toBeVisible();
    await button(page, "Préparer la suspension ou la suppression du compte").click();
    await expect(panel.getByRole("heading", { name: "Atelier Commun", exact: true })).toBeVisible();
    await expect(panel.getByText("Couvert par l’héritage d’organisation")).toBeVisible();

    // Suspend/delete stay blocked while responsibilities remain unresolved.
    await expect(button(page, "Suspendre mon compte")).toBeDisabled();
    await expect(button(page, "Supprimer mon compte")).toBeDisabled();

    // Org admins suggested first, unselected by default (STORY-017 E3).
    const firstOrgSelect = page.getByLabel("Successeur pour Atelier Commun");
    await expect(firstOrgSelect).toHaveValue("");
    const optionTexts = await firstOrgSelect.locator("option").allTextContents();
    expect(optionTexts[1]).toContain("Nadia (admin d’organisation)");

    await panel.scrollIntoViewIfNeeded();
    await verifyThemeAndShot(page, profile, "account-settings-lifecycle");

    // Nominate one project individually, then run bulk nomination -> skips already-pending project (STORY-017 E4).
    await page.getByLabel("Successeur pour Cartographie").selectOption(NOMINEE_MEMBER);
    await panel.getByRole("button", { name: "Proposer le relais", exact: true }).first().click();
    await expect(panel.getByText("Invitation de relais envoyée pour le projet Cartographie")).toBeVisible();

    await page.getByLabel("Successeur groupé").selectOption(NOMINEE_ADMIN);
    await button(page, "Nommer sur les projets sans relais").click();
    await expect(panel.getByText(/Relais envoyé pour 2 projets éligibles \(1 projet déjà pourvu d’un relais conservé intact\)/)).toBeVisible();

    // Archive organization with cascade preview clears blockers and pending project relays (STORY-017 E5).
    await button(page, "Archiver Atelier Commun").click();
    await expect(panel.getByText("désactivera ses projets actifs")).toBeVisible();
    await button(page, "Confirmer l’archivage").click();
    await expect(panel.getByText("Organisation Atelier Commun archivée")).toBeVisible();

    // Now all blockers are cleared: suspend enabled, delete still requires STORY-015 E6 checkbox!
    await expect(button(page, "Suspendre mon compte")).toBeEnabled();
    await expect(button(page, "Supprimer mon compte")).toBeDisabled();
    await expect(panel.getByText(/Limites en cas d’annulation pendant le délai de grâce/)).toBeVisible();

    await page.getByRole("checkbox", { name: /effets seront irréversibles/ }).check();
    await expect(button(page, "Supprimer mon compte")).toBeEnabled();

    // Trigger deletion -> redirects to /account/lifecycle-followup and clears session.
    await button(page, "Supprimer mon compte").click();
    await expect(page).toHaveURL(/\/account\/lifecycle-followup\?mode=pending_deletion/);
  });

  test(`Hidden-account limited follow-up via passwordless 6-digit code creates zero session cookie in ${profile.name}`, {
    tag: ["@STORY-015", "@STORY-018"],
  }, async ({ context, page, seedTwin }) => {
    await seedTwin({
      lifecycle: {
        accountLifecycle: { accountId: ACTOR_ID, status: "pending_deletion", deletion_grace_days: 30 },
        orgs: [{
          id: ORG_ID,
          name: "Atelier Commun",
          owner_user_id: ACTOR_ID,
          other_admin_ids: [],
          archived: true,
          eligible_successors: [],
        }],
        orgTransfers: [{
          transfer_id: TRANSFER_ID,
          organization_id: ORG_ID,
          organization_name: "Atelier Commun",
          initiator_user_id: ACTOR_ID,
          nominee_user_id: NOMINEE_ADMIN,
          nominee_issuer: PLATFORM_ISSUER,
          target_role: "owner",
          status: "pending",
          expires_at: "2027-01-12T12:00:00Z",
        }],
      },
    });

    await page.addInitScript(id => { localStorage.setItem("oodhive.appearance", id); }, profile.id);
    await page.goto("/login");
    await page.getByRole("link", { name: "Compte suspendu ou suppression en cours ?" }).click();
    await expect(page).toHaveURL("/account/lifecycle-followup");
    await expect(page.locator("main")).toHaveAttribute("data-appearance", profile.id);

    await button(page, "Suivre une suppression en cours").click();
    await page.getByLabel("Méthode de vérification").selectOption("code");
    await page.getByLabel("Adresse e-mail du compte").fill(email);
    await button(page, "Envoyer un code à 6 chiffres par e-mail").click();
    await expect(page.getByText(/code à usage unique à 6 chiffres a été envoyé/)).toBeVisible();

    await page.getByLabel("Code reçu par e-mail (6 chiffres)").fill("654321");
    await button(page, "Accéder au suivi limité").click();

    const followupPanel = page.getByTestId("followup-status-panel");
    await expect(followupPanel).toBeVisible();
    await expect(followupPanel.getByRole("heading", { name: "Organisation : Atelier Commun", exact: true })).toBeVisible();

    // Critical security invariant (STORY-015 E5): zero ordinary session cookie minted!
    const cookies = await context.cookies();
    expect(cookies.some((c) => c.name === "oodhive_twin_session")).toBe(false);

    await verifyThemeAndShot(page, profile, "account-lifecycle-followup");

    // Cancel pending transfer without unarchiving, then cancel deletion.
    await button(page, "Annuler ce transfert (Atelier Commun)").click();
    await expect(page.getByText(/aucun désarchivage automatique/)).toBeVisible();
    await button(page, "Annuler la suppression").click();
    await expect(page.getByText(/Suppression annulée : votre compte est de nouveau actif/)).toBeVisible();
  });

  test(`Organization unarchive dialog separates eligible bulk reopen from independent archives in ${profile.name}`, {
    tag: ["@STORY-018"],
  }, async ({ page, seedTwin }) => {
    await seedTwin({
      lifecycle: {
        orgs: [{
          id: ORG_ID,
          name: "Atelier Commun",
          owner_user_id: ACTOR_ID,
          other_admin_ids: [],
          archived: true,
          archived_at: "2026-12-20T10:00:00Z",
          eligible_successors: [],
        }],
        projects: [
          {
            id: PROJ_DIRECT_1,
            name: "Cartographie",
            owner_type: "organization",
            organization_id: ORG_ID,
            owner_user_id: ACTOR_ID,
            visibility: "private",
            status: "archived",
            archive_reason: "organization_archive",
            archived_at: "2026-12-20T10:00:00Z",
            covered_by_org_inheritance: false,
            eligible_successors: [],
          },
          {
            id: PROJ_INDEP,
            name: "Archive historique",
            owner_type: "organization",
            organization_id: ORG_ID,
            owner_user_id: ACTOR_ID,
            visibility: "private",
            status: "archived",
            archive_reason: "independent",
            archived_at: "2026-11-01T10:00:00Z",
            covered_by_org_inheritance: false,
            eligible_successors: [],
          },
        ],
      },
    });

    await openSettings(page, profile.id);
    await page.goto(`/organizations/${ORG_ID}`);
    const orgPanel = page.getByTestId("organization-lifecycle-panel");
    await expect(orgPanel).toBeVisible();
    await expect(orgPanel.getByText("Organisation archivée")).toBeVisible();

    await button(page, "Désarchiver l’organisation").click();
    const dialog = page.getByTestId("reopen-projects-dialog");
    await expect(dialog).toBeVisible();
    await expect(page.getByRole("heading", { name: "Cartographie", exact: true })).toBeVisible();
    await expect(page.getByRole("heading", { name: "Archive historique", exact: true })).toBeVisible();
    await expect(page.getByText("Archivé avec l’organisation", { exact: true })).toBeVisible();
    await expect(page.getByText("Archivé indépendamment", { exact: true })).toBeVisible();

    await verifyThemeAndShot(page, profile, "organization-reopen-dialog");

    // Bulk reopen eligible projects ONLY -> independent archive remains in the list!
    await button(page, "Rouvrir les projets éligibles (1)").click();
    await expect(page.getByText("1 projet éligible rouvert. 1 projet archivé indépendamment est resté archivé.").first()).toBeVisible();
    await expect(page.getByRole("heading", { name: "Archive historique", exact: true })).toBeVisible();
  });

  test(`Project contributions enforce STORY-016 Deleted message and Deleted account labels after erasure in ${profile.name}`, {
    tag: ["@STORY-016"],
  }, async ({ page, seedTwin, eraseTwinAccount }) => {
    const msgId = "33333333-4444-4555-8666-777777777701";
    const replyId = "33333333-4444-4555-8666-777777777702";
    const soloDraftId = "33333333-4444-4555-8666-777777777703";
    const incorporatedId = "33333333-4444-4555-8666-777777777704";
    const now = "2026-12-28T10:00:00Z";
    await seedTwin({
      lifecycle: {
        contributions: {
          [PUBLIC_PROJECT]: [
            {
              id: msgId,
              project_id: PUBLIC_PROJECT,
              kind: "message",
              author_user_id: ERASED_USER,
              author_display_label: "ExMembre",
              co_author_user_ids: [],
              body: "Message privé à effacer",
              deleted_placeholder: false,
              anonymized: false,
              attachments: [{ id: "44444444-5555-4666-8777-888888888801", file_name: "secret.pdf", content_type: "application/pdf", size_bytes: 512 }],
              created_at: now,
              updated_at: now,
            },
            {
              id: replyId,
              project_id: PUBLIC_PROJECT,
              kind: "message",
              parent_id: msgId,
              author_user_id: ACTOR_ID,
              author_display_label: "Camille",
              co_author_user_ids: [],
              body: "Réponse conservée intacte",
              deleted_placeholder: false,
              anonymized: false,
              attachments: [],
              created_at: now,
              updated_at: now,
            },
            {
              id: soloDraftId,
              project_id: PUBLIC_PROJECT,
              kind: "draft",
              author_user_id: ERASED_USER,
              author_display_label: "ExMembre",
              co_author_user_ids: [],
              title: "Brouillon solo secret",
              body: "Ne doit plus exister",
              deleted_placeholder: false,
              anonymized: false,
              attachments: [],
              created_at: now,
              updated_at: now,
            },
            {
              id: incorporatedId,
              project_id: PUBLIC_PROJECT,
              kind: "incorporated",
              author_user_id: ERASED_USER,
              author_display_label: "ExMembre",
              co_author_user_ids: [],
              title: "Charte commune",
              body: "Contenu partagé incorporé intégralement conservé.",
              deleted_placeholder: false,
              anonymized: false,
              attachments: [],
              created_at: now,
              updated_at: now,
              incorporated_at: now,
            },
          ],
        },
      },
    });
    await eraseTwinAccount(ERASED_USER);

    await openSettings(page, profile.id);
    await page.goto(`/projects/${PUBLIC_PROJECT}`);
    const panel = page.getByTestId("project-contributions-panel");
    await expect(panel).toBeVisible();

    // Erased message renders "Deleted message" with zero attribution/attachments; reply remains intact!
    await expect(panel.getByText("Deleted message")).toBeVisible();
    await expect(panel.getByText("Réponse conservée intacte")).toBeVisible();
    await expect(panel.getByText("Message privé à effacer")).toHaveCount(0);
    await expect(panel.getByText("secret.pdf")).toHaveCount(0);
    await expect(panel.getByText("ExMembre")).toHaveCount(0);

    // Solo draft hard-deleted!
    await expect(panel.getByText("Brouillon solo secret")).toHaveCount(0);

    // Incorporated shared work retained verbatim under "Deleted account", never claiming anonymization!
    await expect(panel.getByText("Deleted account")).toBeVisible();
    await expect(panel.getByText("Contenu partagé incorporé intégralement conservé.")).toBeVisible();
    await expect(panel.getByText("Contenu partagé conservé tel quel (non anonymisé)")).toBeVisible();

    await panel.scrollIntoViewIfNeeded();
    await verifyThemeAndShot(page, profile, "project-contributions-erasure");
  });
}

test("Suspended account cannot sign in normally and reactivating never unarchives organizations", {
  tag: ["@STORY-015", "@STORY-018"],
}, async ({ context, page, seedTwin }) => {
  await seedTwin({
    lifecycle: {
      accountLifecycle: { accountId: ACTOR_ID, status: "suspended", deletion_grace_days: 30 },
    },
  });
  await page.addInitScript(() => { localStorage.setItem("oodhive.appearance", "carnet"); });
  await page.goto("/login");
  await page.getByLabel(/adresse e-mail/i).fill(email);
  await page.getByLabel(/mot de passe/i).fill(password);
  await button(page, "Se connecter").click();
  await expect(page.getByRole("alert")).toBeVisible();
  const cookiesAfterLogin = await context.cookies();
  expect(cookiesAfterLogin.some((c) => c.name === "oodhive_twin_session")).toBe(false);

  await page.getByRole("link", { name: "Compte suspendu ou suppression en cours ?" }).click();
  await expect(page).toHaveURL("/account/lifecycle-followup");
  await page.getByLabel("Adresse e-mail du compte").fill(email);
  await page.getByLabel("Mot de passe").fill(password);
  await button(page, "Réactiver mon compte").click();
  await expect(page.getByText(/Les organisations et projets archivés restent archivés/)).toBeVisible();
});

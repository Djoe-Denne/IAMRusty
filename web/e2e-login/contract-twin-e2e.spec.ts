import { isRecord } from "../tooling/contract-twin/validator.ts";
import { expect, test } from "./coverageFixture.ts";

// Real HTTP browser journey through Vite AIFORALL_DEV_API -> Stateful Contract Twin (zero page.route API mocks).
test.use({ trace: "off", screenshot: "off" });

const TWIN_URL = "http://127.0.0.1:15186";
const DEFAULT_PROJECT_ID = "00fbda13-b49e-40f5-9447-db2fdff6517f";
const DEFAULT_ORG_ID = "7f078991-da14-4361-a6ee-aef89875b287";

test(
  "autonomous E2E over Stateful Contract Twin: status, public project, DPoP sign-in, work-admin CAS, and logout",
  { tag: ["@STORY-002", "@STORY-011", "@STORY-024.02"] },
  async ({ page, request }) => {
  const resetRes = await request.post(`${TWIN_URL}/__twin/reset`);
  expect(resetRes.status()).toBe(200);

  // 1. Service status reaches IAM JWKS through Vite proxy -> Contract Twin
  await page.goto("/status");
  await expect(page.getByRole("status")).toHaveText("IAM API reachable");

  // 2. Public project read renders real 11-field ProjectResponse without credentials
  const projectPath = `/projects/${DEFAULT_PROJECT_ID}`;
  await page.goto(projectPath);
  await expect(page.getByRole("heading", { name: "Community Garden", exact: true })).toBeVisible();
  await expect(page.getByText("A shared planting calendar and seed library.", { exact: true })).toBeVisible();

  // 3. Follow sign-in link with return_to preserved and execute real WebCrypto ES256 DPoP challenge + password proof
  await page.getByRole("link", { name: "Se connecter", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Connexion", exact: true })).toBeVisible();
  await page.getByLabel("Adresse e-mail", { exact: true }).fill("camille@example.invalid");
  await page.getByLabel("Mot de passe", { exact: true }).fill("Synthetic-Twin-Password-42!");
  await page.getByRole("button", { name: "Se connecter", exact: true }).click();

  await expect(page).toHaveURL(new URL(projectPath, page.url()).href);
  await expect(page.getByRole("heading", { name: "Community Garden", exact: true })).toBeVisible();

  // 4. Open Work-Connections administration and create a draft connection via DPoP + Idempotency-Key + ETag "1"
  await page.goto(`/work-connections/${DEFAULT_ORG_ID}`);
  await page.getByLabel("Nom affiché").fill("Annuaire Recherche");
  await page.getByLabel("Nom affiché").press("Enter");
  await expect(page.getByRole("heading", { name: "Annuaire Recherche", exact: true })).toBeVisible();
  await expect(page.getByText("Brouillon créé.")).toBeVisible();

  // 5. Inspect Account Settings over established session-challenge DPoP and sign out cleanly
  await page.goto("/account/settings");
  await expect(page.getByRole("heading", { name: "Paramètres du compte", exact: true })).toBeVisible();
  await page.getByRole("button", { name: /se d[ée]connecter/i }).click();
  await expect(page.getByRole("button", { name: /se d[ée]connecter/i })).toHaveCount(0);

  // 6. Verify Contract Twin recorded transcripts across Manifesto, IAM, and Hive with zero contract violations
  const twinStateRes = await request.get(`${TWIN_URL}/__twin/state`);
  expect(twinStateRes.status()).toBe(200);
  const twinState: unknown = await twinStateRes.json();
  expect(isRecord(twinState)).toBe(true);
  if (!isRecord(twinState)) return;
  expect(twinState.violations).toEqual([]);
  const transcripts = Array.isArray(twinState.transcripts) ? twinState.transcripts : [];
  const recordedOps = new Set(
    transcripts
      .map((item: unknown) => (isRecord(item) && typeof item.operationId === "string" ? item.operationId : ""))
      .filter(Boolean),
  );
  expect(recordedOps.has("iam.jwks.get")).toBe(true);
  expect(recordedOps.has("manifesto.public_project.get")).toBe(true);
  expect(recordedOps.has("iam.browser.challenge")).toBe(true);
  expect(recordedOps.has("iam.browser.password")).toBe(true);
  expect(recordedOps.has("iam.browser.session_challenge")).toBe(true);
  expect(recordedOps.has("iam.browser.account")).toBe(true);
  expect(recordedOps.has("hive.work_connections.list")).toBe(true);
  expect(recordedOps.has("hive.work_connections.create")).toBe(true);
  expect(recordedOps.has("hive.work_connections.detail")).toBe(true);
});

import { isRecord } from "../tooling/contract-twin/validator.ts";
import { expect, test as covered, type Page } from "./coverageFixture.ts";

const twin = "http://127.0.0.1:15186";
export const email = "camille@example.invalid";
export const password = "Synthetic-Twin-Password-42!";

type Seed = {
  account?: { id: string; email: string; mfaRequired: boolean; totpCode: string };
  passwordAvailable?: boolean;
  requireStepUp?: boolean;
  interruptDirectory?: "enroll" | "check_withdrawal";
  workLogin?: "linked" | "factor" | "cancelled" | "unlinked";
  lifecycle?: Record<string, unknown>;
};

// Each Playwright shard owns a separate Twin. Reset before each journey and
// inspect only contract violations, never dump the authentication transcript.
export const test = covered.extend<{
  seedTwin: (data: Seed) => Promise<void>;
  eraseTwinAccount: (accountId: string) => Promise<void>;
}>({
  seedTwin: [async ({ request }, use) => {
    expect((await request.post(`${twin}/__twin/reset`)).status()).toBe(200);
    await use(async data => {
      expect((await request.post(`${twin}/__twin/seed`, { data })).status()).toBe(200);
    });
    const response = await request.get(`${twin}/__twin/state`);
    expect(response.status()).toBe(200);
    const state: unknown = await response.json();
    if (!isRecord(state)) throw new Error("Missing Twin status");
    expect(state.violations).toEqual([]);
  }, { auto: true }],
  eraseTwinAccount: async ({ request }, use) => {
    await use(async accountId => {
      expect((await request.post(`${twin}/__twin/erase-account`, { data: { accountId } })).status()).toBe(200);
    });
  },
});

export function button(page: Page, name: string) {
  return page.getByRole("button", { name, exact: true });
}

export async function submitPassword(page: Page, address = email, value = password) {
  await page.getByLabel("Adresse e-mail", { exact: true }).fill(address);
  await page.getByLabel("Mot de passe", { exact: true }).fill(value);
  await button(page, "Se connecter").press("Enter");
}

export async function openSettings(page: Page, profile: string) {
  await page.addInitScript(id => { localStorage.setItem("oodhive.appearance", id); }, profile);
  await page.goto("/login?return_to=%2Faccount%2Fsettings");
  await submitPassword(page);
  await expect(page.getByRole("link", { name: "Organisations et chiffrement" })).toBeVisible();
  await expect(page.locator("main")).toHaveAttribute("data-appearance", profile);
}

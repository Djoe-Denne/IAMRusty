import { expect, type Page } from "./coverageFixture.ts";
import { button, submitPassword, test } from "./twinFixture";

test.use({ trace: "off", screenshot: "off" });

const entry = "W".repeat(43);
const work = "Connexion de l’entreprise";
const provider = "https://provider.example.invalid/work/";

// Only the upstream browser interaction is synthetic. The application still
// has to select a connection, sign each request and follow its normal callback.
async function attempt(page: Page, interactive = false) {
  const target = new URL("/login/complete?method=work", "http://127.0.0.1:15185");
  let visits = 0;
  await page.route(`${provider}**`, async route => {
    const request = route.request();
    const url = new URL(request.url());
    expect(request.method()).toBe("GET");
    expect(url.search).toBe("");
    expect(request.headers()["x-oodhive-login-key"]).toBeUndefined();
    expect(request.headers().authorization).toBeUndefined();
    const match = /^\/work\/([0-9a-f-]{36})(\/continue)?$/.exec(url.pathname);
    if (!match) throw new Error("Unrecognized fixture interaction");
    visits += 1;
    if (interactive && !match[2]) {
      await route.fulfill({ contentType: "text/html", body: `<a href="${url.pathname}/continue">Continue with provider</a>` });
      return;
    }
    const accepted = await page.request.post("http://127.0.0.1:15186/__twin/work-return", { data: { id: match[1] } });
    expect(accepted.status()).toBe(204);
    await route.fulfill({ status: 303, headers: { location: target.href } });
  });
  await page.goto(`/login?entry=${entry}&return_to=%2Fstatus`);
  await button(page, work).press("Enter");
  if (interactive) {
    await page.getByRole("link", { name: "Continue with provider" }).click();
  }
  await expect.poll(() => visits).toBe(interactive ? 2 : 1);
}

async function sessionCount(page: Page) {
  return (await page.context().cookies()).filter(cookie => cookie.name === "oodhive_twin_session").length;
}

for (const interactive of [false, true]) {
  test(`Work provider: ${interactive ? "interactive control" : "automatic return"} reaches the requested page`, {
    tag: ["@STORY-028", "@STORY-028.01", "@STORY-027"],
  }, async ({ page, seedTwin }) => {
    await seedTwin({ workLogin: "linked" });
    await attempt(page, interactive);
    await expect(page).toHaveURL(/\/status$/);
    await expect(page.getByText("Connecté en tant que Camille")).toBeVisible();
    expect(await sessionCount(page)).toBe(1);
  });
}

test("A silent provider return cannot skip a required local factor", {
  tag: ["@STORY-025", "@STORY-028", "@STORY-028.01"],
}, async ({ page, seedTwin }) => {
  await seedTwin({ workLogin: "factor" });
  await attempt(page);
  const code = page.locator('input[name="code"]');
  await expect(code).toBeFocused();
  expect(await sessionCount(page)).toBe(0);
  await code.fill("123456");
  await button(page, "Vérifier le code").click();
  await expect(page).toHaveURL(/\/status$/);
  await expect(page.getByText("Connecté en tant que Camille")).toBeVisible();
  expect(await sessionCount(page)).toBe(1);
});

test("A first work login still needs explicit linking after an automatic return", {
  tag: ["@STORY-025", "@STORY-028", "@STORY-028.01"],
}, async ({ page, seedTwin }) => {
  await seedTwin({ workLogin: "unlinked" });
  await attempt(page);
  await expect(page.getByRole("alert")).toContainText("n’est pas lié");
  expect(await sessionCount(page)).toBe(0);
  await page.getByRole("link", { name: "Se connecter à un compte existant" }).click();
  await expect(page).toHaveURL(/\/login\?return_to=%2Faccount%2Fsettings&guided_existing=1$/);
  expect(await sessionCount(page)).toBe(0);
});

test("A declined work attempt permits a separate password login", {
  tag: ["@STORY-028", "@STORY-028.01"],
}, async ({ page, seedTwin }) => {
  await seedTwin({ workLogin: "cancelled" });
  await attempt(page);
  await expect(page.getByRole("alert")).toContainText("compte professionnel");
  expect(await sessionCount(page)).toBe(0);
  await submitPassword(page);
  await expect(page.getByText("Connecté en tant que Camille")).toBeVisible();
  expect(await sessionCount(page)).toBe(1);
});

test("A provider challenge without a domain session leaves the password option usable", {
  tag: ["@STORY-028", "@STORY-028.01"],
}, async ({ page, seedTwin }) => {
  await seedTwin({ workLogin: "linked" });
  let returns = 0;
  page.on("request", request => {
    if (new URL(request.url()).pathname === "/login/complete") returns += 1;
  });
  // The upstream stops before a callback. Only the deployed Samba test
  // establishes whether Chromium can answer a real Negotiate challenge.
  await page.route(`${provider}**`, route => route.fulfill({
    status: 401, contentType: "text/plain", body: "Work sign-in is required",
    headers: { "Cache-Control": "no-store" },
  }));
  await page.goto(`/login?entry=${entry}&return_to=%2Fstatus`);
  await button(page, work).press("Enter");
  await expect(page.getByText("Work sign-in is required")).toBeVisible();
  expect(returns).toBe(0);
  expect(await sessionCount(page)).toBe(0);
  await page.goto("/login?return_to=%2Fstatus");
  expect(await sessionCount(page)).toBe(0);
  await submitPassword(page);
  await expect(page).toHaveURL(/\/status$/);
  await expect(page.getByText("Connecté en tant que Camille")).toBeVisible();
  expect(await sessionCount(page)).toBe(1);
});

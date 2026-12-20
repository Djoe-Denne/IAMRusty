import { expect, test } from "@playwright/test";

test("the public landing page can open sign-in without reloading the document", async ({ page }) => {
  const response = await page.goto("/");
  expect(response?.status()).toBe(200);
  await expect(page).toHaveTitle("oodhive");
  await expect(page.getByRole("heading", { name: "oodhive is coming" })).toBeVisible();
  const documentStart = await page.evaluate(() => performance.timeOrigin);
  await page.getByRole("link", { name: "Se connecter" }).click();
  await expect(page.getByRole("heading", { name: "Connexion", exact: true })).toBeVisible();
  expect(await page.evaluate(() => performance.timeOrigin)).toBe(documentStart);
});

test("direct navigation and reload reach the API through the same origin", async ({ page }) => {
  const response = await page.goto("/status");
  expect(response?.status()).toBe(200);
  expect(response?.headers()["cache-control"]).toContain("no-cache");
  await expect(page.getByRole("heading", { name: "Service status" })).toBeVisible();
  await expect(page.getByRole("link", { name: "oodhive", exact: true })).toBeVisible();
  await expect(page.getByRole("status")).toHaveText("IAM API reachable");
  await page.reload();
  await expect(page.getByRole("status")).toHaveText("IAM API reachable");
});

test("the exact sign-in URLs serve the application shell", async ({ request }) => {
  for (const path of ["/login", "/login/complete"]) {
    const response = await request.get(path);
    expect(response.status()).toBe(200);
    expect(response.headers()["content-type"]).toContain("text/html");
    expect(response.headers()["cache-control"]).toContain("no-cache");
    expect(response.headers()["content-security-policy"]?.split("; ")).toContain("script-src 'self'");
    expect(response.headers()["referrer-policy"]).toBe("no-referrer");
  }
  const unrelated = await request.get("/login/unrelated");
  expect(unrelated.status()).toBe(404);
});

test("the public project shell serves only canonical read URLs", async ({ request }) => {
  const project = "/projects/6f31cf47-09e7-4321-9998-f97423cb57bc";
  for (const response of [await request.get(project), await request.head(project)]) {
    expect(response.status()).toBe(200);
    expect(response.headers()["content-type"]).toContain("text/html");
    expect(response.headers()["cache-control"]).toContain("no-cache");
    expect(response.headers()["referrer-policy"]).toBe("no-referrer");
  }
  expect((await request.post(project)).status()).toBe(404);
  expect((await request.get(`${project}/extra`)).status()).toBe(404);
  expect((await request.get("/projects/not-a-project-id")).status()).toBe(404);
});

for (const path of ["/work-connections", "/organizations"]) {
  test(`the delivered ${path} administration page requires sign-in on direct entry and reload`, async ({ page, request }) => {
    const scoped = `${path}/6f31cf47-09e7-4321-9998-f97423cb57bc`;
    const entry = await request.head(path);
    expect(entry.status()).toBe(200);
    expect(entry.headers()["cache-control"]).toContain("no-cache");
    const response = await page.goto(scoped);
    expect(response?.status()).toBe(200);
    expect(response?.headers()["referrer-policy"]).toBe("no-referrer");
    const warning = page.getByRole("alert").filter({ hasText: "Session indisponible" });
    await expect(warning).toBeVisible();
    await page.reload();
    await expect(warning).toBeVisible();
    await expect(page.getByRole("button", { name: /Annuaire et accès|Vérifier la clé/ })).toHaveCount(0);
    await page.getByRole("link", { name: "Se connecter", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Connexion", exact: true })).toBeVisible();
    await expect(page).toHaveURL(/\/login\?return_to=%2Faccount%2Fsettings$/);
    expect((await request.get(`${path}/unknown`)).status()).toBe(404);
    expect((await request.get(`${scoped}/extra`)).status()).toBe(404);
    expect((await request.post(scoped)).status()).toBe(404);
  });
}

test("asset misses and API errors do not return the application shell", async ({ request }) => {
  const asset = await request.get("/assets/missing.js");
  expect(asset.status()).toBe(404);
  expect(asset.headers()["content-type"] ?? "").not.toContain("text/html");
  expect(asset.headers()["cache-control"] ?? "").not.toContain("immutable");

  const api = await request.get("/iam/api/not-a-route");
  expect(api.status()).toBe(404);
  expect(api.headers()["content-type"]).toContain("application/json");
  expect(await api.json()).toEqual({ error: "fixture_not_found" });
});

test("the password recovery shell is an exact read-only route with private headers", async ({ request }) => {
  for (const response of [await request.get("/reset-password"), await request.head("/reset-password")]) {
    expect(response.status()).toBe(200);
    expect(response.headers()["cache-control"]).toBe("no-store");
    expect(response.headers()["referrer-policy"]).toBe("no-referrer");
  }
  expect((await request.post("/reset-password")).status()).toBe(404);
  expect((await request.get("/reset-password/other")).status()).toBe(404);
});

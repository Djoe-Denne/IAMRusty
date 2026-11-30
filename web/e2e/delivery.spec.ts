import { expect, test } from "@playwright/test";

test("the public landing page renders the launch message", async ({ page }) => {
  const response = await page.goto("/");
  expect(response?.status()).toBe(200);
  await expect(page.getByRole("heading", { name: "AIForAll is coming" })).toBeVisible();
});

test("direct navigation and reload reach the API through the same origin", async ({ page }) => {
  const response = await page.goto("/status");
  expect(response?.status()).toBe(200);
  expect(response?.headers()["cache-control"]).toContain("no-cache");
  await expect(page.getByRole("heading", { name: "Service status" })).toBeVisible();
  await expect(page.getByRole("status")).toHaveText("IAM API reachable");
  await page.reload();
  await expect(page.getByRole("status")).toHaveText("IAM API reachable");
});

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

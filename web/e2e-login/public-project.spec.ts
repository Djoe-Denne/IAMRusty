import { expect, test } from "./coverageFixture.ts";
import { makeContractProjectResponse } from "../tooling/contract-twin/validator.ts";

const projectId = "00fbda13-b49e-40f5-9447-db2fdff6517f";
const projectPath = `/projects/${projectId}`;
const apiPath = `/manifesto/api/projects/${projectId}`;
const projectDescription = "A shared planting calendar and seed library.";
const project = {
  ...makeContractProjectResponse({
    id: projectId,
    name: "Community Garden",
    description: projectDescription,
    visibility: "public",
    status: "active",
  }),
  description: projectDescription,
};

test("a visitor can read the public project directly and after reload", { tag: ["@STORY-002", "@STORY-002.01"] }, async ({ context, page, baseURL }, testInfo) => {
  if (!baseURL) throw new Error("Missing browser fixture origin");
  await context.addCookies([{ name: "project_fixture", value: "present", url: baseURL }]);
  let reads = 0;
  await page.route(apiPath, async (route) => {
    const request = route.request();
    const headers = await request.allHeaders();
    expect(request.method()).toBe("GET");
    expect(headers.cookie).toBeUndefined();
    expect(headers.authorization).toBeUndefined();
    expect(headers.dpop).toBeUndefined();
    reads++;
    await route.fulfill({ json: project });
  });

  const response = await page.goto(projectPath);
  expect(response?.status()).toBe(200);
  await expect(page).toHaveTitle(`${project.name} | oodhive`);
  await expect(page.getByRole("heading", { name: project.name, exact: true }),
    "anonymous deep link renders the seeded project heading").toBeVisible();
  await expect(page.getByText(project.description, { exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "Se connecter" }))
    .toHaveAttribute("href", `/login?return_to=${encodeURIComponent(projectPath)}`);

  await page.reload();
  await expect(page).toHaveURL(projectPath);
  await expect(page.getByRole("heading", { name: project.name, exact: true })).toBeVisible();
  await expect(page.getByText(project.description, { exact: true })).toBeVisible();
  expect(reads).toBe(2);
  await page.screenshot({ path: testInfo.outputPath("public-project.png") });
  await page.getByRole("link", { name: "oodhive", exact: true }).click();
  await expect(page).toHaveTitle("oodhive");
});

test("a project with a long title reflows at 320 CSS pixels and keeps sign-in keyboard reachable", { tag: ["@STORY-002", "@STORY-002.01"] }, async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 700 });
  const name = "CommunityGarden".repeat(12);
  await page.route(apiPath, (route) => route.fulfill({ json: { ...project, name, description: null } }));
  await page.goto(projectPath);
  await expect(page.getByRole("heading", { name, exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: "Se connecter" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Connexion", exact: true })).toBeVisible();
});

const protectedProject = {
  ...project,
  name: "Restricted project marker",
  description: "Restricted description marker",
};

const unavailableCases = [
  { reason: "denied", status: 403, body: JSON.stringify(protectedProject) },
  { reason: "private", status: 200, body: JSON.stringify({ ...protectedProject, visibility: "private" }) },
  { reason: "inactive", status: 200, body: JSON.stringify({ ...protectedProject, status: "draft" }) },
  { reason: "wrong project", status: 200, body: JSON.stringify({ ...protectedProject, id: "c780431f-5994-49b2-ad98-1ad9be68da54" }) },
  { reason: "invalid field", status: 200, body: JSON.stringify({ ...protectedProject, description: [protectedProject.description] }) },
  { reason: "invalid JSON", status: 200, body: protectedProject.description },
];

for (const { reason, status, body } of unavailableCases) {
  test(`shows unavailable without project content when the response is ${reason}`, { tag: ["@STORY-002", "@STORY-002.01"] }, async ({ page }, testInfo) => {
    await page.route(apiPath, (route) => route.fulfill({ status, body, contentType: "application/json" }));
    await page.goto(projectPath);
    await expect(page).toHaveTitle("Project unavailable | oodhive");
    await expect(page.getByRole("heading", { name: "Project unavailable", exact: true })).toBeVisible();
    await expect(page.locator("body")).not.toContainText(protectedProject.name);
    await expect(page.locator("body")).not.toContainText(protectedProject.description);
    if (reason === "denied") {
      await page.reload();
      await expect(page.getByRole("heading", { name: "Project unavailable", exact: true })).toBeVisible();
      await expect(page.locator("body")).not.toContainText(protectedProject.name);
      await expect(page.locator("body")).not.toContainText(protectedProject.description);
      await page.screenshot({ path: testInfo.outputPath("project-unavailable.png") });
    }
  });
}

test("a noncanonical project path renders unavailable without fetching a project", { tag: ["@STORY-002", "@STORY-002.01"] }, async ({ page }) => {
  const reads: string[] = [];
  await page.route("**/manifesto/api/projects/**", async (route) => {
    reads.push(route.request().url());
    await route.abort();
  });
  for (const path of [`/projects/${projectId.toUpperCase()}`, `/projects/%30${projectId.slice(1)}`, `${projectPath}/`]) {
    await page.goto(path);
    await expect(page.getByRole("heading", { name: "Project unavailable", exact: true })).toBeVisible();
    await expect(page.getByRole("link", { name: "Se connecter" })).toHaveAttribute("href", "/login");
  }
  expect(reads).toEqual([]);
});

import { expect, test, type Page } from "@playwright/test";
import { atlas, type Place } from "./catalogue";
import { createWorld } from "./continuous/world";
import { frameSite, position, worldCamera } from "./continuous/navigation";
import { screenPoint } from "./continuous/projection";
import { expandCatalogue } from "./large-catalogue";
import { project } from "./places";

type Venue = "sillage" | "strates";
const large = "/?continu&fonds=grand";
const farPath = "/lumieres/lumieres-f50/lumieres-f50-p100";

function walk(root: Place): Place[] {
  return [root, ...root.children.flatMap(walk)];
}

async function open(page: Page, venue: Venue, path = "", big = true) {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(`${big ? large : "/?continu"}#${venue}${path}`);
  await expect(page.locator("main")).toHaveAttribute("data-world", "continuous");
  await expect(page.locator(".stage")).not.toHaveAttribute("aria-busy", "true");
}

async function index(page: Page) {
  if (await page.locator("main").getAttribute("data-mode") !== "index") {
    await page.getByRole("button", { name: "Index", exact: true }).click();
  }
  await expect(page.getByRole("region", { name: "Exploration textuelle" })).toBeVisible();
  return page.locator(".index-entries button");
}

async function expectIndex(page: Page, count: number) {
  const entries = await index(page);
  await expect(entries).toHaveCount(count);
  const names = await entries.allTextContents();
  expect(new Set(names.map(name => name.trim())).size, "every direct child is distinguishable").toBe(count);
  // Acceptance safety envelope: a view must not mount the 50,000-project corpus.
  expect(await page.locator("*").count(), "bounded DOM at the visible hierarchy").toBeLessThan(5_000);
  return entries;
}

async function enterLast(page: Page, count: number, venue: Venue, path: string, keyboard = false) {
  const entries = await expectIndex(page, count);
  const destination = entries.last();
  if (keyboard) {
    await destination.focus();
    await page.keyboard.press("Enter");
  } else await destination.click();
  await expect(page).toHaveURL(url => url.hash === `#${venue}${path}`);
}

async function enterFamily(page: Page, venue: Venue, familyId: string, keyboard = false) {
  const root = structuredClone(atlas); expandCatalogue(root);
  const world = createWorld(root), family = world.byId.get(familyId)?.node;
  if (!family?.parent) throw new Error(`Missing family ${familyId}`);
  const domainId = family.parent.id;
  if (venue === "sillage") {
    const group = world.groups.ofFamily.get(family);
    if (!group) throw new Error(`Missing cluster for ${familyId}`);
    const entries = await expectIndex(page, 4);
    await entries.filter({ hasText: group.name }).click();
    await expect(page).toHaveURL(url => url.hash === `#sillage/${domainId}/${group.id}`);
    await expectIndex(page, group.children.length);
  } else await expectIndex(page, 50);
  const target = page.locator(".index-entries button").filter({ hasText: family.name });
  if (keyboard) { await target.focus(); await page.keyboard.press("Enter"); }
  else await target.click();
  await expect(page).toHaveURL(url => url.hash === `#${venue}/${domainId}/${familyId}`);
}

test("large data: every branch contains real unique projects and preserves the small edition", () => {
  const original = structuredClone(atlas);
  const root = structuredClone(atlas);
  expandCatalogue(root);
  expect(atlas).toEqual(original);
  expect(root.children).toHaveLength(10);
  expect(new Set(root.children.map(node => node.name)).size).toBe(10);
  const nodes = walk(root);
  expect(new Set(nodes.map(node => node.id)).size).toBe(nodes.length);
  expect(nodes.filter(node => node.kind === "project")).toHaveLength(50_000);
  expect(root.projects).toBe(50_000);
  expect(root.observations).toBe(nodes.reduce((n, node) => n + (node.kind === "project" ? node.observations : 0), 0));
  const invalidProjects: string[] = [];
  for (const domain of root.children) {
    expect(domain.kind, domain.id).toBe("domain");
    expect(domain.parent, domain.id).toBe(root);
    expect(domain.children, domain.id).toHaveLength(50);
    expect(domain.projects, domain.id).toBe(5_000);
    expect(new Set(domain.children.map(node => node.name)).size, domain.id).toBe(50);
    for (const family of domain.children) {
      expect(family.kind, family.id).toBe("study");
      expect(family.parent, family.id).toBe(domain);
      expect(family.children, family.id).toHaveLength(100);
      expect(family.projects, family.id).toBe(100);
      expect(new Set(family.children.map(node => node.name)).size, family.id).toBe(100);
      for (const project of family.children) {
        if (project.kind !== "project" || project.parent !== family
          || project.children.length !== 0 || project.name.trim() === "") {
          invalidProjects.push(project.id);
        }
      }
    }
  }
  expect(invalidProjects, "each project is a named leaf owned by its actual family").toEqual([]);
  const byId = new Map(nodes.map(node => [node.id, node]));
  for (const known of walk(original)) {
    const expanded = byId.get(known.id);
    expect(expanded?.name, known.id).toBe(known.name);
    expect(expanded?.parent?.id, known.id).toBe(known.parent?.id);
    expect(expanded?.kind, known.id).toBe(known.kind);
  }
  expect(byId.get("eaux-p100")?.parent?.id).toBe("eaux");
  expect(byId.get("lumieres-f50-p100")?.parent?.id).toBe("lumieres-f50");
  expect(byId.get("lumieres-f50")?.parent?.id).toBe("lumieres");
  const second = structuredClone(original);
  expandCatalogue(second);
  expect(walk(second).map(node => node.id)).toEqual(nodes.map(node => node.id));
  const normal = createWorld(root);
  for (const node of walk(second)) node.children.reverse();
  const reordered = createWorld(second);
  expect(normal.dense).toBe(true);
  expect(normal.relief).toEqual(reordered.relief);
  for (const id of ["lumieres", "lumieres-f50", "lumieres-f50-p100", "delta"]) {
    const before = normal.byId.get(id), after = reordered.byId.get(id);
    expect(after?.land).toEqual(before?.land);
    expect(after?.sky).toEqual(before?.sky);
  }
  const coast = normal.byId.get("eaux");
  if (!coast) throw new Error("Missing coast survey");
  const buoy = project(coast.node, "added-buoy", "Bouée ajoutée", "", 0);
  coast.node.children = [buoy, ...coast.node.children.filter(child => child !== buoy)];
  const extended = createWorld(root);
  expect(extended.byId.get("eaux")?.skyRadius).toBeGreaterThan(coast.skyRadius);
  for (const id of ["terre", "eaux", "delta", "eaux-p100", "lumieres-f50-p100"]) {
    expect(extended.byId.get(id)?.land, id).toEqual(normal.byId.get(id)?.land);
    // A newer addition may advance aggregate chronological depth, not XY.
    expect(extended.byId.get(id)?.sky.slice(0, 2), id).toEqual(normal.byId.get(id)?.sky.slice(0, 2));
  }
});

test("the large survey frames every direct child's point at the named wide and portrait views", () => {
  const root = structuredClone(atlas);
  expandCatalogue(root);
  const world = createWorld(root);
  const missed: string[] = [];
  let total = 0;
  for (const venue of ["strates", "sillage"] as const) {
    const subjects = venue === "sillage" ? world.byId.values() : world.sites;
    for (const site of subjects) {
      if (!site.node.children.length) continue;
      for (const [width, height] of [[320, 345], [1280, 550]] as const) {
        const pose = frameSite(world, site, venue, .12, width / height);
        const cam = worldCamera(pose, width / height, venue);
        const children = venue === "sillage" && site.node.kind === "domain"
          ? world.groups.byDomain.get(site.node) ?? site.node.children : site.node.children;
        for (const child of children) {
          const target = world.byId.get(child.id);
          if (!target) throw new Error(`Missing ${child.id}`);
          const p = screenPoint(position(world, target, venue, .12), cam, width, height);
          if (p.depth <= .002 || p.x < 6 || p.x > width - 6 || p.y < 28 || p.y > height - 44) {
            if (missed.length < 6) missed.push(`${venue} ${String(width)} ${child.id} at ${p.x.toFixed(1)},${p.y.toFixed(1)}`);
            total++;
          }
        }
      }
    }
  }
  expect(total, missed.join("; ")).toBe(0);
});

for (const venue of ["sillage", "strates"] as const) {
  test(`${venue}: the dense scene draws survey points and a late project opens from its point`, async ({ page }) => {
    await open(page, venue, "/terre/eaux");
    const marks = page.locator(".marks [data-mark]");
    await expect(page.locator("main")).toHaveAttribute("data-mode", "scene");
    await expect(marks).toHaveCount(100);
    const dot = page.locator(".marks [data-dot]").first();
    const dotId = await dot.getAttribute("data-mark");
    if (!dotId) throw new Error("Missing unnamed survey point");
    await dot.hover();
    await expect(dot.locator(".flag")).toBeVisible();
    await dot.locator(".flag").click();
    await expect(page).toHaveURL(url => url.hash === `#${venue}/terre/eaux/${dotId}`);
    await page.getByRole("button", { name: /Retour/ }).click();
    await expect(marks).toHaveCount(100);
    const late = page.locator('[data-mark="eaux-p100"] .pin');
    await expect(late).toBeVisible();
    const pin = await late.boundingBox();
    if (!pin) throw new Error("Missing final project's projected point");
    await page.mouse.click(pin.x + pin.width / 2, pin.y + pin.height / 2);
    await expect(page).toHaveURL(url => url.hash === `#${venue}/terre/eaux/eaux-p100`);
    const exit = page.locator(".actions .crossing").first();
    await expect(exit.locator("small")).not.toHaveText("");
    await exit.click();
    await expect(page).toHaveURL(url => !url.hash.startsWith(`#${venue}/terre/`));
    await page.getByRole("button", { name: /Retour/ }).click();
    await expect(page).toHaveURL(url => url.hash === `#${venue}/terre/eaux/eaux-p100`);
    await page.getByRole("link", { name: /19 projets/ }).click();
    await expect(page).toHaveURL(url => !url.searchParams.has("fonds") && url.hash === `#${venue}/terre/eaux`);
    await expect(marks).toHaveCount(3);
  });

  test(`${venue}: large Index reaches high ordinals, survives reload, venue change and return`, async ({ page }) => {
    const errors: string[] = [];
    page.on("pageerror", error => errors.push(error.message));
    await open(page, venue);
    let entries = await expectIndex(page, 10);
    await entries.filter({ hasText: "Terre vivante" }).click();
    await enterFamily(page, venue, "eaux");
    entries = await expectIndex(page, 100);
    await expect(entries.filter({ hasText: "Hydrophone Delta" })).toHaveCount(1);
    await enterLast(page, 100, venue, "/terre/eaux/eaux-p100", true);
    const heading = page.getByRole("heading", { level: 1 });
    const highName = await heading.innerText();
    expect(highName).not.toBe("Hydrophone Delta");
    await page.reload();
    await expect(heading).toHaveText(highName);
    await expect(page).toHaveURL(url => url.hash === `#${venue}/terre/eaux/eaux-p100`);
    await page.keyboard.press("Escape");
    await expect(page).toHaveURL(url => url.hash === `#${venue}/terre/eaux`);
    await expectIndex(page, 100);
    await open(page, venue);
    await enterLast(page, 10, venue, "/lumieres");
    await enterFamily(page, venue, "lumieres-f50", true);
    await enterLast(page, 100, venue, farPath);
    const farName = await heading.innerText();
    expect(farName).not.toBe(highName);
    const other = venue === "sillage" ? "strates" : "sillage";
    await page.getByRole("button", { name: new RegExp(other, "i") }).click();
    await expect(page).toHaveURL(url => url.hash === `#${other}${farPath}`);
    await expect(heading).toHaveText(farName);
    await open(page, other, farPath);
    await expect(heading).toHaveText(farName);
    await page.reload();
    await expect(heading).toHaveText(farName);
    expect(await page.locator("*").count()).toBeLessThan(5_000);
    await open(page, venue, "/terre/eaux/delta");
    await expect(heading).toHaveText("Hydrophone Delta");
    await open(page, venue, "/arts/partitions/marees");
    await expect(heading).toHaveText("Partition des marées");
    expect(errors).toEqual([]);
  });
}

test("large opt-in does not replace the ordinary little edition", async ({ page }) => {
  await open(page, "sillage", "", false);
  await expectIndex(page, 4);
  await open(page, "sillage", "/terre", false);
  await expectIndex(page, 3);
  await open(page, "sillage", "/terre/eaux", false);
  const entries = await expectIndex(page, 3);
  await expect(entries.filter({ hasText: "Hydrophone Delta" })).toHaveCount(1);
});

test("the narrow Index starts below its wrapped catalogue path", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 740 });
  await open(page, "strates", "/terre/eaux");
  await expectIndex(page, 100);
  const path = page.getByRole("navigation", { name: "Position dans le catalogue" });
  const heading = page.getByText("Index du lieu", { exact: true });
  for (const fontSize of ["", "150%"]) {
    await path.evaluate((nav, size) => { nav.style.fontSize = size; }, fontSize);
    const trail = await path.boundingBox(), title = await heading.boundingBox();
    if (!trail || !title) throw new Error("Missing Index path or heading");
    expect(title.y).toBeGreaterThan(trail.y + trail.height);
  }
});

test("Strates identifies summit populations at the point without entering", async ({ page }) => {
  await open(page, "strates", "/terre", false);
  const stage = page.locator(".stage");
  await stage.focus();
  for (const [name, count] of [["Eaux côtières", "3 projets"], ["Sols habités", "2 projets"], ["Canopées", "1 projet"]] as const) {
    await page.keyboard.press("ArrowRight");
    const summit = page.getByRole("button", { name, exact: true, pressed: true });
    await expect(summit.getByText(count, { exact: true })).toBeVisible();
    await expect(summit).toHaveAccessibleDescription(count);
    await expect(page).toHaveURL(url => url.hash === "#strates/terre");
  }
});

test("dense project name leaders avoid unrelated names and point centres", async ({ page }) => {
  for (const venue of ["sillage", "strates"] as const) {
    await open(page, venue, "/terre/eaux");
    const marks = page.locator(".marks [data-mark]");
    await expect(marks).toHaveCount(100);
    await expect(page.locator("canvas")).toHaveAttribute("data-distance", /.+/);
    const result = await marks.evaluateAll(buttons => {
      const points = buttons.map(button => {
        const pin = button.querySelector(".pin")?.getBoundingClientRect();
        const name = button.getAttribute("aria-label"), flag = button.querySelector(".flag");
        if (!pin || !flag || !name) throw new Error("Missing labelled survey point");
        return { button, name, flag: button.hasAttribute("data-dot") ? null : flag.getBoundingClientRect(),
          x: pin.x + pin.width / 2, y: pin.y + pin.height / 2 };
      });
      const collisions = new Set<string>();
      let drawn = 0;
      for (const point of points) {
        const ink = getComputedStyle(point.button, "::before"), length = parseFloat(ink.width);
        if (!point.flag || ink.display === "none" || !length) continue;
        drawn++;
        const matrix = new DOMMatrixReadOnly(ink.transform);
        for (let d = 0; d < length; d++) {
          const x = point.x + matrix.e + d * matrix.a, y = point.y + matrix.f + d * matrix.b + parseFloat(ink.height) / 2;
          for (const other of points) {
            if (point === other) continue;
            const box = other.flag;
            if (Math.hypot(x - other.x, y - other.y) < 3 ||
                (box && x > box.left && x < box.right && y > box.top && y < box.bottom)) {
              collisions.add(`${point.name} → ${other.name}`);
            }
          }
        }
      }
      return { drawn, collisions: [...collisions] };
    });
    expect(result.drawn, venue).toBeGreaterThan(1);
    expect(result.collisions, venue).toEqual([]);
  }
});

test("large without WebGL: high-ordinal direct link and complete Index remain usable", async ({ page }) => {
  await open(page, "sillage", "/terre/eaux");
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
  await enterLast(page, 100, "sillage", "/terre/eaux/eaux-p100", true);
  const heading = page.getByRole("heading", { level: 1 });
  const name = await heading.innerText();
  await page.reload();
  await expect(heading).toHaveText(name);
  await page.keyboard.press("Escape");
  await expectIndex(page, 100);
  await open(page, "strates");
  await enterLast(page, 10, "strates", "/lumieres");
  await enterLast(page, 50, "strates", "/lumieres/lumieres-f50");
  await enterLast(page, 100, "strates", farPath, true);
  await expect(heading).not.toHaveText(name);
  await page.reload();
  await expect(page).toHaveURL(url => url.hash === `#strates${farPath}`);
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
});

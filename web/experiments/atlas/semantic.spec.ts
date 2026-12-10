import { expect, test, type Page } from "@playwright/test";
import assert from "node:assert/strict";
import { atlas, type Place } from "./catalogue";
import { expandCatalogue } from "./large-catalogue";
import { createWorld, type Site, type World } from "./continuous/world";
import { frameSite, worldCamera } from "./continuous/navigation";
import { elevation } from "./continuous/geology";
import { screenPoint } from "./continuous/projection";
import { installFrameProbe } from "./frame-probe";

// Acceptance contract, deliberately independent of the layout implementation.
// Supplied example labels used as acceptance fixtures, not a universal naming
// rule. The topic partition below is the corresponding thematic interpretation.
const clusterNames = [
  "Passages et franchissements", "Haltes et correspondances",
  "Chemins et itinéraires", "Terrains et voies",
];
const clusterIds = clusterNames.map((_, i) => `mobilites-amas-${String(i + 1)}`);
function dense() {
  const root = structuredClone(atlas);
  expandCatalogue(root);
  return root;
}
function descendants(node: Place): Place[] {
  return [node, ...node.children.flatMap(descendants)];
}
function date(node: Place): string {
  const value = node.lastAddedOn;
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value))
    throw new Error(`${node.id}: invalid ISO addition day ${String(value)}`);
  const parsed = new Date(`${value}T00:00:00Z`);
  if (!Number.isFinite(parsed.getTime()) || parsed.toISOString().slice(0, 10) !== value)
    throw new Error(`${node.id}: nonexistent calendar day ${value}`);
  return value;
}
function required<T>(value: T | undefined, label: string): T {
  if (value === undefined) throw new Error(`Missing ${label}`);
  return value;
}
function sameNumbers(actual: ArrayLike<number>, expected: ArrayLike<number>, label: string) {
  assert.equal(actual.length, expected.length, `${label}: coordinate count`);
  for (let i = 0; i < actual.length; i++) {
    if (!Object.is(actual[i], expected[i]))
      throw new Error(`${label}[${String(i)}]: expected ${String(expected[i])}, received ${String(actual[i])}`);
  }
}
function site(world: World, id: string) {
  const found = world.byId.get(id);
  if (!found) throw new Error(`Missing site ${id}`);
  return found;
}

test("semantic model: four thematic clusters partition real families without rewriting the catalogue", () => {
  const root = dense(), before = descendants(root);
  // Snapshot scalar IDs before construction, not a second alias of cyclic Place objects.
  const catalogue = before.map(n => [n.id, n.parent?.id, n.children.map(c => c.id)]);
  const world = createWorld(root), ownership = world.groups;
  assert.deepEqual(world.sites.map(s => s.node.id).sort(), before.map(n => n.id).sort());
  expect(world.sites).toHaveLength(50_511);
  assert.deepEqual(descendants(root).map(n => [n.id, n.parent?.id, n.children.map(c => c.id)]), catalogue);
  for (const node of before) {
    if (site(world, node.id).node !== node) throw new Error(`${node.id}: catalogue object identity changed`);
  }
  for (const domain of root.children) {
    const clusters = ownership.byDomain.get(domain);
    expect(clusters, domain.id).toHaveLength(4);
    if (!clusters) throw new Error(`Missing clusters of ${domain.id}`);
    expect(clusters.map(g => g.id)).toEqual([1, 2, 3, 4].map(n => `${domain.id}-amas-${String(n)}`));
    const members = clusters.flatMap(g => g.children);
    assert.deepEqual(members.map(f => f.id).sort(), domain.children.map(f => f.id).sort(), domain.id);
    expect(members).toHaveLength(50);
    expect(domain.projects).toBe(5_000);
    expect(clusters.reduce((sum, g) => sum + g.projects, 0)).toBe(5_000);
    for (const group of clusters) {
      expect(group.children.length).toBeGreaterThan(0);
      expect(group.name.trim()).not.toBe("");
      if (site(world, group.id).node !== group) throw new Error(`${group.id}: group object identity changed`);
      expect(world.sites.some(s => s.node === group), "synthetic groups are not catalogue sites").toBe(false);
      for (const family of group.children) {
        if (family.parent !== domain) throw new Error(`${family.id}: legacy domain parent identity changed`);
        if (ownership.ofFamily.get(family) !== group) throw new Error(`${family.id}: incorrect owning cluster`);
      }
    }
  }
  const systems = site(world, "systemes").node;
  for (const [subject, expected] of [["capteurs", "Instruments et repères"], ["modèles", "Calcul et modèles"]] as const) {
    const readings = systems.children.filter(family => family.name.endsWith(subject));
    expect(readings.length).toBeGreaterThan(1);
    for (const family of readings) expect(ownership.ofFamily.get(family)?.name).toBe(expected);
  }
  const mobility = site(world, "mobilites").node;
  expect(ownership.byDomain.get(mobility)?.map(g => g.name)).toEqual(clusterNames);
  // Repeated readings of one topic must not be scattered by hash/arrival order.
  const topicGroups = ["traversées", "seuils", "escales", "haltes", "gares", "boucles", "parcours", "détours", "pentes", "pistes"]
    .map(topic => {
      const families = mobility.children.filter(f => f.name.includes(topic));
      expect(families, topic).toHaveLength(5);
      const owners = new Set(families.map(f => ownership.ofFamily.get(f)));
      expect(owners.size, topic).toBe(1);
      return required([...owners][0], `${topic}: owning cluster`).id;
    });
  expect(topicGroups[0]).toBe(topicGroups[1]);
  expect(topicGroups[2]).toBe(topicGroups[3]);
  expect(topicGroups[3]).toBe(topicGroups[4]);
  expect(topicGroups[5]).toBe(topicGroups[6]);
  expect(topicGroups[6]).toBe(topicGroups[7]);
  expect(new Set([topicGroups[0], topicGroups[2], topicGroups[5], topicGroups[8]]).size).toBe(4);
});

test("semantic XY: Mobilités is closer to Territoires than Systèmes, independent of catalogue order", () => {
  const root = dense(), world = createWorld(root);
  const mobility = site(world, "mobilites").sky;
  const distance = (id: string) => {
    const other = site(world, id).sky;
    return Math.hypot(mobility[0] - other[0], mobility[1] - other[1]);
  };
  expect(distance("territoires"), "related subject domains are planar neighbours")
    .toBeLessThan(distance("systemes"));
  for (const node of descendants(root)) node.children.reverse();
  const reordered = createWorld(root);
  assert.equal(reordered.byId.size, world.byId.size, "reorder must preserve every site");
  for (const [id, before] of world.byId) {
    const after = site(reordered, id);
    sameNumbers(after.sky, before.sky, `${id}.sky after reorder`);
    sameNumbers(after.land, before.land, `${id}.land after reorder`);
    assert.equal(after.skyRadius, before.skyRadius, `${id}.skyRadius after reorder`);
    assert.equal(after.landRadius, before.landRadius, `${id}.landRadius after reorder`);
    assert.equal(after.diskPhase, before.diskPhase, `${id}.diskPhase after reorder`);
  }
  sameNumbers(reordered.relief, world.relief, "Strates relief after reorder");
});

function verifyAdditionDates(root: Place) {
  const world = createWorld(root);
  const latestByNode = new Map<Place, string>();
  function verify(node: Place): string {
    const actual = date(node);
    const latest = node.children.reduce((last, child) => {
      const childDay = verify(child);
      return childDay > last ? childDay : last;
    }, "");
    if (node.children.length) assert.equal(actual, latest, `${node.id}: latest actual descendant`);
    latestByNode.set(node, actual);
    return actual;
  }
  verify(root);
  // Children were checked exactly once above. Synthetic aggregates reuse those
  // independent results, never recursively re-check the 50,000 projects.
  for (const clusters of world.groups.byDomain.values()) for (const group of clusters) {
    const latest = group.children.reduce((last, family) => {
      const childDay = required(latestByNode.get(family), `${family.id}: verified day`);
      return childDay > last ? childDay : last;
    }, "");
    assert.equal(date(group), latest, `${group.id}: latest actual member descendant`);
  }
}

test("chronology: both editions date every project and aggregate the latest descendant addition", () => {
  verifyAdditionDates(structuredClone(atlas));
  verifyAdditionDates(dense());
});

test("chronology Z: newer sibling projects are nearer; equal days share depth without moving XY or Strates", () => {
  const root = dense(), initial = createWorld(root);
  const family = site(initial, "mobilites-f01").node;
  // A controlled day-only mutation is independent of the generator's dates.
  family.children.forEach((p, i) => {
    p.lastAddedOn = i === 0 ? "2025-01-01" : i === 1 ? "2026-01-01" : "2025-06-01";
  });
  const changed = createWorld(root);
  const old = site(changed, required(family.children[0], "old project").id);
  const recent = site(changed, required(family.children[1], "recent project").id);
  expect(recent.sky[2], "positive Z encodes the later addition").toBeGreaterThan(old.sky[2]);
  const reference = site(changed, required(family.children[2], "equal-day reference project").id);
  let minimum = reference, maximum = reference;
  for (const project of family.children.slice(2)) {
    const current = site(changed, project.id);
    if (current.sky[2] < minimum.sky[2]) minimum = current;
    if (current.sky[2] > maximum.sky[2]) maximum = current;
    assert.ok(maximum.sky[2] - minimum.sky[2] < 1e-10,
      `${maximum.node.id}/${minimum.node.id}: equal-day depth range ${String(maximum.sky[2])}/${String(minimum.sky[2])}`);
  }
  expect(date(family)).toBe("2026-01-01");
  assert.equal(changed.byId.size, initial.byId.size, "date-only change preserves every site");
  sameNumbers(changed.relief, initial.relief, "Strates relief coefficients");
  assert.equal(changed.dense, initial.dense, "Strates relief-grid mode");
  for (const [id, before] of initial.byId) {
    const after = site(changed, id);
    sameNumbers(after.sky.slice(0, 2), before.sky.slice(0, 2), `${id}.semantic XY`);
    sameNumbers(after.land, before.land, `${id}.Strates address`);
    assert.equal(after.skyRadius, before.skyRadius, `${id}.skyRadius`);
    assert.equal(after.landRadius, before.landRadius, `${id}.landRadius`);
    assert.equal(after.diskPhase, before.diskPhase, `${id}.diskPhase`);
    // Exhaustive uncut heights plus identical xz/relief prove every cut:
    // onSurface clips only this height against the fixed cutHeight(tool).
    // Evaluate the expensive surface once per world/site, not once per cut.
    assert.equal(elevation(changed, ...after.land), elevation(initial, ...before.land), `${id}.uncut Strates height`);
  }
});

test("chronology scale: domains, clusters, member families and projects compare by the same day within their level", () => {
  const root = dense(), world = createWorld(root), ownership = world.groups;
  const levels: readonly Place[][] = [
    root.children,
    ...[...ownership.byDomain.values()].map(g => [...g]),
    ...[...ownership.byDomain.values()].flatMap(g => g.map(cluster => cluster.children)),
    ...root.children.flatMap(domain => domain.children.map(family => family.children)),
  ];
  for (const siblings of levels) {
    const ordered = siblings.map(node => ({ node, day: date(node) })).sort((a, b) => a.day.localeCompare(b.day));
    for (let i = 1; i < ordered.length; i++) {
      const a = required(ordered[i - 1], "earlier sibling"), b = required(ordered[i], "later sibling");
      const az = site(world, a.node.id).sky[2], bz = site(world, b.node.id).sky[2];
      if (a.day === b.day) assert.ok(Math.abs(az - bz) < 5e-11, `${a.node.id}/${b.node.id}: equal days, depths ${String(az)}/${String(bz)}`);
      else assert.ok(bz > az, `${a.node.id}/${b.node.id}: later day must be nearer, depths ${String(az)}/${String(bz)}`);
    }
  }
});

test("face-on distance measures subjects independently of dates; the profile reads newer to the right", () => {
  const world = createWorld(atlas), here = site(world, "atlas");
  const [x, y, z] = site(world, "arts").sky;
  for (const [width, height] of [[1280, 640], [390, 430]] as const) {
    const aspect = width / height, face = frameSite(world, here, "sillage", 0, aspect);
    for (const zoom of [1, 2, 4, 8]) {
      const pose = { ...face, distance: face.distance / zoom };
      const front = worldCamera(pose, aspect, "sillage");
      const side = worldCamera({ ...pose, yaw: -Math.PI / 2, pitch: 0 }, aspect, "sillage");
      const earlier = screenPoint([x, y, z - .12], front, width, height);
      const later = screenPoint([x, y, z + .12], front, width, height);
      expect(later.depth).toBeLessThan(earlier.depth);
      expect(later.x).toBeCloseTo(earlier.x, 8);
      expect(later.y).toBeCloseTo(earlier.y, 8);
      const left = screenPoint([x, y, z - .12], side, width, height);
      const right = screenPoint([x, y, z + .12], side, width, height);
      expect(right.x).toBeGreaterThan(left.x);
      expect(right.y).toBeCloseTo(left.y, 8);
    }
  }
});

async function open(page: Page, path = "", plate = "sillage") {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(`/?continu&fonds=grand#${plate}${path}`);
  await expect(page.locator("main")).toHaveAttribute("data-world", "continuous");
  await expect(page.locator(".stage")).not.toHaveAttribute("aria-busy", "true");
}
async function index(page: Page) {
  if (await page.locator("main").getAttribute("data-mode") !== "index")
    await page.getByRole("button", { name: "Index", exact: true }).click();
  return page.locator(".index-entries button");
}
async function ids(page: Page) {
  return page.locator(".marks [data-mark]").evaluateAll(nodes => nodes.map(n => n.getAttribute("data-mark")).sort());
}
async function expectClusters(page: Page) {
  await expect.poll(() => ids(page)).toEqual([...clusterIds].sort());
  for (const [i, id] of clusterIds.entries()) {
    const mark = page.locator(`[data-mark="${id}"]`);
    await expect(mark).toHaveAccessibleName(required(clusterNames[i], `${id}: fixture name`));
    await expect(mark.locator(".flag")).toBeVisible();
  }
}

test("cluster journey: Atlas enters Mobilités, four named destinations replace fifty named families", async ({ page }) => {
  await open(page);
  await page.locator('[data-mark="mobilites"] .flag').click();
  await expect(page).toHaveURL(/#sillage\/mobilites$/);
  await expectClusters(page);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Mobilités douces");
  await expect(page.locator("main")).toContainText(/5[\s\u202f\u00a0]?000/);
  const entries = await index(page);
  await expect(entries).toHaveCount(4);
  for (const [i, name] of clusterNames.entries()) {
    const entry = entries.filter({ hasText: name });
    await expect(entry).toHaveCount(1);
    await expect(entry).toContainText(i === 0 || i === 3 ? /1[\s\u202f\u00a0]?000/ : /1[\s\u202f\u00a0]?500/);
  }
  await expect(page.locator(".index-entries")).not.toContainText("Atlas des traversées");
});

test("portrait: cluster names and profile dates fit, and the next Index begins at its heading", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 568 });
  await open(page, "/mobilites");
  await expectClusters(page);
  const names = page.locator(".marks .flag > span");
  for (const name of await names.all()) {
    const rect = await name.boundingBox();
    if (!rect) throw new Error("Missing cluster name");
    expect(rect.x).toBeGreaterThanOrEqual(0);
    expect(rect.x + rect.width).toBeLessThanOrEqual(320);
  }
  await page.getByRole("button", { name: "De profil : dates" }).click();
  await expect(page.locator(".marks .profile-date:visible")).toHaveCount(4);
  const entries = await index(page);
  await entries.filter({ hasText: "Haltes et correspondances" }).click();
  const target = entries.filter({ hasText: "Portraits des gares" });
  await target.scrollIntoViewIfNeeded();
  await target.click();
  const heading = page.getByRole("heading", { name: "Portraits des gares", level: 2 });
  await expect(heading).toBeFocused();
  await expect(heading).toBeInViewport();
  await expect(entries.first()).toBeInViewport();
});

for (const activation of ["point", "name", "Enter", "Index"] as const) {
  test(`cluster journey: ${activation} enters a cluster before any family, then preserves legacy links and return`, async ({ page }) => {
    await open(page, "/mobilites");
    const id = required(clusterIds[0], "first cluster ID"), name = required(clusterNames[0], "first cluster name");
    const mark = page.locator(`[data-mark="${id}"]`);
    await expectClusters(page);
    if (activation === "Index") await (await index(page)).filter({ hasText: name }).click();
    else if (activation === "Enter") { await mark.focus(); await page.keyboard.press("Enter"); }
    else if (activation === "name") await mark.locator(".flag").click();
    else {
      const point = await mark.locator(".pin").boundingBox();
      if (!point) throw new Error("Missing cluster point");
      await page.mouse.click(point.x + point.width / 2, point.y + point.height / 2);
    }
    await expect(page).toHaveURL(new RegExp(`#sillage/mobilites/${id}$`));
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(name);
    await expect(page.getByRole("navigation", { name: "Position dans le catalogue" })).toContainText(name);
    const expected = required(dense().children.find(d => d.id === "mobilites"), "mobility domain").children
      .filter(f => /traversées|seuils/.test(f.name));
    if (await page.locator("main").getAttribute("data-mode") === "index")
      await page.getByRole("button", { name: /Vue spatiale/ }).click();
    await expect.poll(() => ids(page)).toEqual(expected.map(f => f.id).sort());
    for (const family of expected)
      await expect(page.locator(`[data-mark="${family.id}"]`)).toHaveAccessibleName(family.name);
    const entries = await index(page);
    await expect(entries).toHaveCount(expected.length);
    for (const family of expected) await expect(entries.filter({ hasText: family.name })).toHaveCount(1);
    await expect(entries.filter({ hasText: "Atlas des escales" })).toHaveCount(0);
    await expect(entries.filter({ hasText: "Station" })).toHaveCount(0);
    await page.reload();
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(name);
    await (await index(page)).filter({ hasText: "Atlas des traversées" }).click();
    await expect(page).toHaveURL(/#sillage\/mobilites\/mobilites-f01$/);
    await expect(await index(page)).toHaveCount(100);
    await page.keyboard.press("Escape");
    await expect(page).toHaveURL(new RegExp(`#sillage/mobilites/${id}$`));
    await page.getByRole("button", { name: /Retour/ }).click();
    await expect(page).toHaveURL(/#sillage\/mobilites$/);
    await expect(await index(page)).toHaveCount(4);
  });
}

test("cluster routes: nested aliases, legacy deep reload, browser Back and Strates domain fallback", async ({ page }) => {
  await open(page, "/mobilites/mobilites-amas-1");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(required(clusterNames[0], "first cluster name"));
  await page.getByRole("navigation", { name: "Comparer les instruments" })
    .getByRole("button", { name: /Strates/i }).click();
  await expect(page).toHaveURL(/#strates\/mobilites$/);
  await expect(await index(page)).toHaveCount(50);
  await open(page, "/mobilites/mobilites-amas-1/mobilites-f01/mobilites-f01-p100");
  const heading = page.getByRole("heading", { level: 1 });
  const project = descendants(dense()).find(p => p.id === "mobilites-f01-p100");
  if (!project) throw new Error("Missing legacy mobility project fixture");
  const title = project.name;
  await expect(heading).toHaveText(title);
  await page.reload(); await expect(heading).toHaveText(title);
  await open(page, "/mobilites/mobilites-f01/mobilites-f01-p100");
  await expect(heading).toHaveText(title);
  await page.reload(); await expect(heading).toHaveText(title);
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#sillage\/mobilites\/mobilites-f01$/);
  await page.goBack();
  await expect(heading).toHaveText(title);
});

async function clickFamilyLight(page: Page, world: World, owner: Site) {
  const canvas = page.locator("canvas"), box = await canvas.boundingBox();
  if (!box) throw new Error("Missing galaxy canvas");
  await expect(canvas).toHaveAttribute("data-distance", /.+/);
  const pose = frameSite(world, owner, "sillage", 0, box.width / box.height);
  pose.distance = Number(await canvas.getAttribute("data-distance"));
  const camera = worldCamera(pose, box.width / box.height, "sillage");
  const anchors = owner.node.children.map(f => {
    const p = screenPoint(site(world, f.id).sky, camera, box.width, box.height);
    return { id: f.id, x: box.x + p.x, y: box.y + p.y };
  });
  await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(0);
  const light = await canvas.evaluate((canvas, anchors) => {
    const probe = window.atlasFrameProbe, box = canvas.getBoundingClientRect();
    if (!probe?.frame || !probe.rgba || probe.error) throw new Error(probe?.error ?? "Missing real GPU frame");
    const { width, height } = probe.frame, rgba = probe.rgba;
    const lum = (x: number, y: number) => {
      const px = Math.floor((x - box.x) * width / box.width);
      const py = Math.floor((box.y + box.height - y) * height / box.height);
      if (px < 0 || px >= width || py < 0 || py >= height) return 0;
      const i = (py * width + px) * 4;
      const red = rgba[i], green = rgba[i + 1], blue = rgba[i + 2];
      if (red === undefined || green === undefined || blue === undefined)
        throw new Error(`Missing GPU pixel at ${String(px)},${String(py)}`);
      return (.2126 * red + .7152 * green + .0722 * blue) / 255;
    };
    for (const anchor of anchors) {
      if (anchor.x < box.x + 14 || anchor.y < box.y + 14
        || anchor.x > box.right - 14 || anchor.y > box.bottom - 14) continue;
      const nearest = Math.min(...anchors.filter(other => other.id !== anchor.id)
        .map(other => Math.hypot(anchor.x - other.x, anchor.y - other.y)));
      const radius = Math.min(8, nearest * .28);
      if (radius <= 2) continue;
      const background = Array.from({ length: 48 }, (_, i) =>
        lum(anchor.x + (radius + 3) * Math.cos(i * Math.PI / 24),
          anchor.y + (radius + 3) * Math.sin(i * Math.PI / 24))).sort((a, b) => a - b)[24];
      if (background === undefined) throw new Error(`Missing background sample for ${anchor.id}`);
      let area = 0, peak = 0, bright = { x: anchor.x, y: anchor.y };
      for (let y = -8; y <= 8; y++) for (let x = -8; x <= 8; x++) {
        if (Math.hypot(x, y) > radius) continue;
        const contrast = lum(anchor.x + x, anchor.y + y) - background;
        if (contrast > .08) area++;
        if (contrast > peak) { peak = contrast; bright = { x: anchor.x + x, y: anchor.y + y }; }
      }
      if (peak > .08 && area >= 3 && document.elementFromPoint(bright.x, bright.y) === canvas)
        return { ...bright, id: anchor.id, peak, area };
    }
    return null;
  }, anchors);
  expect(light, "an unobscured real family light, not an HTML cluster button").not.toBeNull();
  if (!light) throw new Error("No pickable family galaxy");
  await page.mouse.click(light.x, light.y);
  return site(world, light.id).node;
}

test("cluster light: a real galaxy at the domain opens its cluster, then a member light opens its family", async ({ page }) => {
  await installFrameProbe(page);
  await open(page, "/mobilites");
  await expectClusters(page);
  const world = createWorld(dense());
  const family = await clickFamilyLight(page, world, site(world, "mobilites"));
  const group = required(world.groups.ofFamily.get(family), `owner of ${family.id}`);
  await expect(page).toHaveURL(url => url.hash === `#sillage/mobilites/${group.id}`);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(group.name);
  const member = await clickFamilyLight(page, world, site(world, group.id));
  expect(group.children).toContain(member);
  await expect(page).toHaveURL(url => url.hash === `#sillage/mobilites/${member.id}`);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(member.name);
  await expect(page.locator(".marks [data-mark]")).toHaveCount(member.projects);
});

test("cluster Index without WebGL: four named clusters still precede member families and their projects", async ({ page }) => {
  await open(page, "/mobilites");
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
  const entries = await index(page);
  await expect(entries).toHaveCount(4);
  const target = entries.filter({ hasText: required(clusterNames[0], "first cluster name") });
  await target.focus(); await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#sillage\/mobilites\/mobilites-amas-1$/);
  await expect(await index(page)).toHaveCount(10);
  await (await index(page)).filter({ hasText: "Atlas des traversées" }).click();
  await expect(page).toHaveURL(/#sillage\/mobilites\/mobilites-f01$/);
  await expect(await index(page)).toHaveCount(100);
});

test("chronology visible: Sillage explains date depth and exposes the project's actual addition day", async ({ page }) => {
  await open(page, "/mobilites");
  const main = page.locator("main");
  const legend = main.locator(".sky-guide");
  await expect(legend).toBeVisible();
  await expect(legend).toContainText(/ajout|date/i);
  await expect(legend).toContainText(/récent[^.]*?(?:premier plan|près|proche|avant)/i);
  await expect(legend).toContainText(/ficti|simul/i);
  await open(page, "/mobilites/mobilites-f01/mobilites-f01-p100");
  const root = dense(), project = required(descendants(root).find(p => p.id === "mobilites-f01-p100"), "dated project");
  const day = date(project);
  const french = new Intl.DateTimeFormat("fr-FR", { dateStyle: "long", timeZone: "UTC" }).format(new Date(`${day}T00:00:00Z`));
  const time = main.locator(".reading time");
  await expect(time).toHaveCount(1);
  await expect(time).toBeVisible();
  await expect(time).toHaveAttribute("datetime", day);
  await expect(time).toHaveText(french);
});

type ProjectedPin = { id: string; x: number; y: number };
async function projectedPins(page: Page): Promise<ProjectedPin[]> {
  const selection = ["mobilites", "territoires", "systemes", "terre", "arts"];
  return page.locator(".marks [data-mark]").evaluateAll((nodes, selected) => nodes.flatMap(node => {
    const id = node.getAttribute("data-mark");
    if (id === null || !selected.includes(id)) return [];
    const pin = node.querySelector(".pin");
    if (!pin) throw new Error(`Missing DOM pin for ${id}`);
    const box = pin.getBoundingClientRect();
    if (box.width <= 0 || box.height <= 0) throw new Error(`Empty DOM pin for ${id}`);
    return [{ id, x: box.x + box.width / 2, y: box.y + box.height / 2 }];
  }).sort((a, b) => a.id.localeCompare(b.id)), selection);
}
async function stablePins(page: Page) {
  let prior: ProjectedPin[] = [], stable = 0;
  await expect.poll(async () => {
    const current = await projectedPins(page);
    const unchanged = current.length === 5 && prior.length === current.length && current.every((pin, i) => {
      const previous = prior[i];
      return previous !== undefined && pin.id === previous.id && Math.hypot(pin.x - previous.x, pin.y - previous.y) < .1;
    });
    stable = unchanged ? stable + 1 : 0;
    prior = current;
    return stable;
  }, { intervals: [30, 60, 120] }).toBeGreaterThanOrEqual(3);
  return prior;
}
function pinDistance(pins: readonly ProjectedPin[], a: string, b: string) {
  const from = required(pins.find(pin => pin.id === a), `projected ${a}`);
  const to = required(pins.find(pin => pin.id === b), `projected ${b}`);
  return Math.hypot(from.x - to.x, from.y - to.y);
}

for (const viewport of [{ width: 1280, height: 800 }, { width: 390, height: 844 }]) {
  test(`semantic orientation ${String(viewport.width)}: face subjects, profile dates, and restore without visiting`, async ({ page }) => {
    await page.setViewportSize(viewport);
    await open(page);
    const faceButton = page.getByRole("button", { name: "De face : sujets", exact: true });
    const profileButton = page.getByRole("button", { name: "De profil : dates", exact: true });
    await faceButton.click();
    const face = await stablePins(page), route = page.url(), scope = await ids(page);
    const heading = await page.getByRole("heading", { level: 1 }).innerText();
    expect(pinDistance(face, "mobilites", "territoires"), "related subjects remain closer in the actual face projection")
      .toBeLessThan(pinDistance(face, "mobilites", "systemes"));
    await profileButton.click();
    const profile = await stablePins(page);
    await expect(page).toHaveURL(route);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(heading);
    expect(await ids(page), "orientation must not disclose a new catalogue level").toEqual(scope);
    const changes = face.flatMap((a, i) => face.slice(i + 1).map(b =>
      Math.abs(pinDistance(face, a.id, b.id) - pinDistance(profile, a.id, b.id))));
    expect(Math.max(...changes), "normal profile button changes the relative DOM-pin projection, not only a label").toBeGreaterThan(2);
    await faceButton.click();
    const restored = await stablePins(page);
    for (const original of face) {
      const actual = required(restored.find(pin => pin.id === original.id), `restored ${original.id}`);
      expect(Math.hypot(actual.x - original.x, actual.y - original.y), `${original.id}: restored face`).toBeLessThan(.5);
    }
    await expect(page).toHaveURL(route);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(heading);
    expect(await ids(page)).toEqual(scope);
  });
}

import { expect, test, type Page } from "@playwright/test";
import published from "./graph/layout.json" with { type: "json" };
import data from "./graph/oud-hive-atlas-500-projets.json" with { type: "json" };
import { installFrameProbe } from "./frame-probe";
import { expectSystemOnly, installSystemProbe, systemOptics } from "./system-probe";

const root = "?continu&fonds=graphe#sillage";
const deltaId = "oh-hydrophone-delta";
const deltaDescription = "Dans l’estuaire de la Gironde, une petite équipe suit les sons sous-marins sur deux cycles de marée. Elle aligne des extraits d’hydrophone sur les relevés de marée et annote les passages de bateaux pour faciliter la lecture des sons biologiques. Une fiche courte utilisable sur téléphone est testée pour faciliter les retours du terrain.";
const main = (page: Page) => page.locator('main[data-catalogue="graphe"]');
const canvas = (page: Page) => main(page).locator("canvas");

function persistedPosition(id: string) {
  // The checked-in layout is the acceptance fixture, not a second invocation
  // of the graph builder or the renderer's projection.
  const positions: Readonly<Record<string, { x: number; y: number; community: string }>> = published.positions;
  const position = positions[id];
  if (!position) throw new Error(`Persisted graph position missing: ${id}`);
  return position;
}
const galaxyOfDelta = persistedPosition(deltaId).community;
const clusterOfDelta = (published.galaxyClusters as Readonly<Record<string, string>>)[galaxyOfDelta] ?? "";
const groupOfDelta = (published.communityGroups as Readonly<Record<string, string>>)[galaxyOfDelta] ?? "";
function groupBy<T, K>(rows: readonly T[], key: (row: T) => K) {
  const grouped = new Map<K, T[]>();
  for (const row of rows) {
    const id = key(row), group = grouped.get(id);
    if (group) group.push(row); else grouped.set(id, [row]);
  }
  return grouped;
}
async function cameraAttr(page: Page, name: "target" | "zoom") {
  const value = await canvas(page).getAttribute(`data-${name}`);
  if (!value) throw new Error(`Missing camera ${name}`);
  return value;
}

async function galaxyProjectPoint(page: Page) {
  await expect(main(page).locator('button[data-kind="project"]:visible').first()).toBeVisible();
  return canvas(page).evaluate(surface => {
    const box = surface.getBoundingClientRect();
    for (const button of document.querySelectorAll<HTMLButtonElement>('.graph-labels button[data-kind="project"]')) {
      if (button.hidden) continue;
      const anchor = button.hasAttribute("data-pin") ? button : button.previousElementSibling;
      if (!(anchor instanceof HTMLElement)) continue;
      const { m41, m42 } = new DOMMatrix(anchor.style.transform), x = box.x + m41, y = box.y + m42;
      if (x > box.left + 35 && x < box.right - 35 && y > box.top + 35 && y < box.bottom - 35
        && document.elementFromPoint(x, y) === surface) return { id: button.dataset.mark ?? "", x, y };
    }
    throw new Error("No real unobstructed galaxy project light available");
  });
}

async function expectDelta(page: Page) {
  await expect(page).toHaveURL(/#sillage\/oh-hydrophone-delta$/);
  await expect(main(page).getByRole("heading", { name: "Hydrophone Delta", exact: true, level: 1 })).toBeVisible();
  await expect(main(page).getByText(deltaDescription, { exact: true })).toBeVisible();
  for (const label of ["Terre vivante", "Eaux côtières", "Observatoire"]) {
    await expect(main(page).getByText(label, { exact: true }).first()).toBeVisible();
  }
}

async function searchDelta(page: Page) {
  const search = main(page).getByRole("searchbox", { name: "Rechercher un projet", exact: true });
  await search.fill("Hydrophone Delta");
  await main(page).getByRole("button", { name: /Hydrophone Delta/ }).click();
  await expectDelta(page);
}

test("graph: group overview zooms and pans without opening a visit", async ({ page }) => {
  await page.goto(root);
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await expect(canvas(page)).toBeVisible();
  const marks = main(page).locator("button[data-mark]:visible");
  await expect.poll(() => marks.count()).toBeGreaterThan(1);
  const ids = await marks.evaluateAll(nodes => nodes.map(node => node.getAttribute("data-mark")));
  expect(ids.sort()).toEqual([...new Set(Object.values(published.communityGroups))].sort());
  const target = await cameraAttr(page, "target"), zoom = Number(await cameraAttr(page, "zoom"));
  expect(zoom).toBeGreaterThan(0);
  await main(page).getByRole("button", { name: "Rapprocher le point de vue", exact: true }).click();
  await expect(canvas(page)).toHaveAttribute("data-zoom", String(zoom * 2));
  await expect(canvas(page)).toHaveAttribute("data-target", target);
  await expect(main(page).getByRole("button", { name: "De face : sujets", exact: true })).toBeVisible();
  await main(page).getByRole("button", { name: "De profil : dates", exact: true }).click();
  await expect(page).toHaveURL(/#sillage$/);
  const beforePan = await cameraAttr(page, "target");
  const box = await canvas(page).boundingBox();
  if (!box) throw new Error("Graph canvas has no pointer surface");
  await page.mouse.move(box.x + box.width * .45, box.y + box.height * .6);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * .55, box.y + box.height * .65, { steps: 8 });
  await page.mouse.up();
  await expect(canvas(page)).not.toHaveAttribute("data-target", beforePan);
  await expect(page).toHaveURL(/#sillage$/);
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
});

// G-2: native Index search opens the imported project's system, and both
// forms of Back restore the free overview camera (XY stays a galaxy oracle).
test("graph: Index search opens the real project and Back restores the camera", async ({ page }) => {
  await installSystemProbe(page);
  await page.goto(root);
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await main(page).getByRole("button", { name: "Rapprocher le point de vue", exact: true }).click();
  const previousTarget = await cameraAttr(page, "target"), previousZoom = await cameraAttr(page, "zoom");
  await main(page).getByRole("button", { name: "Index", exact: true }).click();
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await expect(main(page).getByRole("button", { name: /Vue spatiale/ })).toBeVisible();
  await searchDelta(page);
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await expect(canvas(page)).toHaveAttribute("data-zoom", "32");
  await expectSystemOnly(page);
  await main(page).getByRole("button", { name: /Retour/ }).click();
  await expect(page).toHaveURL(/#sillage$/);
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await main(page).getByRole("button", { name: /Vue spatiale/ }).click();
  await expect(canvas(page)).toHaveAttribute("data-target", previousTarget);
  await expect(canvas(page)).toHaveAttribute("data-zoom", previousZoom);
  await main(page).getByRole("button", { name: "Index", exact: true }).click();
  await searchDelta(page);
  await page.goBack();
  await expect(page).toHaveURL(/#sillage$/);
  await main(page).getByRole("button", { name: /Vue spatiale/ }).click();
  await expect(canvas(page)).toHaveAttribute("data-target", previousTarget);
  await expect(canvas(page)).toHaveAttribute("data-zoom", previousZoom);
});

// G-3: the existing named entry, community bookmarks and real semantic
// neighbours resolve without falling through to the synthetic catalogue.
test("graph: footer, community and neighbouring project bookmarks resolve", async ({ page }) => {
  await installSystemProbe(page);
  await page.goto("/?continu#sillage");
  await page.getByRole("link", { name: /500 projets/ }).click();
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await expect(page).toHaveURL(/[?&]fonds=graphe/);
  await main(page).locator(`button[data-mark="${groupOfDelta}"]`).click();
  await expect(page).toHaveURL(new RegExp(`#sillage/${groupOfDelta}$`));
  await main(page).locator(`button[data-mark="${clusterOfDelta}"]`).click();
  await expect(page).toHaveURL(new RegExp(`#sillage/${clusterOfDelta}$`));
  const mark = main(page).locator(`button[data-mark="${galaxyOfDelta}"]`);
  await expect(mark).toBeVisible();
  const community = await mark.getAttribute("data-mark");
  if (!community) throw new Error("Overview community has no bookmark ID");
  await mark.click();
  await expect(page).toHaveURL(new RegExp(`#sillage/${community}$`));
  const communityHeading = main(page).getByRole("heading", { level: 1 });
  await expect(communityHeading).toBeVisible();
  const communityName = (await communityHeading.innerText()).trim();
  await page.goto(`${root}/${community}`);
  await expect(main(page).getByRole("heading", { level: 1 })).toHaveText(communityName);
  await page.goto(`${root}/${deltaId}`);
  await expectDelta(page);
  await main(page).getByRole("button", { name: "Plan des orbites" }).click();
  await main(page).getByRole("button", { name: "Rapprocher le point de vue" }).click();
  await expectSystemOnly(page);
  const systemPixels = () => page.evaluate(() => window.atlasFrameProbe?.frame?.pixels ?? []);
  const deltaFrame = await systemPixels();
  expect(deltaFrame.length).toBeGreaterThan(0);
  // A real, high-weight edge in the supplied dataset, not a generated example.
  const neighbourId = "oh-eaux-cotieres-observatoire-03";
  const neighbour = data.projects.find(project => project.id === neighbourId);
  if (!neighbour) throw new Error(`Neighbour fixture missing: ${neighbourId}`);
  await main(page).getByRole("link", { name: new RegExp(neighbour.title) }).click();
  await expect(page).toHaveURL(new RegExp(`#sillage/${neighbourId}$`));
  await expect(main(page).getByRole("heading", { name: neighbour.title, exact: true, level: 1 })).toBeVisible();
  await expect(main(page).getByText(neighbour.description, { exact: true })).toBeVisible();
  await expectSystemOnly(page);
  const neighbourFrame = await systemPixels();
  expect(neighbourFrame).not.toEqual(deltaFrame);
  await page.goBack();
  await expectDelta(page);
  await expectSystemOnly(page);
  expect(await systemPixels(), "Back restores the same star, orientation and scale").toEqual(deltaFrame);
  await page.goForward();
  await page.reload();
  await expect(main(page).getByRole("heading", { name: neighbour.title, exact: true, level: 1 })).toBeVisible();
  await expectSystemOnly(page);
  expect(await systemPixels(), "A bookmark reproduces this project's stellar surface").toEqual(neighbourFrame);
});

test("graph: a narrow Index opens the community member list directly and keeps its map label legible", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(root);
  const graph = main(page), name = "Eaux côtières · Sons comparables";
  await graph.getByRole("button", { name: "Index", exact: true }).click();
  for (const id of [groupOfDelta, clusterOfDelta]) {
    const buttons = graph.locator(`.graph-community-row[data-region="${id}"]`);
    await buttons.getByRole("button", { name: /^Voir/ }).click();
  }
  const row = graph.locator(".graph-index li").filter({ hasText: name });
  await row.getByRole("button", { name: /Voir les 37 projets/ }).click();
  await expect(graph).toHaveAttribute("data-mode", "index");
  await expect(graph.getByRole("heading", { name, exact: true })).toBeFocused();
  await expect(graph.locator(".graph-index li")).toHaveCount(37);
  await graph.getByRole("button", { name: "Vue spatiale" }).click();
  const mark = graph.locator(`button[data-mark="${persistedPosition(deltaId).community}"]`);
  await expect(mark).toHaveAttribute("aria-pressed", "true");
  await expect(mark).toHaveCSS("opacity", "1");
  await page.goBack();
  await expect(graph).toHaveAttribute("data-mode", "index");
  await expect(row.getByRole("button", { name: /Situer sur la carte/ })).toBeVisible();
});

// G-4: WebGL absence must not replace real data or strand textual discovery.
// The existing no-gpu project selects this test by its "without WebGL" name.
test("graph without WebGL: direct links and search retain the usable real-project Index", async ({ page }) => {
  await page.goto(`${root}/${deltaId}`);
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await expectDelta(page);
  await page.goto(root);
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  for (const id of [groupOfDelta, clusterOfDelta, galaxyOfDelta])
    await main(page).locator(`.graph-community-row[data-region="${id}"] button`).click();
  await expect(main(page).locator(".graph-index li")).toHaveCount(37);
  await searchDelta(page);
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`#sillage/${galaxyOfDelta}$`));
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await expect(main(page).getByRole("searchbox", { name: "Rechercher un projet", exact: true })).toBeVisible();
});

test("graph: brightest web intersections sit on the published groups, while a filament is inert", async ({ page }) => {
  await installFrameProbe(page);
  await page.goto(root);
  await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(0);
  await main(page).getByRole("button", { name: "De face : sujets", exact: true }).click();
  const groups = groupBy(Object.entries(published.galaxyClusters), ([galaxy]) =>
    (published.communityGroups as Readonly<Record<string, string>>)[galaxy]);
  // Measured on 9bba1e7, before the intermediate partition was introduced:
  // each original community contributed one XY centre to its published group.
  const anchors = [
    { id: "groupe-amas-oh-acces-soins-etude-03", x: .45471, y: -.24414 },
    { id: "groupe-amas-oh-accessibilite-web-jeu-de-donnees-01", x: .15994, y: .51765 },
    { id: "groupe-amas-oh-acoustique-ouverte-etude-02", x: -.41490, y: -.20558 },
  ];
  const sampled = await page.locator("canvas").evaluate((surface, groups) => {
    const probe = window.atlasFrameProbe, frame = probe?.frame, rgba = probe?.rgba;
    if (!frame || !rgba || probe.error) throw new Error("No rendered graph to sample");
    const bounds = surface.getBoundingClientRect();
    const scale = Math.min(frame.width, frame.height) * .39;
    const cores = groups.map(g => ({ id: g.id, x: Math.round(frame.width / 2 + scale * g.x), y: Math.round(frame.height / 2 - scale * g.y) }));
    let filament: { x: number; y: number } | null = null, hotOutside = 0;
    const hot = new Set<string>();
    for (let y = 3; y < frame.height - 3; y++) for (let x = 3; x < frame.width - 3; x++) {
      const i = ((frame.height - 1 - y) * frame.width + x) * 4;
      const r = rgba[i] ?? 0, g = rgba[i + 1] ?? 0;
      if (r > 220 && g > 170) {
        const owner = cores.find(p => Math.hypot(x - p.x, y - p.y) <= 8);
        if (owner?.id) hot.add(owner.id); else hotOutside++;
      } else if (!filament && r > 70 && cores.every(p => Math.hypot(x - p.x, y - p.y) > 55)
          && document.elementFromPoint(bounds.left + x, bounds.top + y) === surface)
        filament = { x: bounds.left + x, y: bounds.top + y };
    }
    const core = cores.find(p => document.elementFromPoint(bounds.left + p.x, bounds.top + p.y) === surface);
    if (!filament || !core) throw new Error("Missing unobscured filament or group core");
    return { hot: [...hot], hotOutside, filament, core: { id: core.id, x: bounds.left + core.x, y: bounds.top + core.y } };
  }, anchors);
  expect(sampled.hot.sort()).toEqual([...groups.keys()].sort());
  expect(sampled.hotOutside).toBe(0);
  await page.mouse.click(sampled.filament.x, sampled.filament.y);
  await expect(page).toHaveURL(/#sillage$/);
  await page.mouse.click(sampled.core.x, sampled.core.y);
  await expect(page).toHaveURL(new RegExp(`#sillage/${sampled.core.id}$`));
  await main(page).getByRole("button", { name: "Index", exact: true }).click();
  await expect(page.locator(".graph-index .graph-list li")).toHaveCount(new Set(groups.get(sampled.core.id)?.map(m=>m[1])).size);
});

test("graph system: direct arrival replaces the map with a substantial textured central star", async ({ page }, testInfo) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await installSystemProbe(page);
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await page.goto(`${root}/${deltaId}`);
    await expectDelta(page);
    await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(0);
    // Independent soft observations retain both the optical and submission red.
    const optics = await systemOptics(page);
    await testInfo.attach(`system-optics-${String(width)}`, { body: JSON.stringify(optics), contentType: "application/json" });
    expect.soft(await cameraAttr(page, "zoom"), "A new project opens at 32×").toBe("32");
    expect.soft(optics.diameterRatio, "Photosphere occupies a substantial fraction of the short side").toBeGreaterThan(.20);
    expect.soft(optics.diameterRatio, "Photosphere leaves room for orbital paths").toBeLessThan(.43);
    expect.soft(optics.centreErrorRatio, "The real stellar disk is centred").toBeLessThan(.025);
    expect.soft(optics.centre - optics.background, "Photosphere is visibly luminous").toBeGreaterThan(35);
    expect.soft(optics.texture, "Photosphere has spatial texture, not a flat disk or smooth avatar").toBeGreaterThan(.3);
    await expectSystemOnly(page);
  }
});

// Local chronology/XY remains covered at the real galaxy level by the
// Fonds lisibles stellar-slice test below, not by opening a sibling project.
test("graph system: orbital plan has multiple visible paths and zoom never reactivates the galaxy", async ({ page }, testInfo) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await installSystemProbe(page);
  await page.goto(`${root}/${deltaId}`);
  const graph = main(page);
  await systemOptics(page);
  const oblique = await page.evaluate(() => window.atlasFrameProbe?.frame?.pixels ?? []);
  await expect(graph.getByRole("button", { name: "Vue du système", exact: true })).toBeVisible();
  await graph.getByRole("button", { name: "Plan des orbites", exact: true }).click();
  const optics = await systemOptics(page);
  expect(await page.evaluate(() => window.atlasFrameProbe?.frame?.pixels ?? []), "Face-on orbital plan differs from the default oblique view").not.toEqual(oblique);
  await testInfo.attach("face-on-orbital-paths", { body: JSON.stringify(optics), contentType: "application/json" });
  expect(optics.paths.length, "At least two distinct radii have azimuthally extended paths outside the photosphere").toBeGreaterThanOrEqual(2);
  const face = await page.evaluate(() => window.atlasFrameProbe?.frame?.pixels);
  const target = await cameraAttr(page, "target");
  await graph.locator(".graph-stage").press("ArrowRight");
  await expectSystemOnly(page);
  expect(await cameraAttr(page, "target"), "Turning with the keyboard keeps the star centred").toBe(target);
  expect(await page.evaluate(() => window.atlasFrameProbe?.frame?.pixels)).not.toEqual(face);
  const images: number[][] = [];
  for (const label of [...Array<string>(5).fill("Éloigner le point de vue"), ...Array<string>(2).fill("Rapprocher le point de vue")]) {
    const serial = await page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0);
    await graph.getByRole("button", { name: label, exact: true }).click();
    await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(serial);
    await expectSystemOnly(page);
    await expectDelta(page);
    images.push(await page.evaluate(() => window.atlasFrameProbe?.frame?.pixels ?? []));
  }
  expect(images[0], "Manual zoom changes actual rendered scale/orbit projection").not.toEqual(images[1]);
  expect(images[1], "Further zoom changes actual rendered output, not only a badge").not.toEqual(images[2]);
  await graph.getByRole("button", { name: "Vue du système", exact: true }).click();
  await expectSystemOnly(page);
  await expect(graph.getByRole("button", { name: "De profil : dates", exact: true })).toHaveCount(0);
});

test("graph system oracle: scattered stars are not orbits but extended antialiased paths are", async ({ page }) => {
  // Offline analyser qualification only: no application shader/draw mutation.
  await page.setContent('<canvas width="512" height="512"></canvas>');
  for (const withPaths of [false, true]) {
    await page.evaluate(withPaths => {
      const surface = document.querySelector("canvas"), context = surface?.getContext("2d");
      if (!surface || !context) throw new Error("Missing offline optical fixture");
      context.fillStyle = "rgb(5,5,5)"; context.fillRect(0, 0, 512, 512);
      let state = 173;
      const random = () => { state = (Math.imul(state, 1664525) + 1013904223) >>> 0; return state / 4294967296; };
      for (let i = 0; i < 900; i++) {
        const x = random() * 512, y = random() * 512, radius = .6 + random();
        context.fillStyle = `rgb(${String(50 + Math.floor(random() * 130))},100,120)`;
        context.beginPath(); context.arc(x, y, radius, 0, Math.PI * 2); context.fill();
      }
      context.fillStyle = "rgb(210,190,160)";
      context.beginPath(); context.arc(256, 256, 64, 0, Math.PI * 2); context.fill();
      if (withPaths) for (const radius of [118, 174]) {
        context.strokeStyle = "rgb(95,105,115)"; context.lineWidth = 1.2;
        context.beginPath(); context.arc(256, 256, radius, 0, Math.PI * 2); context.stroke();
      }
      const pixels = context.getImageData(0, 0, 512, 512).data, rgba = new Uint8Array(pixels.length);
      for (let row = 0; row < 512; row++) rgba.set(pixels.subarray(row * 2048, (row + 1) * 2048), (511 - row) * 2048);
      window.atlasFrameProbe = { frame: { width: 512, height: 512, serial: 1, pixels: [] }, rgba, error: null };
    }, withPaths);
    const sample = await systemOptics(page);
    expect(sample.raysWithTwoPaths, "The scattered-star fixture fools the old independent-ray peak check").toBeGreaterThanOrEqual(8);
    if (withPaths) expect(sample.paths.length, "Two actual extended paths survive scattered stars and antialiasing").toBeGreaterThanOrEqual(2);
    else expect(sample.paths, "No coherent orbital radius exists in the star-only output").toEqual([]);
  }
});

test("graph: narrow profile labels preserve distinguishing details and stay readable", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const graph = main(page);
  const labels = graph.locator(".graph-labels button[data-mark]:visible");
  await page.goto(`${root}/${galaxyOfDelta}`);
  await graph.getByRole("button", { name: "De profil : dates" }).click();
  await graph.getByRole("button", { name: "Éloigner le point de vue" }).click();
  await expect(graph.getByLabel("Grossissement")).toHaveText("3×");
  await expect.poll(() => labels.count()).toBeGreaterThan(1);
  for (const mark of await labels.all()) await expect(mark).toHaveCSS("opacity", "1");

  await page.goto(`${root}/${persistedPosition("oh-eaux-cotieres-etude-01").community}`);
  const baie = graph.getByRole("button", { name: "Écoutes du littoral · Baie de Somme — Étude", exact: true });
  await expect(baie).toHaveText("Baie de Somme — Étude");
  await page.goto(`${root}/${persistedPosition("oh-eaux-cotieres-etude-03").community}`);
  const rade = graph.getByRole("button", { name: "Écoutes du littoral · Rade de Brest — Étude", exact: true });
  await expect(rade).toHaveText("Écoutes · Rade de Brest — Étude");
});

test("graph: galaxy light replaces drawn edges while actual project links remain in the record", async ({ page }) => {
  await installFrameProbe(page);
  await page.addInitScript(() => {
    const prototype = WebGL2RenderingContext.prototype, methods = Object.getOwnPropertyDescriptors(prototype);
    const arrays = methods.drawArrays.value, instanced = methods.drawArraysInstanced.value;
    if (!arrays || !instanced) throw new Error("Missing WebGL2 drawing methods");
    const isLine = (gl: WebGL2RenderingContext, mode: number) => mode === gl.LINES || mode === gl.LINE_STRIP || mode === gl.LINE_LOOP;
    prototype.drawArrays = function (this: WebGL2RenderingContext, mode: number, first: number, count: number) {
      if (this.canvas instanceof HTMLCanvasElement && isLine(this, mode)) this.canvas.dataset.testEdges = "drawn";
      arrays.call(this, mode, first, count);
    };
    prototype.drawArraysInstanced = function (this: WebGL2RenderingContext, mode: number, start: number, count: number, instances: number) {
      if (this.canvas instanceof HTMLCanvasElement && isLine(this, mode))
        this.canvas.dataset.testEdges = "drawn";
      if (this.canvas instanceof HTMLCanvasElement && mode === this.TRIANGLES && count === 6)
        this.canvas.dataset.testGalaxies = String(instances);
      instanced.call(this, mode, start, count, instances);
    };
  });
  await page.goto(root);
  const graph = main(page);
  const serial = () => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0);
  const closer = graph.getByRole("button", { name: "Rapprocher le point de vue" });
  await closer.click();
  const beforeFour = await serial();
  await closer.click();
  await expect(canvas(page)).toHaveAttribute("data-zoom", "4");
  await expect.poll(serial).toBeGreaterThan(beforeFour);
  await expect(canvas(page)).toHaveAttribute("data-test-galaxies", "16");
  await expect(canvas(page)).not.toHaveAttribute("data-test-edges", "drawn");
  await graph.getByRole("button", { name: "Éloigner le point de vue" }).click();
  const beforeOne = await serial();
  await graph.getByRole("button", { name: "Éloigner le point de vue" }).click();
  await expect(canvas(page)).toHaveAttribute("data-zoom", "1");
  await expect.poll(serial).toBeGreaterThan(beforeOne);
  const violetPixels = await page.evaluate(() => {
    const rgba = window.atlasFrameProbe?.rgba;
    if (!rgba) throw new Error("Missing galaxy framebuffer");
    let total = 0;
    for (let i = 0; i < rgba.length; i += 4) {
      const r = rgba[i] ?? 0, g = rgba[i + 1] ?? 0, b = rgba[i + 2] ?? 0;
      if (b > 60 && r > g + 16 && b > g + 20) total++;
    }
    return total;
  });
  expect(violetPixels).toBeGreaterThan(1_500);
  await page.goto(`${root}/${deltaId}`);
  await expect(graph.locator(".graph-detail .graph-list a")).toHaveCount(9);
  // Dedicated system optics/program exclusivity is checked independently.
});

test("graph: the same star responds to hover, keyboard focus and a single activation", async ({ page }) => {
  await installSystemProbe(page);
  await page.goto(`${root}/${galaxyOfDelta}`);
  const { id: system, x, y } = await galaxyProjectPoint(page);
  const graph = main(page), marker = graph.locator(`button[data-mark="${system}"]`), light = graph.locator(".graph-reticle");
  await expect(marker).toBeVisible();
  await page.mouse.move(1, 1);
  await expect(light).toBeHidden();
  const initial = await cameraAttr(page, "target"), zoom = await cameraAttr(page, "zoom");
  expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.tagName, { x, y })).toBe("CANVAS");
  await page.mouse.move(x, y);
  await expect(light).toBeVisible();
  await expect(light).toHaveAttribute("data-mark", system);
  await expect(canvas(page)).toHaveCSS("cursor", "pointer");
  const litBox = await light.boundingBox();
  if (!litBox) throw new Error("Hover indicium has no extent");
  expect(Math.hypot(litBox.x + litBox.width / 2 - x, litBox.y + litBox.height / 2 - y)).toBeLessThan(1);
  await expect(page).toHaveURL(new RegExp(`${galaxyOfDelta}$`));
  expect(await cameraAttr(page, "target")).toBe(initial);
  await page.mouse.move(1, 1);
  await expect(light).toBeHidden();
  await page.keyboard.press("Tab");
  await marker.focus();
  await expect(light).toBeVisible();
  await expect(light).toHaveAttribute("data-mark", system);
  await expect(page).toHaveURL(new RegExp(`${galaxyOfDelta}$`));
  await marker.press("Enter");
  await expect(page).toHaveURL(new RegExp(`${system}$`));
  await expectSystemOnly(page);
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`${galaxyOfDelta}$`));
  await expect(canvas(page)).toHaveAttribute("data-target", initial);
  await expect(canvas(page)).toHaveAttribute("data-zoom", zoom);
  await expect(marker).toBeVisible();
  await page.mouse.click(x, y);
  await expect(page).toHaveURL(new RegExp(`${system}$`));
  await expectSystemOnly(page);
  await graph.getByRole("button", { name: /Retour/ }).click();
  await expect(page).toHaveURL(new RegExp(`${galaxyOfDelta}$`));
  await expect(canvas(page)).toHaveAttribute("data-target", initial);
});

test("graph: real galaxy project colours retain the source categories without deliverable glyphs", async ({ page }) => {
  await page.addInitScript(() => {
    const gl = WebGL2RenderingContext.prototype, draw = Object.getOwnPropertyDescriptors(gl).drawArrays.value;
    if (!draw) throw new Error("Missing project draw method");
    gl.drawArrays = function (mode: number, start: number, count: number) {
      const program: unknown = this.getParameter(this.CURRENT_PROGRAM);
      if (mode === this.POINTS && count === 500 && program instanceof WebGLProgram) {
        const index = this.getAttribLocation(program, "colour");
        if (index >= 0) {
          const buffer: unknown = this.getVertexAttrib(index, this.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING);
          const stride = Number(this.getVertexAttrib(index, this.VERTEX_ATTRIB_ARRAY_STRIDE)) || 12;
          const offset = this.getVertexAttribOffset(index, this.VERTEX_ATTRIB_ARRAY_POINTER);
          const previous: unknown = this.getParameter(this.ARRAY_BUFFER_BINDING);
          if (buffer instanceof WebGLBuffer) {
            this.bindBuffer(this.ARRAY_BUFFER, buffer);
            const bytes = new Float32Array((499 * stride + 12) / 4);
            this.getBufferSubData(this.ARRAY_BUFFER, offset, bytes);
            window.atlasSourceColours = Array.from({ length: 500 }, (_, i) => Array.from(bytes.slice(i * stride / 4, i * stride / 4 + 3)));
            this.bindBuffer(this.ARRAY_BUFFER, previous instanceof WebGLBuffer ? previous : null);
          }
        }
      }
      draw.call(this, mode, start, count);
    };
  });
  await page.goto(`${root}/${galaxyOfDelta}`);
  await expect.poll(() => page.evaluate(() => window.atlasSourceColours?.length ?? 0)).toBe(500);
  const colours = await page.evaluate(() => window.atlasSourceColours ?? []);
  const legend = await main(page).locator(".graph-legend li b").evaluateAll(nodes => nodes.map(node => {
    const colour = getComputedStyle(node).color.match(/[\d.]+/g)?.slice(0, 3).map(Number);
    if (!colour) throw new Error("Missing native source-colour legend");
    return colour.map(n => n / 255);
  }));
  expect(legend).toHaveLength(data.categories.length);
  for (const [i, record] of data.projects.entries()) {
    const category = data.categories.findIndex(c => c.id === record.categoryId);
    const expected = legend[category];
    expect(expected, `${record.id}: real source category`).toBeDefined();
    colours[i]?.forEach((channel, c) => { expect(channel, `${record.id}: GPU tint agrees with source category legend`).toBeCloseTo(expected?.[c] ?? NaN, 4); });
    expect(colours[i]).toHaveLength(3);
  }
  expect(new Set(legend.map(colour => colour.join(","))).size, "Categories remain visually distinguishable").toBe(data.categories.length);
});

declare global {
  interface Window { atlasSourceColours?: number[][] }
}

test("graph: restoring the WebGL context retains the frame and releases only live objects", async ({ page }) => {
  await installSystemProbe(page);
  await page.goto(`${root}/${deltaId}`);
  const graph = main(page), surface = canvas(page);
  await graph.getByRole("button", { name: "Rapprocher le point de vue" }).click();
  const target = await cameraAttr(page, "target"), zoom = await cameraAttr(page, "zoom");
  for (let cycle = 0; cycle < 3; cycle++) {
    const extension = await surface.evaluateHandle(c => {
      if (!(c instanceof HTMLCanvasElement)) throw new Error("Missing canvas");
      const gl = c.getContext("webgl2"), ext = gl?.getExtension("WEBGL_lose_context");
      if (!gl || !ext) throw new Error("Cannot exercise WebGL context loss");
      delete c.dataset.firstProjection;
      c.addEventListener("webglcontextrestored", () => {
        const draw = gl.drawArrays.bind(gl);
        gl.drawArrays = (...args) => {
          const program: unknown = gl.getParameter(gl.CURRENT_PROGRAM);
          const at = program instanceof WebGLProgram ? gl.getUniformLocation(program, "viewport") : null;
          const size: unknown = at && program instanceof WebGLProgram ? gl.getUniform(program, at) : null;
          c.dataset.firstProjection = size instanceof Float32Array ? Array.from(size).join(",") : "missing";
          gl.drawArrays = draw;
          draw(...args);
        };
      }, { once: true });
      return ext;
    });
    await extension.evaluate(ext => { ext.loseContext(); });
    await expect(graph).toHaveAttribute("data-mode", "index");
    await extension.evaluate(ext => { ext.restoreContext(); });
    await extension.dispose();
    await expect(graph).toHaveAttribute("data-mode", "scene");
    await expectSystemOnly(page);
    await expectDelta(page);
    const optics = await systemOptics(page);
    expect(optics.centre - optics.background, "Restored system is actually drawn").toBeGreaterThan(35);
    const expectedSize = await surface.evaluate(c => `${String(c.clientWidth)},${String(c.clientHeight)}`);
    await expect(surface).toHaveAttribute("data-first-projection", expectedSize);
    const error = await surface.evaluate(c => c instanceof HTMLCanvasElement && c.getContext("webgl2")?.getError());
    expect(error, "No invalid deletes from the previous context generation").toBe(0);
    await expect(surface).toHaveAttribute("data-target", target);
    await expect(surface).toHaveAttribute("data-zoom", zoom);
  }
});

test("graph: restoring from the Index does not apply the last system camera to another place", async ({ page }) => {
  await page.goto(`${root}/${deltaId}`);
  const graph = main(page);
  await graph.getByRole("button", { name: "Index", exact: true }).click();
  await graph.getByRole("link", { name: /^Galaxie :/ }).click();
  await expect(page).toHaveURL(new RegExp(`#sillage/${galaxyOfDelta}$`));
  const extension = await canvas(page).evaluateHandle(c => {
    const ext = c instanceof HTMLCanvasElement && c.getContext("webgl2")?.getExtension("WEBGL_lose_context");
    if (!ext) throw new Error("Cannot exercise WebGL context loss");
    return ext;
  });
  await extension.evaluate(ext => { ext.loseContext(); });
  await expect(graph.getByRole("button", { name: "Index textuel" })).toBeDisabled();
  await extension.evaluate(ext => { ext.restoreContext(); });
  await extension.dispose();
  await graph.getByRole("button", { name: "Vue spatiale" }).click();
  await expect(graph.getByLabel("Grossissement")).toHaveText("6×");
  await expect(graph.getByRole("button", { name: "De profil : dates" })).toBeVisible();
});

test.describe("graph on a touch screen", () => {
  test.use({ hasTouch: true, viewport: { width: 390, height: 844 } });
  test("the single-child group has a named next stop; dragging a star and tapping it create one visit", async ({ page }) => {
    await installSystemProbe(page);
    await page.goto(root);
    const graph = main(page);
    const groups = graph.locator('button[data-kind="group"]:not([data-pin]):visible');
    await expect(groups).toHaveCount(3);
    const group = "groupe-amas-oh-accessibilite-web-jeu-de-donnees-01";
    await graph.locator(`button[data-mark="${group}"]`).tap();
    const clusters = graph.locator('button[data-kind="cluster"]:not([data-pin]):visible');
    await expect(clusters).toHaveCount(1);
    const child = await clusters.getAttribute("data-mark");
    await clusters.tap();
    await expect(page).toHaveURL(new RegExp(`#sillage/${child ?? ""}$`));
    await expect(graph.locator(".graph-address [aria-current]")).toHaveText("Amas de galaxies");

    await page.goto(`${root}/${galaxyOfDelta}`);
    const { id: system, x, y } = await galaxyProjectPoint(page);
    const surface = canvas(page);
    expect(await page.evaluate(p => document.elementFromPoint(p.x, p.y)?.tagName, { x, y })).toBe("CANVAS");
    const before = await cameraAttr(page, "target"), cdp = await page.context().newCDPSession(page);
    async function drag(fromX: number, fromY: number) {
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: fromX, y: fromY }] });
      await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: fromX - 24, y: fromY + 18 }] });
      await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    }
    await drag(x, y);
    await expect(surface).not.toHaveAttribute("data-target", before);
    const dragged = await cameraAttr(page, "target");
    await expect(page).toHaveURL(new RegExp(`#sillage/${galaxyOfDelta}$`));
    await page.touchscreen.tap(x - 24, y + 18);
    await expect(page).toHaveURL(new RegExp(`#sillage/${system}$`));
    await graph.getByRole("button", { name: "Plan des orbites" }).tap();
    await expectSystemOnly(page);
    const plane = await page.evaluate(() => window.atlasFrameProbe?.frame?.pixels);
    const systemTarget = await cameraAttr(page, "target"), box = await surface.boundingBox();
    if (!box) throw new Error("Missing system canvas");
    await drag(box.x + box.width / 2, box.y + box.height / 2);
    await expectSystemOnly(page);
    expect(await cameraAttr(page, "target")).toBe(systemTarget);
    expect(await page.evaluate(() => window.atlasFrameProbe?.frame?.pixels)).not.toEqual(plane);
    await graph.getByRole("button", { name: /Retour/ }).tap();
    await expect(page).toHaveURL(new RegExp(`#sillage/${galaxyOfDelta}$`));
    await expect(surface).toHaveAttribute("data-target", dragged);
    await cdp.detach();
  });
});

declare global {
  interface Window {
    atlasStellarSlice?: { zoom: number; x: number; y: number; z: number; radius: number; phase: number;
      target: number[]; right: number[]; up: number[]; disk: number[] };
  }
}

test("graph: Fonds lisibles dates stay inside their luminous stellar slice while zoom unfolds them", async ({ page }, testInfo) => {
  const galaxy = "amas-oh-archives-accessibles-etude-03";
  const members = data.projects.filter(p => persistedPosition(p.id).community === galaxy)
    .sort((a, b) => a.createdOn.localeCompare(b.createdOn) || a.id.localeCompare(b.id));
  expect(members).toHaveLength(42);
  expect(members[0]?.id).toBe("oh-demarches-observatoire-03");
  expect(members.at(-1)?.id).toBe("oh-demarches-modele-04");
  const centre = {
    x: members.reduce((sum, p) => sum + persistedPosition(p.id).x, 0) / members.length,
    y: members.reduce((sum, p) => sum + persistedPosition(p.id).y, 0) / members.length,
  };
  await page.setViewportSize({ width: 1800, height: 900 });
  await installFrameProbe(page);
  await page.addInitScript(({ x, y }) => {
    // Observe the shipped optical material, without changing any draw or position.
    const prototype = WebGL2RenderingContext.prototype;
    const draw = Object.getOwnPropertyDescriptors(prototype).drawArrays.value;
    if (!draw) throw new Error("Missing WebGL2 draw method");
    prototype.drawArrays = function (mode: number, first: number, count: number) {
      if (mode === this.POINTS && this.canvas instanceof HTMLCanvasElement) {
        const program: unknown = this.getParameter(this.CURRENT_PROGRAM);
        if (program instanceof WebGLProgram) {
          const uniform = (name: string): unknown => {
            const location = this.getUniformLocation(program, name);
            return location === null ? null : this.getUniform(program, location);
          };
          const center = uniform("uCenter"), radius = uniform("uRadius"), phase = uniform("uPhase"), target = uniform("uTarget");
          const right = uniform("uRight"), up = uniform("uUp"), disk = uniform("uDiskFrame");
          if (center instanceof Float32Array && Math.abs((center[0] ?? Infinity) - x) < 1e-5
            && Math.abs((center[1] ?? Infinity) - y) < 1e-5 && typeof radius === "number" && typeof phase === "number"
            && target instanceof Float32Array && right instanceof Float32Array && up instanceof Float32Array) {
            window.atlasStellarSlice = { zoom: Number(this.canvas.dataset.zoom), x: center[0] ?? NaN, y: center[1] ?? NaN,
              z: center[2] ?? NaN, radius, phase, target: Array.from(target), right: Array.from(right),
              up: Array.from(up), disk: disk instanceof Float32Array ? Array.from(disk) : [] };
          }
        }
      }
      draw.call(this, mode, first, count);
    };
  }, centre);
  await page.goto(`${root}/${galaxy}`);
  const graph = main(page), surface = canvas(page);
  await expect(surface).toHaveAttribute("data-zoom", "6");
  await graph.getByRole("button", { name: "De profil : dates" }).click();
  const serial = () => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0);
  const samples = [];
  for (const zoom of [3, 6, 3]) {
    const before = await serial();
    await graph.getByRole("button", {
      name: zoom === 6 ? "Rapprocher le point de vue" : "Éloigner le point de vue", exact: true,
    }).click();
    await expect(surface).toHaveAttribute("data-zoom", String(zoom));
    await expect.poll(serial).toBeGreaterThan(before);
    await expect.poll(() => page.evaluate(() => window.atlasStellarSlice?.zoom)).toBe(zoom);
    const sample = await surface.evaluate((element, rows) => {
      if (!(element instanceof HTMLCanvasElement)) throw new Error("Missing graph canvas");
      const material = window.atlasStellarSlice;
      if (!material) throw new Error("Missing observed galaxy material");
      const zoom = Number(element.dataset.zoom), width = element.clientWidth, height = element.clientHeight;
      const scale = Math.min(width, height) * .39 * zoom;
      const labels = element.parentElement?.querySelector(".graph-labels");
      if (!labels) throw new Error("Missing actual graph marks");
      const seats = rows.map(row => {
        const button = labels.querySelector<HTMLButtonElement>(`button[data-mark="${row.id}"]`);
        if (!button || button.hidden) throw new Error(`Member has no profile seat: ${row.id} at ${String(zoom)}×`);
        const anchor = button.hasAttribute("data-pin") ? button : button.previousElementSibling;
        // Named labels move to avoid collisions. Their preceding anchor stays at
        // the star; the 1px pin is itself seated there. Never measure label text.
        if (!(anchor instanceof HTMLElement)) throw new Error(`Missing anchor: ${row.id}`);
        const transform = new DOMMatrix(anchor.style.transform);
        const sx = transform.m41, sy = transform.m42;
        if (material.disk.length !== 9) throw new Error("Missing physical uDiskFrame for the local stellar slice");
        const [ax = NaN, ay = NaN] = material.disk;
        const nx = material.disk[6] ?? NaN, ny = material.disk[7] ?? NaN, nz = material.disk[8] ?? NaN;
        const dot = (a: number[], b: number[]) => a.reduce((sum, n, i) => sum + n * (b[i] ?? NaN), 0);
        const center = [material.x, material.y, material.z];
        const targetOffset = material.target.map((n, i) => n - (center[i] ?? NaN));
        const h = (sx - width / 2) / scale + dot(targetOffset, material.right);
        const dx = row.x - material.x, dy = row.y - material.y;
        const u = dx * ax + dy * ay;
        const sinInclination = Math.hypot(nx, ny);
        const v = ((-ay * dx + ax * dy) + sinInclination * h) / nz;
        const angle = Math.atan2(v, u) - material.phase * .74;
        // Published XY can extend past the compact disk at distant zoom.
        // The shared profile evaluates those depths at its outer radius.
        const r = Math.min(1.3, Math.hypot(u, v) / material.radius);
        // Measure the stellar layer's half-thickness, independently of point
        // size, bloom, the scene extent or the chronology fit being tested.
        const warp = material.radius * .036 * r * Math.sin(2 * angle + 3 * r + material.phase);
        const halfThickness = material.radius * (.055 + .12 * Math.exp(-5 * r));
        const displacement = h;
        // Up is the observed line of nodes: no reconstruction from an assumed
        // global Y camera, and no collision-shifted label boxes.
        const worldZ = (h - nx * dx - ny * dy) / nz;
        const relative = [row.x - (material.target[0] ?? NaN), row.y - (material.target[1] ?? NaN),
          material.z + worldZ - (material.target[2] ?? NaN)];
        return { id: row.id, date: row.date, displacement, halfThickness, warp,
          overflowPx: (Math.abs(displacement - warp) - halfThickness) * scale,
          yErrorPx: Math.abs(sy - (height / 2 - dot(relative, material.up) * scale)) };
      });
      return { zoom, radius: material.radius, scale, seats };
    }, members.map(p => ({ id: p.id, date: p.createdOn, ...persistedPosition(p.id) })));
    samples.push(sample);
  }
  await testInfo.attach("stellar-slice-seats", { body: JSON.stringify(samples, null, 2), contentType: "application/json" });
  const spans: number[] = [];
  for (const sample of samples) {
    const worst = sample.seats.reduce((a, b) => a.overflowPx > b.overflowPx ? a : b);
    expect.soft(worst.overflowPx,
      `${String(sample.zoom)}× ${worst.id}: seat must be inside local warped luminous thickness (CSS px overflow)`).toBeLessThanOrEqual(.75);
    expect(Math.max(...sample.seats.map(p => p.yErrorPx)), "Profile retains the persisted XY projected on the line of nodes").toBeLessThanOrEqual(.75);
    for (const [i, current] of sample.seats.entries()) {
      const previous = sample.seats[i - 1];
      if (previous) expect(current.displacement + .002 / sample.scale, `${previous.id} precedes ${current.id}`).toBeGreaterThanOrEqual(previous.displacement);
    }
    const span = (sample.seats.at(-1)?.displacement ?? NaN) - (sample.seats[0]?.displacement ?? NaN);
    spans.push(span);
    expect(span * sample.scale, `${String(sample.zoom)}× retains a visible temporal range`).toBeGreaterThan(1);
  }
  const [start = NaN, open = NaN, restored = NaN] = spans;
  expect(open, "Zoom unfolds dates beyond ordinary screen magnification").toBeGreaterThan(start * 1.01);
  expect(restored, "Returning to 3× restores the temporal slice").toBeCloseTo(start, 5);
  await expect(page).toHaveURL(new RegExp(`#sillage/${galaxy}$`));
});

// Greenheck contract: count submitted POINTS, not labels, buffers or LOD metadata.
// The optical run alone normalizes geometry to compare equal-density exposure.
declare global {
  interface Window {
    atlasDecorativeDraw?: { count: number; light: number; calls: number[];
      sampleSource?: "default-composite" | "default-direct"; pixelRadius?: number;
      localBasis?: { right: number[]; up: number[]; back: number[] } };
  }
}

function decorativeFixture(size: number) {
  const galaxies = groupBy(data.projects, p => persistedPosition(p.id).community);
  const entry = [...galaxies].find(([, members]) => members.length === size);
  if (!entry) throw new Error(`Missing ${String(size)}-member galaxy fixture`);
  const [id, members] = entry;
  return { id, members, x: members.reduce((sum, p) => sum + persistedPosition(p.id).x, 0) / size,
    y: members.reduce((sum, p) => sum + persistedPosition(p.id).y, 0) / size };
}

async function installDecorativeDrawProbe(page: Page, size: number, referenceExposure = false) {
  const { x, y } = decorativeFixture(size);
  await page.addInitScript(({ x, y, referenceExposure }) => {
    const prototype = WebGL2RenderingContext.prototype;
    const draw = Object.getOwnPropertyDescriptors(prototype).drawArrays.value;
    if (!draw) throw new Error("Missing WebGL2 drawArrays");
    const capture = (gl: WebGL2RenderingContext, source: "default-composite" | "default-direct") => {
      if (gl.getParameter(gl.READ_FRAMEBUFFER_BINDING) !== null)
        throw new Error("Reference photometry must read the default LDR framebuffer, never the HDR attachment");
      const observed = window.atlasDecorativeDraw;
      if (!observed) throw new Error("Composite has no isolated stellar exposure");
      const pixels = new Uint8Array(gl.drawingBufferWidth * gl.drawingBufferHeight * 4);
      gl.readPixels(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      if (gl.getError() !== gl.NO_ERROR) throw new Error("Default LDR reference readPixels failed");
      let light = 0;
      for (let i = 0; i < pixels.length; i += 4)
        light += .2126 * (pixels[i] ?? 0) + .7152 * (pixels[i + 1] ?? 0) + .0722 * (pixels[i + 2] ?? 0);
      observed.light = light;
      observed.sampleSource = source;
    };
    prototype.drawArrays = function (mode: number, first: number, count: number) {
      const program: unknown = this.getParameter(this.CURRENT_PROGRAM);
      if (referenceExposure && program instanceof WebGLProgram && this.getUniformLocation(program, "uLight") !== null
        && this.getParameter(this.DRAW_FRAMEBUFFER_BINDING) === null && window.atlasDecorativeDraw) {
        // Composite only the isolated stellar HDR attachment onto zero LDR.
        // clearBufferfv does not change clear color, masks, framebuffer bindings
        // or blending state; read before any labels/project stars can be drawn.
        this.clearBufferfv(this.COLOR, 0, new Float32Array(4));
        draw.call(this, mode, first, count);
        capture(this, "default-composite");
        return;
      }
      if (mode !== this.POINTS || !(program instanceof WebGLProgram)) {
        if (!referenceExposure) draw.call(this, mode, first, count);
        return;
      }
      const centerLocation = this.getUniformLocation(program, "uCenter");
      const center: unknown = centerLocation && this.getUniform(program, centerLocation);
      if (!(center instanceof Float32Array) || Math.abs((center[0] ?? Infinity) - x) > 1e-5
        || Math.abs((center[1] ?? Infinity) - y) > 1e-5) {
        if (!referenceExposure) draw.call(this, mode, first, count);
        return;
      }
      const observed = window.atlasDecorativeDraw ??= { count: 0, light: 0, calls: [] };
      if (!observed.calls.includes(count)) observed.calls.push(count);
      if (referenceExposure && this.getUniformLocation(program, "uCloudMap") !== null) return;
      const radiusLocation = this.getUniformLocation(program, "uRadius");
      const phaseLocation = this.getUniformLocation(program, "uPhase");
      const targetLocation = this.getUniformLocation(program, "uTarget");
      const pixelRadiusLocation = this.getUniformLocation(program, "uPixelRadius");
      const diskLocation = this.getUniformLocation(program, "uDiskFrame");
      const disk: unknown = diskLocation && this.getUniform(program, diskLocation);
      if (referenceExposure) {
        const physical = disk instanceof Float32Array ? Array.from(disk) : [1, 0, 0, 0, 1, 0, 0, 0, 1];
        const local = (name: string) => {
          const location = this.getUniformLocation(program, name);
          const value: unknown = location === null ? null : this.getUniform(program, location);
          if (!(value instanceof Float32Array)) throw new Error(`Missing actual camera basis ${name}`);
          return [0, 3, 6].map(offset => value.reduce((sum, n, i) => sum + n * (physical[offset + i] ?? NaN), 0));
        };
        observed.localBasis = { right: local("uRight"), up: local("uUp"), back: local("uBack") };
      }
      const radius: unknown = radiusLocation && this.getUniform(program, radiusLocation);
      const phase: unknown = phaseLocation && this.getUniform(program, phaseLocation);
      const target: unknown = targetLocation && this.getUniform(program, targetLocation);
      const pixelRadius: unknown = pixelRadiusLocation && this.getUniform(program, pixelRadiusLocation);
      const normalized = referenceExposure && typeof radius === "number" && typeof phase === "number"
        && target instanceof Float32Array;
      if (normalized) {
        // Same center, physical radius, phase, viewport and zoom: only the
        // shipped per-galaxy optical energy and stellar draw remain variable.
        this.uniform3fv(centerLocation, target);
        this.uniform1f(radiusLocation, .12);
        this.uniform1f(phaseLocation, 0);
        if (!(this.canvas instanceof HTMLCanvasElement)) throw new Error("Reference exposure requires the scene canvas");
        observed.pixelRadius = .12 * .39 * Math.min(this.canvas.clientWidth, this.canvas.clientHeight) * 6 * devicePixelRatio;
        if (typeof pixelRadius === "number") this.uniform1f(pixelRadiusLocation, observed.pixelRadius);
        this.clearBufferfv(this.COLOR, 0, new Float32Array(4));
      }
      try {
        draw.call(this, mode, first, count);
        observed.count = Math.max(observed.count, count);
        if (normalized) {
          // Older named baselines draw directly to default; HDR versions are
          // sampled only when their real composite reaches default above.
          if (this.getParameter(this.DRAW_FRAMEBUFFER_BINDING) === null) capture(this, "default-direct");
        }
      } finally {
        if (normalized) {
          this.uniform3fv(centerLocation, center);
          this.uniform1f(radiusLocation, radius);
          this.uniform1f(phaseLocation, phase);
          if (typeof pixelRadius === "number") this.uniform1f(pixelRadiusLocation, pixelRadius);
        }
      }
    };
    if (referenceExposure) {
      prototype.drawArraysInstanced = () => { /* Keep envelopes and project geometry out of the reference exposure. */ };
    }
  }, { x, y, referenceExposure });
}

for (const [size, expected] of [[9, 450_000], [13, 650_000], [26, 1_000_000], [43, 1_000_000]] as const) {
  test(`graph: Greenheck ${String(size)} members submit ${String(expected)} decorative POINTS without new project targets`, async ({ page }, testInfo) => {
    const fixture = decorativeFixture(size);
    await installDecorativeDrawProbe(page, size);
    await page.goto(`${root}/${fixture.id}`);
    await expect(canvas(page)).toHaveAttribute("data-zoom", /^[1-9]\d*(?:\.\d+)?$/);
    await expect.poll(() => page.evaluate(() => window.atlasDecorativeDraw?.count ?? 0)).toBeGreaterThan(0);
    const observed = await page.evaluate(() => window.atlasDecorativeDraw);
    await testInfo.attach("natural-galaxy-drawArrays-POINTS", { body: JSON.stringify({ size, expected, observed }),
      contentType: "application/json" });
    expect.soft(observed?.count, "Largest actual centered-galaxy POINTS submission, excluding the smaller cloud draw").toBe(expected);
    const targets = await main(page).locator("button[data-mark]").evaluateAll(nodes =>
      nodes.map(node => node.getAttribute("data-mark") ?? ""));
    const knownTargets = new Set([...data.projects.map(p => p.id), ...Object.keys(published.galaxyClusters),
      ...Object.values(published.galaxyClusters), ...Object.values(published.communityGroups)]);
    expect(targets.filter(id => data.projects.some(p => p.id === id)).length, "The real galaxy retains its source project targets").toBeGreaterThan(0);
    expect(targets.filter(id => !knownTargets.has(id)), "Decorative particles never become project targets").toEqual([]);
    await expect(page).toHaveURL(new RegExp(`#sillage/${fixture.id}$`));
  });
}

test("graph: Greenheck capped 43-member light exceeds capped 26-member light at equal reference density", async ({ page }, testInfo) => {
  const exposures = [];
  for (const size of [26, 43]) {
    // Each navigation gets just one probe, avoiding nested draw interception.
    const reference = await page.context().newPage();
    try {
      await reference.setViewportSize({ width: 900, height: 900 });
      await installDecorativeDrawProbe(reference, size, true);
      await reference.goto(`${process.env.ATLAS_REFERENCE_BASELINE ?? "/"}${root}/${decorativeFixture(size).id}`);
      await expect(canvas(reference)).toHaveAttribute("data-zoom", "6");
      await main(reference).getByRole("button", { name: "De profil : dates", exact: true }).click();
      await expect.poll(() => reference.evaluate(() => window.atlasDecorativeDraw?.localBasis?.right[2] ?? 0)).toBeCloseTo(1, 5);
      const box = await canvas(reference).boundingBox();
      if (!box) throw new Error("Missing physical reference orbit surface");
      const x = box.x + box.width * .35, y = box.y + box.height * .6;
      expect(await reference.evaluate(p => document.elementFromPoint(p.x, p.y)?.tagName, { x, y })).toBe("CANVAS");
      await reference.evaluate(() => { if (window.atlasDecorativeDraw) window.atlasDecorativeDraw.light = 0; });
      await reference.keyboard.down("Shift");
      try {
        await reference.mouse.move(x, y);
        await reference.mouse.down();
        await reference.mouse.move(x + 210, y, { steps: 7 });
      } finally {
        await reference.mouse.up();
        await reference.keyboard.up("Shift");
      }
      await reference.evaluate(() => new Promise<void>(resolve => { requestAnimationFrame(() => { requestAnimationFrame(() => { resolve(); }); }); }));
      await expect.poll(() => reference.evaluate(() => window.atlasDecorativeDraw?.localBasis?.right[2] ?? 1)).toBeLessThan(.95);
      await expect.poll(() => reference.evaluate(() => window.atlasDecorativeDraw?.light ?? 0)).toBeGreaterThan(0);
      exposures.push({ size, ...await reference.evaluate(() => window.atlasDecorativeDraw) });
    } finally {
      await reference.close();
    }
  }
  await testInfo.attach("equal-density-rendered-exposure", { body: JSON.stringify(exposures), contentType: "application/json" });
  for (const exposure of exposures) expect.soft(exposure.count, "Both reference exposures are capped at one million actual stars").toBe(1_000_000);
  const first = exposures[0]?.localBasis, second = exposures[1]?.localBasis;
  expect(first, "First exposure records the actual disk-relative view").toBeDefined();
  expect(second, "Second exposure records the actual disk-relative view").toBeDefined();
  for (const axis of ["right", "up", "back"] as const) {
    expect(first?.[axis]).toHaveLength(3);
    expect(second?.[axis]).toHaveLength(3);
    first?.[axis].forEach((n, i) => {
      expect(n, `Equal physical reference view: ${axis}[${String(i)}]`).toBeCloseTo(second?.[axis][i] ?? NaN, 5);
    });
  }
  expect(exposures[1]?.light ?? 0, "Membership still increases rendered luminance above the count cap")
    .toBeGreaterThan((exposures[0]?.light ?? Infinity) * 1.01);
});

type PhysicalDraw = { center: number[]; disk: number[]; right: number[]; up: number[]; count: number; zoom: number;
  radius: number; pixelsPerWorld: number; screenCenter: number[] };
declare global {
  interface Window {
    atlasRelief?: { camera?: { right: number[]; up: number[] }; xy?: number[][];
      draws: Record<string, PhysicalDraw> };
  }
}

// Read actual submitted geometry/uniforms, never the scene builder's output.
// The observer does not replace draws, advance time or reduce point counts.
async function installReliefProbe(page: Page) {
  await page.addInitScript(() => {
    window.atlasRelief = { draws: {} };
    const prototype = WebGL2RenderingContext.prototype;
    const draw = Object.getOwnPropertyDescriptors(prototype).drawArrays.value;
    if (!draw) throw new Error("Missing native drawArrays");
    prototype.drawArrays = function (mode: number, first: number, count: number) {
      const observed = window.atlasRelief, program: unknown = this.getParameter(this.CURRENT_PROGRAM);
      if (observed && program instanceof WebGLProgram) {
        const array = (name: string): number[] => {
          const at = this.getUniformLocation(program, name);
          const value: unknown = at === null ? null : this.getUniform(program, at);
          return value instanceof Float32Array ? Array.from(value) : [];
        };
        const right = array("uRight"), up = array("uUp"), center = array("uCenter");
        const graphRight = array("right"), graphUp = array("up");
        if (graphRight.length === 3) observed.camera = { right: graphRight, up: graphUp };
        if (mode === this.POINTS && center.length === 3) {
          const scalar = (name: string) => {
            const at = this.getUniformLocation(program, name);
            return at === null ? NaN : Number(this.getUniform(program, at));
          };
          const target = array("uTarget"), back = array("uBack"), q = center.map((v, i) => v - (target[i] ?? NaN));
          const dot = (axis: number[]) => q.reduce((sum, v, i) => sum + v * (axis[i] ?? NaN), 0);
          const depth = scalar("uOrthographic") > .5 ? scalar("uDistance") : scalar("uDistance") - dot(back);
          const width = this.canvas instanceof HTMLCanvasElement ? this.canvas.clientWidth : NaN;
          const height = this.canvas instanceof HTMLCanvasElement ? this.canvas.clientHeight : NaN;
          const pixelsPerWorld = .5 * height * scalar("uFocal") / depth;
          const kind = this.getUniformLocation(program, "uCloudMap") === null ? "stars" : "cloud";
          observed.draws[`${(center[0] ?? NaN).toFixed(5)},${(center[1] ?? NaN).toFixed(5)}:${kind}`] =
            { center, disk: array("uDiskFrame"), right, up, count,
              radius: scalar("uRadius"), pixelsPerWorld,
              screenCenter: [width / 2 + dot(right) * pixelsPerWorld, height / 2 - dot(up) * pixelsPerWorld],
              zoom: this.canvas instanceof HTMLCanvasElement ? Number(this.canvas.dataset.zoom) : NaN };
        }
        if (mode === this.POINTS && count === 500 && !observed.xy && graphRight.length === 3) {
          const index = this.getAttribLocation(program, "position");
          if (index >= 0) {
            const buffer: unknown = this.getVertexAttrib(index, this.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING);
            const stride = Number(this.getVertexAttrib(index, this.VERTEX_ATTRIB_ARRAY_STRIDE)) || 12;
            const offset = this.getVertexAttribOffset(index, this.VERTEX_ATTRIB_ARRAY_POINTER);
            const previous: unknown = this.getParameter(this.ARRAY_BUFFER_BINDING);
            if (buffer instanceof WebGLBuffer) {
              this.bindBuffer(this.ARRAY_BUFFER, buffer);
              const bytes = new Float32Array((499 * stride + 12) / 4);
              this.getBufferSubData(this.ARRAY_BUFFER, offset, bytes);
              observed.xy = Array.from({ length: 500 }, (_, i) => [bytes[i * stride / 4] ?? NaN, bytes[i * stride / 4 + 1] ?? NaN]);
              this.bindBuffer(this.ARRAY_BUFFER, previous instanceof WebGLBuffer ? previous : null);
            }
          }
        }
      }
      draw.call(this, mode, first, count);
    };
  });
}

async function physicalDraw(page: Page, size: number, kind: "stars" | "cloud") {
  const { x, y } = decorativeFixture(size), key = `${x.toFixed(5)},${y.toFixed(5)}:${kind}`;
  await expect.poll(() => page.evaluate(key => window.atlasRelief?.draws[key]?.count ?? 0, key)).toBeGreaterThan(0);
  const draw = await page.evaluate(key => window.atlasRelief?.draws[key], key);
  if (!draw) throw new Error(`Missing actual ${kind} draw for ${String(size)} members`);
  return draw;
}

async function profileSeats(page: Page, ids: string[]) {
  await main(page).getByRole("button", { name: "De profil : dates", exact: true }).click();
  await expect.poll(() => page.evaluate(() => window.atlasRelief?.camera?.right[2] ?? 0)).toBeCloseTo(1, 5);
  const up = await page.evaluate(() => window.atlasRelief?.camera?.up ?? []);
  expect(up, "Every open macro region uses the global profile up axis").toHaveLength(3);
  up.forEach((n, i) => { expect(n).toBeCloseTo(i === 1 ? 1 : 0, 5); });
  return canvas(page).evaluate((surface, ids) => {
    if (!(surface instanceof HTMLCanvasElement)) throw new Error("Missing macro canvas");
    const scale = Math.min(surface.clientWidth, surface.clientHeight) * .39 * Number(surface.dataset.zoom);
    return ids.map(id => {
      const button = document.querySelector<HTMLButtonElement>(`.graph-labels button[data-mark="${id}"]`);
      if (!button || button.hidden) throw new Error(`Missing actual macro seat: ${id}`);
      const anchor = button.hasAttribute("data-pin") ? button : button.previousElementSibling;
      if (!(anchor instanceof HTMLElement)) throw new Error(`Missing macro anchor: ${id}`);
      const { m41: x, m42: y } = new DOMMatrix(anchor.style.transform);
      return { id, depth: (x - surface.clientWidth / 2) / scale,
        inside: x >= 0 && x <= surface.clientWidth && y >= 0 && y <= surface.clientHeight };
    });
  }, ids);
}

function fixtureMedian(values: readonly number[]) {
  const sorted = [...values].sort((a, b) => a - b);
  if (!sorted.length) throw new Error("Missing dated acceptance fixture");
  return ((sorted[Math.floor((sorted.length - 1) / 2)] ?? NaN) + (sorted[Math.floor(sorted.length / 2)] ?? NaN)) / 2;
}

// Spacing contract: untouched public entries, not a fitted/test-only camera.
function spacingBranches() {
  const clusters = groupBy(Object.entries(published.galaxyClusters), ([, id]) => id);
  const groups = groupBy(Object.entries(published.galaxyClusters), ([galaxy]) =>
    (published.communityGroups as Readonly<Record<string, string>>)[galaxy] ?? "");
  return [
    { kind: "universe", id: "", children: [...groups.keys()] },
    ...[...groups].map(([id, entries]) => ({ kind: "group", id, children: [...new Set(entries.map(([, cluster]) => cluster))] })),
    ...[...clusters].map(([id, entries]) => ({ kind: "cluster", id, children: entries.map(([galaxy]) => galaxy) })),
  ];
}

async function entryTargets(page: Page, ids: string[]) {
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await expect(canvas(page)).toHaveAttribute("data-zoom", /.+/);
  // Labels are placed by the scheduled render, after canvas setup attributes.
  await page.evaluate(() => new Promise<void>(resolve => {
    requestAnimationFrame(() => { requestAnimationFrame(() => { resolve(); }); });
  }));
  return canvas(page).evaluate((surface, ids) => {
    const bounds = surface.getBoundingClientRect();
    return ids.map(id => {
      const button = document.querySelector<HTMLButtonElement>(`.graph-labels button[data-mark="${id}"]:not([data-pin])`);
      const anchor = button?.previousElementSibling;
      if (!button || !(anchor instanceof HTMLElement)) return { id, x: NaN, y: NaN, label: null,
        width: 0, height: 0, centreInside: false, labelInside: false, reachable: false };
      const { m41: x, m42: y } = new DOMMatrix(anchor.style.transform), box = button.getBoundingClientRect();
      const cx = box.x + box.width / 2, cy = box.y + box.height / 2;
      const hit = document.elementFromPoint(cx, cy);
      return { id, x, y, label: button.textContent, width: box.width, height: box.height,
        centreInside: x >= 0 && x <= bounds.width && y >= 0 && y <= bounds.height,
        labelInside: box.left >= Math.max(0, bounds.left) && box.right <= Math.min(innerWidth, bounds.right)
          && box.top >= Math.max(0, bounds.top) && box.bottom <= Math.min(innerHeight, bounds.bottom),
        reachable: !button.hidden && !button.disabled && !!hit && (hit === button || button.contains(hit)) };
    });
  }, ids);
}

for (const viewport of [{ width: 1440, height: 900 }, { width: 390, height: 844 }, { width: 320, height: 740 }]) {
  test(`graph spacing: every direct child is on screen and tappable at ${String(viewport.width)}`, async ({ page }, testInfo) => {
    test.setTimeout(90_000);
    await page.setViewportSize(viewport);
    const evidence = [];
    for (const branch of spacingBranches()) {
      await page.goto(`${root}${branch.id ? `/${branch.id}` : ""}`);
      const targets = await entryTargets(page, branch.children);
      evidence.push({ branch: branch.id || "universe", targets });
      if (branch.kind === "group" && targets.length >= 3) {
        const shortSide = await canvas(page).evaluate(el => Math.min(el.clientWidth, el.clientHeight));
        const distances = targets.flatMap((p, i) => targets.slice(i + 1).map(q => Math.hypot(p.x - q.x, p.y - q.y)));
        expect.soft(Math.max(...distances) / shortSide, `${branch.id}: three stops read as a spread-out group`).toBeGreaterThan(.55);
      }
      for (const target of targets) {
        const context = `${branch.id || "universe"} → ${target.id}`;
        expect.soft(target.centreInside, `${context}: actual centre fits untouched entry`).toBe(true);
        expect.soft(target.labelInside, `${context}: entire native label fits`).toBe(true);
        expect.soft(target.reachable, `${context}: native label receives input`).toBe(true);
        expect.soft(target.label?.trim(), `${context}: named native target`).toBeTruthy();
        expect.soft(Math.min(target.width, target.height), `${context}: minimum tap target`).toBeGreaterThanOrEqual(24);
      }
    }
    await testInfo.attach("untouched-entry-targets", { body: JSON.stringify(evidence), contentType: "application/json" });
    expect(evidence).toHaveLength(10);
  });
}

test("graph spacing: narrow keyboard visits both Lisières galaxies and Return restores the prior visit without panning", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const cluster = "archipel-amas-oh-capteurs-citoyens-jeu-de-donnees-02";
  const children = spacingBranches().find(branch => branch.id === cluster)?.children;
  expect(children, "The real Lisières branch has two galaxies").toHaveLength(2);
  await page.goto(`${root}/${cluster}`);
  const before = { target: await cameraAttr(page, "target"), zoom: await cameraAttr(page, "zoom") };
  for (const child of children ?? []) {
    const label = main(page).locator(`button[data-mark="${child}"]:not([data-pin])`);
    await expect(label).toBeInViewport({ ratio: 1 });
    await label.focus();
    await expect(label).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(new RegExp(`#sillage/${child}$`));
    await expect(main(page).getByRole("heading", { level: 1 })).toBeVisible();
    const back = main(page).getByRole("button", { name: /Retour/ });
    await back.focus();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(new RegExp(`#sillage/${cluster}$`));
    await expect(canvas(page)).toHaveAttribute("data-target", before.target);
    await expect(canvas(page)).toHaveAttribute("data-zoom", before.zoom);
  }
});

test("graph spacing: untouched cluster siblings have clearance between submitted compact cores", async ({ page }, testInfo) => {
  test.setTimeout(90_000);
  await installReliefProbe(page);
  const evidence = [];
  for (const branch of spacingBranches().filter(branch => branch.kind === "cluster")) {
    await page.goto(`${root}/${branch.id}`);
    const seats = await entryTargets(page, branch.children);
    await expect.poll(() => page.evaluate(() => Object.keys(window.atlasRelief?.draws ?? {}).length)).toBeGreaterThan(0);
    const draws = await page.evaluate(() => window.atlasRelief?.draws ?? {});
    const cores = seats.map(seat => {
      const members = data.projects.filter(p => persistedPosition(p.id).community === seat.id);
      const x = members.reduce((sum, p) => sum + persistedPosition(p.id).x, 0) / members.length;
      const y = members.reduce((sum, p) => sum + persistedPosition(p.id).y, 0) / members.length;
      const draw = Object.values(draws).find(d => Math.hypot((d.center[0] ?? NaN) - x, (d.center[1] ?? NaN) - y) < 1e-4);
      expect(draw, `${seat.id}: actual sibling GPU submission`).toBeDefined();
      const radius = (draw?.radius ?? NaN) * (draw?.pixelsPerWorld ?? NaN);
      expect(radius, `${seat.id}: physical radius projected into CSS pixels`).toBeGreaterThan(0);
      const [xScreen = NaN, yScreen = NaN] = draw?.screenCenter ?? [];
      expect(Math.hypot(xScreen - seat.x, yScreen - seat.y), `${seat.id}: native anchor agrees with submitted GPU centre`).toBeLessThan(1);
      return { ...seat, x: xScreen, y: yScreen, radius, center: draw?.center };
    });
    const pairs = cores.flatMap((a, i) => cores.slice(i + 1).map(b => ({
      a: a.id, b: b.id, distance: Math.hypot(a.x - b.x, a.y - b.y), radii: a.radius + b.radius,
      ratio: Math.hypot(a.x - b.x, a.y - b.y) / (a.radius + b.radius),
    })));
    evidence.push({ branch: branch.id, cores, pairs });
    for (const pair of pairs) expect.soft(pair.ratio, `${branch.id}: ${pair.a} / ${pair.b} compact-core clearance`).toBeGreaterThanOrEqual(1.4);
  }
  await testInfo.attach("submitted-compact-core-clearance", { body: JSON.stringify(evidence), contentType: "application/json" });
  expect(evidence).toHaveLength(6);
});

// README's historical date contract gives each galaxy one vote, regardless
// of its membership count. Derive dates from records, not production depths.
function fixtureRegionDates() {
  const galaxies = groupBy(data.projects, p => persistedPosition(p.id).community);
  const galaxyDates = new Map([...galaxies].map(([id, members]) =>
    [id, fixtureMedian(members.map(p => Date.parse(p.createdOn)))] as const));
  const dates = new Map(galaxyDates);
  for (const membership of [published.communityGroups, published.galaxyClusters]) {
    for (const [region, entries] of groupBy(Object.entries(membership), ([, region]) => region)) {
      dates.set(region, fixtureMedian(entries.map(([galaxy]) => {
        const date = galaxyDates.get(galaxy);
        if (date === undefined) throw new Error(`Missing galaxy date: ${galaxy}`);
        return date;
      })));
    }
  }
  return dates;
}

// Relief contract: every macro branch participates, including both groups
// with multiple clusters and all six clusters' galaxy children.
test("graph: relief separates all groups, sibling clusters and galaxies in global profile", async ({ page }, testInfo) => {
  test.setTimeout(90_000);
  await installReliefProbe(page);
  await page.goto(root);
  const groupIds = [...new Set(Object.values(published.communityGroups))];
  const observations = [{ level: "groups", minimum: 1, seats: await profileSeats(page, groupIds) }];
  const clusterGroups = groupBy(Object.entries(published.galaxyClusters), ([galaxy]) =>
    (published.communityGroups as Readonly<Record<string, string>>)[galaxy] ?? "");
  for (const [group, galaxies] of clusterGroups) {
    const siblings = [...new Set(galaxies.map(([, cluster]) => cluster))];
    if (siblings.length < 2) continue;
    await page.goto(`${root}/${group}`);
    observations.push({ level: group, minimum: .45, seats: await profileSeats(page, siblings) });
  }
  const clusters = groupBy(Object.entries(published.galaxyClusters), ([, cluster]) => cluster);
  expect(clusters.size, "All six published clusters are exercised").toBe(6);
  for (const [cluster, children] of clusters) {
    expect(children.length, `${cluster}: genuine galaxy siblings`).toBeGreaterThan(1);
    await page.goto(`${root}/${cluster}`);
    observations.push({ level: cluster, minimum: .20, seats: await profileSeats(page, children.map(([galaxy]) => galaxy)) });
  }
  await testInfo.attach("global-profile-macro-seats", { body: JSON.stringify(observations), contentType: "application/json" });
  expect(observations).toHaveLength(9);
  const dates = fixtureRegionDates();
  for (const { level, minimum, seats } of observations) {
    const depths = seats.map(p => p.depth);
    expect.soft(Math.max(...depths) - Math.min(...depths), `${level}: substantial world depth`).toBeGreaterThanOrEqual(minimum);
    expect.soft(seats.every(p => p.inside), `${level}: every branch remains navigable within the framed canvas`).toBe(true);
    for (const seat of seats) expect(dates.has(seat.id), `Known dated fixture: ${seat.id}`).toBe(true);
    const ordered = [...seats].sort((a, b) => (dates.get(a.id) ?? NaN) - (dates.get(b.id) ?? NaN));
    for (let i = 1; i < ordered.length; i++)
      expect.soft(ordered[i]?.depth, `${level}: median dates run left to right`).toBeGreaterThanOrEqual((ordered[i - 1]?.depth ?? NaN) - 1e-5);
  }
});

test("graph: relief keeps all 500 topic XY addresses and starts the macro camera obliquely", async ({ page }, testInfo) => {
  await installReliefProbe(page);
  await page.goto(root);
  await expect.poll(() => page.evaluate(() => window.atlasRelief?.xy?.length ?? 0)).toBe(500);
  const initial = await page.evaluate(() => window.atlasRelief?.camera);
  await testInfo.attach("initial-world-camera", { body: JSON.stringify(initial), contentType: "application/json" });
  expect.soft(Math.hypot(initial?.right[2] ?? 0, initial?.up[2] ?? 0), "Default macro is visibly oblique, not global XY").toBeGreaterThan(.1);
  expect.soft(Math.hypot(initial?.right[2] ?? 0, initial?.up[2] ?? 0), "Default macro is mild, not edge-on").toBeLessThan(.8);
  await main(page).getByRole("button", { name: "De face : sujets", exact: true }).click();
  await expect.poll(() => page.evaluate(() => {
    const right = window.atlasRelief?.camera?.right ?? [];
    return Math.hypot((right[0] ?? NaN) - 1, right[1] ?? NaN, right[2] ?? NaN);
  })).toBeLessThan(1e-6);
  const faceUp = await page.evaluate(() => window.atlasRelief?.camera?.up ?? []);
  faceUp.forEach((n, i) => { expect(n).toBeCloseTo(i === 1 ? 1 : 0, 6); });
  const xy = await page.evaluate(() => window.atlasRelief?.xy ?? []);
  const key = (point: number[]) => point.map(n => n.toFixed(5)).join(",");
  expect(xy.map(key).sort(), "Actual submitted project positions retain the entire published XY address set")
    .toEqual(data.projects.map(p => { const { x, y } = persistedPosition(p.id); return key([Math.fround(x), Math.fround(y)]); }).sort());
});

test("graph: relief galaxy frames are physical, diverse and stable across camera zoom and reload", async ({ page }, testInfo) => {
  test.setTimeout(120_000);
  await installReliefProbe(page);
  const normals: number[][] = [], evidence = [];
  for (const size of [9, 13, 26, 42, 43]) {
    const fixture = decorativeFixture(size);
    await page.goto(`${root}/${fixture.id}`);
    const stars = await physicalDraw(page, size, "stars"), cloud = await physicalDraw(page, size, "cloud");
    evidence.push({ size, stars, cloud });
    expect.soft(stars.count, "Physical geometry samples keep the natural decorative POINTS count").toBe(Math.min(1_000_000, size * 50_000));
    expect.soft(stars.disk, `${fixture.id}: stars bind physical column-major uDiskFrame`).toHaveLength(9);
    expect.soft(cloud.disk, `${fixture.id}: clouds share the stellar frame`).toEqual(stars.disk);
    if (stars.disk.length !== 9) continue; // Missing frame already fails; retain all baseline evidence.
    const axes = [stars.disk.slice(0, 3), stars.disk.slice(3, 6), stars.disk.slice(6, 9)];
    for (const [i, axis] of axes.entries()) {
      expect.soft(Math.hypot(...axis), `${fixture.id}: unit axis ${String(i)}`).toBeCloseTo(1, 5);
      for (const other of axes.slice(i + 1))
        expect.soft(axis.reduce((sum, n, j) => sum + n * (other[j] ?? NaN), 0)).toBeCloseTo(0, 5);
    }
    const [x = [], y = [], normal = []] = axes;
    expect.soft(x[2], "Line of nodes lies in global XY").toBeCloseTo(0, 5);
    const cross = [(x[1] ?? NaN) * (y[2] ?? NaN) - (x[2] ?? NaN) * (y[1] ?? NaN),
      (x[2] ?? NaN) * (y[0] ?? NaN) - (x[0] ?? NaN) * (y[2] ?? NaN),
      (x[0] ?? NaN) * (y[1] ?? NaN) - (x[1] ?? NaN) * (y[0] ?? NaN)];
    cross.forEach((n, i) => { expect.soft(n, "Right-handed physical frame").toBeCloseTo(normal[i] ?? NaN, 5); });
    expect.soft(Math.hypot(normal[0] ?? 0, normal[1] ?? 0), "Each sampled galaxy is genuinely inclined").toBeGreaterThan(.15);
    expect.soft(normal[2], "Local profile remains invertible").toBeGreaterThan(0);
    normals.push(normal);
    await main(page).getByRole("button", { name: "De profil : dates", exact: true }).click();
    expect((await physicalDraw(page, size, "stars")).right).toHaveLength(3);
    await expect.poll(async () => {
      const { right } = await physicalDraw(page, size, "stars");
      return Math.hypot(...right.map((n, i) => n - (normal[i] ?? NaN)));
    }).toBeLessThan(1e-6);
    (await physicalDraw(page, size, "stars")).up.forEach((n, i) => { expect(n).toBeCloseTo(x[i] ?? NaN, 5); });
    await main(page).getByRole("button", { name: "Rapprocher le point de vue", exact: true }).click();
    const zoom = Number(await cameraAttr(page, "zoom"));
    await expect.poll(async () => (await physicalDraw(page, size, "stars")).zoom).toBe(zoom);
    expect((await physicalDraw(page, size, "stars")).disk).toEqual(stars.disk);
    await page.reload();
    expect((await physicalDraw(page, size, "stars")).disk).toEqual(stars.disk);
    expect((await physicalDraw(page, size, "cloud")).disk).toEqual(stars.disk);
    await page.goto(`${root}/${fixture.id}`);
    await main(page).getByRole("button", { name: "De face : sujets", exact: true }).click();
    const direct = await physicalDraw(page, size, "stars");
    direct.right.forEach((n, i) => { expect(n, "Galaxy map retains global topic face").toBeCloseTo(i === 0 ? 1 : 0, 5); });
    direct.up.forEach((n, i) => { expect(n).toBeCloseTo(i === 1 ? 1 : 0, 5); });
    await main(page).getByRole("button", { name: "De profil : dates", exact: true }).click();
    await expect.poll(async () => {
      const { right } = await physicalDraw(page, size, "stars");
      return Math.hypot(...right.map((n, i) => n - (normal[i] ?? NaN)));
    }).toBeLessThan(1e-6);
    (await physicalDraw(page, size, "stars")).up.forEach((n, i) => { expect(n).toBeCloseTo(x[i] ?? NaN, 5); });
    await expect(page).toHaveURL(new RegExp(`#sillage/${fixture.id}$`));
  }
  await testInfo.attach("physical-galaxy-frames", { body: JSON.stringify(evidence), contentType: "application/json" });
  expect(normals).toHaveLength(5);
  const distances = normals.flatMap(a => normals.map(b => Math.hypot(...a.map((n, i) => n - (b[i] ?? NaN)))));
  expect(Math.max(...distances), "Different IDs produce substantial normal diversity, not in-plane rotation").toBeGreaterThan(.4);
  expect(new Set(normals.map(n => n.map(v => v.toFixed(3)).join(","))).size).toBe(5);
});

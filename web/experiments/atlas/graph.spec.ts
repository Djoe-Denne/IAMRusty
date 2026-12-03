import { expect, test, type Page } from "@playwright/test";
import published from "./graph/layout.json" with { type: "json" };
import data from "./graph/oud-hive-atlas-500-projets.json" with { type: "json" };
import { installFrameProbe } from "./frame-probe";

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
async function cameraAttr(page: Page, name: "target" | "zoom") {
  const value = await canvas(page).getAttribute(`data-${name}`);
  if (!value) throw new Error(`Missing camera ${name}`);
  return value;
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

// G-1: computed communities are the overview; manipulating the camera is not
// a visit. Catches the old catalogue, a decorative zoom button and drag-clicks.
test("graph: community overview zooms and pans without opening a visit", async ({ page }) => {
  await page.goto(root);
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await expect(canvas(page)).toBeVisible();
  const marks = main(page).locator("button[data-mark]:visible");
  await expect.poll(() => marks.count()).toBeGreaterThan(1);
  const ids = await marks.evaluateAll(nodes => nodes.map(node => node.getAttribute("data-mark")));
  expect(ids.every(id => id?.startsWith("amas-")), "overview labels are computed communities, not old subject domains").toBe(true);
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

// G-2: a native Index search selects the actual imported project, focuses its
// persisted XY, and both forms of Back restore the free overview camera.
test("graph: Index search opens the real project and Back restores the camera", async ({ page }) => {
  await page.goto(root);
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await main(page).getByRole("button", { name: "Rapprocher le point de vue", exact: true }).click();
  const previousTarget = await cameraAttr(page, "target"), previousZoom = await cameraAttr(page, "zoom");
  await main(page).getByRole("button", { name: "Index", exact: true }).click();
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await expect(main(page).getByRole("button", { name: /Vue spatiale/ })).toBeVisible();
  await searchDelta(page);
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  const position = persistedPosition(deltaId);
  await expect(canvas(page)).toHaveAttribute("data-target", new RegExp(
    `^\\[${String(position.x).replace(".", "\\.")},${String(position.y).replace(".", "\\.")},`));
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
  await page.goto("/?continu#sillage");
  await page.getByRole("link", { name: /500 projets/ }).click();
  await expect(main(page)).toHaveAttribute("data-mode", "scene");
  await expect(page).toHaveURL(/[?&]fonds=graphe/);
  const mark = main(page).locator('button[data-mark^="amas-"]:visible').first();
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
  // A real, high-weight edge in the supplied dataset, not a generated example.
  const neighbourId = "oh-eaux-cotieres-observatoire-03";
  const neighbour = data.projects.find(project => project.id === neighbourId);
  if (!neighbour) throw new Error(`Neighbour fixture missing: ${neighbourId}`);
  await main(page).getByRole("link", { name: new RegExp(neighbour.title) }).click();
  await expect(page).toHaveURL(new RegExp(`#sillage/${neighbourId}$`));
  await expect(main(page).getByRole("heading", { name: neighbour.title, exact: true, level: 1 })).toBeVisible();
  await expect(main(page).getByText(neighbour.description, { exact: true })).toBeVisible();
  await page.reload();
  await expect(main(page).getByRole("heading", { name: neighbour.title, exact: true, level: 1 })).toBeVisible();
});

test("graph: a narrow Index opens the community member list directly and keeps its map label legible", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(root);
  const graph = main(page), name = "Eaux côtières · Sons comparables";
  await graph.getByRole("button", { name: "Index", exact: true }).click();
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
  await searchDelta(page);
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await page.goBack();
  await expect(page).toHaveURL(/#sillage$/);
  await expect(main(page)).toHaveAttribute("data-mode", "index");
  await expect(main(page).getByRole("searchbox", { name: "Rechercher un projet", exact: true })).toBeVisible();
});

test("graph: clicking the overview density opens a community before an individual project", async ({ page }) => {
  await installFrameProbe(page);
  await page.goto(root);
  await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(0);
  // Use real framebuffer light and the actual event target, not a label, a
  // test-only pick API, or a duplicate implementation of the projection.
  const light = await page.locator("canvas").evaluate(surface => {
    const probe = window.atlasFrameProbe, frame = probe?.frame, rgba = probe?.rgba;
    if (!frame || !rgba || probe.error) throw new Error("No rendered graph to sample");
    const bounds = surface.getBoundingClientRect();
    for (let y = 8; y < frame.height - 8; y++) for (let x = 8; x < frame.width - 8; x++) {
      const i = ((frame.height - 1 - y) * frame.width + x) * 4;
      if (Math.max(rgba[i] ?? 0, rgba[i + 1] ?? 0, rgba[i + 2] ?? 0) < 70) continue;
      const sx = bounds.left + (x + .5) * bounds.width / frame.width, sy = bounds.top + (y + .5) * bounds.height / frame.height;
      if (document.elementFromPoint(sx, sy) === surface) return { x: sx, y: sy };
    }
    return null;
  });
  if (!light) throw new Error("No unobscured overview light");
  await page.mouse.click(light.x, light.y);
  await expect(page).toHaveURL(/#sillage\/amas-/);
  const owner = new URL(page.url()).hash.slice("#sillage/".length);
  const members = Object.values(published.positions).filter(p => p.community === owner);
  await main(page).getByRole("button", { name: "Index", exact: true }).click();
  await expect(page.locator(".graph-index .graph-list button")).toHaveCount(members.length);
});

test("graph: nearby projects never displace the visible selection from its saved address", async ({ page }) => {
  await installFrameProbe(page);
  await page.goto(`${root}/${deltaId}`);
  const graph = main(page);
  for (const zoom of [8, 4, 2, 1]) {
    if (zoom !== 8) await graph.getByRole("button", { name: "Éloigner le point de vue" }).click();
    await expect(graph.getByLabel("Grossissement")).toHaveText(`${String(zoom)}×`);
    for (const width of [768, 1216]) {
      await graph.locator(".graph-stage").evaluate((el, w) => {
        el.style.width = `${String(w)}px`; el.style.height = `${String(w / 2)}px`;
      }, width);
      await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.width)).toBe(width);
      const offset = await page.evaluate(() => {
        const probe = window.atlasFrameProbe, frame = probe?.frame, rgba = probe?.rgba;
        if (!frame || !rgba || probe.error) throw new Error("Missing rendered selection");
        const cx = frame.width / 2, cy = frame.height / 2;
        // Isolate the amber selection ring in actual pixels. A CPU camera
        // target alone cannot tell whether neighbouring projects cover it.
        let sx = 0, sy = 0, sum = 0, pixels = 0;
        for (let y = cy - 12; y < cy + 12; y++) for (let x = cx - 12; x < cx + 12; x++) {
          const i = ((frame.height - 1 - y) * frame.width + x) * 4;
          const red = rgba[i] ?? 0, green = rgba[i + 1] ?? 0, blue = rgba[i + 2] ?? 0;
          if (red <= 184 || green <= 161 || red - green < 9 || red - green > 29 || green - blue < 29 || green - blue > 58) continue;
          const weight = red - 184;
          sx += (x + .5 - cx) * weight; sy += (y + .5 - cy) * weight;
          sum += weight; pixels++;
        }
        if (pixels < 4) throw new Error("Selection ring not visible");
        return Math.hypot(sx, sy) / sum;
      });
      expect(offset, `${String(zoom)}× at ${String(width)} CSS px, DPR 1`).toBeLessThanOrEqual(1);
    }
  }
});

test("graph: zoom opens local chronological depth beyond ordinary magnification", async ({ page }) => {
  const earlier = "oh-eaux-cotieres-protocole-01";
  const vertex = data.projects.findIndex(p => p.id === earlier);
  expect(vertex).toBeGreaterThanOrEqual(0);
  expect(persistedPosition(earlier).community).toBe(persistedPosition(deltaId).community);
  await installFrameProbe(page);
  await page.addInitScript(({ index, size }) => {
    // Isolate one real vertex, keeping the actual program, buffers, camera and draw path.
    const prototype = WebGL2RenderingContext.prototype;
    const draw = Object.getOwnPropertyDescriptors(prototype).drawArrays.value;
    if (!draw) throw new Error("Missing WebGL2 draw method");
    prototype.drawArrays = function (this: WebGL2RenderingContext, mode: number, first: number, count: number) {
      if (mode === this.POINTS && count === size) draw.call(this, mode, first + index, 1);
    };
    prototype.drawArraysInstanced = () => { /* Leave the galaxy light out of this isolated project sample. */ };
  }, { index: vertex, size: data.projects.length });
  await page.goto(`${root}/${deltaId}`);
  const graph = main(page);
  const initialSerial = await page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0);
  await graph.getByRole("button", { name: "De profil : dates" }).click();
  const farther = graph.getByRole("button", { name: "Éloigner le point de vue" });
  const closer = graph.getByRole("button", { name: "Rapprocher le point de vue" });
  const samples: number[] = [];
  for (const [i, zoom] of [8, 4, 2, 4, 8].entries()) {
    const serial = i === 0 ? initialSerial : await page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0);
    if (i > 0) await (i < 3 ? farther : closer).click();
    await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(serial);
    await expect(canvas(page)).toHaveAttribute("data-zoom", String(zoom));
    const side = await page.evaluate(() => {
      const { frame, rgba } = window.atlasFrameProbe ?? {};
      if (!frame || !rgba) throw new Error("Missing isolated project");
      let total = 0, offset = 0;
      for (let i = 0; i < rgba.length; i += 4) {
        const weight = Math.max(0, (rgba[i + 1] ?? 0) - 30);
        const x = (i / 4) % frame.width + .5;
        offset += weight * (x - frame.width / 2);
        total += weight;
      }
      if (!total) throw new Error("Earlier sibling is not visible in profile");
      return offset / total;
    });
    expect(side, "Earlier sibling must stay to the left of the selected project").toBeLessThan(-2);
    samples.push(-side / zoom);
  }
  const [atEight = 0, atFour = 0, atTwo = 0, backFour = 0, backEight = 0] = samples;
  expect(atFour).toBeGreaterThan(atTwo * 2);
  expect(atEight).toBeGreaterThan(atFour * 1.4);
  expect(backFour).toBeCloseTo(atFour, 1);
  expect(backEight).toBeCloseTo(atEight, 1);
  await expect(page).toHaveURL(/#sillage\/oh-hydrophone-delta$/);
});

test("graph: narrow profile labels preserve distinguishing details and stay readable", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const graph = main(page);
  const labels = graph.locator(".graph-labels button[data-mark]:visible");
  await page.goto(`${root}/${deltaId}`);
  await graph.getByRole("button", { name: "De profil : dates" }).click();
  await graph.getByRole("button", { name: "Éloigner le point de vue" }).click();
  await expect(graph.getByLabel("Grossissement")).toHaveText("4×");
  await expect.poll(() => labels.count()).toBeGreaterThan(1);
  for (const mark of await labels.all()) await expect(mark).toHaveCSS("opacity", "1");

  await page.goto(`${root}/oh-eaux-cotieres-etude-01`);
  const baie = graph.getByRole("button", { name: "Écoutes du littoral · Baie de Somme — Étude", exact: true });
  await expect(baie).toHaveText("Baie de Somme — Étude");
  await page.goto(`${root}/oh-eaux-cotieres-etude-03`);
  const rade = graph.getByRole("button", { name: "Écoutes du littoral · Rade de Brest — Étude", exact: true });
  await expect(rade).toHaveText("Écoutes · Rade de Brest — Étude");
});

test("graph: galaxy light replaces drawn edges while actual project links remain in the record", async ({ page }) => {
  await installFrameProbe(page);
  await page.addInitScript(() => {
    const prototype = WebGL2RenderingContext.prototype, methods = Object.getOwnPropertyDescriptors(prototype);
    const arrays = methods.drawArrays.value, instanced = methods.drawArraysInstanced.value;
    if (!arrays || !instanced) throw new Error("Missing WebGL2 drawing methods");
    prototype.drawArrays = function (this: WebGL2RenderingContext, mode: number, first: number, count: number) {
      if (this.canvas instanceof HTMLCanvasElement && [this.LINES, this.LINE_STRIP, this.LINE_LOOP].some(line => mode === line))
        this.canvas.dataset.testEdges = "drawn";
      arrays.call(this, mode, first, count);
    };
    prototype.drawArraysInstanced = function (this: WebGL2RenderingContext, mode: number, start: number, count: number, instances: number) {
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
  await expect(canvas(page)).not.toHaveAttribute("data-test-edges", "drawn");
  await graph.getByRole("button", { name: "Éloigner le point de vue" }).click();
  const beforeOne = await serial();
  await graph.getByRole("button", { name: "Éloigner le point de vue" }).click();
  await expect(canvas(page)).toHaveAttribute("data-zoom", "1");
  await expect.poll(serial).toBeGreaterThan(beforeOne);
  await expect(canvas(page)).toHaveAttribute("data-test-galaxies", "16");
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
  await expect(canvas(page)).not.toHaveAttribute("data-test-edges", "drawn");
});

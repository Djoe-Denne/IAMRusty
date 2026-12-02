import { expect, test, type Page } from "@playwright/test";
import { installFrameProbe } from "./frame-probe";
import { frameSite, worldCamera } from "./continuous/navigation";
import { screenPoint } from "./continuous/projection";
import { atlasWorld } from "./continuous/world";

type Plate = "sillage" | "strates";
type Pin = { id: string; x: number; y: number };

const domains = [
  ["terre", "Terre vivante"], ["systemes", "Systèmes ouverts"],
  ["arts", "Arts d’écoute"], ["matieres", "Matières actives"],
] as const;
const families = [["eaux", "Eaux côtières"], ["sols", "Sols habités"], ["canopes", "Canopées"]] as const;
const projects = [["delta", "Hydrophone Delta"], ["varech", "Herbier de varech"], ["limon", "Limon mobile"]] as const;
type Entries = readonly (readonly [string, string])[];

async function settled(page: Page) {
  await expect(page.locator(".stage")).not.toHaveAttribute("aria-busy", "true");
  let prior = "", stable = 0;
  await expect.poll(async () => {
    const current = await page.locator("canvas").evaluate(canvas =>
      [canvas.dataset.distance, canvas.dataset.target, canvas.dataset.cut].join("|"));
    stable = current === prior ? stable + 1 : 0;
    prior = current;
    return stable;
  }, { intervals: [30, 60, 120] }).toBeGreaterThanOrEqual(3);
}

async function open(page: Page, plate: Plate, suffix = "", edition = "") {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(`/?continu${edition}#${plate}${suffix}`);
  await expect(page.locator("main")).toHaveAttribute("data-world", "continuous");
  await expect(page.locator("main")).toHaveAttribute("data-mode", "scene");
  await settled(page);
}

async function scope(page: Page, entries: Entries, visible = false) {
  const marks = page.locator(".marks [data-mark]");
  await expect.poll(() => marks.evaluateAll(nodes => nodes.map(n => n.getAttribute("data-mark")).sort()))
    .toEqual(entries.map(([id]) => id).sort());
  for (const [id, name] of entries) {
    const mark = page.locator(`.marks [data-mark="${id}"]`);
    await expect(mark).toHaveAttribute("aria-label", name);
    if (visible) { await expect(mark).toBeVisible(); await expect(mark).toHaveAccessibleName(name); }
  }
}

async function vacantClicksDoNotEnter(page: Page) {
  const projected = await pins(page), url = page.url();
  const points = await page.locator("canvas").evaluate((canvas, projectedPins) => {
    const box = canvas.getBoundingClientRect(), candidates: { x: number; y: number }[] = [];
    for (const fx of [.2, .5, .8]) for (const fy of [.25, .5, .75]) {
      const x = box.x + box.width * fx, y = box.y + box.height * fy;
      if (document.elementFromPoint(x, y) === canvas
        && projectedPins.every(pin => Math.hypot(pin.x - x, pin.y - y) > 36)) candidates.push({ x, y });
    }
    return candidates;
  }, projected);
  expect(points.length, "need unobscured canvas samples away from domain hit targets").toBeGreaterThan(0);
  for (const point of points) {
    await page.mouse.click(point.x, point.y);
    await expect(page).toHaveURL(url);
    await scope(page, domains);
  }
}

async function pins(page: Page): Promise<Pin[]> {
  return page.locator(".marks [data-mark]:visible").evaluateAll(nodes => nodes.map(node => {
    const pin = node.querySelector(".pin");
    if (!pin) throw new Error("Missing projected pin");
    const box = pin.getBoundingClientRect();
    return { id: node.getAttribute("data-mark") ?? "", x: box.x + box.width / 2, y: box.y + box.height / 2 };
  }));
}

async function separatePins(page: Page) {
  const projected = await pins(page), canvas = await page.locator("canvas").boundingBox();
  if (!canvas) throw new Error("Missing canvas");
  for (const [i, pin] of projected.entries()) {
    expect(pin.x).toBeGreaterThan(canvas.x);
    expect(pin.x).toBeLessThan(canvas.x + canvas.width);
    expect(pin.y).toBeGreaterThan(canvas.y);
    expect(pin.y).toBeLessThan(canvas.y + canvas.height);
    for (const other of projected.slice(i + 1)) {
      // A deliberately modest usability envelope, not a world-space layout.
      expect(Math.hypot(pin.x - other.x, pin.y - other.y), "independent projected destinations").toBeGreaterThan(18);
    }
  }
}

test("a double click on a canvas point enters the domain once; one Return restores Atlas", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.goto("/?continu#sillage"); await scope(page, domains, true);
  const pin = (await pins(page)).find(p => p.id === "terre");
  if (!pin) throw new Error("Missing rendered Terre vivante");
  const x = pin.x - 12, y = pin.y;
  expect(await page.evaluate(p => document.elementFromPoint(p.x, p.y)?.tagName, { x, y })).toBe("CANVAS");
  await page.mouse.dblclick(x, y); await settled(page);
  await expect(page).toHaveURL(/#sillage\/terre$/);
  await page.getByRole("button", { name: /Retour/ }).click();
  await expect(page).toHaveURL(/#sillage$/); await settled(page); await scope(page, domains, true);
});

for (const plate of ["sillage", "strates"] as const) {
  test(`${plate}: every portrait domain opens by its own point and its name`, async ({ page }) => {
    for (const [width, height] of [[320, 740], [360, 740], [390, 844]] as const) {
      await page.setViewportSize({ width, height }); await open(page, plate);
      for (const [id] of domains) for (const target of ["point", "name"]) {
        const mark = page.locator(`[data-mark="${id}"]`);
        await expect(mark).toBeVisible();
        if (target === "name") await mark.locator(".flag").click();
        else {
          const box = await mark.locator(".pin").boundingBox();
          if (!box) throw new Error(`Missing ${id} point`);
          await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
        }
        await expect(page, `${String(width)}px, ${id} ${target}`).toHaveURL(new RegExp(`#${plate}/${id}$`));
        await page.getByRole("button", { name: /Retour/ }).click();
        await expect(page).toHaveURL(new RegExp(`#${plate}$`));
      }
    }
  });
}

test.describe("touchscreen labels", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 360, height: 740 } });
  for (const plate of ["sillage", "strates"] as const) {
    test(`${plate}: a touch drag on a name moves it; the next tap opens exactly one visit`, async ({ page }) => {
      await open(page, plate, "/terre/eaux");
      const name = page.locator('[data-mark="delta"] .flag'), box = await name.boundingBox();
      if (!box) throw new Error("Missing Delta label before the gesture");
      const x = box.x + box.width / 2, y = box.y + box.height / 2;
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
      for (let i = 1; i <= 8; i++) await cdp.send("Input.dispatchTouchEvent",
        { type: "touchMove", touchPoints: [{ x: x + i * 7, y: y + i * 3 }] });
      await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await expect(page).toHaveURL(new RegExp(`#${plate}/terre/eaux$`));
      await expect.poll(async () => {
        const moved = await name.boundingBox();
        return moved ? Math.hypot(moved.x - box.x, moved.y - box.y) : 0;
      }).toBeGreaterThan(5);
      await name.tap();
      await expect(page).toHaveURL(new RegExp(`#${plate}/terre/eaux/delta$`));
      await page.getByRole("button", { name: /Retour/ }).tap();
      await expect(page).toHaveURL(new RegExp(`#${plate}/terre/eaux$`));
      await cdp.detach();
    });
  }
});

async function aimAtCanvas(page: Page) {
  const point = await page.locator("canvas").evaluate(canvas => {
    const box = canvas.getBoundingClientRect();
    for (const fx of [.1, .9, .5]) for (const fy of [.3, .7, .5]) {
      const x = box.x + box.width * fx, y = box.y + box.height * fy;
      if (document.elementFromPoint(x, y) === canvas) return { x, y };
    }
    throw new Error("No unobscured canvas location for real wheel input");
  });
  await page.mouse.move(point.x, point.y);
}

async function moveWithoutEntering(page: Page, expected: Entries) {
  const url = page.url(), stage = page.locator(".stage"), canvas = page.locator("canvas");
  await expect(canvas).toHaveAttribute("data-distance", /.+/);
  const initialDistance = Number(await canvas.getAttribute("data-distance"));
  const readout = page.locator("[data-magnification]");
  await expect(readout).toContainText("1,00×");
  await aimAtCanvas(page);
  await page.mouse.wheel(0, -320); await settled(page);
  let distance = Number(await canvas.getAttribute("data-distance"));
  expect(distance).toBeLessThan(initialDistance);
  // Measure the wheel response, then reach each test magnification by ordinary
  // input. The readout and camera must agree without changing the open place.
  const wheelGain = Math.log(distance / initialDistance) / -320;
  for (const magnification of [2, 4, 8]) {
    const wantedDistance = initialDistance / magnification;
    await aimAtCanvas(page);
    await page.mouse.wheel(0, Math.log(wantedDistance / distance) / wheelGain); await settled(page);
    distance = Number(await canvas.getAttribute("data-distance"));
    expect(initialDistance / distance).toBeCloseTo(magnification, 2);
    await expect(readout).toContainText(`${String(magnification)},00×`);
    await expect(page).toHaveURL(url);
    await scope(page, expected);
  }
  await expect(canvas).toHaveAttribute("data-target", /^\[/);
  const targetBefore = await canvas.getAttribute("data-target");
  await stage.focus();
  await page.keyboard.press("Shift+ArrowRight");
  await settled(page);
  await expect(canvas).not.toHaveAttribute("data-target", targetBefore ?? "");
  // Choosing each available child is not opening any of them.
  for (const [id] of expected) {
    await page.keyboard.press("ArrowRight");
    await scope(page, expected);
    expect(page.url()).toBe(url);
    await expect(page.locator(`.marks [data-mark="${id}"]`)).toHaveAttribute("aria-pressed", "true");
  }
}

for (const plate of ["sillage", "strates"] as const) {
  test(`${plate}: free zoom at 1× to 8× and pan preserve the ten large domains`, async ({ page }) => {
    await open(page, plate, "", "&fonds=grand");
    const allDomains: Entries = [...domains, ["energies", "Énergies locales"], ["territoires", "Territoires habités"],
      ["memoires", "Mémoires collectives"], ["mobilites", "Mobilités douces"], ["climats", "Climats sensibles"], ["lumieres", "Lumières et images"]];
    await scope(page, allDomains, true);
    await moveWithoutEntering(page, allDomains);
  });
}

for (const viewport of [{ width: 1280, height: 800 }, { width: 390, height: 844 }]) {
  for (const plate of ["sillage", "strates"] as const) {
    test(`${plate} ${String(viewport.width)}: only explicit entry discloses children`, async ({ page }) => {
      await page.setViewportSize(viewport);
      await open(page, plate);
      await scope(page, domains, true); await separatePins(page);
      await vacantClicksDoNotEnter(page);
      await moveWithoutEntering(page, domains);
      // Index is another explicit entrance, never an eager descendant list.
      await page.getByRole("button", { name: "Index", exact: true }).click();
      const index = page.locator(".index-entries");
      await expect(index.getByRole("button")).toHaveCount(4);
      await expect(index).not.toContainText("Eaux côtières");
      await index.getByRole("button", { name: /Terre vivante/ }).click();
      await expect(page).toHaveURL(new RegExp(`\\?continu#${plate}/terre$`));
      await page.getByRole("button", { name: /Vue spatiale/ }).click();
      await settled(page); await scope(page, families, true); await separatePins(page);
      const url = page.url();
      await page.locator(".stage").focus(); await page.keyboard.press("ArrowRight");
      await scope(page, families); expect(page.url()).toBe(url);
      await expect(page.locator('[data-mark="eaux"]')).toHaveAttribute("aria-pressed", "true");
      await page.keyboard.press("Enter");
      await expect(page.getByRole("heading", { name: "Eaux côtières", level: 1, exact: true })).toBeVisible();
      await settled(page); await scope(page, projects, true); await separatePins(page);
      await page.locator('[data-mark="delta"]').click();
      await expect(page.getByRole("heading", { name: "Hydrophone Delta", level: 1, exact: true })).toBeVisible();
      await settled(page); await scope(page, []);
      const method = page.getByRole("button", { name: /Partition des marées.*acoustique passive/ });
      await expect(method).toBeVisible(); await method.click();
      await expect(page.getByRole("heading", { name: "Partition des marées", level: 1, exact: true })).toBeVisible();
      await scope(page, []);
      await page.keyboard.press("Escape"); await settled(page);
      await expect(page).toHaveURL(new RegExp(`#${plate}/terre/eaux/delta$`));
      await scope(page, []);
      await page.goBack(); await settled(page); await scope(page, projects);
      const other = plate === "sillage" ? "strates" : "sillage";
      await page.getByRole("navigation", { name: "Comparer les instruments" })
        .getByRole("button", { name: new RegExp(other, "i") }).click();
      await expect(page).toHaveURL(new RegExp(`#${other}/terre/eaux$`));
      await settled(page); await scope(page, projects);
      await open(page, plate, "/terre");
      await scope(page, families, true);
      await open(page, plate, "/terre/eaux");
      await scope(page, projects, true);
      await open(page, plate, "/terre/eaux/delta");
      await scope(page, []); await expect(method).toBeVisible();
      await open(page, plate);
      await page.locator('[data-mark="terre"]').click();
      await expect(page).toHaveURL(new RegExp(`#${plate}/terre$`));
      await settled(page); await scope(page, families, true);
    });
  }
}

async function skyMetrics(page: Page, anchors?: Pin[]) {
  await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(0);
  return page.locator("canvas").evaluate((canvas, pins) => {
    const probe = window.atlasFrameProbe;
    if (!probe?.frame || !probe.rgba || probe.error) throw new Error(probe?.error ?? "No real GPU frame");
    const { width, height, serial } = probe.frame, pixels = probe.rgba;
    const box = canvas.getBoundingClientRect(), cssWidth = box.width, cssHeight = box.height;
    const projected = pins.map(p => ({ id: p.id, x: p.x - box.x, y: p.y - box.y }));
    const lum = (x: number, y: number) => {
      const px = Math.min(width - 1, Math.max(0, Math.floor(x * width / cssWidth)));
      const py = Math.min(height - 1, Math.max(0, Math.floor((cssHeight - y) * height / cssHeight)));
      const offset = (py * width + px) * 4;
      return ((pixels[offset] ?? 0) * .2126 + (pixels[offset + 1] ?? 0) * .7152
        + (pixels[offset + 2] ?? 0) * .0722) / 255;
    };
    const median = (values: number[]) => {
      values.sort((a, b) => a - b);
      return values[Math.floor(values.length / 2)] ?? 0;
    };
    // GPU pixels contain no HTML pins/flags. Estimate local background from an
    // annulus, not a hardcoded sky color or screenshot of the label layer.
    const sources = projected.map(pin => {
      const background: number[] = [];
      for (let a = 0; a < 48; a++) {
        const angle = a * Math.PI / 24;
        background.push(lum(pin.x + Math.cos(angle) * 52, pin.y + Math.sin(angle) * 52));
      }
      const backdrop = median(background);
      let peak = 0, haloArea = 0;
      for (let y = -36; y <= 36; y += 2) for (let x = -36; x <= 36; x += 2) {
        const radius = Math.hypot(x, y), contrast = lum(pin.x + x, pin.y + y) - backdrop;
        if (radius <= 8) peak = Math.max(peak, contrast);
        if (radius > 10 && radius <= 36 && contrast > .08) haloArea += 4;
      }
      return { id: pin.id, peak, haloArea };
    });
    // Local tile medians tolerate sky gradients; disconnected bright pixels
    // away from all four sources expose unlabelled galaxies/hidden strays.
    let strayArea = 0, largestStrayTile = 0;
    for (let top = 0; top < cssHeight; top += 32) for (let left = 0; left < cssWidth; left += 32) {
      const tile: { x: number; y: number; light: number }[] = [];
      for (let y = top + 1; y < Math.min(top + 32, cssHeight); y += 2)
        for (let x = left + 1; x < Math.min(left + 32, cssWidth); x += 2) tile.push({ x, y, light: lum(x, y) });
      const backdrop = median(tile.map(pixel => pixel.light));
      const area = tile.filter(pixel => pixel.light - backdrop > .08
        && projected.every(pin => Math.hypot(pin.x - pixel.x, pin.y - pixel.y) > 14)).length * 4;
      strayArea += area; largestStrayTile = Math.max(largestStrayTile, area);
    }
    return { serial, width, height, sources, strayArea, largestStrayTile };
  }, anchors ?? await pins(page));
}

test("the unopened sibling galaxy fades when Instruments libres is entered", async ({ page }) => {
  await installFrameProbe(page); await open(page, "sillage", "/systemes");
  const before = await skyMetrics(page);
  expect(before.sources.find(s => s.id === "calcul")?.peak).toBeGreaterThan(.10);
  await page.locator('[data-mark="instruments"]').click(); await settled(page);
  // Both galaxy centres are in frame again, but the open address is still
  // Instruments libres. An inactive disk must not look like a destination.
  for (let i = 0; i < 8; i++) await page.getByRole("button", { name: "Éloigner le point de vue" }).click();
  await settled(page);
  const canvas = page.locator("canvas"), box = await canvas.boundingBox(), world = atlasWorld();
  const family = world.byId.get("instruments"), sibling = world.byId.get("calcul");
  if (!box || !family || !sibling) throw new Error("Missing galaxy pair or canvas");
  const pose = frameSite(world, family, "sillage", 0);
  pose.distance = Number(await canvas.getAttribute("data-distance"));
  const camera = worldCamera(pose, box.width / box.height, "sillage");
  const probes = [family, sibling].map(site => {
    const p = screenPoint(site.sky, camera, box.width, box.height);
    expect(p.x).toBeGreaterThan(52); expect(p.x).toBeLessThan(box.width - 52);
    expect(p.y).toBeGreaterThan(52); expect(p.y).toBeLessThan(box.height - 52);
    return { id: site.node.id, x: box.x + p.x, y: box.y + p.y };
  });
  const after = await skyMetrics(page, probes);
  expect(after.sources.find(s => s.id === "instruments")?.peak).toBeGreaterThan(.10);
  expect(after.sources.find(s => s.id === "calcul")?.peak).toBeLessThan(.08);
});

test("Sillage overview renders four distant point sources, not unlabeled galaxy disks", async ({ page }, info) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await installFrameProbe(page);
  await open(page, "sillage");
  let priorSerial = 0;
  for (const state of ["overview", "zoomed-without-opening", "selected-without-opening"]) {
    if (state === "zoomed-without-opening") {
      await aimAtCanvas(page);
      await page.mouse.wheel(0, -40); await settled(page);
    } else if (state === "selected-without-opening") {
      await page.locator(".stage").focus(); await page.keyboard.press("ArrowRight"); await settled(page);
    }
    const metrics = await skyMetrics(page);
    await info.attach(`${state}-gpu-metrics`, { body: Buffer.from(JSON.stringify(metrics)), contentType: "application/json" });
    await info.attach(`${state}-canvas`, { body: await page.locator("canvas").screenshot(), contentType: "image/png" });
    await scope(page, domains);
    if (state !== "selected-without-opening") expect(metrics.serial).toBeGreaterThan(priorSerial);
    priorSerial = metrics.serial;
    expect(metrics.sources.map(source => source.id).sort()).toEqual(domains.map(([id]) => id).sort());
    for (const source of metrics.sources) {
      expect(source.peak, `${source.id}: removing all GPU content is not sparse rendering`).toBeGreaterThan(.10);
      expect(source.haloArea, `${source.id}: distant source must not paint an extended galaxy disk`).toBeLessThan(160);
    }
    // Measure both the occupied area and the largest stray tile in CSS px².
    expect(metrics.strayArea, "unlabelled bright structure away from the four sources").toBeLessThan(160);
    expect(metrics.largestStrayTile, "a hidden bright object cannot hide in the global average").toBeLessThan(40);
    await expect(page).toHaveURL(/\?continu#sillage$/);
  }

  const earth = page.locator('[data-mark="terre"]');
  for (let i = 0; i < 2; i++) {
    await earth.dispatchEvent("wheel", { bubbles: true, cancelable: true, deltaY: -750 });
    await settled(page);
  }
  await expect(page).toHaveURL(/\?continu#sillage$/);
  const close = await skyMetrics(page);
  const point = close.sources.find(source => source.id === "terre");
  expect(point?.peak).toBeGreaterThan(.10);
  expect(point?.haloArea).toBeLessThan(160);
  expect(close.strayArea).toBeLessThan(160);

  await earth.click(); await settled(page); await scope(page, families, true);
  const group = await skyMetrics(page);
  await info.attach("opened-galaxies", { body: JSON.stringify(group), contentType: "application/json" });
  for (const galaxy of group.sources) {
    expect(galaxy.peak).toBeGreaterThan(.10);
    expect(galaxy.haloArea, `${galaxy.id}: each opened disk must have light away from its core`).toBeGreaterThan(16);
  }
});

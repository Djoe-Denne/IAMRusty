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
    return { serial, width, height, sources };
  }, anchors ?? await pins(page));
}

test("the unopened sibling galaxy fades when Instruments libres is entered", async ({ page }) => {
  await installFrameProbe(page); await open(page, "sillage", "/systemes");
  const before = await skyMetrics(page);
  expect(before.sources.find(s => s.id === "calcul")?.peak).toBeGreaterThan(.10);
  await page.locator('[data-mark="instruments"]').click(); await settled(page);
  // Keep the family open. Pull back until both real sampling apertures fit;
  // their separation is determined by the edition's thematic coordinates.
  const canvas = page.locator("canvas"), box = await canvas.boundingBox(), world = atlasWorld();
  const family = world.byId.get("instruments"), sibling = world.byId.get("calcul");
  if (!box || !family || !sibling) throw new Error("Missing galaxy pair or canvas");
  const aspect = box.width / box.height, pose = frameSite(world, family, "sillage", 0, aspect);
  const project = (distance: number) => [family, sibling].map(site => {
    const camera = worldCamera({ ...pose, distance }, aspect, "sillage");
    const p = screenPoint(site.sky, camera, box.width, box.height);
    return { id: site.node.id, x: p.x, y: p.y };
  });
  const fits = (p: Pin) => p.x > 52 && p.x < box.width - 52 && p.y > 52 && p.y < box.height - 52;
  let probes = project(Number(await canvas.getAttribute("data-distance")));
  for (let i = 0; !probes.every(fits) && i < 18; i++) {
    await page.getByRole("button", { name: "Éloigner le point de vue" }).click();
    await settled(page);
    probes = project(Number(await canvas.getAttribute("data-distance")));
  }
  expect(probes.every(fits), "both 52px photometric apertures must fit").toBe(true);
  const [a, b] = probes;
  if (!a || !b) throw new Error("Missing galaxy aperture");
  expect(Math.hypot(a.x - b.x, a.y - b.y), "independent samples").toBeGreaterThan(104);
  await expect(page).toHaveURL(/#sillage\/systemes\/instruments$/);
  const after = await skyMetrics(page, probes.map(p => ({ ...p, x: box.x + p.x, y: box.y + p.y })));
  expect(after.sources.find(s => s.id === "instruments")?.peak).toBeGreaterThan(.10);
  expect(after.sources.find(s => s.id === "calcul")?.peak).toBeLessThan(.08);
});

async function familyAddresses(page: Page, owner = "atlas") {
  const world = atlasWorld(), here = world.byId.get(owner), box = await page.locator("canvas").boundingBox();
  if (!here || !box) throw new Error("Missing world owner or canvas");
  const pose = frameSite(world, here, "sillage", 0);
  pose.distance = Number(await page.locator("canvas").getAttribute("data-distance"));
  const target = await page.locator("canvas").getAttribute("data-target");
  if (!target) throw new Error("Missing camera target");
  const parsed: unknown = JSON.parse(target);
  if (!Array.isArray(parsed) || parsed.length !== 3 || !parsed.every((v: unknown) => typeof v === "number" && Number.isFinite(v))) {
    throw new Error("Invalid camera target");
  }
  pose.target = [Number(parsed[0]), Number(parsed[1]), Number(parsed[2])];
  const camera = worldCamera(pose, box.width / box.height, "sillage");
  return world.sites.filter(site => site.node.kind === "study" && (owner === "atlas" || site.node.parent?.id === owner))
    .map(site => {
      const p = screenPoint(site.sky, camera, box.width, box.height);
      return { id: site.node.id, x: box.x + p.x, y: box.y + p.y };
    });
}

async function familyFrame(page: Page, anchors: Pin[]) {
  await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(0);
  return page.locator("canvas").evaluate((canvas, anchors) => {
    const probe = window.atlasFrameProbe;
    if (!probe?.frame || !probe.rgba || probe.error) throw new Error(probe?.error ?? "No real GPU frame");
    const { width, height, serial } = probe.frame, rgba = probe.rgba, box = canvas.getBoundingClientRect();
    const light = (x: number, y: number) => {
      const px = Math.floor((x - box.x) * width / box.width);
      const py = Math.floor((box.y + box.height - y) * height / box.height);
      if (px < 0 || px >= width || py < 0 || py >= height) throw new Error("Family aperture outside frame");
      const i = (py * width + px) * 4;
      return (.2126 * (rgba[i] ?? 0) + .7152 * (rgba[i + 1] ?? 0) + .0722 * (rgba[i + 2] ?? 0)) / 255;
    };
    const sources = anchors.map(pin => {
      const nearest = Math.min(...anchors.filter(other => other.id !== pin.id)
        .map(other => Math.hypot(pin.x - other.x, pin.y - other.y)));
      // Disjoint apertures prevent a single domain point satisfying several
      // family oracles. No constraints on decorative grains elsewhere.
      const radius = Math.min(10, nearest * .28), background: number[] = [];
      for (let i = 0; i < 48; i++) {
        const a = i * Math.PI / 24;
        background.push(light(pin.x + (radius + 3) * Math.cos(a), pin.y + (radius + 3) * Math.sin(a)));
      }
      background.sort((a, b) => a - b);
      const backdrop = background[24] ?? 0;
      let peak = 0, area = 0, bright = { x: pin.x, y: pin.y };
      for (let y = -radius; y <= radius; y++) for (let x = -radius; x <= radius; x++) {
        if (Math.hypot(x, y) > radius) continue;
        const contrast = light(pin.x + x, pin.y + y) - backdrop;
        if (contrast > peak) { peak = contrast; bright = { x: pin.x + x, y: pin.y + y }; }
        if (contrast > .08) area++;
      }
      return { ...pin, radius, peak, area, bright };
    });
    return { serial, width, height, sources };
  }, anchors);
}

for (const [domain] of domains) {
  test(`Sillage root cluster ${domain}: visible family galaxies retain domain ownership until explicit entry`, async ({ page }, info) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await installFrameProbe(page); await open(page, "sillage");
    const world = atlasWorld(), owner = world.byId.get(domain);
    if (!owner) throw new Error(`Missing domain ${domain}`);
    const children: Entries = owner.node.children.map(node => [node.id, node.name]);
    for (const state of ["folded", "zoomed-without-opening"]) {
      if (state === "zoomed-without-opening") {
        await aimAtCanvas(page); await page.mouse.wheel(0, -40); await settled(page);
      }
      const frame = await familyFrame(page, await familyAddresses(page));
      await info.attach(`${state}-gpu-frame`, { body: JSON.stringify(frame), contentType: "application/json" });
      await info.attach(`${state}-canvas`, { body: await page.locator("canvas").screenshot(), contentType: "image/png" });
      await expect(page).toHaveURL(/\?continu#sillage$/); await scope(page, domains);
      for (const [id] of children) {
        const source = frame.sources.find(source => source.id === id);
        if (!source) throw new Error(`Missing projected family ${id}`);
        expect(source.radius, `${id}: distinguishable family aperture`).toBeGreaterThan(2);
        expect(source.peak, `${domain}/${id}: galaxy light at its permanent projected address`).toBeGreaterThan(.08);
        expect(source.area, `${domain}/${id}: a visible member, not an isolated bright pixel`).toBeGreaterThanOrEqual(3);
      }
      if (state === "zoomed-without-opening") {
        const candidates = frame.sources.filter(source => children.some(([id]) => id === source.id));
        const member = await page.evaluate(candidates => candidates.find(source =>
          document.elementFromPoint(source.bright.x, source.bright.y)?.tagName === "CANVAS"), candidates);
        if (!member) throw new Error(`No unobscured, visibly drawn member of ${domain}`);
        await page.mouse.click(member.bright.x, member.bright.y);
      }
    }
    await expect(page).toHaveURL(new RegExp(`#sillage/${domain}$`));
    await settled(page); await scope(page, children, true);
    const opened = await skyMetrics(page, await familyAddresses(page, domain));
    await info.attach("opened-family-galaxies", { body: JSON.stringify(opened), contentType: "application/json" });
    for (const source of opened.sources) {
      expect(source.peak, `${source.id}: opened galaxy remains visible`).toBeGreaterThan(.10);
      expect(source.haloArea, `${source.id}: extended family disk after domain entry`).toBeGreaterThan(16);
    }
    await page.getByRole("button", { name: /Retour/ }).click();
    await expect(page).toHaveURL(/#sillage$/); await settled(page); await scope(page, domains);
  });
}

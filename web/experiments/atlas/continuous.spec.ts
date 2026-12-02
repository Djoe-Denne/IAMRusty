import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { atlas } from "./catalogue";
import { onSurface } from "./continuous/geology";
import { frameSite, worldCamera } from "./continuous/navigation";
import { screenPoint } from "./continuous/projection";
import { createWorld } from "./continuous/world";

type Plate = "strates" | "sillage";
type Pose = { distance: number; target: number[]; cut: number };
type Frame = { pixels: number[]; width: number; height: number; serial: number };
type Probe = { frame: Frame | null; error: string | null };

declare global {
  interface Window {
    atlasFrameProbe?: Probe;
    atlasSwatch?: (u: number, v: number) => number[];
  }
}

const places = [
  { id: "terre", name: "Terre vivante" },
  { id: "eaux", name: "Eaux côtières" },
  { id: "delta", name: "Hydrophone Delta" },
] as const;

// Test-local acceptance envelopes, not renderer constants or a prescribed LOD.
// RGB values are normalized to [0, 1]; exclude labels/DOM by reading the GPU.
const imageTolerance = 0.025;
const smallStepTolerance = 0.055;

async function installFrameProbe(page: Page) {
  await page.addInitScript(() => {
    const probe: Probe = { frame: null, error: null };
    window.atlasFrameProbe = probe;
    const raf = window.requestAnimationFrame.bind(window);
    let draws = 0, sampled = 0;
    const observed = new WeakSet<WebGL2RenderingContext>();
    window.requestAnimationFrame = callback => raf(time => {
      const canvas = document.querySelector("canvas");
      const gl = canvas?.getContext("webgl2");
      if (gl && !observed.has(gl)) {
        const arrays = gl.drawArrays.bind(gl), elements = gl.drawElements.bind(gl);
        gl.drawArrays = (...args) => { draws++; arrays(...args); };
        gl.drawElements = (...args) => { draws++; elements(...args); };
        observed.add(gl);
      }
      callback(time);
      if (draws === sampled) return;
      sampled = draws;
      if (!gl) { probe.error = "No WebGL2 framebuffer"; return; }
      const width = gl.drawingBufferWidth, height = gl.drawingBufferHeight;
      if (!width || !height) { probe.error = "Empty framebuffer"; return; }
      // Read before the browser discards a non-preserved drawing buffer.
      // Do not inspect shaders, uniforms, meshes, or the number of draw calls.
      const rgba = new Uint8Array(width * height * 4);
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
      const error = gl.getError();
      if (error !== gl.NO_ERROR) { probe.error = `readPixels GL error ${String(error)}`; return; }
      window.atlasSwatch = (u, v) => {
        const x = u * width - .5, y = (1 - v) * height - .5;
        const ix = Math.floor(x), iy = Math.floor(y), fx = x - ix, fy = y - iy;
        const channels = [0, 0, 0];
        for (let dy = -1; dy <= 1; dy++) for (let dx = -1; dx <= 1; dx++) {
          const i = ((iy + dy) * width + ix + dx) * 4;
          for (let c = 0; c < 3; c++) {
            const low = (1 - fx) * (rgba[i + c] ?? 0) + fx * (rgba[i + 4 + c] ?? 0);
            const high = (1 - fx) * (rgba[i + 4 * width + c] ?? 0) + fx * (rgba[i + 4 * width + 4 + c] ?? 0);
            channels[c] = (channels[c] ?? 0) + ((1 - fy) * low + fy * high) / (9 * 255);
          }
        }
        return channels;
      };
      const pixels: number[] = [];
      // A regular central mask avoids edge clipping and canvas decorations.
      for (let y = 0; y < 64; y++) {
        for (let x = 0; x < 96; x++) {
          const sx = Math.floor(width * (0.18 + (x + 0.5) / 96 * 0.64));
          const sy = Math.floor(height * (0.18 + (y + 0.5) / 64 * 0.64));
          const offset = (sy * width + sx) * 4;
          pixels.push(rgba[offset] ?? 0, rgba[offset + 1] ?? 0, rgba[offset + 2] ?? 0);
        }
      }
      probe.frame = { pixels, width, height, serial: (probe.frame?.serial ?? 0) + 1 };
      probe.error = null;
    });
  });
}

async function frame(page: Page): Promise<Frame> {
  // Cache the last *drawn* frame: an idle/paused renderer need not schedule rAF.
  await expect.poll(() => page.evaluate(() => {
    const probe = window.atlasFrameProbe;
    return probe?.error ?? (probe?.frame ? "captured" : "waiting for a rendered rAF");
  })).toBe("captured");
  return page.evaluate(() => {
    const captured = window.atlasFrameProbe?.frame;
    if (!captured) throw new Error("No captured framebuffer");
    return captured;
  });
}

async function pose(page: Page): Promise<Pose> {
  const canvas = page.locator("canvas");
  await expect(canvas).toHaveAttribute("data-distance", /.+/);
  return canvas.evaluate(surface => {
    const distance = Number(surface.dataset.distance);
    const cut = Number(surface.dataset.cut);
    const target: unknown = JSON.parse(surface.dataset.target ?? "null");
    if (!Number.isFinite(distance) || distance <= 0 || !Number.isFinite(cut)
      || cut < 0 || cut > 1 || !Array.isArray(target) || target.length !== 3
      || !target.every((value: unknown): value is number => typeof value === "number" && Number.isFinite(value))) {
      throw new Error("Invalid last-drawn camera/cut observability");
    }
    return { distance, target, cut };
  });
}

function poseError(a: Pose, b: Pose) {
  return Math.max(Math.abs(a.distance / b.distance - 1), Math.abs(a.cut - b.cut),
    ...a.target.map((value, i) => Math.abs(value - (b.target[i] ?? 0)) / Math.max(1, b.distance)));
}

async function settled(page: Page): Promise<Pose> {
  await expect(page.locator(".stage")).not.toHaveAttribute("aria-busy", "true");
  let prior: Pose | undefined, stable = 0;
  await expect.poll(async () => {
    const current = await pose(page);
    stable = prior && poseError(current, prior) < 0.00001 ? stable + 1 : 0;
    prior = current;
    return stable;
  }, { intervals: [30, 60, 120], timeout: 10_000 }).toBeGreaterThanOrEqual(3);
  return pose(page);
}

async function open(page: Page, plate: Plate, suffix = "") {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(`/?continu#${plate}${suffix}`);
  await expect(page.locator("main")).toHaveAttribute("data-world", "continuous");
  await expect(page.locator("main")).toHaveAttribute("data-mode", "scene");
  await settled(page);
}

async function wheel(page: Page, delta: number) {
  await page.locator("canvas").hover({ position: { x: 80, y: 80 } });
  await page.mouse.wheel(0, delta);
  await settled(page);
}

async function drag(page: Page, shift = false) {
  const box = await page.locator("canvas").boundingBox();
  if (!box) throw new Error("Missing world canvas bounds");
  const x = box.x + box.width * 0.45, y = box.y + box.height * 0.6;
  if (shift) await page.keyboard.down("Shift");
  try {
    await page.mouse.move(x, y); await page.mouse.down();
    await page.mouse.move(x + 54, y + 26, { steps: 8 });
    await page.mouse.up();
  } finally { if (shift) await page.keyboard.up("Shift"); }
  await settled(page);
}

function difference(a: Frame, b: Frame) {
  expect(a.pixels.length).toBe(b.pixels.length);
  return a.pixels.reduce((sum, value, i) => sum + Math.abs(value - (b.pixels[i] ?? 0)), 0)
    / a.pixels.length / 255;
}

function largestTileDifference(a: Frame, b: Frame) {
  let largest = 0;
  for (let ty = 0; ty < 8; ty++) {
    for (let tx = 0; tx < 12; tx++) {
      let total = 0;
      for (let y = ty * 8; y < (ty + 1) * 8; y++) {
        for (let x = tx * 8; x < (tx + 1) * 8; x++) {
          for (let channel = 0; channel < 3; channel++) {
            const i = (y * 96 + x) * 3 + channel;
            total += Math.abs((a.pixels[i] ?? 0) - (b.pixels[i] ?? 0));
          }
        }
      }
      largest = Math.max(largest, total / (8 * 8 * 3 * 255));
    }
  }
  return largest;
}

function expectDetail(image: Frame) {
  const mean = image.pixels.reduce((sum, value) => sum + value, 0) / image.pixels.length;
  const deviation = Math.sqrt(image.pixels.reduce((sum, value) => sum + (value - mean) ** 2, 0)
    / image.pixels.length) / 255;
  let edges = 0;
  for (let i = 3; i < image.pixels.length; i++) {
    edges += Math.abs((image.pixels[i] ?? 0) - (image.pixels[i - 3] ?? 0));
  }
  expect(deviation, "central GPU mask must not be blank or a flat clear color").toBeGreaterThan(0.025);
  expect(edges / image.pixels.length / 255, "terrain must contain spatial detail").toBeGreaterThan(0.002);
}

async function attachFrame(page: Page, info: TestInfo, name: string, image: Frame) {
  await info.attach(`${name}-framebuffer`, {
    body: Buffer.from(JSON.stringify(image)), contentType: "application/json",
  });
  await info.attach(`${name}-canvas`, {
    body: await page.locator("canvas").screenshot(), contentType: "image/png",
  });
}

for (const plate of ["strates", "sillage"] as const) {
  test(`${plate}: wheeling on a name approaches that landmark without opening it`, async ({ page }) => {
    await open(page, plate);
    const start = await pose(page);
    if (plate === "strates") await expect(page.locator("button[data-mark]:visible")).toHaveCount(4);
    await page.locator('[data-mark="terre"] .flag').hover();
    await page.mouse.wheel(0, -180);
    await expect.poll(async () => (await pose(page)).distance).toBeLessThan(start.distance);
    const fixed = await settled(page);
    expect(fixed.target).not.toEqual(start.target);
    await expect(page).toHaveURL(new RegExp(`\\?continu#${plate}$`));
    await open(page, plate, "/terre/eaux");
    await page.getByRole("button", { name: "Éloigner le point de vue" }).click();
    await expect(page.locator(".actions .kicker")).toHaveText("3 projets dans « Eaux côtières »");
  });
  test(`${plate}: continuous world is opt-in and catalogue marks enter in one click`, async ({ page }) => {
    await open(page, plate);
    let suffix = "";
    for (const place of places) {
      await page.locator(`[data-mark="${place.id}"]`).click();
      suffix += `/${place.id}`;
      await expect(page).toHaveURL(new RegExp(`\\?continu#${plate}${suffix}$`));
      await expect(page.getByRole("heading", { name: place.name, exact: true, level: 1 })).toBeVisible();
      await settled(page);
    }
    await page.goto(`/#${plate}`);
    await expect(page.locator("main")).not.toHaveAttribute("data-world", "continuous");
  });

  test(`${plate}: clicked destinations and fresh direct links share the canonical GPU frame`, async ({ page, context }, info) => {
    await installFrameProbe(page);
    await open(page, plate);
    const direct = await context.newPage();
    await installFrameProbe(direct);
    try {
      let suffix = "";
      for (const place of places) {
        await page.locator(`[data-mark="${place.id}"]`).click();
        await settled(page);
        suffix += `/${place.id}`;
        const canonical = await pose(page), clickedImage = await frame(page);
        await open(direct, plate, suffix);
        expect(poseError(await pose(direct), canonical), place.name).toBeLessThan(0.001);
        const directImage = await frame(direct);
        expectDetail(clickedImage); expectDetail(directImage);
        await attachFrame(page, info, `${place.id}-clicked`, clickedImage);
        await attachFrame(direct, info, `${place.id}-direct`, directImage);
        expect(difference(clickedImage, directImage), `${place.name}: canonical frame drift`).toBeLessThan(imageTolerance);
      }
    } finally { await direct.close(); }
  });

  test(`${plate}: free zoom has intermediate distances, reverses and never navigates`, async ({ page }, info) => {
    await installFrameProbe(page);
    await open(page, plate, "/terre");
    const url = page.url(), start = await pose(page), original = await frame(page);
    const distances: number[] = [];
    for (let i = 0; i < 8; i++) {
      await wheel(page, -12);
      distances.push((await pose(page)).distance);
      expect(page.url()).toBe(url);
    }
    let prior = start.distance;
    for (const distance of distances) {
      expect(distance, "each wheel increment must move closer, not hit a semantic scale stop").toBeLessThan(prior);
      expect(distance / prior, "small wheel increments must not jump scales").toBeGreaterThan(0.9);
      prior = distance;
    }
    expect(difference(original, await frame(page)), "zoom must change actual rendered geometry").toBeGreaterThan(0.0005);
    for (let i = 0; i < 8; i++) await wheel(page, 12);
    expect(poseError(await pose(page), start)).toBeLessThan(0.002);
    const returned = await frame(page);
    await attachFrame(page, info, "zoom-return", returned);
    expect(difference(original, returned), "reverse zoom should restore the paused frame").toBeLessThan(imageTolerance);
  });
}

test("strates: free zoom passes every canonical semantic scale without artificial stops", async ({ page }, info) => {
  test.setTimeout(75_000);
  await installFrameProbe(page);
  const distances: number[] = [];
  for (const suffix of ["", "/terre", "/terre/eaux", "/terre/eaux/delta"]) {
    await open(page, "strates", suffix);
    distances.push((await pose(page)).distance);
  }
  for (let i = 1; i < distances.length; i++) {
    expect(distances[i], "child canonical views must resolve a closer scale").toBeLessThan(distances[i - 1] ?? 0);
  }
  await open(page, "strates");
  const url = page.url(), initialImage = await frame(page);
  const destination = (distances.at(-1) ?? 0) * 0.8;
  const observed: number[] = [];
  let distance = (await pose(page)).distance;
  for (let i = 0; i < 32 && distance > destination; i++) {
    await wheel(page, -240);
    const next = (await pose(page)).distance;
    expect(next, "wheel must not stop at an atlas/domain/study/project boundary").toBeLessThan(distance);
    distance = next; observed.push(next);
    expect(page.url()).toBe(url);
  }
  await info.attach("semantic-scale-traversal", {
    body: Buffer.from(JSON.stringify({ canonical: distances, wheel: observed })),
    contentType: "application/json",
  });
  expect(distance, "free zoom must pass the deepest canonical frame, not clamp at it").toBeLessThanOrEqual(destination);
  const closeImage = await frame(page);
  await attachFrame(page, info, "free-zoom-beyond-project-scale", closeImage);
  expectDetail(closeImage);
  expect(difference(initialImage, closeImage), "scale traversal must be visible in actual GPU output").toBeGreaterThan(0.005);
});

test("the same mineral transect keeps its colour pattern at fractional magnifications", async ({ page }, info) => {
  await installFrameProbe(page); await open(page, "strates", "/terre/eaux");
  await page.getByRole("slider", { name: "Profondeur de coupe" }).fill("87"); await settled(page);
  const world = createWorld(atlas), site = world.byId.get("eaux");
  if (!site) throw new Error("Missing Eaux côtières");
  const reference = frameSite(world, site, "strates", .87);
  const points = Array.from({ length: 41 }, (_, i) =>
    onSurface(world, site.land[0] + (i - 20) * .0035, site.land[1] + (i - 20) * .002, .87));
  // On the exposed plane all samples remain visible and no camera occlusion is possible.
  for (const p of points) expect(p[1]).toBeCloseTo(reference.target[1], 6);
  const size = await page.locator("canvas").boundingBox();
  if (!size) throw new Error("No canvas");
  async function swatches(distance: number) {
    const { width, height } = size ?? { width: 0, height: 0 };
    const cam = worldCamera({ ...reference, distance }, width / height, "strates");
    const screen = points.map(p => screenPoint(p, cam, width, height)).map(p => [p.x / width, p.y / height]);
    return page.evaluate(coords => coords.map(([x, y]) => {
      if (!window.atlasSwatch || x === undefined || y === undefined) throw new Error("Swatches unavailable");
      return window.atlasSwatch(x, y);
    }), screen);
  }
  const start = await swatches((await pose(page)).distance), drift: number[] = [];
  const reds = start.map(rgb => rgb[0] ?? 0);
  expect(Math.max(...reds) - Math.min(...reds), "a uniform paper or cut cap cannot witness a vein").toBeGreaterThan(.12);
  for (let i = 0; i < 10; i++) {
    await page.getByRole("button", { name: "Rapprocher le point de vue" }).click(); await settled(page);
    const current = await swatches((await pose(page)).distance);
    const errors = current.map((rgb, j) => Math.max(...rgb.map((v, k) => Math.abs(v - (start[j]?.[k] ?? 0))))).sort((a, b) => a - b);
    drift.push(errors[Math.floor(errors.length * .9)] ?? 1);
  }
  await info.attach("material-transect", { body: JSON.stringify({ initial: start, rgb90thPercentiles: drift }), contentType: "application/json" });
  expect(Math.max(...drift), "90% of reprojected vein samples must keep their colour, including filtered grain").toBeLessThan(.12);
});

test("Sillage keeps the stellar knot lit while its orbit resolves at intermediate sizes", async ({ page }, info) => {
  await installFrameProbe(page); await open(page, "sillage", "/terre/eaux/delta");
  const samples: { distance: number; localLight: number }[] = [];
  for (let i = 0; i < 12; i++) {
    const state = await pose(page);
    const localLight = await page.evaluate(() => {
      if (!window.atlasSwatch) throw new Error("Stellar swatch unavailable");
      return window.atlasSwatch(.5, .5).reduce((a, b) => a + b, 0) / 3;
    });
    samples.push({ distance: state.distance, localLight });
    await page.getByRole("button", { name: "Éloigner le point de vue" }).click(); await settled(page);
  }
  await info.attach("stellar-knot", { body: JSON.stringify(samples), contentType: "application/json" });
  for (const [i, s] of samples.entries()) {
    expect(s.localLight, "the star must stay illuminated at the same projected address").toBeGreaterThan(.15);
    if (i) expect(Math.abs(s.localLight - (samples[i - 1]?.localLight ?? 0))).toBeLessThan(.22);
  }
});

// Register a square of actual ink, in CSS pixels of the reference view.
// Normalized correlation tolerates a grain or a stellar halo changing contrast.
const patchRadius = 19, patchWidth = patchRadius * 2 + 1;
function registration(reference: number[], current: number[]) {
  let best = -Infinity, offset = { x: 0, y: 0 };
  for (let dy = -3; dy <= 3; dy += .25) for (let dx = -3; dx <= 3; dx += .25) {
    const ix = Math.floor(dx), iy = Math.floor(dy), fx = dx - ix, fy = dy - iy;
    let a = 0, b = 0, aa = 0, bb = 0, ab = 0, count = 0;
    for (let y = 4; y < patchWidth - 4; y++) for (let x = 4; x < patchWidth - 4; x++) {
      const u = reference[y * patchWidth + x] ?? 0, i = (y + iy) * patchWidth + x + ix;
      const low = (1 - fx) * (current[i] ?? 0) + fx * (current[i + 1] ?? 0);
      const high = (1 - fx) * (current[i + patchWidth] ?? 0) + fx * (current[i + patchWidth + 1] ?? 0);
      const v = (1 - fy) * low + fy * high;
      a += u; b += v; aa += u * u; bb += v * v; ab += u * v; count++;
    }
    const corr = (ab - a * b / count) / Math.max(1e-10, Math.sqrt((aa - a * a / count) * (bb - b * b / count)));
    if (corr > best) { best = corr; offset = { x: dx, y: dy }; }
  }
  return { ...offset, correlation: best };
}
for (const plate of ["strates", "sillage"] as const) {
  test(`${plate}: a fixed rendered landmark drifts at most one CSS pixel across sampling resolutions`, async ({ page }, info) => {
    await installFrameProbe(page);
    await open(page, plate, plate === "strates" ? "/terre/eaux" : "/terre/eaux/delta");
    if (plate === "strates") await page.getByRole("slider", { name: "Profondeur de coupe" }).fill("87");
    else for (let i = 0; i < 10; i++) await page.getByRole("button", { name: "Éloigner le point de vue" }).click();
    const fixed = await settled(page);
    async function readPatch(width: number) {
      await page.locator("canvas").evaluate((el, w) => {
        el.style.width = `${String(w)}px`; el.style.height = `${String(w / 2)}px`;
      }, width);
      await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.width)).toBe(width);
      expect(poseError(await pose(page), fixed)).toBeLessThan(1e-8);
      return page.evaluate(radius => {
        if (!window.atlasSwatch) throw new Error("Missing GPU sample");
        const values: number[] = [];
        for (let y = -radius; y <= radius; y++) for (let x = -radius; x <= radius; x++) {
          const rgb = window.atlasSwatch(.5 + x / 960, .5 + y / 480);
          values.push((rgb[0] ?? 0) * .3 + (rgb[1] ?? 0) * .6 + (rgb[2] ?? 0) * .1);
        }
        return values;
      }, patchRadius);
    }
    const reference = await readPatch(960);
    expect(Math.max(...reference) - Math.min(...reference), "registration needs visible material").toBeGreaterThan(.065);
    const control = reference.map((_, i) => reference[Math.max(0, i - 2)] ?? 0);
    expect(registration(reference, control)).toMatchObject({ x: 2, y: 0 });
    const measures = [];
    for (const width of [768, 1216, 1440, 960]) {
      const match = registration(reference, await readPatch(width));
      measures.push({ width, ...match });
    }
    await info.attach("landmark-registration", { body: JSON.stringify(measures), contentType: "application/json" });
    for (const match of measures) {
      expect(match.correlation, "the same feature remains identifiable").toBeGreaterThan(.78);
      expect(Math.hypot(match.x, match.y), "uncommanded movement of the visible feature in reference CSS pixels").toBeLessThanOrEqual(1);
    }
  });
}

test("strates: ordinary drag pans, Shift-drag orbits, neither cuts nor navigates", async ({ page }, info) => {
  await installFrameProbe(page);
  await open(page, "strates", "/terre/eaux");
  const before = await pose(page), image = await frame(page), url = page.url();
  await drag(page);
  const panned = await pose(page), panImage = await frame(page);
  expect(Math.hypot(...panned.target.map((n, i) => n - (before.target[i] ?? 0)))).toBeGreaterThan(0.001);
  expect(panned.cut).toBeCloseTo(before.cut, 4);
  expect(panned.distance).toBeCloseTo(before.distance, 3);
  expect(difference(image, panImage), "panning must move the framebuffer, not just data-target").toBeGreaterThan(0.0005);
  await drag(page, true);
  const orbited = await pose(page), orbitImage = await frame(page);
  expect(poseError(orbited, panned), "orbit keeps target, distance and cut").toBeLessThan(0.001);
  expect(difference(panImage, orbitImage), "Shift-drag must visibly orbit").toBeGreaterThan(0.0005);
  expect(page.url()).toBe(url);
  await attachFrame(page, info, "pan-and-orbit", orbitImage);
});

test("strates: a crossing and browser history restore a free camera and cut, not the canonical pose", async ({ page }, info) => {
  await installFrameProbe(page);
  await open(page, "strates", "/terre/eaux/delta");
  await wheel(page, -72); await drag(page);
  const cut = page.getByRole("slider", { name: "Profondeur de coupe" });
  await cut.fill("63"); await settled(page);
  const saved = await pose(page), savedImage = await frame(page);
  expect(saved.cut).toBeCloseTo(0.63, 2);
  await page.getByRole("button", { name: /Partition des marées.*acoustique passive/ }).click();
  await expect(page.getByRole("heading", { name: "Partition des marées", exact: true })).toBeVisible();
  await settled(page);
  const crossed = page.url();
  await page.getByRole("button", { name: /Retour/ }).click();
  await expect(page).toHaveURL(/\?continu#strates\/terre\/eaux\/delta$/);
  await settled(page);
  expect(poseError(await pose(page), saved)).toBeLessThan(0.001);
  expect(difference(savedImage, await frame(page))).toBeLessThan(imageTolerance);
  await page.goForward(); await expect(page).toHaveURL(crossed); await settled(page);
  await page.goBack(); await settled(page);
  expect(poseError(await pose(page), saved)).toBeLessThan(0.001);
  const restored = await frame(page);
  await attachFrame(page, info, "history-restored-free-pose", restored);
  expect(difference(savedImage, restored)).toBeLessThan(imageTolerance);
});

test("strates: paused terrain stays detailed through small zoom steps and resolution changes", async ({ page }, info) => {
  await installFrameProbe(page);
  await open(page, "strates", "/terre/eaux");
  const original = await frame(page);
  expectDetail(original);
  // Temporal control: render twice via zero-net camera input. Do not compare
  // the same cached paused frame to itself or require a continuous render loop.
  await wheel(page, -4); await wheel(page, 4);
  const control = await frame(page);
  expect(control.serial).toBeGreaterThan(original.serial);
  expect(difference(original, control), "paused terrain must be repeatable after zero-net input").toBeLessThan(0.003);
  let prior = control, priorPose = await pose(page);
  const changes: number[] = [];
  for (let i = 0; i < 12; i++) {
    await wheel(page, -4);
    const next = await frame(page), nextPose = await pose(page);
    expect(next.serial, "each sample must come from a new rendered frame").toBeGreaterThan(prior.serial);
    expect(poseError(nextPose, priorPose), "visual pop envelope applies only to camera steps below 2%").toBeLessThan(0.02);
    expectDetail(next);
    changes.push(difference(prior, next));
    expect(largestTileDifference(prior, next), "a local terrain tile must not pop behind a low global average").toBeLessThan(0.16);
    prior = next; priorPose = nextPose;
  }
  expect(Math.max(...changes), "nearby camera positions must not pop materials or whole terrain").toBeLessThan(smallStepTolerance);
  expect(difference(original, prior), "a frozen rendering cannot satisfy visual continuity").toBeGreaterThan(0.0005);
  const baseline = await frame(page);
  await page.setViewportSize({ width: 1024, height: 640 }); await settled(page);
  const resized = await frame(page);
  expect(resized.width * resized.height).not.toBe(baseline.width * baseline.height);
  expectDetail(resized);
  await attachFrame(page, info, "intermediate-resolution", resized);
  await page.setViewportSize({ width: 1280, height: 800 }); await settled(page);
  expect(difference(baseline, await frame(page)), "resolution reversal must preserve world geometry/material").toBeLessThan(imageTolerance);
  for (let i = 0; i < 12; i++) await wheel(page, 4);
  const reversed = await frame(page);
  await attachFrame(page, info, "small-step-reversal", reversed);
  expect(difference(original, reversed)).toBeLessThan(imageTolerance);
});

test("continuous index and reduced-motion keyboard navigation retain semantic places", async ({ page }) => {
  await open(page, "strates");
  await expect(page.getByRole("button", { name: /Reprendre le mouvement/ })).toBeVisible();
  await page.getByRole("button", { name: "Index", exact: true }).click();
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
  for (const place of places) {
    const entry = page.locator(".index-entries").getByRole("button", { name: new RegExp(place.name) });
    await entry.focus(); await page.keyboard.press("Enter");
    await expect(page.getByRole("heading", { name: place.name, level: 1, exact: true })).toBeVisible();
  }
  await expect(page).toHaveURL(/\?continu#strates\/terre\/eaux\/delta$/);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("heading", { name: "Eaux côtières", level: 1, exact: true })).toBeVisible();
  await page.getByRole("button", { name: /Vue spatiale/ }).click();
  await expect(page.locator("main")).toHaveAttribute("data-mode", "scene");
  await expect(page.locator("main")).toHaveAttribute("data-world", "continuous");
  await settled(page);
});

test("a plate switch during return preserves the destination bookmark and Contrepoint's tuning", async ({ page }) => {
  await open(page, "strates", "/terre/eaux/delta");
  const cut = page.getByRole("slider", { name: "Profondeur de coupe" });
  await cut.fill("77"); await wheel(page, -92); await drag(page);
  const saved = await settled(page);
  await page.getByRole("button", { name: /Partition des marées.*acoustique passive/ }).click();
  await cut.fill("16"); await settled(page);
  await page.getByRole("button", { name: /Reprendre le mouvement/ }).click();
  await page.getByRole("button", { name: /Retour/ }).click();
  const stage = page.locator(".stage");
  await expect(stage).toHaveAttribute("aria-busy", "true");
  await page.getByRole("button", { name: /III Contrepoint/ }).click();
  const tuning = page.getByRole("slider", { name: "Torsion du timbre" });
  await tuning.fill("73");
  await page.getByRole("button", { name: /II Strates/ }).click();
  expect(poseError(await settled(page), saved)).toBeLessThan(1e-8);
  await page.getByRole("button", { name: /III Contrepoint/ }).click();
  await expect(tuning).toHaveValue("73");
});

test("an interrupted camera flight reports the section actually left on screen", async ({ page }) => {
  await open(page, "strates", "/terre/eaux/delta");
  const cut = page.getByRole("slider", { name: "Profondeur de coupe" });
  await cut.fill("70");
  await page.getByRole("button", { name: /Partition des marées.*acoustique passive/ }).click();
  await cut.fill("15"); await settled(page);
  await page.getByRole("button", { name: /Reprendre le mouvement/ }).click();
  await page.getByRole("button", { name: /Retour/ }).click();
  await page.waitForFunction(() => {
    const level = Number(document.querySelector("canvas")?.dataset.cut);
    return level > .19 && level < .50;
  });
  await page.getByRole("button", { name: "Pivoter à droite" }).click();
  const pose = await settled(page);
  expect(pose.cut).toBeGreaterThan(.15);
  expect(pose.cut).toBeLessThan(.70);
  await expect(cut).toHaveValue(String(Math.round(pose.cut * 100)));
});

test("an off-centre pin stays on its ray throughout a smooth wheel movement", async ({ page }, info) => {
  await open(page, "strates");
  await page.getByRole("button", { name: /Reprendre le mouvement/ }).click();
  const samples = await page.locator('[data-mark="terre"]').evaluate(async button => {
    const pin = button.querySelector(".pin"), canvas = document.querySelector("canvas");
    if (!pin || !canvas) throw new Error("Missing landmark");
    const read = () => {
      const rect = pin.getBoundingClientRect();
      return { x: rect.x + rect.width * .5, y: rect.y + rect.height * .5, distance: Number(canvas.dataset.distance) };
    };
    const results = [read()], start = performance.now();
    button.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: -450 }));
    return await new Promise<typeof results>(resolve => {
      function record(t: number) {
        results.push(read());
        if (t - start < 750) requestAnimationFrame(record); else resolve(results);
      }
      requestAnimationFrame(record);
    });
  });
  const first = samples[0], last = samples.at(-1);
  if (!first || !last) throw new Error("No intermediate frames");
  expect(new Set(samples.map(s => s.distance)).size).toBeGreaterThan(3);
  expect(last.distance).toBeLessThan(first.distance * .7);
  const maxDrift = Math.max(...samples.map(s => Math.hypot(s.x - first.x, s.y - first.y)));
  await info.attach("motion-on-anchor", { body: JSON.stringify({ frames: samples.length, maxDrift }), contentType: "application/json" });
  expect(maxDrift).toBeLessThanOrEqual(1);
});

test("native zoom shortcuts remain available; a culled focused mark hands off to the stage", async ({ page }) => {
  await open(page, "strates");
  const stage = page.locator(".stage"), mark = page.locator('[data-mark="terre"]');
  const native = await stage.evaluate(el => {
    const surface = el.querySelector("canvas");
    if (!surface) throw new Error("No canvas");
    return [{ ctrlKey: true }, { metaKey: true }].every(keys =>
      el.dispatchEvent(new KeyboardEvent("keydown", { key: "+", bubbles: true, cancelable: true, ...keys }))
      && surface.dispatchEvent(new WheelEvent("wheel", { deltaY: -140, bubbles: true, cancelable: true, ...keys })));
  });
  expect(native).toBe(true);
  await mark.focus();
  await mark.dispatchEvent("wheel", { bubbles: true, cancelable: true, deltaY: -1600 });
  await expect(mark).toBeHidden(); await expect(stage).toBeFocused();
});

test("the text index uploads no world meshes and context restoration returns to the same free camera", async ({ page }) => {
  await open(page, "strates", "/terre/eaux");
  await wheel(page, -52);
  const saved = await pose(page);
  const uploads = await page.evaluateHandle(() => {
    const gl = document.querySelector("canvas")?.getContext("webgl2");
    if (!gl) throw new Error("Missing graphics context");
    const record = { buffers: 0, textures: 0 };
    const buffer = gl.createBuffer.bind(gl), texture = gl.createTexture.bind(gl);
    gl.createBuffer = () => { record.buffers++; return buffer(); };
    gl.createTexture = () => { record.textures++; return texture(); };
    return record;
  });
  await page.getByRole("button", { name: "Index", exact: true }).click();
  await page.locator(".index-entries button").filter({ hasText: "Hydrophone Delta" }).click();
  await page.getByRole("button", { name: /Retour/ }).click();
  await expect(page.getByRole("heading", { name: "Eaux côtières", level: 1 })).toBeVisible();
  expect(await uploads.jsonValue()).toEqual({ buffers: 0, textures: 0 });
  await page.getByRole("button", { name: /Vue spatiale/ }).click();
  await settled(page);
  await expect(page.getByRole("button", { name: "Index", exact: true })).toBeFocused();
  const extension = await page.evaluateHandle(() => {
    const ext = document.querySelector("canvas")?.getContext("webgl2")?.getExtension("WEBGL_lose_context");
    if (!ext) throw new Error("No context loss extension");
    ext.loseContext(); return ext;
  });
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
  await expect(page.locator(".stage")).toBeFocused();
  await page.locator(".index-entries button").first().focus();
  await extension.evaluate(ext => { ext.restoreContext(); });
  await expect(page.locator("main")).toHaveAttribute("data-mode", "scene");
  await settled(page);
  await expect(page.locator(".stage")).toBeFocused();
  expect(poseError(await pose(page), saved)).toBeLessThan(0.00001);
});

test("a reader who chose the index can keep reading through a context loss and restoration", async ({ page }) => {
  await open(page, "sillage", "/terre/eaux");
  await page.getByRole("button", { name: "Index", exact: true }).click();
  const entry = page.locator(".index-entries button").first();
  await entry.focus();
  const lost = await page.evaluateHandle(() => {
    const ext = document.querySelector("canvas")?.getContext("webgl2")?.getExtension("WEBGL_lose_context");
    if (!ext) throw new Error("No context loss extension");
    ext.loseContext(); return ext;
  });
  await expect(page.getByRole("button", { name: /Index textuel/ })).toBeDisabled();
  await lost.evaluate(ext => { ext.restoreContext(); });
  await expect(page.getByRole("button", { name: /Vue spatiale/ })).toBeEnabled();
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
  await expect(entry).toBeFocused();
});

test("continuous links without WebGL preserve the discovery route and named crossing", async ({ page }) => {
  await page.goto("/?continu#sillage/terre/eaux/delta");
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
  await page.locator(".index-entries button").filter({ hasText: "Partition des marées" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Partition des marées" })).toBeVisible();
  await page.getByRole("button", { name: /Retour/ }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Hydrophone Delta" })).toBeVisible();
});

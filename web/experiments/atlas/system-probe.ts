import { expect, type Page } from "@playwright/test";
import { installFrameProbe } from "./frame-probe";

type Submission = { map: boolean; galaxy: boolean; bloom: boolean; mode: number; count: number };
declare global {
  interface Window { atlasSystemDraws?: Submission[] }
}

// Observe real programs and framebuffer output. Never suppress/substitute draws.
export async function installSystemProbe(page: Page) {
  await installFrameProbe(page);
  await page.addInitScript(() => {
    let frame: Submission[] = [];
    const raf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = callback => raf(time => { frame = []; callback(time); });
    const gl = WebGL2RenderingContext.prototype, cache = new WeakMap<WebGLProgram, Omit<Submission, "mode" | "count">>();
    const observe = (context: WebGL2RenderingContext, mode: number, count: number) => {
      const program: unknown = context.getParameter(context.CURRENT_PROGRAM);
      if (!(program instanceof WebGLProgram)) return;
      let flags = cache.get(program);
      if (!flags) {
        const source = (context.getAttachedShaders(program) ?? []).map(shader => context.getShaderSource(shader) ?? "").join("\n");
        flags = { map: source.includes("graphPixel(") || source.includes("uniform sampler2D material"),
          galaxy: source.includes("uDiskFrame") || source.includes("uTally"),
          bloom: context.getUniformLocation(program, "uLight") !== null };
        cache.set(program, flags);
      }
      frame.push({ ...flags, mode, count });
      window.atlasSystemDraws = [...frame];
    };
    const descriptors = Object.getOwnPropertyDescriptors(gl);
    const arrays = descriptors.drawArrays.value, instanced = descriptors.drawArraysInstanced.value, elements = descriptors.drawElements.value;
    if (!arrays || !instanced || !elements) throw new Error("Missing native GL draw methods");
    gl.drawArrays = function (mode, first, count) { observe(this, mode, count); arrays.call(this, mode, first, count); };
    gl.drawArraysInstanced = function (mode, first, count, instances) {
      observe(this, mode, count * instances); instanced.call(this, mode, first, count, instances);
    };
    gl.drawElements = function (mode, count, type, offset) {
      observe(this, mode, count); elements.call(this, mode, count, type, offset);
    };
  });
}

export async function expectSystemOnly(page: Page) {
  await settledRender(page);
  await expect.poll(() => page.evaluate(() => window.atlasSystemDraws?.length ?? 0)).toBeGreaterThan(0);
  const draws = await page.evaluate(() => window.atlasSystemDraws ?? []);
  expect(draws.filter(d => d.map || d.galaxy || d.bloom), "A project draws no map, envelopes, avatars, Greenheck matter or galaxy bloom").toEqual([]);
  await expect(page.locator(".graph-labels button[data-mark]:visible"), "The central star has no graph label or sibling hit targets").toHaveCount(0);
}

export async function systemOptics(page: Page) {
  await settledRender(page);
  await expect.poll(() => page.evaluate(() => window.atlasFrameProbe?.frame?.serial ?? 0)).toBeGreaterThan(0);
  const sample = await page.evaluate(() => {
    const { frame, rgba } = window.atlasFrameProbe ?? {};
    if (!frame || !rgba) throw new Error("Missing actual system framebuffer");
    const { width, height } = frame, short = Math.min(width, height), cx = width / 2, cy = height / 2;
    const light = (x: number, y: number) => {
      const i = ((height - 1 - Math.round(y)) * width + Math.round(x)) * 4;
      return .2126 * (rgba[i] ?? 0) + .7152 * (rgba[i + 1] ?? 0) + .0722 * (rgba[i + 2] ?? 0);
    };
    const centre = light(cx, cy), background = light(3, 3), threshold = background + (centre - background) * .28;
    const extent = (sign: number) => {
      for (let r = 1; r < short * .48; r++) if (light(cx + sign * r, cy) < threshold) return r;
      return short * .48;
    };
    const left = extent(-1), right = extent(1), radius = (left + right) / 2;
    const residuals: number[] = [];
    for (let y = -radius * .55; y <= radius * .55; y += 3) for (let x = -radius * .55; x <= radius * .55; x += 3) {
      if (Math.hypot(x, y) > radius * .65) continue;
      residuals.push(Math.abs(light(cx + x, cy + y) - (light(cx + x - 2, cy + y) + light(cx + x + 2, cy + y)) / 2));
    }
    // Thin visible paths produce radial peaks on many rays. This works for
    // native full-canvas TRIANGLES as well as line geometry.
    const rays = Array.from({ length: 72 }, (_, i) => {
      const angle = i * Math.PI / 36, value = (r: number) => light(cx + Math.cos(angle) * r, cy + Math.sin(angle) * r);
      const peaks: number[] = [];
      for (let r = Math.max(radius * 1.35, short * .19); r < short * .48; r++) {
        const v = value(r);
        if (v - Math.max(value(r - 4), value(r + 4)) > 2 && v >= value(r - 1) && v >= value(r + 1)
          && r - (peaks.at(-1) ?? -100) > 7) peaks.push(r);
      }
      return peaks;
    });
    return { width, height, centre, background, diameterRatio: (left + right) / short,
      centreErrorRatio: Math.abs(left - right) / short,
      texture: residuals.reduce((sum, n) => sum + n, 0) / Math.max(1, residuals.length),
      raysWithTwoPaths: rays.filter(peaks => peaks.length >= 2).length, rays };
  });
  return { ...sample, paths: coherentOrbitalPaths(sample.rays, Math.max(2, Math.min(sample.width, sample.height) * .004)) };
}

// A path has a common radius across a broad range of azimuths, not merely
// unrelated bright specks along many rays. Tolerance is pixel/AA based.
export function coherentOrbitalPaths(rays: readonly (readonly number[])[], tolerance: number) {
  if (rays.length < 16 || !(tolerance > 0)) throw new Error("Missing angular orbit samples");
  const candidates = [...new Set(rays.flat())].map(radius => {
    const supported = rays.map(peaks => peaks.some(r => Math.abs(r - radius) <= tolerance));
    const coverage = supported.filter(Boolean).length / rays.length;
    const quadrants = Array.from({ length: 4 }, (_, quadrant) => {
      const sector = supported.slice(Math.floor(quadrant * rays.length / 4), Math.floor((quadrant + 1) * rays.length / 4));
      return sector.filter(Boolean).length / sector.length;
    });
    let gap = 0, longestGap = 0;
    for (const present of [...supported, ...supported]) {
      gap = present ? 0 : gap + 1;
      longestGap = Math.max(longestGap, gap);
    }
    return { radius, coverage, quadrants, gapFraction: Math.min(rays.length, longestGap) / rays.length };
  }).filter(path => path.coverage >= .6 && path.quadrants.every(n => n >= .25) && path.gapFraction <= .25)
    .sort((a, b) => b.coverage - a.coverage);
  const paths: typeof candidates = [];
  for (const candidate of candidates) {
    if (paths.every(path => Math.abs(path.radius - candidate.radius) > 4 * tolerance)) paths.push(candidate);
  }
  return paths.sort((a, b) => a.radius - b.radius);
}

async function settledRender(page: Page) {
  await page.evaluate(() => new Promise<void>(resolve => {
    requestAnimationFrame(() => { requestAnimationFrame(() => { resolve(); }); });
  }));
}

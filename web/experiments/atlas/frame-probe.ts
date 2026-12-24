import type { Page } from "@playwright/test";

export type Frame = { pixels: number[]; width: number; height: number; serial: number };
type Probe = { frame: Frame | null; error: string | null; rgba?: Uint8Array };

declare global {
  interface Window {
    atlasFrameProbe?: Probe;
    atlasSwatch?: (u: number, v: number) => number[];
  }
}

// Capture the last actual draw, before an idle canvas discards its framebuffer.
// The counts distinguish draws from unrelated animation callbacks, never LODs.
export async function installFrameProbe(page: Page) {
  await page.addInitScript(() => {
    const probe: Probe = { frame: null, error: null };
    window.atlasFrameProbe = probe;
    const raf = window.requestAnimationFrame.bind(window);
    let draws = 0, sampled = 0;
    const observed = new WeakSet<WebGL2RenderingContext>();
    window.requestAnimationFrame = callback => raf(time => {
      const gl = document.querySelector("canvas")?.getContext("webgl2");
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
      const rgba = new Uint8Array(width * height * 4);
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
      const error = gl.getError();
      if (error !== gl.NO_ERROR) { probe.error = `readPixels GL error ${String(error)}`; return; }
      probe.rgba = rgba;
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
      for (let y = 0; y < 64; y++) for (let x = 0; x < 96; x++) {
        const sx = Math.floor(width * (0.18 + (x + .5) / 96 * .64));
        const sy = Math.floor(height * (0.18 + (y + .5) / 64 * .64));
        const i = (sy * width + sx) * 4;
        pixels.push(rgba[i] ?? 0, rgba[i + 1] ?? 0, rgba[i + 2] ?? 0);
      }
      probe.frame = { pixels, width, height, serial: (probe.frame?.serial ?? 0) + 1 };
      probe.error = null;
    });
  });
}

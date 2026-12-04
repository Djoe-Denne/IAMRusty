import { extent, seat, type LightSite, type SkyView } from "../continuous/cosmos";
import type { Resources } from "../gpu";
import { dot } from "../space";
import cloudMap from "./greenheck-cloud.png?inline";
import type { DiskFrame } from "./disk-frame";
import { galaxyBloom } from "./galaxy-bloom";
import { cloudFragment, cloudVertex, starFragment, starVertex } from "./greenheck-shaders";

interface PopulationSite extends LightSite {
  frame: DiskFrame;
  starCount: number;
  luminosity: number;
  light: number;
}

function cloudTexture(gl: WebGL2RenderingContext, signal: AbortSignal, repaint: () => void) {
  const texture = gl.createTexture();
  signal.addEventListener("abort", () => { gl.deleteTexture(texture); }, { once: true });
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4));
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  const image = new Image();
  image.addEventListener("load", () => {
    if (gl.isContextLost()) return;
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    repaint();
  }, { once: true, signal });
  image.src = cloudMap;
  return texture;
}

export function greenheckGalaxy(res: Resources, signal: AbortSignal, repaint: () => void) {
  const gl = res.gl, vao = res.vao();
  const stars = res.ink(starVertex, starFragment), clouds = res.ink(cloudVertex, cloudFragment);
  const texture = cloudTexture(gl, signal, repaint), bloom = galaxyBloom(res, signal);
  const box = { pixels: 0, x: 0, y: 0, width: 0, height: 0 };
  function draw(view: SkyView, sites: readonly PopulationSite[], home: string | null, resolvedHome: boolean) {
    let started = false;
    for (const site of sites) {
      if (site.light <= .001 || !extent(view.cam, site.sky, site.skyRadius * 1.3, view.width, view.height, box)) continue;
      const diameter = box.pixels / 1.3, pixelRadius = .5 * diameter * view.dpr;
      if (diameter < 4) continue;
      if (!started) { gl.bindVertexArray(vao); bloom.begin(); started = true; }
      const focused = resolvedHome && site.node.id === home;
      // Edge-on sprite columns overlap; compensate for this disk's projected area.
      const facing = dot(view.cam.back, site.frame.normal);
      const areaFraction = Math.hypot(facing, .10);
      const exposure = .60 * areaFraction;
      const light = site.light * site.light * exposure;
      // The inclined disk only covers a fraction of its enclosing circle. Keep
      // its actual radius for geometry and compensate each sample for the stars it represents.
      const areaSamples = Math.ceil(5 * pixelRadius * pixelRadius * Math.min(1, areaFraction));
      const samples = focused ? site.starCount : Math.min(site.starCount, Math.max(512, areaSamples));
      const cloudCount = focused ? 5000 : Math.min(5000, Math.max(64, Math.ceil(pixelRadius * 12)));
      clouds.use(view.cam, 0, light * 5000 / cloudCount, 0, view.dpr);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      gl.uniform1i(clouds.at("uCloudMap"), 0);
      seat(clouds, site, site.skyRadius, view.selected);
      gl.uniformMatrix3fv(clouds.at("uDiskFrame"), false, site.frame.matrix);
      gl.uniform1f(clouds.at("uPixelRadius"), pixelRadius);
      gl.uniform1f(clouds.at("uLuminosity"), site.luminosity);
      gl.drawArrays(gl.POINTS, 0, cloudCount);
      stars.use(view.cam, 0, light, 0, view.dpr);
      seat(stars, site, site.skyRadius, view.selected);
      gl.uniformMatrix3fv(stars.at("uDiskFrame"), false, site.frame.matrix);
      gl.uniform1f(stars.at("uPixelRadius"), pixelRadius);
      gl.uniform1f(stars.at("uLuminosity"), site.luminosity);
      gl.uniform1f(stars.at("uSampleArea"), site.starCount / samples);
      gl.drawArrays(gl.POINTS, 0, samples);
    }
    if (started) bloom.composite();
  }
  return { vao, draw };
}

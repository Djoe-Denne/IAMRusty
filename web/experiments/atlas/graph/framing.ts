import { dot, type V3 } from "../space";
import { depthWeights, worldDepth } from "./depth";
import { compactRadius } from "./galaxy-slice";
import type { GraphRegion } from "./scene";

export const scalePerShortSide = .39;
export const overview = { yaw: -.54, pitch: .17 };
export const reliefView = { yaw: -.43, pitch: .45 };

// Keep the GPU field, marks and CSS labels on the same camera.
export const mapViewGLSL = `
uniform vec3 target, right, up, back;
uniform vec2 viewport;
uniform float scale, perspective;
float mapScale(vec3 offset) {
  if(perspective<=0.) return scale;
  return scale*perspective/max(.01,perspective-dot(offset,back));
}
vec2 mapPixel(vec3 offset) {
  if(perspective>0. && perspective-dot(offset,back)<=.01) return vec2(1e8);
  return vec2(dot(offset,right),dot(offset,up))*mapScale(offset);
}
`;

export function cameraAxes(yaw: number, pitch: number, bearing: number) {
  const c = Math.cos(bearing), s = Math.sin(bearing);
  const turn = (x: number, y: number, z: number): V3 => [c * x - s * y, s * x + c * y, z];
  const cy = Math.cos(yaw), sy = Math.sin(yaw), cp = Math.cos(pitch), sp = Math.sin(pitch);
  return { right: turn(cy, 0, -sy), up: turn(sy * sp, cp, cy * sp), back: turn(sy * cp, -sp, cy * cp) };
}

// Keep north upright. Start with the familiar overview, then try the other
// side, a lower angle and two steeper views. No change of camera while panning.
const viewpoints = [
  overview, { yaw: .54, pitch: .17 }, { yaw: -.54, pitch: -.48 }, { yaw: .54, pitch: -.48 },
  { yaw: -.98, pitch: .33 }, { yaw: .98, pitch: .33 }, { yaw: -.34, pitch: .53 }, { yaw: .34, pitch: .53 },
].map(view => ({ ...view, ...cameraAxes(view.yaw, view.pitch, 0) }));

export function branchView(parent: GraphRegion, children: readonly GraphRegion[], zoom: number) {
  if (children.length < 2) return overview;
  const weights = depthWeights(zoom), z = worldDepth(parent.depth, weights);
  const scale = scalePerShortSide * zoom;
  const siblings = children.map(child => ({
    offset: [child.x - parent.x, child.y - parent.y, worldDepth(child.depth, weights) - z] as V3,
    radius: child.kind === "galaxy" ? scale * compactRadius(child) : 0,
  }));
  let best = overview, bestScore = -1;
  for (const view of viewpoints) {
    const points = siblings.map(({ offset, radius }) => ({
      x: scale * dot(offset, view.right), y: scale * dot(offset, view.up), radius,
    }));
    let extent = 0, spacing = 1;
    for (const [i, p] of points.entries()) {
      extent = Math.max(extent, Math.max(Math.abs(p.x), Math.abs(p.y)) + p.radius);
      for (const q of points.slice(i + 1)) {
        // Between disks, aim for a mean diameter of clear sky. Between the
        // labelled cluster knots, reserve a quarter of the viewport's short side.
        const desired = parent.kind === "cluster" ? 2 * (p.radius + q.radius) : .25;
        spacing = Math.min(spacing, Math.hypot(p.x - q.x, p.y - q.y) / desired);
      }
    }
    // Keep the overview if it already fits, including a 7% margin on each side.
    const score = Math.min(spacing, .43 / extent);
    if (score > bestScore) { best = view; bestScore = score; }
    if (score === 1) break;
  }
  return best;
}

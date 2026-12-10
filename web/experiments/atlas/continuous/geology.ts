import { clamp, cutHeight, type V3 } from "../space";
import { spread, type Pair, type Site, type World } from "./world";
import { reliefCell, reliefGrid } from "./relief-grid";

// Octaves and bands are fixed in the rock, including when a camera zooms past them.
export const ripples = [
  [3.8, 3.1, .081], [10.4, -7.8, .029], [-22.1, 25.3, .011],
  [55.6, 43.1, .0037], [113.2, -95.1, .0011], [-231.5, 194.3, .00031],
] as const;
export function elevation(world: World, x: number, z: number) {
  const u = x + .13 * Math.sin(z * 2.1 + .68) + .048 * Math.cos(z * 4.4 - x);
  const v = z + .10 * Math.sin(x * 1.85 - .68);
  const warp = 1.55 * Math.sin(v * 2.1 + .68);
  // Compact inverse-distance interpolation passes through each measured
  // summit. A neighbouring hill or a decorative fold cannot change its rank.
  let stone = 0, weights = 1;
  const c = world.relief;
  const grid = world.dense ? reliefGrid(world) : null;
  const indices = grid?.cells[reliefCell(grid, x, z)];
  const count = indices ? indices.length : c.length / 4;
  for (let j = 0; j < count; j++) {
    const i = indices?.[j] ?? j * 4;
    const dx = (x - (c[i] ?? 0)) * (c[i + 2] ?? 0);
    const dz = (z - (c[i + 1] ?? 0)) * (c[i + 2] ?? 0) * 1.19;
    const d2 = dx * dx + dz * dz, summit = c[i + 3] ?? 0;
    if (d2 < 1e-10) return summit;
    const w = Math.max(0, 1 - .68 * d2), weight = w * w * w / d2;
    weights += weight; stone += weight * summit;
  }
  let folds = 0;
  for (const [kx, kz, amplitude] of ripples) folds += amplitude * Math.sin(u * kx + v * kz + warp);
  return (.11 + folds + stone) / weights;
}
export function onSurface(world: World, x: number, z: number, tool: number): V3 {
  return [x, Math.min(elevation(world, x, z), cutHeight(tool)), z];
}
export function landmarkInRock(world: World, site: Site, tool: number): V3 {
  return onSurface(world, site.land[0], site.land[1], tool);
}

// Original specimen outline. Invert it only to centre the sampling mesh;
// all material, cutting, landmarks and heights are evaluated in actual world XYZ.
export function outline(u: number, v: number): Pair {
  return [spread.strates * (u * (3.15 - .24 * v * v + .09 * Math.sin(v * 5 + .68)) + .15 * v),
    spread.strates * v * (1.87 - .27 * u ** 4 + .085 * Math.sin(u * 7 - .68))];
}
export function chartAt(x: number, z: number): Pair {
  x /= spread.strates; z /= spread.strates;
  let u = clamp(x / 3.15, -.998, .998), v = clamp(z / 1.87, -.998, .998);
  for (let i = 0; i < 4; i++) {
    u = clamp((x - .15 * v) / (3.15 - .24 * v * v + .09 * Math.sin(v * 5 + .68)), -.998, .998);
    v = clamp(z / (1.87 - .27 * u ** 4 + .085 * Math.sin(u * 7 - .68)), -.998, .998);
  }
  return [u, v];
}

// A single connected mesh. The density of samples changes continuously, while
// both endpoints and the focus are fixed. There are no independent tile borders.
export function sampleAxis(t: number, focus: number, span: number) {
  const edge = t < 0 ? -1 - focus : 1 - focus;
  const core = Math.min(span, 1 - Math.abs(focus));
  return focus + core * t + (Math.abs(edge) - core) * t ** 3;
}

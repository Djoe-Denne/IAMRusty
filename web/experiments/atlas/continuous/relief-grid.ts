import type { World } from "./world";

// The polynomial peaks have compact support in warped (u,v), not world (x,z).
// Bin complete support boxes, retaining coefficient order in every cell: neither
// zoom nor the current visit can change the field or its summation order.
const cols = 32, rows = 24;
export interface ReliefGrid {
  bounds: [number, number, number, number];
  cells: readonly number[][];
  data: Float32Array<ArrayBuffer>;
  width: number;
}
const grids = new WeakMap<World, ReliefGrid>();
export function reliefCell(grid: ReliefGrid, u: number, v: number) {
  const [x, z, sx, sz] = grid.bounds;
  const col = Math.max(0, Math.min(cols - 1, Math.floor((u - x) * sx)));
  const row = Math.max(0, Math.min(rows - 1, Math.floor((v - z) * sz)));
  return row * cols + col;
}
export function reliefGrid(world: World): ReliefGrid {
  const cached = grids.get(world);
  if (cached) return cached;
  const c = world.relief;
  const support: { offset: number; u: number; v: number; radius: number }[] = [];
  let x = Infinity, z = Infinity, right = -Infinity, top = -Infinity;
  for (let i = 0; i < c.length; i += 4) {
    const u = c[i] ?? 0, v = c[i + 1] ?? 0, radius = Math.sqrt(1 / .68) / (c[i + 2] ?? 1);
    support.push({ offset: i, u, v, radius });
    x = Math.min(x, u - radius); right = Math.max(right, u + radius);
    z = Math.min(z, v - radius / 1.19); top = Math.max(top, v + radius / 1.19);
  }
  if (!c.length) { x = z = -1; right = top = 1; }
  const bounds: ReliefGrid["bounds"] = [x, z, cols / (right - x), rows / (top - z)];
  const cells: number[][] = Array.from({ length: cols * rows }, () => []);
  const grid: ReliefGrid = { bounds, cells, data: new Float32Array(0), width: 0 };
  for (const { offset, u, v, radius } of support) {
    // Pad by one cell as well as epsilon, covering CPU/GLSL boundary rounding.
    const r = radius + .00001;
    const lo = reliefCell(grid, u - r, v - r / 1.19);
    const hi = reliefCell(grid, u + r, v + r / 1.19);
    for (let row = Math.max(0, Math.floor(lo / cols) - 1); row <= Math.min(rows - 1, Math.floor(hi / cols) + 1); row++) {
      for (let col = Math.max(0, lo % cols - 1); col <= Math.min(cols - 1, hi % cols + 1); col++) {
        cells[row * cols + col]?.push(offset);
      }
    }
  }
  grid.width = 1 + Math.max(...cells.map(cell => cell.length));
  grid.data = new Float32Array(grid.width * rows * cols * 4);
  for (const [cell, indices] of cells.entries()) {
    const start = cell * grid.width * 4;
    grid.data[start] = indices.length;
    for (const [j, index] of indices.entries()) grid.data.set(c.subarray(index, index + 4), start + (j + 1) * 4);
  }
  grids.set(world, grid);
  return grid;
}

export const reliefBinsShader = `
uniform highp sampler2D uBins;
uniform vec4 uBinBounds;
int reliefBin(vec2 p) {
  ivec2 cell=ivec2(clamp(floor((p-uBinBounds.xy)*uBinBounds.zw),vec2(0.),vec2(31.,23.)));
  return cell.y*32+cell.x;
}
`;

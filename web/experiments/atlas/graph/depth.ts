/** Absolute group plane, community offset, and project offset, in six-year units. */
export type Depth = readonly [number, number, number];
const sixYears = 6 * 365.25 * 86_400_000;
export const maxProjectWeight = .68;

export function median(values: readonly number[]) {
  const sorted = [...values].sort((a, b) => a - b);
  const left = sorted[Math.floor((sorted.length - 1) / 2)], right = sorted[Math.floor(sorted.length / 2)];
  if (left === undefined || right === undefined) throw new Error("Cannot date an empty group");
  return (left + right) / 2;
}

export function calendarDepth(date: number, parent: number) {
  return (date - parent) / sixYears;
}

/** Leave the group plane fixed while progressively unfolding its children. */
export function depthWeights(zoom: number): Depth {
  // Keep a third of the thin stellar layer visible before close inspection.
  const projectReveal = (1 + 2 * smooth(2, 6, zoom)) / 3;
  return [1, .2 + .6 * smooth(1, 3.5, zoom), maxProjectWeight * projectReveal];
}

export const worldDepth = (depth: Depth, weights: Depth, projectFit = 1) =>
  depth[0] + depth[1] * weights[1] + depth[2] * weights[2] * projectFit;

function smooth(from: number, to: number, value: number) {
  const t = Math.min(1, Math.max(0, (value - from) / (to - from)));
  return t * t * (3 - 2 * t);
}

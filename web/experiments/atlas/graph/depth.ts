/** World Z of the supporting plane, galaxy offset, and the project's vertical date offset. */
export type Depth = readonly [number, number, number];
export type DepthMetric = "creation" | "activite" | "participants";
export type GalaxyLight = "population" | "etoiles";
export const depthOptions = [
  { id: "creation", label: "Date de création", near: "Les plus récents" },
  { id: "activite", label: "Dernière activité", near: "Actifs le plus récemment" },
  { id: "participants", label: "Participants actifs sur 30 j", near: "Plus de participants actifs" },
] as const satisfies readonly { id: DepthMetric; label: string; near: string }[];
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

/** The full span belongs to this set of siblings. Equal dates remain together. */
export function siblingDepth(dates: readonly number[], parentDate: number, reach: number) {
  const extent = dates.reduce((largest, time) => Math.max(largest, Math.abs(time - parentDate)), 0);
  return (time: number) => extent ? Math.sign(time - parentDate) * reach * Math.sqrt(Math.abs(time - parentDate) / extent) : 0;
}

/** Group and cluster planes stay fixed; galaxies and their thin stellar layers unfold separately. */
export function depthWeights(zoom: number): Depth {
  // Keep a third of the thin stellar layer visible before close inspection.
  const projectReveal = (1 + 2 * smooth(2, 6, zoom)) / 3;
  return [1, .65 + .35 * smooth(1, 3.5, zoom), maxProjectWeight * projectReveal];
}

export const worldDepth = (depth: Depth, weights: Depth, projectFit = 1) =>
  depth[0] + depth[1] * weights[1] + depth[2] * weights[2] * projectFit;

function smooth(from: number, to: number, value: number) {
  const t = Math.min(1, Math.max(0, (value - from) / (to - from)));
  return t * t * (3 - 2 * t);
}

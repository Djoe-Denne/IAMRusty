import type { Depth, DepthMetric } from "./depth";
import type { V3 } from "../space";
import { meshCategories } from "./territory-mesh";

export interface GraphPoint {
  id: string;
  name: string;
  x: number;
  y: number;
  depth: Depth;
}

export interface SystemPoint extends GraphPoint {
  kind: "project";
  community: string;
  category: number;
  stars: number;
}

export interface GraphRegion extends GraphPoint {
  kind: "group" | "cluster" | "galaxy";
  parent: string | null;
  count: number;
  radius: number;
}

export type Place = SystemPoint | GraphRegion;
export interface GalaxyRegion extends GraphRegion { members: readonly SystemPoint[] }
export interface GraphScene {
  projects: readonly SystemPoint[];
  galaxies: readonly GalaxyRegion[];
  clusters: readonly GraphRegion[];
  groups: readonly GraphRegion[];
}

// Number galaxies in tree order so an entire branch fits in two vertex
// attributes. These numbers only select lights; they are not map coordinates.
export function branchSpans(scene: GraphScene) {
  const spans = new Map<string, readonly [number, number]>();
  const children = [...scene.clusters, ...scene.galaxies];
  let next = 0;
  function visit(region: GraphRegion) {
    const first = next;
    if (region.kind === "galaxy") next++;
    else for (const child of children) if (child.parent === region.id) visit(child);
    spans.set(region.id, [first, next - 1]);
  }
  for (const group of scene.groups) visit(group);
  return (id: string) => {
    const span = spans.get(id);
    if (!span) throw new Error(`Région inconnue : ${id}`);
    return span;
  };
}

export interface GraphPose {
  x: number;
  y: number;
  z: number;
  communityOffset: number;
  projectOffset: number;
  zoom: number;
  yaw: number;
  pitch: number;
  bearing: number;
  view: "auto" | "free" | "profile" | "face" | "relief";
  depthMetric?: DepthMetric;
}

// Category tint is independent of the stellar profile and interaction light.
export const categoryColors: readonly string[] = meshCategories.map(category => category.colour);

export function categoryRgb(category: number): V3 {
  const hex = Number.parseInt((categoryColors[category] ?? "#a9b8bc").slice(1), 16);
  return [(hex >> 16) / 255, ((hex >> 8) & 255) / 255, (hex & 255) / 255];
}

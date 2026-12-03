import type { Depth } from "./depth";

export interface GraphPoint {
  id: string;
  name: string;
  x: number;
  y: number;
  depth: Depth;
  category: number;
  shape: number;
  stars: number;
}

export interface GraphCluster extends GraphPoint {
  count: number;
  radius: number;
}

export interface GraphScene {
  projects: readonly (GraphPoint & { community: string })[];
  clusters: readonly GraphCluster[];
  edges: readonly { source: number; target: number; weight: number }[];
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
}

// Dataset order: category and classification indices are never sorted by colour.
export const categoryColors: readonly string[] = [
  "#80bb91", "#83bbcf", "#c5a176", "#e7c56e", "#b8c878",
  "#e599a6", "#bb9cd6", "#8ba6e2", "#db9974", "#86c6bc",
];
// Circle, square, triangle, diamond, cross, ring, hexagon (shader forms 0–6).
export const shapeGlyphs: readonly string[] = ["●", "■", "▲", "◆", "✚", "○", "⬢"];

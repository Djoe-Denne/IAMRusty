import { destinations, type Place } from "./catalogue";
import type { Plate } from "./instruments";

export type V3 = [number, number, number];
export const origin: V3 = [0, 0, 0];
export const tau = Math.PI * 2;
export const clamp = (x: number, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, x));
export const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
export const mix3 = (a: V3, b: V3, t: number): V3 => [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)];
export const sub = (a: V3, b: V3): V3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
export const dot = (a: V3, b: V3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

export function seed(id: string) {
  let value = 2166136261;
  for (const letter of id) value = Math.imul(value ^ letter.charCodeAt(0), 16777619);
  return value >>> 0;
}
export function randomFrom(initial: number) {
  let state = initial;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 4294967296;
  };
}
export interface Anchor {
  node: Place;
  pos: V3;
  radius: number;
  phase: number;
  activity: number;
}
export interface Field {
  node: Place;
  plate: Plate;
  anchors: Anchor[];
  seed: number;
}

// Coordinates are in local instrument space. They are never presented as measured distances.
function seat(i: number, count: number, plate: Plate): V3 {
  const along = count > 1 ? i / (count - 1) : 0.5;
  if (plate === "contrepoint") return [2.4 + Math.sin(along * Math.PI) * 0.46, 1.28 - 2.56 * along, (along - 0.5) * 0.7];
  if (count === 1) return [0, 0, 0];
  if (count === 2) return [lerp(-1.6, 1.65, along), 0.05, lerp(0.55, -0.5, along)];
  const seats: V3[] = [[-2.0, 0.05, 0.28], [0.2, 0.19, -1.08], [2.12, -0.1, 0.24], [-0.32, -0.33, 1.48]];
  return seats[i] ?? [2 * Math.cos(along * tau), 0, Math.sin(along * tau)];
}
export function fieldFor(node: Place, plate: Plate): Field {
  // At a project's scale the specimen occupies the field; its exits are named in the caption.
  const items = node.kind === "project" ? [node] : destinations(node);
  return {
    plate, node, seed: seed(node.id) % 991,
    anchors: items.map((item, index) => {
      const local = seed(item.id);
      return {
        node: item, pos: seat(index, items.length, plate),
        radius: node.kind === "project" ? 1.92 : 0.47 + 0.28 * Math.sqrt(item.projects),
        activity: item.observations / Math.max(1, item.projects) / 20,
        phase: local % 628 / 100,
      };
    }),
  };
}

export const cutHeight = (tool: number) => 1.94 - tool * 2.02;
export function relief(field: Field, x: number, z: number) {
  const k = field.seed * 0.035;
  const u = x + 0.18 * Math.sin(z * 2.1 + k) + 0.09 * Math.cos(z * 4.4 - x);
  const v = z + 0.14 * Math.sin(x * 1.85 - k);
  let peaks = 0;
  for (const anchor of field.anchors) {
    const dx = (u - anchor.pos[0]) / (0.66 + anchor.radius * 0.55);
    const dz = (v - anchor.pos[2]) / (0.51 + anchor.radius * 0.36);
    peaks += (0.61 + anchor.radius * 0.64) * Math.exp(-1.24 * (dx * dx + dz * dz));
  }
  const fold = Math.sin(u * 3.8 + v * 3.1 + 1.7 * Math.sin(v * 2.1 + k));
  return 0.02 + peaks * (0.79 + 0.16 * fold) + 0.1 * fold
    + 0.043 * Math.sin(u * 11.4 - v * 7.8 + 1.8 * fold) + 0.014 * Math.sin(v * 27.1 + u * 13.2);
}
export function landmark(field: Field, anchor: Anchor, tool: number): V3 {
  if (field.plate !== "strates") return anchor.pos;
  const [x, , z] = anchor.pos;
  return [x, Math.min(relief(field, x, z), cutHeight(tool)), z];
}
export function cutReading(field: Field, tool: number, selected: Place | undefined) {
  const plane = cutHeight(tool);
  let exposed = 0, sample: Place | undefined;
  for (const anchor of field.anchors) {
    const height = relief(field, anchor.pos[0], anchor.pos[2]);
    if (plane >= height) continue;
    exposed++;
    if (anchor.node !== selected || !selected.children.length) continue;
    const depth = clamp((height - plane) / (height - cutHeight(1)));
    const index = Math.min(selected.children.length - 1, Math.floor(depth * selected.children.length));
    sample = selected.children[index];
  }
  return { exposed, sample };
}

export interface View { yaw: number; pitch: number; distance: number; tool: number }
export function defaultView(plate: Plate): View {
  if (plate === "strates") return { yaw: -0.32, pitch: 0.58, distance: 7.8, tool: 0.12 };
  if (plate === "contrepoint") return { yaw: -0.08, pitch: 0.075, distance: 7.15, tool: 0.5 };
  return { yaw: 0.14, pitch: 0.50, distance: 6.35, tool: 0 };
}
export interface Camera {
  target: V3; right: V3; up: V3; back: V3; distance: number; aspect: number; focal: number;
  // Continuous sky only: distance controls scale, clipDepth bounds either side
  // of the target plane. Omitted metadata retains every perspective sketch.
  orthographic?: boolean;
  clipDepth?: number;
}
export function camera(view: View, aspect: number, plate: Plate, target: V3 = origin): Camera {
  const cy = Math.cos(view.yaw), sy = Math.sin(view.yaw);
  const cp = Math.cos(view.pitch), sp = Math.sin(view.pitch);
  // Hang the deep-field plate diagonally in portrait; picking and travel share this basis.
  const portrait = plate === "sillage" ? clamp((1.32 - aspect) / 0.55) : 0;
  const roll = portrait * 0.76, c = Math.cos(roll), s = Math.sin(roll);
  return { target, right: [c * cy + s * sy * sp, -s * cp, -c * sy + s * cy * sp],
    up: [s * cy - c * sy * sp, c * cp, -s * sy - c * cy * sp], back: [sy * cp, sp, cy * cp],
    distance: view.distance * Math.max(1, (1.52 - portrait * 0.36) / aspect), aspect, focal: 2.31 };
}
export function project(pos: V3, cam: Camera) {
  const local = sub(pos, cam.target);
  const depth = Math.max(0.05, cam.distance - dot(local, cam.back));
  return [0.5 + dot(local, cam.right) * cam.focal / (2 * depth * cam.aspect),
    0.5 - dot(local, cam.up) * cam.focal / (2 * depth), depth] as const;
}

import { camera, clamp, defaultView, dot, lerp, mix3, sub, type Camera, type V3, type View } from "../space";
import { chartAt, landmarkInRock, onSurface, outline } from "./geology";
import { eyeDepth, screenPoint } from "./projection";
import { skyChildren } from "./sky-hierarchy";
import { spread, type Site, type World, type WorldPlate } from "./world";

export interface Pose extends View { target: V3 }
export type Bookmarks = WeakMap<object, Partial<Record<WorldPlate, Pose>>>;
export function worldCamera(p: Pose, aspect: number, plate: WorldPlate) {
  const cam = camera(p, aspect, plate, p.target);
  if (plate === "sillage") {
    // Keep XY semantic distance and +Z recency legible in both orientations.
    // The historical sketches retain their own portrait roll.
    cam.right = [Math.cos(p.yaw), 0, -Math.sin(p.yaw)];
    cam.up = [-Math.sin(p.yaw) * Math.sin(p.pitch), Math.cos(p.pitch), -Math.cos(p.yaw) * Math.sin(p.pitch)];
    cam.orthographic = true;
    cam.clipDepth = Math.max(64, cam.distance * 2);
  }
  return cam;
}
export const overviewDistance = (plate: WorldPlate) => defaultView(plate).distance * spread[plate] * (plate === "sillage" ? .8 : 1);
export function position(world: World, site: Site, plate: WorldPlate, tool: number): V3 {
  return plate === "strates" ? landmarkInRock(world, site, tool) : site.sky;
}
export function frameSite(world: World, site: Site, plate: WorldPlate, tool: number, aspect = 1.52): Pose {
  const view = defaultView(plate);
  if (plate === "sillage") {
    const pose: Pose = { ...view, yaw: 0, pitch: 0, tool, target: site.sky,
      distance: site.node.kind === "atlas" ? overviewDistance(plate) : site.skyRadius * 2.9 };
    const cam = worldCamera(pose, aspect, plate), scale = cam.distance / pose.distance;
    // Fit the real lights, not a fictional point at a group's centre. Only the
    // family entry inspects projects; folded domains never traverse that corpus.
    const children = site.node.kind === "atlas"
      ? site.node.children.flatMap(domain => domain.children)
      : site.node.kind === "domain" ? site.node.children : skyChildren(site.node, world.groups);
    for (const node of children) {
      const child = world.byId.get(node.id);
      if (!child) continue;
      const offset = sub(child.sky, pose.target), radius = child.skyRadius * 1.4;
      const span = Math.max((Math.abs(dot(offset, cam.right)) + radius) / aspect, Math.abs(dot(offset, cam.up)) + radius);
      pose.distance = Math.max(pose.distance, cam.focal * span / (.70 * scale));
    }
    return pose;
  }
  if (site.node.kind === "atlas") return { ...view, distance: overviewDistance(plate), tool, target: [0, .34, 0] };
  if (world.dense) {
    // High ground is read from above.
    const pitch = 1.33;
    const radius = site.landRadius;
    const target = position(world, site, plate, tool);
    const pose = { ...view, pitch, target, tool, distance: radius * (site.node.kind === "project" ? 4.3 : 2.9) };
    if (site.node.kind === "study") {
      // On a steep face, part of the survey can be closer to the eye than its
      // centre. Fit the actual stations when opening it, including label space.
      const cam = worldCamera(pose, 1.52, plate);
      for (const child of site.node.children) {
        const station = world.byId.get(child.id);
        if (!station) continue;
        const offset = sub(position(world, station, plate, tool), target);
        const span = Math.max(Math.abs(dot(offset, cam.right)) / cam.aspect, Math.abs(dot(offset, cam.up)));
        pose.distance = Math.max(pose.distance, dot(offset, cam.back) + cam.focal * span / .72);
      }
    }
    return pose;
  }
  return { ...view, tool, target: position(world, site, plate, tool),
    pitch: .88, distance: 2.75 * site.landRadius };
}
export function interpolatePose(from: Pose, to: Pose, progress: number): Pose {
  const t = progress * progress * (3 - 2 * progress);
  const yawDelta = Math.atan2(Math.sin(to.yaw - from.yaw), Math.cos(to.yaw - from.yaw));
  // A long crossing pulls out in proportion to actual world separation.
  const travel = Math.hypot(...from.target.map((x, i) => x - (to.target[i] ?? 0)));
  const arch = Math.max(0, travel - Math.max(from.distance, to.distance)) * 1.65 * Math.sin(Math.PI * t);
  return { target: mix3(from.target, to.target, t), yaw: from.yaw + yawDelta * t, pitch: lerp(from.pitch, to.pitch, t),
    tool: lerp(from.tool, to.tool, t), distance: from.distance * (to.distance / from.distance) ** t + arch };
}
export function fly(world: World, plate: WorldPlate, from: Pose, to: Pose, progress: number) {
  const pose = interpolatePose(from, to, progress);
  if (plate === "strates") {
    const clearance = (p: Pose) => p.target[1] - onSurface(world, p.target[0], p.target[2], p.tool)[1];
    const t = progress * progress * (3 - 2 * progress);
    pose.target[1] = onSurface(world, pose.target[0], pose.target[2], pose.tool)[1] + lerp(clearance(from), clearance(to), t);
  }
  return pose;
}

function rayAt(cam: Camera, x: number, y: number, width: number, height: number) {
  const u = (2 * x / width - 1) * cam.aspect / cam.focal, v = (1 - 2 * y / height) / cam.focal;
  return (depth: number): V3 => {
    const component = (i: 0 | 1 | 2) => cam.target[i] + cam.back[i] * (eyeDepth(cam) - depth)
      + (cam.right[i] * u + cam.up[i] * v) * (cam.orthographic ? cam.distance : depth);
    return [component(0), component(1), component(2)];
  };
}
// Hit the same projected ellipse as the folded galaxy. Only a pointer event
// needs this lookup, and the result belongs to the domain that contains it.
export function clusterMemberAt(world: World, here: Site, cam: Camera, width: number, height: number, x: number, y: number) {
  let best = 1, hit: { owner: string; depth: number } | undefined;
  const members = here.node.kind === "atlas" ? here.node.children.flatMap(domain => domain.children)
    : here.node.kind === "domain" || here.node.kind === "cluster" ? here.node.children : [];
  for (const node of members) {
    const family = world.byId.get(node.id);
    if (!family) continue;
    const p = screenPoint(family.sky, cam, width, height);
    if (p.depth < .002) continue;
    const radius = Math.max(5, 1.35 * p.pixels * family.skyRadius);
    const dx = x - p.x, dy = p.y - y;
    if (Math.abs(dx) > radius || Math.abs(dy) > radius) continue;
    const a = family.diskPhase * .74;
    const axis: V3 = [Math.cos(a), Math.sin(a), 0];
    const normal: V3 = [0, 0, 1];
    const ux = dot(axis, cam.right), uy = dot(axis, cam.up), length = Math.hypot(ux, uy);
    const c = length > .01 ? ux / length : 1, s = length > .01 ? uy / length : 0;
    const minor = Math.max(5, radius * Math.max(.26, Math.abs(dot(normal, cam.back))));
    const relative = ((dx * c + dy * s) / radius) ** 2 + ((dy * c - dx * s) / minor) ** 2;
    if (relative < best) {
      const owner = here.node.kind === "atlas" ? node.parent : here.node.kind === "domain" ? world.groups.ofFamily.get(node) ?? node : node;
      best = relative; hit = { owner: owner?.id ?? node.id, depth: p.depth };
    }
  }
  return hit;
}
export function underPointer(world: World, here: Site, plate: WorldPlate, cam: Camera, width: number, height: number,
  x: number, y: number, tool: number) {
  const ray = rayAt(cam, x, y, width, height);
  if (plate === "sillage") {
    const member = clusterMemberAt(world, here, cam, width, height, x, y);
    if (member) return ray(member.depth);
    let best = 1, depth = eyeDepth(cam);
    for (const node of skyChildren(here.node, world.groups)) {
      const site = world.byId.get(node.id);
      if (!site) continue;
      const p = screenPoint(site.sky, cam, width, height);
      if (p.depth < .002) continue;
      const radius = clamp(p.pixels * site.skyRadius * .20, 7, 54);
      const relative = Math.hypot(x - p.x, y - p.y) / radius;
      if (relative < best) { best = relative; depth = lerp(eyeDepth(cam), p.depth, (1 - relative ** 2) ** 2); }
    }
    return ray(depth);
  }
  const delta = (depth: number) => {
    const [px, py, pz] = ray(depth);
    return py - onSurface(world, px, pz, tool)[1];
  };
  let a = .001;
  for (let b = a + cam.distance * .029; b < cam.distance + 11; b += Math.max(.002, b * .055 + cam.distance * .026)) {
    if (delta(b) <= 0) {
      let end = b;
      for (let j = 0; j < 11; j++) {
        const mid = (a + end) / 2;
        if (delta(mid) > 0) a = mid; else end = mid;
      }
      const hit = ray((a + end) / 2), chart = outline(...chartAt(hit[0], hit[2]));
      // The analytical rock extends past the hand-cut edge. The paper around
      // the specimen is not another surface to which the wheel should fly.
      return Math.hypot(chart[0] - hit[0], chart[1] - hit[2]) < .02 ? hit : cam.target;
    }
    a = b;
  }
  return ray(cam.distance);
}
export function zoomPose(pose: Pose, delta: number, point: V3, plate: WorldPlate, minDistance = .024): Pose {
  const distance = clamp(pose.distance * Math.exp(clamp(delta * .0014, -1.7, 1.7)), minDistance, overviewDistance(plate) * 2.4);
  const ratio = distance / pose.distance;
  const target = mix3(point, pose.target, ratio);
  return { ...pose, distance, target };
}

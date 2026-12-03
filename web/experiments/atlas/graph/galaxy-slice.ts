import { stellarDepthLimit } from "../continuous/disk-profile";
import { seed } from "../space";
import { maxProjectWeight } from "./depth";
import type { GalaxyRegion, GraphRegion } from "./scene";

export const diskPhase = (id: string) => seed(id) / 4294967296 * Math.PI * 2;

/** The same physical radius is used for the optical disk and its dated systems. */
export function galaxyRadius(galaxy: GraphRegion, opening = 0) {
  const compact = .042 + .42 * Math.min(.20, galaxy.radius);
  const resolved = Math.max(compact, Math.min(.56, galaxy.radius));
  return compact + opening * (resolved - compact);
}

export function galaxySlice(galaxy: GalaxyRegion) {
  const openRadius = galaxyRadius(galaxy, 1), phase = diskPhase(galaxy.id);
  const seats = galaxy.members.filter(p => p.depth[2] !== 0).map(p => ({
    limit: stellarDepthLimit(p.x - galaxy.x, p.y - galaxy.y, phase, Math.sign(p.depth[2]), openRadius),
    height: Math.abs(p.depth[2]) * maxProjectWeight,
  }));
  // Use one positive scale for all dates. Clamping individual stars to the
  // faces of the disk would merge distinct dates and erase their ordering.
  function fit(radius: number) {
    let scale = 1;
    for (const seat of seats) scale = Math.min(scale, seat.limit(radius) / seat.height);
    return scale;
  }
  const compact = fit(galaxyRadius(galaxy)), resolved = fit(openRadius);
  return { compact, at(opening: number) {
    if (opening === 0) return compact;
    if (opening === 1) return resolved;
    return fit(galaxyRadius(galaxy, opening));
  } };
}

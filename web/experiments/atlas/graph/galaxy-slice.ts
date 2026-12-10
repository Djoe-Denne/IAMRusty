import { stellarDepthLimit } from "../continuous/disk-profile";
import { seed } from "../space";
import { maxProjectWeight } from "./depth";
import { diskAddress, diskFrame } from "./disk-frame";
import type { GalaxyRegion, GraphRegion } from "./scene";

export const diskPhase = (id: string) => seed(id) / 4294967296 * Math.PI * 2;

function visitCoreRadius(galaxy: GraphRegion) {
  return .042 + .42 * Math.min(.20, galaxy.radius);
}

// Leave space between spiral arms when several galaxies share the same view.
export const compactRadius = (galaxy: GraphRegion) => .72 * visitCoreRadius(galaxy);

export function galaxySlice(galaxy: GalaxyRegion) {
  const frame = diskFrame(galaxy.id), phase = diskPhase(galaxy.id), compactSize = compactRadius(galaxy);
  const visitRadius = visitCoreRadius(galaxy);
  let openRadius = visitRadius;
  const seats = galaxy.members.flatMap(p => {
    const [u, v] = diskAddress(frame, p.x - galaxy.x, p.y - galaxy.y);
    openRadius = Math.max(openRadius, Math.hypot(u, v));
    if (p.depth[2] === 0) return [];
    return [{ limit: stellarDepthLimit(u, v, phase, Math.sign(p.depth[2]), frame.slope),
      height: Math.abs(p.depth[2]) * frame.normal[2] * maxProjectWeight }];
  });
  // Keep the visited disk thick enough to read its dates even when zooming back out.
  const radiusAt = (opening: number) => visitRadius + opening * (openRadius - visitRadius);
  // Use one positive scale for all dates. Clamping individual stars to the
  // faces of the disk would merge distinct dates and erase their ordering.
  function fit(radius: number) {
    let scale = 1;
    for (const seat of seats) scale = Math.min(scale, seat.limit(radius) / seat.height);
    return scale;
  }
  const compact = fit(compactSize), resolved = fit(openRadius);
  let lastOpening = NaN, lastFit = resolved;
  return { galaxy, frame, phase, compactSize, radiusAt, compact, at(opening: number) {
    if (opening === 1) return resolved;
    if (opening !== lastOpening) {
      lastFit = fit(radiusAt(opening));
      lastOpening = opening;
    }
    return lastFit;
  } };
}
export type GalaxySlice = ReturnType<typeof galaxySlice>;

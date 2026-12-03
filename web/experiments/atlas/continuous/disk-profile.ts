// The disk's local vertical axis is world Z. Both the gas and the stellar
// grains follow this warp; their outer scale heights differ slightly.
const warp = .036, stellarRim = .055, bulge = .12, falloff = 5, edge = 1.3;
const rotation = .74, twist = 3;

export const diskProfileGLSL = `
const float diskEdge=${String(edge)}, stellarRim=${String(stellarRim)};
float diskRotation(float phase) { return phase*${String(rotation)}; }
float diskWarp(float r, float angle, float phase) {
  return ${String(warp)}*sin(2.*angle+r*${twist.toFixed(1)}+phase)*r;
}
float diskHeight(float r, float rim) {
  return rim+${String(bulge)}*exp(-${falloff.toFixed(1)}*r);
}`;

/** Distance available from the median plane towards this star's side of the disk. */
export function stellarDepthLimit(dx: number, dy: number, phase: number, side: number, openRadius: number) {
  const distance = Math.hypot(dx, dy), openR = Math.min(edge, distance / openRadius);
  const angle = Math.atan2(dy, dx) - phase * rotation;
  const openBend = side * Math.sin(2 * angle + openR * twist + phase);
  return (radius: number) => {
    const r = Math.min(edge, distance / radius);
    // At full opening use the actual warped face. In a smaller disk the sine
    // can change by at most its angle change. This inner bound widens continuously
    // as the disk opens without ever putting the star beyond that face.
    const bend = Math.max(-1, openBend - twist * (r - openR));
    return radius * (stellarRim + bulge * Math.exp(-falloff * r) + warp * r * bend);
  };
}

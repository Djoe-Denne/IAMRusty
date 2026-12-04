// In disk coordinates, gas and stars share the warp but not quite the same rim.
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

/** Distance a date can travel along the normal while its published world XY stays fixed. */
export function stellarDepthLimit(u: number, v: number, phase: number, side: number, slope: number) {
  // At normal height h the XY constraint shifts the in-plane address by h*tan(i).
  // Bound how fast the warped face can approach that moving address: the rim
  // gradient is at most bulge*falloff; differentiating r*sin(2a+twist*r)
  // contributes at most 1 (radius) + 2 (angle) + twist*edge.
  const approach = 1 + slope * (bulge * falloff + warp * (3 + twist * edge));
  return (radius: number) => {
    let height = 0;
    for (let step = 0; step < 6; step++) {
      const across = v + side * height * slope;
      const r = Math.min(edge, Math.hypot(u, across) / radius);
      const angle = Math.atan2(across, u) - phase * rotation;
      const bend = side * warp * r * Math.sin(2 * angle + twist * r + phase);
      const face = radius * (stellarRim + bulge * Math.exp(-falloff * r) + bend);
      // Even if the face slopes towards us at its fastest possible rate, every
      // height up to this step is inside. Stopping early stays conservative.
      height += (face - height) / approach;
    }
    return height;
  };
}

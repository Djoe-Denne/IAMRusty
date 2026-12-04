import { randomFrom, seed, tau, type V3 } from "../space";

/** A rigid, ID-seeded orientation in the map, independent of the camera. */
export function diskFrame(id: string) {
  const random = randomFrom(seed(`inclination/${id}`));
  const bearing = tau * random(), inclination = (16 + 52 * random()) * Math.PI / 180;
  const x = Math.cos(bearing), y = Math.sin(bearing);
  const c = Math.cos(inclination), s = Math.sin(inclination);
  const axis: V3 = [x, y, 0], across: V3 = [-y * c, x * c, s], normal: V3 = [y * s, -x * s, c];
  return { axis, across, normal, slope: s / c, matrix: new Float32Array([...axis, ...across, ...normal]) };
}
export type DiskFrame = ReturnType<typeof diskFrame>;

/** In-plane coordinates at the intersection of a published XY address and the median plane. */
export function diskAddress(frame: DiskFrame, dx: number, dy: number): [number, number] {
  const [x, y] = frame.axis;
  return [dx * x + dy * y, (-dx * y + dy * x) / frame.normal[2]];
}

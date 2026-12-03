import type { Place } from "../catalogue";
import { randomFrom, seed, tau } from "../space";
import type { Pair } from "./world";

// A synthetic spring strength, keyed by its two endpoints. It never uses an
// observation or project total. Mix the hash again so sequential fixture IDs
// do not create a gradient in the layout.
export function edgeWeight(a: string, b: string) {
  let h = seed(a < b ? `${a}/${b}` : `${b}/${a}`);
  h = Math.imul(h ^ h >>> 16, 0x7feb352d);
  h = Math.imul(h ^ h >>> 15, 0x846ca68b);
  return ((h ^ h >>> 16) >>> 0) / 4294967296;
}

// Warp the permanent survey seats toward four local concentrations. The
// warp depends on the parent and the individual seat, never on a neighbour:
// inserting even an earlier-sorting record cannot move an existing one.
export function weightedSeats(parent: Place): Map<Place, Pair> {
  const seats = new Map<Place, Pair>();
  const rng = randomFrom(seed(`coasts/${parent.id}`)), phase = tau * rng();
  const families = parent.kind === "domain", capacity = families ? 50 : 100;
  const knots = Array.from({ length: 4 }, (_, i) => {
    const angle = phase + (i + rng() * .68) * tau / 4, reach = .35 + .38 * rng();
    return { x: reach * Math.cos(angle), y: reach * Math.sin(angle) };
  });
  for (const node of parent.children) {
    const slot = node.slot ?? seed(node.id), strength = edgeWeight(parent.id, node.id);
    const r = .91 * Math.sqrt((slot % capacity + .5) / capacity);
    const angle = phase + slot * 2.39996323 + .45 * r + .065 * (strength - .5);
    const x = r * Math.cos(angle), y = r * Math.sin(angle);
    let nearest = Infinity, dx = 0, dy = 0;
    for (const knot of knots) {
      const d = (knot.x - x) ** 2 + (knot.y - y) ** 2;
      if (d < nearest) { nearest = d; dx = knot.x - x; dy = knot.y - y; }
    }
    const pull = families ? .25 + .25 * strength : .06 + .08 * strength;
    seats.set(node, [x + pull * dx, y + pull * dy]);
  }
  return seats;
}

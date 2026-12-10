import { lineage, type Place } from "../catalogue";
import { clamp, lerp } from "../space";

// A domain, family or project opens only by visiting it. A moving camera never
// opens places. Track the few changing ancestors so a second click can reverse
// a half-open branch without moving or redrawing two copies of a landmark.
export class OpenBranch {
  readonly weights = new Map<Place, number>();
  private changes: { node: Place; start: number; end: number }[] = [];
  private since = 0;
  get moving() { return this.changes.length !== 0; }
  visit(place: Place, animate: boolean, now: number, ancestors: readonly Place[] = lineage(place)) {
    this.sample(now);
    const path = new Set(ancestors);
    this.changes = [];
    for (const node of new Set([...path, ...this.weights.keys()])) {
      const start = this.weights.get(node) ?? 0, end = Number(path.has(node));
      if (start !== end) this.changes.push({ node, start, end });
    }
    this.since = now;
    if (!animate) this.finish();
  }
  sample(now: number) {
    const t = clamp((now - this.since) / 900);
    if (t === 1) { this.finish(); return; }
    if (t === 0) return;
    for (const c of this.changes) this.weights.set(c.node, lerp(c.start, c.end, t * t * (3 - 2 * t)));
  }
  finish() {
    for (const c of this.changes) {
      if (c.end) this.weights.set(c.node, c.end); else this.weights.delete(c.node);
    }
    this.changes = [];
  }
}

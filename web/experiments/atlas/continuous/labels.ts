import { clamp, type Camera } from "../space";
import { attachLabel, attachPoint, placeLabel, type LabelBox } from "../label-layout";
import { position } from "./navigation";
import { screenPoint } from "./projection";
import type { Site, World, WorldPlate } from "./world";

interface Label { button: HTMLButtonElement; flag: HTMLElement; site: Site; width: number; height: number }
interface Leader { x: number; y: number; endX: number; endY: number }

function leaderTo(x: number, y: number, box: LabelBox): Leader {
  return { x, y, endX: clamp(x, box.x, box.x + box.w), endY: clamp(y, box.y, box.y + box.h) };
}

// The separating axes of a rectangle and a segment are its two sides and
// the normal to the segment. This includes short, vertical and diagonal leads.
function crosses(lead: Leader, box: LabelBox) {
  const { x, y, endX, endY } = lead;
  if (Math.max(x, endX) < box.x || Math.min(x, endX) > box.x + box.w ||
      Math.max(y, endY) < box.y || Math.min(y, endY) > box.y + box.h) return false;
  const dx = endX - x, dy = endY - y;
  const side = dx * (box.y + box.h / 2 - y) - dy * (box.x + box.w / 2 - x);
  return 2 * Math.abs(side) <= Math.abs(dx) * box.h + Math.abs(dy) * box.w;
}

// Keep names off the centres of the visible galaxies. Only the domain gets
// a button; these boxes reserve ink, they are not extra navigation targets.
function reserveGalaxies(world: World, domain: Site, cam: Camera, w: number, h: number, occupied: LabelBox[]) {
  let bounds: LabelBox | undefined;
  for (const node of domain.node.children) {
    const family = world.byId.get(node.id);
    if (!family) continue;
    const p = screenPoint(family.sky, cam, w, h);
    if (p.depth <= .002 || p.x < 0 || p.y < 0 || p.x > w || p.y > h) continue;
    const r = domain.node.kind === "cluster" ? Math.max(5, family.skyRadius * p.pixels * 1.4) : clamp(family.skyRadius * p.pixels, 3, 10);
    const box = { x: p.x - r, y: p.y - r, w: 2 * r, h: 2 * r };
    occupied.push(box);
    if (!bounds) bounds = { ...box };
    else {
      const right = Math.max(bounds.x + bounds.w, box.x + box.w), bottom = Math.max(bounds.y + bounds.h, box.y + box.h);
      bounds.x = Math.min(bounds.x, box.x); bounds.y = Math.min(bounds.y, box.y);
      bounds.w = right - bounds.x; bounds.h = bottom - bounds.y;
    }
  }
  return bounds;
}

// A group name belongs beside its real member disks, not at a viewport rail.
// Search short local offsets before falling back to the global margins. The
// same occupied set protects every other pin, galaxy disk, control and caption.
function clusterLabel(x: number, y: number, label: Label, bounds: LabelBox, w: number, h: number,
  occupied: LabelBox[], accepts?: (box: LabelBox) => boolean) {
  let best: LabelBox | undefined, nearest = Infinity;
  const consider = (left: number, top: number) => {
    const box = { x: left, y: top, w: label.width, h: label.height };
    if (left < 8 || left + box.w > w - 8 || top < 28 || top + box.h > h - 44) return;
    if (occupied.some(o => o.x < left + box.w + 3 && o.x + o.w > left - 3 && o.y < top + box.h + 2 && o.y + o.h > top - 2)) return;
    const distance = Math.hypot(clamp(x, left, left + box.w) - x, clamp(y, top, top + box.h) - y);
    if (distance < nearest && (!accepts || accepts(box))) { nearest = distance; best = box; }
  };
  for (const gap of [8, 20, 36, 56, 80, 112]) {
    for (const shift of [0, -1, 1, -2, 2]) {
      const top = y - label.height / 2 + shift * (label.height + 8);
      consider(bounds.x - gap - label.width, top);
      consider(bounds.x + bounds.w + gap, top);
    }
    for (const left of [x - label.width / 2, bounds.x, bounds.x + bounds.w - label.width]) {
      consider(left, bounds.y - gap - label.height);
      consider(left, bounds.y + bounds.h + gap);
    }
  }
  return best;
}

// In a dense portrait field there may be room for names only in the margins.
// Each stays connected to its real point.
function marginLabel(x: number, y: number, label: Label, w: number, h: number, occupied: LabelBox[],
  accepts?: (box: LabelBox) => boolean) {
  let best: LabelBox | undefined, nearest = Infinity;
  for (const left of [4, w - label.width - 4]) for (let top = 36; top + label.height <= h - 43; top += label.height + 4) {
    const box = { x: left, y: top, w: label.width, h: label.height };
    if (occupied.some(o => o.x < left + box.w + 3 && o.x + o.w > left - 3 && o.y < top + box.h + 2 && o.y + o.h > top - 2)) continue;
    const distance = Math.hypot(clamp(x, left, left + box.w) - x, clamp(y, top, top + box.h) - y);
    if (distance < nearest && (!accepts || accepts(box))) { nearest = distance; best = box; }
  }
  return best;
}

export class WorldLabels {
  private labels: Label[] = [];
  private visible: { id: string; x: number; y: number }[] = [];
  private stage: HTMLElement | null = null;
  private layer: HTMLElement | null = null;
  clear() { this.labels = []; this.visible = []; this.stage = null; this.layer = null; }
  bind(layer: HTMLElement, world: World) {
    this.clear();
    this.layer = layer;
    if (world.dense) this.stage = layer.parentElement;
    this.labels = Array.from(layer.querySelectorAll("button[data-mark]")).flatMap(button => {
      if (!(button instanceof HTMLButtonElement)) return [];
      const site = world.byId.get(button.dataset.mark ?? "");
      const flag = button.querySelector<HTMLElement>(".flag");
      return site && flag ? [{ button, flag, site, width: 0, height: 0 }] : [];
    });
    this.measure();
  }
  measure() {
    for (const l of this.labels) {
      const element = l.button.hasAttribute("data-dot") ? l.flag : l.button;
      l.width = Math.max(24, element.offsetWidth); l.height = Math.max(24, element.offsetHeight);
    }
  }
  project(world: World, plate: WorldPlate, cam: Camera, w: number, h: number,
    tool: number, selected: string | null, opening: number) {
    // Reserve all point hit areas before placing even the selected name. A
    // label may move to the other side of a pin, but must never steal its tap.
    const dense = world.dense, pinRadius = dense ? 6 : 12, occupied: LabelBox[] = [];
    const profile = plate === "sillage" && cam.right[2] > .999 && cam.up[1] > .999;
    if (this.layer && this.layer.hasAttribute("data-date-profile") !== profile) {
      this.layer.toggleAttribute("data-date-profile", profile);
      this.measure();
    }
    if (this.stage) {
      const rect = this.stage.getBoundingClientRect();
      for (const control of this.stage.querySelectorAll(".survey-head > *, .apparatus > *")) {
        const box = control.getBoundingClientRect();
        if (box.width) occupied.push({ x: box.x - rect.x, y: box.y - rect.y, w: box.width, h: box.height });
      }
    }
    const ordered = [...this.labels].sort((a, b) => Number(b.site.node.id === selected) - Number(a.site.node.id === selected));
    const projected = ordered.map(label => {
      const p = screenPoint(position(world, label.site, plate, tool), cam, w, h);
      const eligible = opening > .06 && p.depth > .002
        && p.x >= 6 && p.x <= w - 6 && p.y >= 28 && p.y <= h - 44;
      const pin = { x: p.x - pinRadius, y: p.y - pinRadius, w: 2 * pinRadius, h: 2 * pinRadius };
      if (eligible) occupied.push(pin);
      const bounds = plate === "sillage" && (label.site.node.kind === "domain" || label.site.node.kind === "cluster")
        ? reserveGalaxies(world, label.site, cam, w, h, occupied) : undefined;
      return { label, p, eligible, pin, bounds };
    });
    this.visible = [];
    const inView = projected.reduce((n, item) => n + Number(item.eligible), 0);
    // At a crowded scale, letter only a few widely distributed stations. All
    // the other stations keep their own point, keyboard target and Index name.
    const stride = dense && inView > 12 ? Math.ceil(inView / (w < 520 ? 4 : 12)) : 1;
    let visibleIndex = 0, lastNamedGroup = -1;
    const leaders: Leader[] = [];
    for (const { label, p, eligible, pin, bounds } of projected) {
      const { site, button } = label;
      const group = eligible ? Math.floor(visibleIndex++ / stride) : -1;
      const named = eligible && (group !== lastNamedGroup || site.node.id === selected || button === document.activeElement);
      // Try the next station in this group if this one has no clear line.
      // A resting name may not cross another point or cover an earlier lead.
      const clearLead = named && stride > 1 ? (box: LabelBox) => {
        const lead = leaderTo(p.x, p.y, box);
        return !occupied.some(obstacle => obstacle !== pin && crosses(lead, obstacle))
          && !leaders.some(prior => crosses(prior, box));
      } : undefined;
      let box = named ? placeLabel(p.x, p.y, label.width, label.height, w, h, occupied, pinRadius, clearLead) : undefined;
      if (!box && named && plate === "sillage" && site.node.kind === "cluster" && bounds) {
        box = clusterLabel(p.x, p.y, label, bounds, w, h, occupied, clearLead);
      }
      if (!box && named && (dense || site.node.kind === "domain")) box = marginLabel(p.x, p.y, label, w, h, occupied, clearLead);
      const point = dense && eligible && !box;
      button.toggleAttribute("data-dot", point);
      if (!box && !point && button === document.activeElement) button.closest<HTMLElement>(".stage")?.focus({ preventScroll: true });
      button.style.visibility = box || point ? "visible" : "hidden";
      if (!box && !point) continue;
      button.style.opacity = String(opening);
      this.visible.push({ id: site.node.id, x: p.x, y: p.y });
      if (box) {
        lastNamedGroup = group;
        if (clearLead) leaders.push(leaderTo(p.x, p.y, box));
        occupied.push(box); attachLabel(button, box, p.x, p.y, true);
      } else {
        // The canvas already picks the nearest centre, including the space
        // around a dot. Its native hover/focus button must not steal a closer
        // neighbour's tap, even when an orbit projects two stations together.
        let radius = 5;
        for (const other of projected) if (other.eligible && other.label !== label) {
          radius = Math.min(radius, .49 * Math.max(Math.abs(p.x - other.p.x), Math.abs(p.y - other.p.y)));
        }
        attachPoint(button, p.x, p.y, w, radius);
      }
    }
  }
  pick(x: number, y: number, radius = 30) {
    let best = radius, id: string | null = null;
    for (const v of this.visible) {
      const d = Math.hypot(v.x - x, v.y - y);
      if (d < best) { best = d; id = v.id; }
    }
    return id;
  }
}

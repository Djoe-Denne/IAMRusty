import { clamp, type Camera } from "../space";
import { attachLabel, attachPoint, placeLabel, type LabelBox } from "../label-layout";
import { position } from "./navigation";
import { screenPoint } from "./projection";
import type { Site, World, WorldPlate } from "./world";

interface Label { button: HTMLButtonElement; flag: HTMLElement; site: Site; width: number; height: number }

// In a dense portrait field there may be room for names only in the margins.
// Each stays connected to its real point.
function marginLabel(x: number, y: number, label: Label, w: number, h: number, occupied: LabelBox[]) {
  let best: LabelBox | undefined, nearest = Infinity;
  for (const left of [4, w - label.width - 4]) for (let top = 36; top + label.height <= h - 43; top += label.height + 4) {
    const box = { x: left, y: top, w: label.width, h: label.height };
    if (occupied.some(o => o.x < left + box.w + 3 && o.x + o.w > left - 3 && o.y < top + box.h + 2 && o.y + o.h > top - 2)) continue;
    const distance = Math.hypot(clamp(x, left, left + box.w) - x, clamp(y, top, top + box.h) - y);
    if (distance < nearest) { nearest = distance; best = box; }
  }
  return best;
}

export class WorldLabels {
  private labels: Label[] = [];
  private visible: { id: string; x: number; y: number }[] = [];
  private stage: HTMLElement | null = null;
  clear() { this.labels = []; this.visible = []; this.stage = null; }
  bind(layer: HTMLElement, world: World) {
    this.clear();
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
      if (eligible) occupied.push({ x: p.x - pinRadius, y: p.y - pinRadius, w: 2 * pinRadius, h: 2 * pinRadius });
      return { label, p, eligible };
    });
    this.visible = [];
    const inView = projected.reduce((n, item) => n + Number(item.eligible), 0);
    // At a crowded scale, letter only a few widely distributed stations. All
    // the other stations keep their own point, keyboard target and Index name.
    const stride = dense && inView > 12 ? Math.ceil(inView / (w < 520 ? 4 : 12)) : 1;
    let visibleIndex = 0;
    for (const { label, p, eligible } of projected) {
      const { site, button } = label;
      const named = eligible && (visibleIndex++ % stride === 0 || site.node.id === selected || button === document.activeElement);
      let box = named ? placeLabel(p.x, p.y, label.width, label.height, w, h, occupied, pinRadius) : undefined;
      if (!box && named && dense) box = marginLabel(p.x, p.y, label, w, h, occupied);
      const point = dense && eligible && !box;
      button.toggleAttribute("data-dot", point);
      if (!box && !point && button === document.activeElement) button.closest<HTMLElement>(".stage")?.focus({ preventScroll: true });
      button.style.visibility = box || point ? "visible" : "hidden";
      if (!box && !point) continue;
      button.style.opacity = String(opening);
      this.visible.push({ id: site.node.id, x: p.x, y: p.y });
      if (box) { occupied.push(box); attachLabel(button, box, p.x, p.y, true); }
      else attachPoint(button, p.x, p.y, w);
    }
  }
  pick(x: number, y: number) {
    let best = 30, id: string | null = null;
    for (const v of this.visible) {
      const d = Math.hypot(v.x - x, v.y - y);
      if (d < best) { best = d; id = v.id; }
    }
    return id;
  }
}

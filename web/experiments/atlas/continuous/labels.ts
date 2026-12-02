import { type Camera } from "../space";
import { attachLabel, placeLabel, type LabelBox } from "../label-layout";
import { position } from "./navigation";
import { screenPoint } from "./projection";
import type { Site, World, WorldPlate } from "./world";

interface Label { button: HTMLButtonElement; site: Site; width: number; height: number }
export class WorldLabels {
  private labels: Label[] = [];
  private visible: { id: string; x: number; y: number }[] = [];
  clear() { this.labels = []; this.visible = []; }
  bind(layer: HTMLElement, world: World) {
    this.clear();
    this.labels = Array.from(layer.querySelectorAll("button[data-mark]")).flatMap(button => {
      if (!(button instanceof HTMLButtonElement)) return [];
      const site = world.byId.get(button.dataset.mark ?? "");
      return site ? [{ button, site, width: 0, height: 0 }] : [];
    });
    this.measure();
  }
  measure() {
    for (const l of this.labels) {
      l.width = l.button.offsetWidth; l.height = l.button.offsetHeight;
    }
  }
  project(world: World, plate: WorldPlate, cam: Camera, w: number, h: number,
    tool: number, selected: string | null, opening: number) {
    // Reserve all point hit areas before placing even the selected name. A
    // label may move to the other side of a pin, but must never steal its tap.
    const pinRadius = 12, occupied: LabelBox[] = [];
    const ordered = [...this.labels].sort((a, b) => Number(b.site.node.id === selected) - Number(a.site.node.id === selected));
    const projected = ordered.map(label => {
      const p = screenPoint(position(world, label.site, plate, tool), cam, w, h);
      const eligible = opening > .06 && p.depth > .002
        && p.x >= 6 && p.x <= w - 6 && p.y >= 28 && p.y <= h - 44;
      if (eligible) occupied.push({ x: p.x - pinRadius, y: p.y - pinRadius, w: 2 * pinRadius, h: 2 * pinRadius });
      return { label, p, eligible };
    });
    this.visible = [];
    for (const { label, p, eligible } of projected) {
      const { site, button } = label;
      const box = eligible ? placeLabel(p.x, p.y, label.width, label.height, w, h, occupied, pinRadius) : undefined;
      if (!box && button === document.activeElement) button.closest<HTMLElement>(".stage")?.focus({ preventScroll: true });
      button.style.visibility = box ? "visible" : "hidden";
      if (!box) continue;
      button.style.opacity = String(opening);
      occupied.push(box); this.visible.push({ id: site.node.id, x: p.x, y: p.y });
      attachLabel(button, box, p.x, p.y, true);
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

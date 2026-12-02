import { type Camera } from "../space";
import { attachLabel, placeLabel, type LabelBox } from "../label-layout";
import { position } from "./navigation";
import { screenPoint } from "./projection";
import type { Site, World, WorldPlate } from "./world";

interface Label { button: HTMLButtonElement; site: Site; width: number; height: number }
export class WorldLabels {
  private labels: Label[] = [];
  private visible: { id: string; x: number; y: number }[] = [];
  bind(layer: HTMLElement, world: World) {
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
    here: Site, tool: number, selected: string | null) {
    const occupied: LabelBox[] = [];
    this.visible = [];
    const rank = (s: Site) => s.node.id === selected ? 0 : s.node.parent === here.node ? 1 :
      s.node.kind === "project" ? 2 : s.node.kind === "study" ? 3 : 4;
    const ordered = [...this.labels].sort((a, b) => rank(a.site) - rank(b.site));
    for (const l of ordered) {
      const { site, button } = l, radius = plate === "strates" ? site.landRadius : site.skyRadius;
      const p = screenPoint(position(world, site, plate, tool), cam, w, h);
      const span = p.pixels * radius;
      const minSpan = site.node.kind === "domain" ? 4 : site.node.kind === "study"
        ? (plate === "strates" ? Math.max(70, h * .14) : 45) : plate === "strates" ? Math.max(49, h * .10) : 11;
      const eligible = site !== here && p.depth > .002 && span < h * .95
        && (span >= minSpan || here.node === site.node.parent)
        && p.x >= 6 && p.x <= w - 6 && p.y >= 28 && p.y <= h - 44;
      const box = eligible ? placeLabel(p.x, p.y, l.width, l.height, w, h, occupied) : undefined;
      if (!box && button === document.activeElement) button.closest<HTMLElement>(".stage")?.focus({ preventScroll: true });
      button.style.visibility = box ? "visible" : "hidden";
      if (!box) continue;
      occupied.push(box); this.visible.push({ id: site.node.id, x: p.x, y: p.y });
      attachLabel(button, box, p.x, p.y);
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

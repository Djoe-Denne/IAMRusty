import { clamp } from "./space";

export interface LabelBox { x: number; y: number; w: number; h: number }
export function attachPoint(button: HTMLElement, x: number, y: number, width: number, radius = 5) {
  button.style.transform = `translate(${(x - radius).toFixed(2)}px,${(y - radius).toFixed(2)}px)`;
  button.style.setProperty("--dot-size", `${(2 * radius).toFixed(2)}px`);
  button.style.setProperty("--pin-x", `${radius.toFixed(2)}px`); button.style.setProperty("--pin-y", `${radius.toFixed(2)}px`);
  button.toggleAttribute("data-left-name", x > width / 2);
}
export function placeLabel(x: number, y: number, width: number, height: number,
  viewportWidth: number, viewportHeight: number, occupied: LabelBox[], pinRadius = 0, accepts?: (box: LabelBox) => boolean) {
  const gap = pinRadius ? pinRadius + 4 : 10, right = x + gap, left = x - gap - width;
  let nearest: LabelBox | undefined, minDistance = Infinity;
  for (const candidate of (right + width < viewportWidth ? [right, left] : [left, right])) {
    const tx = clamp(candidate, 4, viewportWidth - width - 4);
    for (const dy of [6, -height - 5, height + 8, -2 * height - 8, 2 * height + 10, -3 * height - 10]) {
      const box = { x: tx, y: clamp(y + dy, 25, viewportHeight - 32 - height), w: width, h: height };
      if (occupied.some(o => o.x < box.x + width + 3 && o.x + o.w + 3 > box.x
        && o.y < box.y + height + 2 && o.y + o.h + 2 > box.y)) continue;
      if (!pinRadius) return box;
      const edgeX = clamp(x, box.x, box.x + width) - x, edgeY = clamp(y, box.y, box.y + height) - y;
      const distance = edgeX * edgeX + edgeY * edgeY;
      if (distance < minDistance && (!accepts || accepts(box))) { nearest = box; minDistance = distance; }
    }
  }
  return nearest;
}
export function attachLabel(button: HTMLElement, box: LabelBox, anchorX: number, anchorY: number, leader = false) {
  button.style.transform = `translate(${box.x.toFixed(2)}px,${box.y.toFixed(2)}px)`;
  button.style.setProperty("--pin-x", `${(anchorX - box.x).toFixed(2)}px`);
  button.style.setProperty("--pin-y", `${(anchorY - box.y).toFixed(2)}px`);
  if (leader) {
    const dx = clamp(anchorX, box.x, box.x + box.w) - anchorX, dy = clamp(anchorY, box.y, box.y + box.h) - anchorY;
    button.style.setProperty("--leader-length", `${Math.max(0, Math.hypot(dx, dy) - 4).toFixed(2)}px`);
    button.style.setProperty("--leader-angle", `${Math.atan2(dy, dx).toFixed(5)}rad`);
  }
}

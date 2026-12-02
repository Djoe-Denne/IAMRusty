import { clamp } from "./space";

export interface LabelBox { x: number; y: number; w: number; h: number }
export function placeLabel(x: number, y: number, width: number, height: number,
  viewportWidth: number, viewportHeight: number, occupied: LabelBox[]) {
  const right = x + 10, left = x - 10 - width;
  for (const candidate of (right + width < viewportWidth ? [right, left] : [left, right])) {
    const tx = clamp(candidate, 4, viewportWidth - width - 4);
    for (const dy of [6, -height - 5, height + 8, -2 * height - 8, 2 * height + 10, -3 * height - 10]) {
      const box = { x: tx, y: clamp(y + dy, 25, viewportHeight - 32 - height), w: width, h: height };
      if (!occupied.some(o => o.x < box.x + width + 3 && o.x + o.w + 3 > box.x
        && o.y < box.y + height + 2 && o.y + o.h + 2 > box.y)) return box;
    }
  }
  return undefined;
}
export function attachLabel(button: HTMLElement, box: LabelBox, anchorX: number, anchorY: number) {
  button.style.transform = `translate(${box.x.toFixed(2)}px,${box.y.toFixed(2)}px)`;
  button.style.setProperty("--pin-x", `${(anchorX - box.x).toFixed(2)}px`);
  button.style.setProperty("--pin-y", `${(anchorY - box.y).toFixed(2)}px`);
}

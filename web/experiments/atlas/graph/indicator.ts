import type { Place } from "./scene";

type ScreenPoint = { point: Place; x: number; y: number };
const buttonAt = (target: EventTarget | null) =>
  target instanceof Element ? target.closest<HTMLButtonElement>("button[data-mark]") : null;

/** One non-intercepting light shared by native keyboard targets and canvas picking. */
export class StarIndicator {
  private readonly light = document.createElement("span");
  private pointer: string | null = null;
  private focused: string | null = null;
  private lit: HTMLButtonElement | null = null;

  constructor(private canvas: HTMLCanvasElement, labels: HTMLDivElement, pick: (x: number, y: number) => string | null,
    private locate: (id: string) => ScreenPoint | null, private label: (id: string) => HTMLButtonElement | undefined,
    signal: AbortSignal) {
    const stage = canvas.parentElement ?? canvas, options = { signal };
    this.light.className = "graph-reticle";
    this.light.hidden = true;
    this.light.setAttribute("aria-hidden", "true");
    labels.append(this.light);
    const follow = (e: PointerEvent) => {
      if (e.pointerType === "touch" || e.buttons) { this.clearPointer(); return; }
      const id = buttonAt(e.target)?.dataset.mark ?? (e.target === canvas ? pick(e.offsetX, e.offsetY) : null);
      if (id === this.pointer) return;
      this.pointer = id; this.refresh();
    };
    stage.addEventListener("pointermove", follow, options);
    stage.addEventListener("pointerover", follow, options);
    for (const event of ["pointerleave", "pointerdown", "pointercancel", "wheel"])
      stage.addEventListener(event, this.clearPointer, options);
    labels.addEventListener("focusin", e => {
      const mark = buttonAt(e.target);
      this.pointer = null;
      this.focused = mark?.matches(":focus-visible") ? mark.dataset.mark ?? null : null;
      this.refresh();
    }, options);
    labels.addEventListener("focusout", () => { this.focused = null; this.refresh(); }, options);
    signal.addEventListener("abort", () => { this.light.remove(); this.lit?.removeAttribute("data-lit"); }, { once: true });
  }

  clearPointer = () => {
    if (this.pointer === null) return;
    this.pointer = null; this.refresh();
  };

  refresh(): void {
    const id = this.pointer ?? this.focused;
    const spot = id ? this.locate(id) : null;
    this.lit?.removeAttribute("data-lit");
    this.lit = id ? this.label(id) ?? null : null;
    this.canvas.toggleAttribute("data-pointed", this.pointer !== null && spot !== null);
    this.light.hidden = !spot;
    if (!spot) { delete this.light.dataset.mark; return; }
    this.lit?.setAttribute("data-lit", "");
    this.light.dataset.mark = spot.point.id;
    this.light.dataset.caption = this.lit && !this.lit.hasAttribute("data-pin") ? "" : spot.point.name;
    this.light.toggleAttribute("data-flip", spot.x > this.canvas.clientWidth / 2);
    this.light.style.transform = `translate(${String(spot.x)}px, ${String(spot.y)}px)`;
  }
}

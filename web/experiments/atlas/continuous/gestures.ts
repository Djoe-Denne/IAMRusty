interface Controls {
  pan(dx: number, dy: number): void;
  orbit(dx: number, dy: number): void;
  zoom(delta: number, x?: number, y?: number, mark?: string): void;
  pick(x: number, y: number): string | null;
}
interface Touch { x: number; y: number; downX: number; downY: number; dragged: boolean }

export function attachGestures(canvas: HTMLCanvasElement, controls: Controls, enter: (id: string) => void, orbitByDefault: boolean) {
  const pointers = new Map<number, Touch>();
  const events = new AbortController(), options = { signal: events.signal };
  const stage = canvas.parentElement ?? canvas;
  stage.addEventListener("wheel", e => {
    if (e.ctrlKey || e.metaKey) return;
    const mark = e.target instanceof Element ? e.target.closest<HTMLButtonElement>("button[data-mark]")?.dataset.mark : undefined;
    if (e.target !== canvas && !mark) return;
    e.preventDefault();
    const r = canvas.getBoundingClientRect();
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? r.height : 1;
    controls.zoom(e.deltaY * unit, e.clientX - r.left, e.clientY - r.top, mark);
  }, { ...options, passive: false });
  canvas.addEventListener("pointerdown", e => {
    if (e.button !== 0 && e.button !== 2) return;
    canvas.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, downX: e.clientX, downY: e.clientY, dragged: false });
    if (pointers.size > 1) for (const p of pointers.values()) p.dragged = true;
  }, options);
  canvas.addEventListener("pointermove", e => {
    const p = pointers.get(e.pointerId);
    if (!p) return;
    const dx = e.clientX - p.x, dy = e.clientY - p.y;
    const other = Array.from(pointers.values()).find(q => q !== p);
    if (other) {
      const before = Math.hypot(p.x - other.x, p.y - other.y);
      const after = Math.hypot(e.clientX - other.x, e.clientY - other.y);
      if (before > 3 && after > 3) {
        const r = canvas.getBoundingClientRect();
        controls.zoom(Math.log(before / after) / .0014,
          (e.clientX + other.x) / 2 - r.left, (e.clientY + other.y) / 2 - r.top);
      }
      controls.pan(dx / 2, dy / 2);
    } else {
      p.dragged ||= Math.hypot(e.clientX - p.downX, e.clientY - p.downY) > 3;
      if (p.dragged) {
        if (e.buttons === 2 || orbitByDefault !== e.shiftKey) controls.orbit(dx, dy); else controls.pan(dx, dy);
      }
    }
    p.x = e.clientX; p.y = e.clientY;
  }, options);
  canvas.addEventListener("pointerup", e => {
    const p = pointers.get(e.pointerId);
    pointers.delete(e.pointerId);
    if (!p || p.dragged || e.button !== 0) return;
    const r = canvas.getBoundingClientRect(), id = controls.pick(e.clientX - r.left, e.clientY - r.top);
    if (id) enter(id);
  }, options);
  canvas.addEventListener("pointercancel", e => { pointers.delete(e.pointerId); }, options);
  canvas.addEventListener("lostpointercapture", e => { pointers.delete(e.pointerId); }, options);
  canvas.addEventListener("contextmenu", e => { e.preventDefault(); }, options);
  return () => { events.abort(); pointers.clear(); };
}

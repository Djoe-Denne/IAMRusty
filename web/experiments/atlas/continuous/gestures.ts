interface Controls {
  pan(dx: number, dy: number): void;
  orbit(dx: number, dy: number): void;
  zoom(delta: number, x?: number, y?: number, mark?: string): void;
  pick(x: number, y: number): string | null;
}
interface Touch { x: number; y: number; downX: number; downY: number; dragged: boolean; mark: HTMLButtonElement | null }

export function attachGestures(canvas: HTMLCanvasElement, controls: Controls, enter: (id: string) => void,
  orbitByDefault: () => boolean, manual = () => true) {
  const pointers = new Map<number, Touch>();
  const handledMarks = new WeakSet<HTMLButtonElement>();
  let lastTouch: number | null = null;
  const events = new AbortController(), options = { signal: events.signal };
  const stage = canvas.parentElement ?? canvas;
  const markAt = (target: EventTarget | null) => target instanceof Element ? target.closest<HTMLButtonElement>("button[data-mark]") : null;
  stage.addEventListener("wheel", e => {
    if (!manual() || e.ctrlKey || e.metaKey) return;
    const mark = markAt(e.target)?.dataset.mark;
    if (e.target !== canvas && !mark) return;
    e.preventDefault();
    const r = canvas.getBoundingClientRect();
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? r.height : 1;
    controls.zoom(e.deltaY * unit, e.clientX - r.left, e.clientY - r.top, mark);
  }, { ...options, passive: false });
  // The surface already handles this drag. If the browser also treats it as a
  // fling, the next tap can stop that fling instead of clicking a native control.
  stage.addEventListener("touchmove", e => {
    if (manual() && pointers.size && e.cancelable) e.preventDefault();
  }, { ...options, passive: false });
  stage.addEventListener("pointerdown", e => {
    if (!manual() || (e.button !== 0 && e.button !== 2)) return;
    const mark = markAt(e.target);
    if (e.target !== canvas && !mark) return;
    if (mark) handledMarks.delete(mark);
    (mark ?? canvas).setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, downX: e.clientX, downY: e.clientY, dragged: false, mark });
    if (pointers.size > 1) for (const p of pointers.values()) p.dragged = true;
  }, options);
  stage.addEventListener("pointermove", e => {
    const p = pointers.get(e.pointerId);
    if (!p || !manual()) return;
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
        if (e.buttons === 2 || orbitByDefault() !== e.shiftKey) controls.orbit(dx, dy); else controls.pan(dx, dy);
      }
    }
    p.x = e.clientX; p.y = e.clientY;
  }, options);
  stage.addEventListener("pointerup", e => {
    const p = pointers.get(e.pointerId);
    pointers.delete(e.pointerId);
    if (!p || !manual() || e.button !== 0) return;
    const touch = e.pointerType === "touch";
    if (touch && e.isPrimary) lastTouch = e.pointerId;
    if (p.mark) {
      if (p.dragged || touch) handledMarks.add(p.mark);
      // Some touch browsers omit the compatibility click for a tap just
      // after a drag. Activate the native button once on the observed tap.
      if (touch && !p.dragged) p.mark.click();
      return;
    }
    if (p.dragged) return;
    const r = canvas.getBoundingClientRect(), id = controls.pick(e.clientX - r.left, e.clientY - r.top);
    if (id) enter(id);
  }, options);
  stage.addEventListener("click", e => {
    const mark = markAt(e.target);
    if (!manual() || !e.detail || !mark) return; // Keyboard, assistive and button.click() activation.
    const touchHandled = e instanceof PointerEvent && e.pointerType === "touch" && e.pointerId === lastTouch;
    if (handledMarks.delete(mark) || touchHandled) { e.preventDefault(); e.stopPropagation(); }
  }, { ...options, capture: true });
  stage.addEventListener("pointercancel", e => { pointers.delete(e.pointerId); }, options);
  document.addEventListener("lostpointercapture", e => { pointers.delete(e.pointerId); }, options);
  stage.addEventListener("contextmenu", e => { if (manual() && (e.target === canvas || markAt(e.target))) e.preventDefault(); }, options);
  return () => { events.abort(); pointers.clear(); };
}

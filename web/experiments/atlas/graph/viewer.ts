import { attachGestures } from "../continuous/gestures";
import { Resources, type Ink as Shader } from "../gpu";
import { depthWeights } from "./depth";
import { categoryColors, type GraphPoint, type GraphPose, type GraphScene } from "./scene";

type V3 = readonly [number, number, number];
interface Mark { button: HTMLButtonElement; anchor: HTMLSpanElement; leader: HTMLSpanElement }
interface Ink { shader: Shader; vao: WebGLVertexArrayObject; buffer: WebGLBuffer; count: number }
interface Box { x: number; y: number; w: number; h: number }
const clamp = (n: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, n));
const fade = (lo: number, hi: number, n: number) => {
  const t = clamp((n - lo) / (hi - lo), 0, 1);
  return t * t * (3 - 2 * t);
};
const dot = (a: V3, b: V3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const starBrightnessCap = 256;
const magnification = new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 1 });

function compactProjectNames(projects: readonly GraphPoint[]) {
  const counts = new Map<string, number>();
  const names = projects.flatMap(({ id, name }) => {
    const [prefix, detail] = name.split(" · ", 2);
    if (!prefix || !detail?.includes(" — ")) return [];
    counts.set(detail, (counts.get(detail) ?? 0) + 1);
    return [{ id, name, prefix, detail }];
  });
  return new Map(names.filter(p => p.name.length > 34).map(({ id, prefix, detail }) => {
    const text = counts.get(detail) === 1 ? detail : `${prefix.split(" ", 1)[0] ?? prefix} · ${detail}`;
    return [id, text] as const;
  }));
}

const vertex = `#version 300 es
precision highp float;
layout(location=0) in vec3 position;
layout(location=1) in vec3 colour;
layout(location=2) in float shape;
layout(location=3) in float strength;
layout(location=4) in float selected;
layout(location=5) in vec3 localDepth;
uniform vec3 target, right, up;
uniform vec2 viewport;
uniform vec2 depthScale;
uniform float profileFocus, localCommunity;
uniform float scale, dpr, zoom, selectedIndex, drawCentre;
out vec3 tint;
out float form, power, focus, coreRatio, contextFade;
void main() {
  vec3 q=vec3(position.xy,position.z+dot(localDepth.xy,depthScale))-target;
  gl_Position=vec4(2.*dot(q,right)*scale/viewport.x,2.*dot(q,up)*scale/viewport.y,0.,1.);
  float highlight=1.-step(.25,abs(selected-selectedIndex));
  float coreSize=mix(4.,12.,smoothstep(1.,3.,zoom));
  gl_PointSize=dpr*mix(coreSize+highlight*6.,10.,drawCentre);
  coreRatio=coreSize/(coreSize+highlight*6.);
  tint=colour; form=shape; power=strength; focus=highlight;
  contextFade=1.-profileFocus*step(.5,abs(localDepth.z-localCommunity));
}`;
const pointsFragment = `#version 300 es
precision highp float;
in vec3 tint;
in float form, power, focus, coreRatio, contextFade;
uniform float zoom;
uniform bool selectionOverlay;
out vec4 outColor;
void main() {
  if(focus>.5 && !selectionOverlay) discard;
  vec2 raw=gl_PointCoord*2.-1.;
  vec2 p=raw/coreRatio;
  float r=length(p), d=r;
  if(form>.5 && form<1.5) d=max(abs(p.x),abs(p.y));
  if(form>1.5 && form<2.5) d=max(abs(p.x)*1.5-p.y*.8,p.y);
  if(form>2.5 && form<3.5) d=abs(p.x)+abs(p.y);
  if(form>3.5 && form<4.5) d=min(max(abs(p.x),abs(p.y)*2.8),max(abs(p.y),abs(p.x)*2.8));
  if(form>4.5 && form<5.5) d=max(r,1.3-r);
  if(form>5.5) d=max(abs(p.x)*.866+abs(p.y)*.5,abs(p.y));
  float detailed=1.-smoothstep(.72,.86,d);
  float density=exp(-r*r*5.)*(1.-smoothstep(.8,1.,r));
  float a=mix(density,detailed,smoothstep(1.3,2.4,zoom));
  float halo=focus*smoothstep(.72,.82,length(raw))*(1.-smoothstep(.88,.98,length(raw)));
  outColor=vec4(mix(tint*(.7+power*.3),vec3(1.,.92,.7),halo),max(a*(.62+power*.33)*contextFade,halo));
}`;
const edgesFragment = `#version 300 es
precision highp float;
in vec3 tint;
in float power, contextFade;
uniform float zoom, sideView;
out vec4 outColor;
void main() {
  outColor=vec4(tint,(.025+.32*power)*smoothstep(3.,4.5,zoom)*contextFade*mix(1.,.42,sideView));
}`;
const centroidsFragment = `#version 300 es
precision highp float;
uniform float zoom;
out vec4 outColor;
void main() {
  float r=length(gl_PointCoord*2.-1.);
  float ring=smoothstep(.35,.5,r)*(1.-smoothstep(.65,.85,r));
  outColor=vec4(.8,.88,.87,ring*(1.-smoothstep(2.,5.,zoom)));
}`;

/** One orthographic map; navigation and history belong to the caller. */
export class GraphViewer {
  private readonly gl: WebGL2RenderingContext;
  private readonly resources: Resources;
  private points: Ink;
  private edges: Ink;
  private readonly centroids: Ink;
  private readonly marks = new Map<string, Mark>();
  private readonly pool: Mark[] = [];
  private readonly sizes = new Map<string, { width: number; height: number; text: string }>();
  private readonly compactNames: ReadonlyMap<string, string>;
  private readonly byId = new Map<string, GraphPoint>();
  private readonly neighbourhoods = new Map<string, number>();
  private readonly observer: ResizeObserver;
  private readonly detach: () => void;
  private readonly events = new AbortController();
  private readonly fonts: FontFaceSet;
  private pose: GraphPose = { x: 0, y: 0, z: 0, communityOffset: 0, projectOffset: 0, zoom: 1, yaw: 0, pitch: 0 };
  private depthScale = depthWeights(1);
  private targetDepth = 0;
  private selected: string | null = null;
  private selectedIndex = -1;
  private localCommunity = -1;
  private width = 1;
  private height = 1;
  private dpr = 1;
  private pending = 0;
  private disposed = false;

  constructor(private readonly canvas: HTMLCanvasElement, private readonly labels: HTMLDivElement,
    private readonly scene: GraphScene, open: (id: string) => void) {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: true });
    if (!gl) throw new Error("WebGL2 is required for the project graph.");
    this.gl = gl;
    this.compactNames = compactProjectNames(scene.projects);
    this.resources = new Resources(gl);
    this.points = this.ink(pointsFragment);
    this.edges = this.ink(edgesFragment);
    this.centroids = this.ink(centroidsFragment);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    labels.classList.add("graph-labels");
    for (const point of [...scene.clusters, ...scene.projects]) this.byId.set(point.id, point);
    const communityIndices = new Map(scene.clusters.map((p, index) => [p.id, index]));
    for (const [id, index] of communityIndices) this.neighbourhoods.set(id, index);
    for (const p of scene.projects) this.neighbourhoods.set(p.id, communityIndices.get(p.community) ?? -1);
    labels.addEventListener("click", event => {
      const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>("button[data-mark]") : null;
      if (button && labels.contains(button) && button.dataset.mark) open(button.dataset.mark);
    }, { signal: this.events.signal });
    this.uploadEdges();
    this.uploadPoints();
    this.upload(this.centroids, scene.clusters.flatMap(p => this.values(p, 0, -2)));
    this.detach = attachGestures(canvas, {
      pan: (dx, dy) => { this.pan(dx, dy); },
      orbit: (dx, dy) => {
        this.pose.yaw -= dx * .006;
        this.pose.pitch = clamp(this.pose.pitch + dy * .006, -1.4, 1.4);
        this.invalidate();
      },
      zoom: (delta, x, y) => { this.zoomAt(Math.exp(-delta * .0014), x, y); },
      pick: (x, y) => this.pick(x, y),
    }, open, false);
    this.observer = new ResizeObserver(this.resize);
    this.observer.observe(canvas);
    this.fonts = document.fonts;
    this.fonts.addEventListener("loadingdone", this.remeasure);
    this.resize();
  }

  capture(): GraphPose { return { ...this.pose }; }
  restore(pose: GraphPose): void {
    if (!Object.values(pose).every(Number.isFinite)) return;
    this.pose = { ...pose, zoom: clamp(pose.zoom, 1, 64), pitch: clamp(pose.pitch, -1.4, 1.4) };
    this.invalidate();
  }
  frame(id: string | null): void {
    if (id === null) this.pose = { ...this.pose, x: 0, y: 0, z: 0, communityOffset: 0, projectOffset: 0, zoom: 1 };
    else {
      const point = this.byId.get(id);
      if (!point) return;
      const cluster = this.scene.clusters.find(p => p.id === id);
      const zoom = cluster ? clamp(1 / Math.max(.04, cluster.radius * 1.3), 1, 24) : Math.max(8, this.pose.zoom);
      const [z, communityOffset, projectOffset] = point.depth;
      this.pose = { ...this.pose, x: point.x, y: point.y, z, communityOffset, projectOffset, zoom };
    }
    this.invalidate();
  }
  select(id: string | null): void {
    this.selected = id;
    this.selectedIndex = this.scene.projects.findIndex(p => p.id === id);
    this.localCommunity = id ? this.neighbourhoods.get(id) ?? -1 : -1;
    this.invalidate();
  }
  orient(view: "face" | "profile"): void {
    this.pose.yaw = view === "face" ? 0 : -Math.PI / 2;
    this.pose.pitch = 0;
    this.invalidate();
  }
  magnify(factor: number): void { this.zoomAt(factor); }
  pan(dx: number, dy: number): void {
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) return;
    const { right, up } = this.basis(), scale = this.scale();
    this.pose.x += (-right[0] * dx + up[0] * dy) / scale;
    this.pose.y += (-right[1] * dx + up[1] * dy) / scale;
    this.pose.z += (-right[2] * dx + up[2] * dy) / scale;
    this.invalidate();
  }
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    cancelAnimationFrame(this.pending);
    this.observer.disconnect();
    this.detach();
    this.events.abort();
    this.fonts.removeEventListener("loadingdone", this.remeasure);
    for (const mark of [...this.marks.values(), ...this.pool]) {
      mark.button.remove(); mark.anchor.remove(); mark.leader.remove();
    }
    this.marks.clear(); this.pool.length = 0;
    this.sizes.clear();
    this.resources.dispose();
  }

  private basis(): { right: V3; up: V3 } {
    const { yaw, pitch } = this.pose;
    return {
      right: [Math.cos(yaw), 0, -Math.sin(yaw)],
      up: [Math.sin(yaw) * Math.sin(pitch), Math.cos(pitch), Math.cos(yaw) * Math.sin(pitch)],
    };
  }
  private scale(): number { return Math.min(this.width, this.height) * .39 * this.pose.zoom; }
  private project(p: GraphPoint) {
    const q: V3 = [p.x - this.pose.x, p.y - this.pose.y, dot(p.depth, this.depthScale) - this.targetDepth];
    const { right, up } = this.basis(), scale = this.scale();
    return { x: this.width / 2 + dot(q, right) * scale, y: this.height / 2 - dot(q, up) * scale };
  }
  private zoomAt(factor: number, x = this.width / 2, y = this.height / 2): void {
    if (!Number.isFinite(factor) || factor <= 0) return;
    const before = this.scale();
    this.pose.zoom = clamp(this.pose.zoom * factor, 1, 64);
    const shift = 1 / before - 1 / this.scale(), { right, up } = this.basis();
    const dx = (x - this.width / 2) * shift, dy = (this.height / 2 - y) * shift;
    this.pose.x += right[0] * dx + up[0] * dy;
    this.pose.y += right[1] * dx + up[1] * dy;
    this.pose.z += right[2] * dx + up[2] * dy;
    this.invalidate();
  }
  private pick(x: number, y: number): string | null {
    let best = Infinity, id: string | null = null;
    const disclosure = fade(1.3, 2.4, this.pose.zoom);
    let centroid: string | null = null;
    if (this.pose.zoom < 4.7) {
      for (const p of this.scene.clusters) {
        const screen = this.project(p), d = Math.hypot(screen.x - x, screen.y - y);
        if (d <= 7 && d < best) { best = d; centroid = p.id; }
      }
      if (centroid && disclosure < .5) return centroid;
    }
    best = Infinity;
    for (const p of this.scene.projects) {
      const screen = this.project(p), dx = x - screen.x, dy = y - screen.y, d = Math.hypot(dx, dy);
      const size = 4 + 8 * fade(1, 3, this.pose.zoom);
      const core = disclosure >= .5 && this.core(p.shape, dx * 2 / size, dy * 2 / size) <= .72;
      const density = disclosure < .98 && d <= Math.max(2, size * .32);
      if (d < best && (core || density)) {
        best = d;
        id = core ? p.id : this.byId.has(p.community) ? p.community : null;
      }
    }
    return id ?? centroid;
  }
  private core(shape: number, x: number, y: number): number {
    const r = Math.hypot(x, y), ax = Math.abs(x), ay = Math.abs(y);
    switch (shape) {
      case 1: return Math.max(ax, ay);
      case 2: return Math.max(ax * 1.5 - y * .8, y);
      case 3: return ax + ay;
      case 4: return Math.min(Math.max(ax, ay * 2.8), Math.max(ay, ax * 2.8));
      case 5: return Math.max(r, 1.3 - r);
      case 6: return Math.max(ax * .866 + ay * .5, ay);
      default: return r;
    }
  }
  private resize = () => {
    const width = this.canvas.clientWidth, height = this.canvas.clientHeight;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (!width || !height || (width === this.width && height === this.height && dpr === this.dpr)) return;
    if (width !== this.width) this.sizes.clear();
    this.width = width; this.height = height; this.dpr = dpr;
    this.canvas.width = Math.round(width * dpr);
    this.canvas.height = Math.round(height * dpr);
    this.invalidate();
  };
  private remeasure = () => { this.sizes.clear(); this.invalidate(); };
  private invalidate(): void {
    this.depthScale = depthWeights(this.pose.zoom);
    this.targetDepth = dot([this.pose.z, this.pose.communityOffset, this.pose.projectOffset], this.depthScale);
    this.canvas.dataset.zoom = String(this.pose.zoom);
    this.canvas.dataset.target = JSON.stringify([this.pose.x, this.pose.y, this.targetDepth]);
    const output = this.canvas.parentElement?.parentElement?.querySelector<HTMLOutputElement>("[data-graph-magnification]");
    if (output) output.value = `${magnification.format(this.pose.zoom)}×`;
    if (!this.disposed && !this.pending && !this.gl.isContextLost()) this.pending = requestAnimationFrame(this.render);
  }
  private render = () => {
    this.pending = 0;
    if (this.disposed || this.gl.isContextLost()) return;
    const gl = this.gl;
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clearColor(.063, .098, .118, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    if (this.pose.zoom >= 3) this.draw(this.edges, gl.LINES);
    this.draw(this.points, gl.POINTS);
    if (this.pose.zoom < 5) this.draw(this.centroids, gl.POINTS);
    // A dense neighbourhood must not paint over the selected project's ring.
    if (this.selectedIndex >= 0) this.draw(this.points, gl.POINTS, true);
    this.layoutLabels();
  };
  private draw(ink: Ink, mode: number, selectedOnly = false): void {
    const gl = this.gl, { right, up } = this.basis();
    const side = Math.hypot(right[2], up[2]);
    gl.useProgram(ink.shader.program);
    gl.bindVertexArray(ink.vao);
    const u = (name: string) => ink.shader.at(name);
    gl.uniform3f(u("target"), this.pose.x, this.pose.y, this.targetDepth);
    gl.uniform3f(u("right"), ...right);
    gl.uniform3f(u("up"), ...up);
    gl.uniform2f(u("viewport"), this.width, this.height);
    gl.uniform2f(u("depthScale"), this.depthScale[1], this.depthScale[2]);
    gl.uniform1f(u("profileFocus"), this.profileFocus(side));
    gl.uniform1f(u("localCommunity"), this.localCommunity);
    if (ink === this.edges) gl.uniform1f(u("sideView"), side);
    gl.uniform1f(u("scale"), this.scale());
    gl.uniform1f(u("dpr"), this.dpr);
    gl.uniform1f(u("zoom"), this.pose.zoom);
    gl.uniform1f(u("selectedIndex"), this.selectedIndex);
    gl.uniform1f(u("drawCentre"), Number(ink === this.centroids));
    if (ink === this.points) gl.uniform1i(u("selectionOverlay"), Number(selectedOnly));
    gl.drawArrays(mode, selectedOnly ? this.selectedIndex : 0, selectedOnly ? 1 : ink.count);
  }
  private layoutLabels(): void {
    const active = document.activeElement instanceof HTMLButtonElement ? document.activeElement.dataset.mark : undefined;
    const priority = (p: { point: GraphPoint }) => p.point.id === this.selected || p.point.id === active;
    const { right, up } = this.basis();
    const localFirst = this.profileFocus(Math.hypot(right[2], up[2])) > .3;
    const inCommunity = (p: { point: GraphPoint }) => this.neighbourhoods.get(p.point.id) === this.localCommunity;
    const candidates = [
      ...this.scene.clusters.map(point => ({ point, cluster: true, alpha: 1 - fade(2, 5, this.pose.zoom), ...this.project(point) })),
      ...this.scene.projects.map(point => ({ point, cluster: false, alpha: fade(4, 8, this.pose.zoom), ...this.project(point) })),
    ].filter(p => p.point.id === active || (p.alpha > .02 || p.point.id === this.selected)
      && p.x >= 0 && p.y >= 0 && p.x <= this.width && p.y <= this.height);
    const order = (p: { point: GraphPoint }) => priority(p) ? 0 : localFirst && !inCommunity(p) ? 2 : 1;
    const ordered = candidates.sort((a, b) => order(a) - order(b));
    this.measureLabels(ordered);
    const cores = (this.pose.zoom >= 1.8 ? this.scene.projects : this.scene.clusters).map(p => ({ id: p.id, ...this.project(p) }))
      .filter(p => p.x >= -8 && p.y >= -8 && p.x <= this.width + 8 && p.y <= this.height + 8);
    const boxes: Box[] = [], kept = new Set<string>();
    for (const p of ordered) {
      const size = this.sizes.get(p.point.id);
      if (!size) continue;
      const { width: w, height: h, text } = size;
      const options = [0, -h - 8, h + 8, -2 * h - 16, 2 * h + 16].flatMap(dy => [
        { x: p.x + 14, y: p.y - h / 2 + dy, w, h },
        { x: p.x - w - 14, y: p.y - h / 2 + dy, w, h },
      ]);
      let box = options.find(b => b.x >= 2 && b.y >= 2 && b.x + w <= this.width - 2 && b.y + h <= this.height - 2
        && !boxes.some(other => this.overlap(b, other, 5))
        && !cores.some(core => core.id !== p.point.id && this.overlap(b, { x: core.x - 7, y: core.y - 7, w: 14, h: 14 }, 0)));
      if (!box && priority(p)) box = { x: clamp(p.x + 14, 2, this.width - w - 2), y: clamp(p.y, 2, this.height - h - 2), w, h };
      if (!box) continue;
      boxes.push(box);
      kept.add(p.point.id);
      const mark = this.mark(p.point, p.cluster, text);
      mark.button.setAttribute("aria-pressed", String(p.point.id === this.selected));
      mark.button.toggleAttribute("data-context", localFirst && !inCommunity(p));
      mark.button.style.transform = `translate(${String(box.x)}px, ${String(box.y)}px)`;
      mark.anchor.style.transform = `translate(${String(p.x)}px, ${String(p.y)}px)`;
      const alpha = priority(p) ? 1 : p.alpha;
      mark.anchor.style.opacity = String(alpha);
      const endX = clamp(p.x, box.x, box.x + w), endY = box.y + h / 2;
      mark.leader.style.transform = `translate(${String(p.x)}px, ${String(p.y)}px) rotate(${String(Math.atan2(endY - p.y, endX - p.x))}rad)`;
      mark.leader.style.width = `${String(Math.hypot(endX - p.x, endY - p.y))}px`;
      mark.leader.style.opacity = String(alpha * .6);
    }
    for (const [id, mark] of this.marks) {
      if (kept.has(id)) continue;
      mark.button.hidden = true; mark.anchor.hidden = true; mark.leader.hidden = true;
      this.marks.delete(id);
      this.pool.push(mark);
    }
  }
  private overlap(a: Box, b: Box, gap: number): boolean {
    return a.x < b.x + b.w + gap && a.x + a.w + gap > b.x && a.y < b.y + b.h + gap && a.y + a.h + gap > b.y;
  }
  private measureLabels(candidates: readonly { point: GraphPoint; cluster: boolean }[]) {
    const missing = candidates.filter(({ point }) => !this.sizes.has(point.id));
    if (!missing.length) return;
    const batch = document.createElement("div");
    batch.className = "graph-measurements";
    batch.inert = true;
    const probes = missing.map(({ point, cluster }) => {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "graph-mark";
      button.dataset.kind = cluster ? "cluster" : "project";
      const shortCluster = cluster && point.name.length > 34 ? `${point.name.slice(0, 31).trimEnd()}…` : point.name;
      const text = this.width < 640 ? this.compactNames.get(point.id) ?? shortCluster : point.name;
      button.textContent = text;
      batch.append(button);
      return { id: point.id, button, text };
    });
    // Measure rendered text at the real viewport width, with no DOM writes between reads.
    this.labels.append(batch);
    for (const { id, button, text } of probes)
      this.sizes.set(id, { width: button.offsetWidth, height: button.offsetHeight, text });
    batch.remove();
  }
  private mark(point: GraphPoint, cluster: boolean, text: string): Mark {
    let mark = this.marks.get(point.id);
    if (!mark) {
      mark = this.pool.pop();
      if (!mark) {
        const button = document.createElement("button"), anchor = document.createElement("span"), leader = document.createElement("span");
        button.type = "button";
        button.className = "graph-mark";
        anchor.className = "graph-anchor"; leader.className = "graph-leader";
        anchor.setAttribute("aria-hidden", "true"); leader.setAttribute("aria-hidden", "true");
        this.labels.append(leader, anchor, button);
        mark = { button, anchor, leader };
      }
      mark.button.dataset.mark = point.id;
      mark.button.setAttribute("aria-label", point.name);
      mark.button.title = point.name;
      mark.button.hidden = false; mark.anchor.hidden = false; mark.leader.hidden = false;
      this.marks.set(point.id, mark);
    }
    if (mark.button.textContent !== text) mark.button.textContent = text;
    mark.button.dataset.kind = cluster ? "cluster" : "project";
    mark.anchor.dataset.kind = cluster ? "cluster" : "project";
    return mark;
  }
  private values(p: GraphPoint, strength: number, selected = 0): number[] {
    const hex = categoryColors[p.category] ?? "#a9b8bc";
    const rgb = [1, 3, 5].map(i => Number.parseInt(hex.slice(i, i + 2), 16) / 255);
    const [z, communityOffset, projectOffset] = p.depth;
    return [p.x, p.y, z, ...rgb, p.shape, strength, selected, communityOffset, projectOffset, this.neighbourhoods.get(p.id) ?? -1];
  }
  private profileFocus(side: number) {
    return this.localCommunity < 0 ? 0 : .82 * fade(.35, 1, side) * fade(2, 5, this.pose.zoom);
  }
  private uploadPoints(): void {
    const data = this.scene.projects.flatMap((p, index) => this.values(p, this.strength(p), index));
    this.upload(this.points, data);
  }
  private strength(p: GraphPoint): number {
    return clamp(Math.log1p(Math.max(0, p.stars)) / Math.log1p(starBrightnessCap), 0, 1);
  }
  private uploadEdges(): void {
    const data: number[] = [];
    for (const edge of this.scene.edges) {
      const a = this.scene.projects[edge.source], b = this.scene.projects[edge.target];
      if (!a || !b) continue;
      data.push(...this.values(a, clamp(edge.weight, 0, 1)), ...this.values(b, clamp(edge.weight, 0, 1)));
    }
    this.upload(this.edges, data);
  }
  private upload(ink: Ink, data: number[]): void {
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, ink.buffer);
    this.gl.bufferData(this.gl.ARRAY_BUFFER, new Float32Array(data), this.gl.STATIC_DRAW);
    ink.count = data.length / 12;
  }
  private ink(fragment: string): Ink {
    const gl = this.gl, shader = this.resources.ink(vertex, fragment), vao = this.resources.vao();
    const buffer = this.resources.buffer(gl.ARRAY_BUFFER, new Float32Array(0));
    for (const [location, size, offset] of [[0, 3, 0], [1, 3, 3], [2, 1, 6], [3, 1, 7], [4, 1, 8], [5, 3, 9]] as const) {
      gl.enableVertexAttribArray(location);
      gl.vertexAttribPointer(location, size, gl.FLOAT, false, 48, offset * 4);
    }
    return { shader, vao, buffer, count: 0 };
  }
}

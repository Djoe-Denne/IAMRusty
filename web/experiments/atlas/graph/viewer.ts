import { attachGestures } from "../continuous/gestures";
import { stellarDiameter, stellarProfile } from "../continuous/cosmos";
import { Resources, type Ink as Shader } from "../gpu";
import type { Camera, V3 as CameraVector } from "../space";
import { depthWeights, worldDepth } from "./depth";
import { diskOpening, galaxyInk, graphProjection, systemRadius } from "./galaxy";
import { compactRadius, galaxySlice } from "./galaxy-slice";
import { cosmicWeb } from "./cosmic-web";
import { StarIndicator } from "./indicator";
import { branchSpans, categoryColors, type GraphPoint, type GraphPose, type GraphScene, type Place, type SystemPoint } from "./scene";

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

function cameraAxes(yaw: number, pitch: number, bearing: number) {
  const c = Math.cos(bearing), s = Math.sin(bearing);
  const turn = (x: number, y: number, z: number): CameraVector => [c * x - s * y, s * x + c * y, z];
  const cy = Math.cos(yaw), sy = Math.sin(yaw), cp = Math.cos(pitch), sp = Math.sin(pitch);
  return { right: turn(cy, 0, -sy), up: turn(sy * sp, cp, cy * sp), back: turn(sy * cp, -sp, cy * cp) };
}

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

const vertex = graphProjection + stellarDiameter + `
layout(location=1) in vec3 colour;
layout(location=3) in float strength;
uniform float profileFocus, localCommunity, localStars, homeDepthGain;
uniform float dpr, selectedIndex;
out vec3 tint;
out float power, focus, coreRatio, markRatio, ringRatio, contextFade, local;
void main() {
  float home=1.-step(.5,abs(localDepth.z-localCommunity));
  gl_Position=vec4(graphPixel(3.,mix(1.,homeDepthGain,home))*2./viewport,0.,1.);
  float highlight=1.-step(.25,abs(float(gl_VertexID)-selectedIndex));
  float markSize=mix(8.,17.,smoothstep(3.,6.,zoom));
  float restSize=max(markSize,min(86.,zoom*1.15));
  float resolvedSize=stellarDiameter(2.*${String(systemRadius)}*scale);
  float coreSize=mix(restSize,max(restSize,resolvedSize),highlight*smoothstep(3.55,6.4,zoom));
  float diameter=max(coreSize,markSize+highlight*6.);
  gl_PointSize=dpr*diameter;
  coreRatio=coreSize/diameter; markRatio=markSize/diameter; ringRatio=(markSize+6.)/diameter;
  tint=colour; power=strength; focus=highlight;
  contextFade=1.-profileFocus*(1.-home);
  local=localStars*home;
}`;
const pointsFragment = `#version 300 es
precision highp float;
in vec3 tint;
in float power, focus, coreRatio, markRatio, ringRatio, contextFade, local;
uniform float zoom;
uniform bool selectionOverlay;
out vec4 outColor;
${stellarProfile}
void main() {
  if(focus>.5 && !selectionOverlay) discard;
  vec2 raw=gl_PointCoord*2.-1.;
  vec2 p=raw/coreRatio;
  float d=dot(p,p), r=length(raw)/markRatio;
  float sides=smoothstep(.22,.6,abs(raw.x+.32*raw.y)/markRatio);
  float arc=smoothstep(.72,.80,r)*(1.-smoothstep(.85,.94,r))*sides;
  float open=focus*smoothstep(3.55,6.4,zoom);
  float detail=smoothstep(3.,5.2,zoom)*(1.-open);
  float opacity=max(max(focus,local),smoothstep(2.6,5.4,zoom))*contextFade;
  vec3 star=stellarColor(mix(vec3(1.,.69,.32),tint,.50),d);
  star=mix(star,tint,arc*detail);
  float energy=stellarEnergy(d)*(.81+.19*power)+.48*detail*arc;
  float ring=(focus-open)*smoothstep(.74,.82,length(raw)/ringRatio)*(1.-smoothstep(.90,.98,length(raw)/ringRatio));
  float alpha=max(clamp(energy,0.,1.)*opacity,ring);
  // Give the two short arcs a dark edge against bright galaxy dust. There
  // is no rim around the decorative particles or the resolved stellar core.
  float rim=smoothstep(.52,.67,r)*(1.-smoothstep(.95,1.,r))*sides;
  float coverage=alpha+(1.-alpha)*rim*detail*opacity*.83;
  vec3 colour=mix(star,vec3(1.,.92,.7),ring);
  outColor=vec4(mix(vec3(.05,.03,.075),colour,alpha/max(.00001,coverage)),coverage);
}`;

const rank = { group: 0, cluster: 1, galaxy: 2, project: 3 } as const;
function visibility(zoom: number): Record<Place["kind"], number> {
  const amas = fade(1.25, 1.9, zoom), galaxies = fade(2.55, 3.55, zoom), stars = fade(4.4, 5.9, zoom);
  return { group: 1 - amas, cluster: amas * (1 - galaxies), galaxy: galaxies * (1 - stars), project: stars };
}

/** One orthographic map; navigation and history belong to the caller. */
export class GraphViewer {
  private readonly gl: WebGL2RenderingContext;
  private readonly resources: Resources;
  private readonly points: Ink;
  private readonly galaxies: ReturnType<typeof galaxyInk>;
  private readonly web: ReturnType<typeof cosmicWeb>;
  private readonly indicator: StarIndicator;
  private readonly marks = new Map<string, Mark>();
  private readonly pool: Mark[] = [];
  private readonly sizes = new Map<string, { width: number; height: number; text: string }>();
  private readonly compactNames: ReadonlyMap<string, string>;
  private readonly byId = new Map<string, Place>();
  private readonly places: readonly Place[];
  private visible: { point: Place; x: number; y: number; alpha: number }[] | null = null;
  private readonly neighbourhoods = new Map<string, number>();
  private readonly slices: ReturnType<typeof galaxySlice>[];
  private homeFit = 1;
  private readonly span: ReturnType<typeof branchSpans>;
  private scope: readonly [number, number] = [0, 0];
  private scopeLevel: number = rank.project;
  private readonly observer: ResizeObserver;
  private readonly detach: () => void;
  private readonly events = new AbortController();
  private readonly fonts: FontFaceSet;
  private pose: GraphPose = { x: 0, y: 0, z: 0, communityOffset: 0, projectOffset: 0, zoom: 1,
    yaw: 0, pitch: 0, bearing: 0, view: "auto" };
  private axes = cameraAxes(0, 0, 0);
  private depthScale = depthWeights(1);
  private targetDepth = 0;
  private selected: string | null = null;
  private selectedIndex = -1;
  private localCommunity = -1;
  private width = 0;
  private height = 0;
  private dpr = 1;
  private pending = 0;
  private disposed = false;

  constructor(private readonly canvas: HTMLCanvasElement, private readonly labels: HTMLDivElement,
    private readonly scene: GraphScene, open: (id: string) => void) {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: true });
    if (!gl) throw new Error("WebGL2 is required for the project graph.");
    this.gl = gl;
    this.slices = scene.galaxies.map(galaxySlice);
    this.compactNames = compactProjectNames(scene.projects);
    this.resources = new Resources(gl);
    this.points = this.ink(pointsFragment);
    this.span = branchSpans(scene);
    this.galaxies = galaxyInk(this.resources, this.slices, this.span, this.events.signal, () => { this.invalidate(); });
    this.web = cosmicWeb(this.resources, [...scene.groups, ...scene.clusters], this.span, this.events.signal, () => { this.invalidate(); });
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    labels.classList.add("graph-labels");
    this.places = [...scene.groups, ...scene.clusters, ...scene.galaxies, ...scene.projects];
    for (const point of this.places) this.byId.set(point.id, point);
    const communityIndices = new Map(scene.galaxies.map((p, index) => [p.id, index]));
    for (const [id, index] of communityIndices) this.neighbourhoods.set(id, index);
    for (const p of scene.projects) this.neighbourhoods.set(p.id, communityIndices.get(p.community) ?? -1);
    labels.addEventListener("click", event => {
      const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>("button[data-mark]") : null;
      if (button && labels.contains(button) && button.dataset.mark) open(button.dataset.mark);
    }, { signal: this.events.signal });
    this.uploadPoints();
    this.indicator = new StarIndicator(canvas, labels, (x, y) => this.pick(x, y), id => {
      const point = this.byId.get(id);
      return point ? { point, ...this.project(point) } : null;
    }, id => this.marks.get(id)?.button, this.events.signal);
    this.detach = attachGestures(canvas, {
      pan: (dx, dy) => { this.pan(dx, dy); },
      orbit: (dx, dy) => {
        this.pose.view = "free";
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
    const { view, ...camera } = pose;
    if (!Object.values(camera).every(Number.isFinite)) return;
    this.pose = { ...camera, view, zoom: clamp(pose.zoom, 1, 64), pitch: clamp(pose.pitch, -1.4, 1.4) };
    this.invalidate();
  }
  frame(id: string | null): void {
    const point = id ? this.byId.get(id) : undefined;
    if (this.pose.view === "auto") {
      const macro = !point || point.kind === "group" || point.kind === "cluster";
      this.pose.yaw = macro ? -.54 : 0;
      this.pose.pitch = macro ? .17 : 0;
    } else if (this.pose.view === "profile") this.alignProfile(id);
    if (id === null) this.pose = { ...this.pose, x: 0, y: 0, z: 0, communityOffset: 0, projectOffset: 0, zoom: 1 };
    else {
      if (!point) return;
      const zoom = point.kind === "project" ? Math.max(8, this.pose.zoom) : point.kind === "group" ? 2 :
        point.kind === "cluster" ? 3.7 : clamp(1 / Math.max(.04, point.radius * 1.3), 6, 24);
      const [z, communityOffset, projectOffset] = point.depth;
      this.pose = { ...this.pose, x: point.x, y: point.y, z, communityOffset, projectOffset, zoom };
    }
    this.invalidate();
  }
  select(id: string | null): void {
    this.selected = id;
    this.selectedIndex = this.scene.projects.findIndex(p => p.id === id);
    this.localCommunity = id ? this.neighbourhoods.get(id) ?? -1 : -1;
    const place = id ? this.byId.get(id) : undefined;
    this.scopeLevel = place ? rank[place.kind] : rank.project;
    if (place && place.kind !== "project") this.scope = this.span(place.id);
    this.invalidate();
  }
  orient(view: "face" | "profile"): void {
    this.pose.view = view === "profile" ? "profile" : "free";
    if (view === "profile") this.alignProfile(this.selected);
    else { this.pose.yaw = 0; this.pose.pitch = 0; this.pose.bearing = 0; }
    this.invalidate();
  }
  magnify(factor: number): void { this.zoomAt(factor); }
  pan(dx: number, dy: number): void {
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) return;
    const { right, up } = this.axes, scale = this.scale();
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

  private alignProfile(id: string | null) {
    const frame = id ? this.slices[this.neighbourhoods.get(id) ?? -1]?.frame : undefined;
    // At large scales world Z reads left-to-right. Inside a disk its normal
    // reads left-to-right and the line of nodes is vertical on screen.
    this.pose.yaw = frame ? -Math.asin(frame.normal[2]) : -Math.PI / 2;
    this.pose.bearing = frame ? Math.atan2(frame.axis[1], frame.axis[0]) - Math.PI / 2 : 0;
    this.pose.pitch = 0;
  }
  private scale(): number { return Math.min(this.width, this.height) * .39 * this.pose.zoom; }
  private project(p: Place) {
    const community = this.neighbourhoods.get(p.id) ?? -1;
    const fit = community === this.localCommunity ? this.homeFit : this.slices[community]?.compact ?? 1;
    const q: V3 = [p.x - this.pose.x, p.y - this.pose.y, worldDepth(p.depth, this.depthScale, fit) - this.targetDepth];
    const { right, up } = this.axes, scale = this.scale();
    return { x: this.width / 2 + dot(q, right) * scale, y: this.height / 2 - dot(q, up) * scale };
  }
  private zoomAt(factor: number, x = this.width / 2, y = this.height / 2): void {
    if (!Number.isFinite(factor) || factor <= 0) return;
    const before = this.scale();
    this.pose.zoom = clamp(this.pose.zoom * factor, 1, 64);
    const shift = 1 / before - 1 / this.scale(), { right, up } = this.axes;
    const dx = (x - this.width / 2) * shift, dy = (this.height / 2 - y) * shift;
    this.pose.x += right[0] * dx + up[0] * dy;
    this.pose.y += right[1] * dx + up[1] * dy;
    this.pose.z += right[2] * dx + up[2] * dy;
    this.invalidate();
  }
  private pick(x: number, y: number): string | null {
    let best = Infinity, id: string | null = null;
    for (const spot of this.visiblePlaces()) {
      if (spot.alpha < .5) continue;
      const { point } = spot;
      const radius = point.kind === "galaxy" ? clamp(compactRadius(point) * this.scale(), 12, 36) :
        point.kind === "project" ? 12 : 18;
      const distance = Math.hypot(x - spot.x, y - spot.y);
      if (distance <= radius && distance < best) { best = distance; id = point.id; }
    }
    return id;
  }
  private visiblePlaces() {
    if (this.visible) return this.visible;
    const weights = visibility(this.pose.zoom);
    const selected = this.selected ? this.byId.get(this.selected) : undefined;
    const localStars = this.localStarVisibility();
    const active = document.activeElement instanceof HTMLButtonElement ? document.activeElement.dataset.mark : null;
    this.visible = this.places.flatMap(point => {
      const local = point.kind === "project" && this.neighbourhoods.get(point.id) === this.localCommunity;
      const alpha = Math.max(weights[point.kind], local ? localStars : 0);
      if (point === selected && (point.kind === "group" || point.kind === "cluster") && alpha <= .02) return [];
      if (point.id !== active && point !== selected) {
        if (alpha <= .02) return [];
        if (rank[point.kind] > this.scopeLevel) {
          const [lo, hi] = this.span(point.kind === "project" ? point.community : point.id);
          if (hi < this.scope[0] || lo > this.scope[1]) return [];
        }
      }
      const { x, y } = this.project(point);
      return point.id !== active && (x < 0 || y < 0 || x > this.width || y > this.height) ? [] : [{ point, x, y, alpha }];
    });
    return this.visible;
  }
  private localStarVisibility() {
    return this.sideWeight() * fade(1, 2.2, this.pose.zoom);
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
    this.visible = null;
    this.indicator.clearPointer();
    this.axes = cameraAxes(this.pose.yaw, this.pose.pitch, this.pose.bearing);
    this.depthScale = depthWeights(this.pose.zoom);
    this.homeFit = this.slices[this.localCommunity]?.at(diskOpening(this.pose.zoom)) ?? 1;
    this.targetDepth = worldDepth([this.pose.z, this.pose.communityOffset, this.pose.projectOffset], this.depthScale, this.homeFit);
    this.canvas.dataset.zoom = String(this.pose.zoom);
    this.canvas.dataset.target = JSON.stringify([this.pose.x, this.pose.y, this.targetDepth]);
    const output = this.canvas.parentElement?.parentElement?.querySelector<HTMLOutputElement>("[data-graph-magnification]");
    if (output) output.value = `${magnification.format(this.pose.zoom)}×`;
    if (this.width && this.height && !this.disposed && !this.pending && !this.gl.isContextLost())
      this.pending = requestAnimationFrame(this.render);
  }
  private render = () => {
    this.pending = 0;
    if (this.disposed || this.gl.isContextLost()) return;
    const gl = this.gl;
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clearColor(.071, .047, .109, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.web.texture);
    this.bindProjection(this.web.field.shader, this.web.field.vao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (this.pose.zoom < 4.35) {
      this.bindProjection(this.web.knots.shader, this.web.knots.vao);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, this.web.knots.count);
    }
    gl.blendFunc(gl.ONE, gl.ONE);
    if (this.pose.zoom > 1.25 && this.pose.zoom < 5) {
      this.bindProjection(this.galaxies.shader, this.galaxies.vao);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, this.galaxies.count);
    }
    this.galaxies.draw({ cam: this.opticalCamera(), width: this.width, height: this.height, time: 0,
      dpr: this.dpr, selected: this.selected }, this.pose.zoom, this.depthScale, this.scope, this.scopeLevel, this.homeFit,
      this.selected ? this.byId.get(this.selected) : undefined);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    this.drawPoints();
    // A dense neighbourhood must not paint over the selected project's ring.
    if (this.selectedIndex >= 0) this.drawPoints(true);
    this.layoutLabels();
    this.indicator.refresh();
  };
  private opticalCamera(): Camera {
    return { target: [this.pose.x, this.pose.y, this.targetDepth], ...this.axes,
      orthographic: true, clipDepth: 8, distance: 1, aspect: this.width / this.height, focal: this.scale() * 2 / this.height };
  }
  private bindProjection(shader: Shader, vao: WebGLVertexArrayObject): void {
    const gl = this.gl, { right, up } = this.axes;
    gl.useProgram(shader.program);
    gl.bindVertexArray(vao);
    const u = (name: string) => shader.at(name);
    gl.uniform3f(u("target"), this.pose.x, this.pose.y, this.targetDepth);
    gl.uniform3f(u("right"), ...right);
    gl.uniform3f(u("up"), ...up);
    gl.uniform2f(u("viewport"), this.width, this.height);
    gl.uniform2f(u("depthScale"), this.depthScale[1], this.depthScale[2]);
    gl.uniform1f(u("scale"), this.scale());
    gl.uniform1f(u("zoom"), this.pose.zoom);
    gl.uniform1f(u("profileFocus"), this.profileFocus());
    gl.uniform1f(u("localCommunity"), this.localCommunity);
    gl.uniform1f(u("homeDepthGain"), this.homeFit / (this.slices[this.localCommunity]?.compact ?? 1));
    gl.uniform1f(u("localStars"), this.localStarVisibility());
    gl.uniform2f(u("scope"), ...this.scope);
    gl.uniform1f(u("scopeLevel"), this.scopeLevel);
  }
  private drawPoints(selectedOnly = false): void {
    const gl = this.gl, { shader, vao, count } = this.points;
    this.bindProjection(shader, vao);
    const u = (name: string) => shader.at(name);
    gl.uniform1f(u("dpr"), this.dpr);
    gl.uniform1f(u("selectedIndex"), this.selectedIndex);
    gl.uniform1i(u("selectionOverlay"), Number(selectedOnly));
    gl.drawArrays(gl.POINTS, selectedOnly ? this.selectedIndex : 0, selectedOnly ? 1 : count);
  }
  private layoutLabels(): void {
    const active = document.activeElement instanceof HTMLButtonElement ? document.activeElement.dataset.mark : undefined;
    const priority = (p: { point: Place }) => p.point.id === active || (p.point.kind === "project" && p.point.id === this.selected);
    const localFirst = this.profileFocus() > .3;
    const inCommunity = (p: { point: GraphPoint }) => this.neighbourhoods.get(p.point.id) === this.localCommunity;
    const candidates = this.visiblePlaces();
    const order = (p: { point: Place }) => priority(p) ? 0 : p.point.id === this.selected ? 3 : localFirst && !inCommunity(p) ? 2 : 1;
    const ordered = [...candidates].sort((a, b) => order(a) - order(b));
    this.measureLabels(ordered);
    const cores = candidates.filter(p => p.alpha >= .5);
    const boxes: Box[] = [], kept = new Set<string>();
    const labelLimit = Math.max(3, Math.floor(this.width * this.height / 88_000));
    const namedStars: { x: number; y: number }[] = [];
    for (const p of ordered) {
      const size = this.sizes.get(p.point.id);
      if (!size) continue;
      const { width: w, height: h, text } = size;
      const options = [0, -h - 8, h + 8, -2 * h - 16, 2 * h + 16].flatMap(dy => [
        { x: p.x + 14, y: p.y - h / 2 + dy, w, h },
        { x: p.x - w - 14, y: p.y - h / 2 + dy, w, h },
      ]);
      if (p.point.kind !== "project") for (const dy of [-1, 1, -2, 2, -3, 3])
        options.push({ x: clamp(p.x - w / 2, 2, this.width - w - 2), y: p.y - h / 2 + dy * (h + 9), w, h });
      const crowded = p.point.kind === "project" && !priority(p) && (namedStars.length >= labelLimit ||
        namedStars.some(star => Math.hypot(star.x - p.x, star.y - p.y) < 49));
      let box = crowded ? undefined : options.find(b => b.x >= 2 && b.y >= 2 && b.x + w <= this.width - 2 && b.y + h <= this.height - 2
        && !boxes.some(other => this.overlap(b, other, 5))
        && !cores.some(core => this.overlap(b, { x: core.x - 7, y: core.y - 7, w: 14, h: 14 }, 0)));
      if (!box && priority(p)) box = { x: clamp(p.x + 14, 2, this.width - w - 2), y: clamp(p.y, 2, this.height - h - 2), w, h };
      if (!box && p.alpha < .5 && p.point.id !== this.selected) continue;
      kept.add(p.point.id);
      const mark = this.mark(p.point, text);
      mark.button.setAttribute("aria-pressed", String(p.point.id === this.selected));
      mark.button.toggleAttribute("data-pin", !box);
      mark.button.toggleAttribute("data-context", localFirst && !inCommunity(p));
      mark.anchor.hidden = !box;
      mark.leader.hidden = !box;
      if (!box) {
        mark.button.style.transform = `translate(${String(p.x)}px, ${String(p.y)}px)`;
        continue;
      }
      boxes.push(box);
      if (p.point.kind === "project") namedStars.push(p);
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
  private measureLabels(candidates: readonly { point: Place }[]) {
    const missing = candidates.filter(({ point }) => !this.sizes.has(point.id));
    if (!missing.length) return;
    const batch = document.createElement("div");
    batch.className = "graph-measurements";
    batch.inert = true;
    const probes = missing.map(({ point }) => {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "graph-mark";
      button.dataset.kind = point.kind;
      const shortCluster = point.kind === "group" ? point.name.split(" · ")[0] : point.name;
      const text = this.width < 640 ? this.compactNames.get(point.id) ?? shortCluster ?? point.name : point.name;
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
  private mark(point: Place, text: string): Mark {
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
    mark.button.dataset.kind = point.kind;
    mark.anchor.dataset.kind = point.kind;
    return mark;
  }
  private values(p: SystemPoint): number[] {
    const hex = categoryColors[p.category] ?? "#a9b8bc";
    const rgb = [1, 3, 5].map(i => Number.parseInt(hex.slice(i, i + 2), 16) / 255);
    const [z, communityOffset, projectOffset] = p.depth;
    const community = this.neighbourhoods.get(p.id) ?? -1;
    const compactOffset = projectOffset * (this.slices[community]?.compact ?? 1);
    return [p.x, p.y, z, ...rgb, this.strength(p), communityOffset, compactOffset, community, ...this.span(p.community)];
  }
  private sideWeight() {
    const normal = this.slices[this.localCommunity]?.frame.normal;
    return normal ? fade(.35, 1, Math.hypot(dot(this.axes.right, normal), dot(this.axes.up, normal))) : 0;
  }
  private profileFocus() {
    return .82 * this.sideWeight() * fade(2, 5, this.pose.zoom);
  }
  private uploadPoints(): void {
    const data = this.scene.projects.flatMap(p => this.values(p));
    this.upload(this.points, data);
  }
  private strength(p: SystemPoint): number {
    return clamp(Math.log1p(Math.max(0, p.stars)) / Math.log1p(starBrightnessCap), 0, 1);
  }
  private upload(ink: Ink, data: number[]): void {
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, ink.buffer);
    this.gl.bufferData(this.gl.ARRAY_BUFFER, new Float32Array(data), this.gl.STATIC_DRAW);
    ink.count = data.length / 12;
  }
  private ink(fragment: string): Ink {
    const gl = this.gl, shader = this.resources.ink(vertex, fragment), vao = this.resources.vao();
    const buffer = this.resources.buffer(gl.ARRAY_BUFFER, new Float32Array(0));
    for (const [location, size, offset] of [[0, 3, 0], [1, 3, 3], [3, 1, 6], [5, 3, 7], [6, 2, 10]] as const) {
      gl.enableVertexAttribArray(location);
      gl.vertexAttribPointer(location, size, gl.FLOAT, false, 48, offset * 4);
    }
    return { shader, vao, buffer, count: 0 };
  }
}

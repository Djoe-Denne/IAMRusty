import { attachGestures } from "../continuous/gestures";
import { stellarProfile } from "../continuous/cosmos";
import { screenPoint } from "../continuous/projection";
import { Resources, type Ink as Shader } from "../gpu";
import type { Camera } from "../space";
import { depthWeights, worldDepth, type DepthMetric, type GalaxyLight } from "./depth";
import { diskOpening, galaxyInk, graphProjection } from "./galaxy";
import { compactRadius, galaxySlice } from "./galaxy-slice";
import { branchView, cameraAxes, overview, reliefView, scalePerShortSide } from "./framing";
import { cosmicWeb } from "./cosmic-web";
import type { Passage } from "./discovery-data";
import { discoveryWeb, type WebPassageGeometry, type WebVariant } from "./discovery-web";
import { StarIndicator } from "./indicator";
import { branchSpans, categoryRgb, type GraphPoint, type GraphPose, type GraphScene, type Place, type SystemPoint } from "./scene";
import { inDiskFrame, stellarSystem, systemView, systemZoom } from "./stellar-system";

type V3 = readonly [number, number, number];
interface Mark { button: HTMLButtonElement; anchor: HTMLSpanElement; leader: HTMLSpanElement }
interface Ink { shader: Shader; vao: WebGLVertexArrayObject; buffer: WebGLBuffer; count: number }
interface MapLayers {
  points: Ink;
  galaxies: ReturnType<typeof galaxyInk>;
  pink?: ReturnType<typeof cosmicWeb>;
  density?: ReturnType<typeof discoveryWeb>;
}
interface Box { x: number; y: number; w: number; h: number }
const clamp = (n: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, n));
const fade = (lo: number, hi: number, n: number) => {
  const t = clamp((n - lo) / (hi - lo), 0, 1);
  return t * t * (3 - 2 * t);
};
const dot = (a: V3, b: V3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
function visibleSegment(a: readonly [number, number], b: readonly [number, number],
  width: number, height: number): readonly [number, number] | null {
  let low = 0, high = 1;
  for (const [dimension, limit] of [[0, width], [1, height]] as const) {
    const origin = a[dimension], step = b[dimension] - origin, margin = 20;
    if (Math.abs(step) < .001) {
      if (origin < margin || origin > limit - margin) return null;
      continue;
    }
    const enter = (margin - origin) / step, exit = (limit - margin - origin) / step;
    low = Math.max(low, Math.min(enter, exit));
    high = Math.min(high, Math.max(enter, exit));
  }
  if (low >= high || Math.hypot(b[0] - a[0], b[1] - a[1]) * (high - low) < 14) return null;
  return [low, high];
}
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

const vertex = graphProjection + `
layout(location=1) in vec3 colour;
layout(location=3) in float strength;
uniform float profileFocus, localCommunity, localStars, homeDepthGain;
uniform float dpr;
out vec3 tint;
out float power, markRatio, contextFade, local;
void main() {
  float home=1.-step(.5,abs(localDepth.z-localCommunity));
  gl_Position=vec4(graphPixel(3.,mix(1.,homeDepthGain,home))*2./viewport,0.,1.);
  float markSize=mix(8.,17.,smoothstep(3.,6.,zoom));
  float diameter=max(markSize,min(86.,zoom*1.15));
  gl_PointSize=dpr*diameter;
  markRatio=markSize/diameter;
  tint=colour; power=strength;
  contextFade=1.-profileFocus*(1.-home);
  local=localStars*home;
}`;
const pointsFragment = `#version 300 es
precision highp float;
in vec3 tint;
in float power, markRatio, contextFade, local;
uniform float zoom, quietMarkers, observatory;
out vec4 outColor;
${stellarProfile}
void main() {
  vec2 raw=gl_PointCoord*2.-1.;
  float d=dot(raw,raw), r=length(raw)/markRatio;
  float sides=smoothstep(.22,.6,abs(raw.x+.32*raw.y)/markRatio);
  float arc=smoothstep(.72,.80,r)*(1.-smoothstep(.85,.94,r))*sides;
  float detail=smoothstep(3.,5.2,zoom)*(1.-quietMarkers);
  float opacity=max(local,smoothstep(2.6,5.4,zoom))*contextFade;
  vec3 star=stellarColor(mix(vec3(1.,.69,.32),tint,mix(.50,.90,observatory)),d);
  star=mix(star,tint,arc*detail);
  float energy=stellarEnergy(d)*(.81+.19*power)+.48*detail*arc;
  float alpha=clamp(energy,0.,1.)*opacity;
  // Give the two short arcs a dark edge against bright galaxy dust.
  float rim=smoothstep(.52,.67,r)*(1.-smoothstep(.95,1.,r))*sides;
  float coverage=alpha+(1.-alpha)*rim*detail*opacity*.83;
  outColor=vec4(mix(vec3(.05,.03,.075),star,alpha/max(.00001,coverage)),coverage);
}`;

const rank = { group: 0, cluster: 1, galaxy: 2, project: 3 } as const;
function visibility(zoom: number): Record<Place["kind"], number> {
  const amas = fade(1.25, 1.9, zoom), galaxies = fade(2.55, 3.55, zoom), stars = fade(4.4, 5.9, zoom);
  return { group: 1 - amas, cluster: amas * (1 - galaxies), galaxy: galaxies * (1 - stars), project: stars };
}

/** The map and project close-up share a camera and canvas; history belongs to the caller. */
export class GraphViewer {
  private readonly gl: WebGL2RenderingContext;
  private readonly resources: Resources;
  private map: MapLayers | null = null;
  private system: ReturnType<typeof stellarSystem> | null = null;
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
  private projectVisit: SystemPoint | null = null;
  private guided = false;
  private web: WebVariant = "a";
  private passages: readonly Passage[] = [];
  private grain = 0;
  private quietMarkers = false;
  private observatory = false;
  private continuous = false;
  private crisp = false;
  private galaxyLight: GalaxyLight = "population";
  private followed: ReadonlySet<string> = new Set();
  private approach: { id: string; u: number; v: number; start: number | null } | null = null;
  private localCommunity = -1;
  private width = 0;
  private height = 0;
  private dpr = 1;
  private pending = 0;
  private disposed = false;

  constructor(private readonly canvas: HTMLCanvasElement, private readonly labels: HTMLDivElement,
    private readonly scene: GraphScene, open: (id: string) => void, private readonly depthMetric: DepthMetric = "creation") {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: true });
    if (!gl) throw new Error("WebGL2 is required for the project graph.");
    this.gl = gl;
    this.slices = scene.galaxies.map(galaxySlice);
    this.compactNames = compactProjectNames(scene.projects);
    this.resources = new Resources(gl);
    this.span = branchSpans(scene);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    labels.classList.add("graph-labels");
    this.places = [...scene.groups, ...scene.clusters, ...scene.galaxies, ...scene.projects];
    for (const point of this.places) this.byId.set(point.id, point);
    const communityIndices = new Map(scene.galaxies.map((p, index) => [p.id, index]));
    for (const [id, index] of communityIndices) this.neighbourhoods.set(id, index);
    for (const p of scene.projects) this.neighbourhoods.set(p.id, communityIndices.get(p.community) ?? -1);
    const openFromMap = (id: string) => {
      if (this.projectVisit) return;
      const point = this.byId.get(id);
      if (point?.kind === "project" && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
        const { x, y } = this.project(point);
        if (x >= 0 && x <= this.width && y >= 0 && y <= this.height)
          this.approach = { id, u: x / this.width, v: y / this.height, start: null };
      }
      open(id);
    };
    labels.addEventListener("click", event => {
      const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>("button[data-mark]") : null;
      if (button && labels.contains(button) && button.dataset.mark) openFromMap(button.dataset.mark);
    }, { signal: this.events.signal });
    this.indicator = new StarIndicator(canvas, labels, (x, y) => this.pick(x, y), id => {
      const point = this.projectVisit ? undefined : this.byId.get(id);
      return point ? { point, ...this.project(point) } : null;
    }, id => this.marks.get(id)?.button, this.events.signal);
    this.detach = attachGestures(canvas, {
      pan: (dx, dy) => { this.pan(dx, dy); },
      orbit: (dx, dy) => { this.orbit(dx, dy); },
      zoom: (delta, x, y) => { this.zoomAt(Math.exp(-delta * .0014), x, y); },
      pick: (x, y) => this.pick(x, y),
    }, openFromMap, () => this.projectVisit !== null || this.observatory, () => !this.guided);
    this.observer = new ResizeObserver(this.resize);
    this.observer.observe(canvas);
    this.fonts = document.fonts;
    this.fonts.addEventListener("loadingdone", this.remeasure);
    this.resize();
  }

  capture(): GraphPose { return { ...this.pose, depthMetric: this.depthMetric }; }

  setGuided(guided: boolean): void { this.guided = guided; }

  setGalaxyLight(light: GalaxyLight): void {
    this.galaxyLight = light;
    this.invalidate();
  }

  setFollowed(followed: ReadonlySet<string>): void {
    this.followed = followed;
    this.invalidate();
  }

  setWeb(web: WebVariant, passages: readonly Passage[], grain: number, quietMarkers: boolean, observatory = false,
    continuous = false, crisp = false): void {
    if (this.web === web && this.passages === passages && this.grain === grain && this.quietMarkers === quietMarkers &&
      this.observatory === observatory && this.continuous === continuous && this.crisp === crisp) return;
    this.web = web;
    this.passages = passages;
    this.grain = grain;
    this.quietMarkers = quietMarkers;
    this.observatory = observatory;
    this.continuous = continuous;
    this.crisp = crisp;
    if (this.map && !this.projectVisit && !this.canvas.parentElement?.hidden) this.prepareWeb(this.map);
    this.invalidate();
  }

  visit(id: string | null, saved: GraphPose | null): void {
    const place = id ? this.byId.get(id) : undefined;
    if (id && !place) return;
    const leavingSystem = this.projectVisit !== null;
    this.selected = id;
    this.projectVisit = place?.kind === "project" ? place : null;
    this.localCommunity = id ? this.neighbourhoods.get(id) ?? -1 : -1;
    this.scopeLevel = place ? rank[place.kind] : rank.project;
    if (place && place.kind !== "project") this.scope = this.span(place.id);
    if (this.projectVisit) {
      const normal = this.slices[this.localCommunity]?.frame.normal ?? [0, 0, 1];
      this.system ??= stellarSystem(this.resources);
      this.system.select(this.projectVisit, normal, this.strength(this.projectVisit));
    } else {
      this.map ??= this.createMap();
      this.prepareWeb(this.map);
    }
    this.labels.hidden = this.projectVisit !== null;
    if (saved || this.approach?.id !== id) this.approach = null;
    if (saved) {
      const [z, communityOffset, projectOffset] = (saved.depthMetric ?? "creation") === this.depthMetric
        ? [saved.z, saved.communityOffset, saved.projectOffset] : place?.depth ?? [0, 0, 0];
      this.pose = { ...saved, z, communityOffset, projectOffset };
    }
    else {
      if (leavingSystem || this.projectVisit) this.pose.view = "auto";
      this.frame(place);
    }
    this.invalidate();
  }
  private frame(point: Place | undefined): void {
    const zoom = !point ? 1 : point.kind === "project" ? systemZoom : point.kind === "group" ? 2 :
      point.kind === "cluster" ? 3.7 : clamp(1 / Math.max(.04, point.radius * 1.3), 6, 24);
    if (this.pose.view === "auto") {
      let view = point?.kind === "project" ? systemView : this.observatory ? reliefView : point ? { yaw: 0, pitch: 0 } : overview;
      if (point?.kind === "group" || point?.kind === "cluster") {
        const regions = point.kind === "group" ? this.scene.clusters : this.scene.galaxies;
        view = branchView(point, regions.filter(child => child.parent === point.id), zoom);
      }
      this.pose.yaw = view.yaw; this.pose.pitch = view.pitch; this.pose.bearing = 0;
    } else if (this.pose.view === "profile") this.alignProfile(point?.id ?? null);
    const [z, communityOffset, projectOffset] = point?.depth ?? [0, 0, 0];
    this.pose = { ...this.pose, x: point?.x ?? 0, y: point?.y ?? 0, z, communityOffset, projectOffset, zoom };
  }
  orient(view: "face" | "profile" | "oblique" | "relief"): void {
    this.approach = null;
    this.pose.view = view === "oblique" ? "free" : view;
    if (view === "profile") this.alignProfile(this.selected);
    else {
      const angle = view === "oblique" ? systemView : view === "relief" ? reliefView : { yaw: 0, pitch: 0 };
      this.pose.yaw = angle.yaw;
      this.pose.pitch = angle.pitch;
      this.pose.bearing = 0;
    }
    this.invalidate();
  }
  magnify(factor: number): void { this.zoomAt(factor); }
  orbit(dx: number, dy: number): void {
    this.approach = null;
    this.pose.view = "free";
    this.pose.yaw -= dx * .006;
    this.pose.pitch = clamp(this.pose.pitch + dy * .006, -1.4, 1.4);
    this.invalidate();
  }
  pan(dx: number, dy: number): void {
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) return;
    this.approach = null;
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
  private scale(): number { return Math.min(this.width, this.height) * scalePerShortSide * this.pose.zoom; }
  private perspective(): number {
    return this.observatory && this.web !== "a" && !this.projectVisit && this.pose.view !== "profile" && this.pose.view !== "face" ? 3.2 : 0;
  }
  private project(p: Place) {
    const community = this.neighbourhoods.get(p.id) ?? -1;
    const fit = community === this.localCommunity ? this.homeFit : this.slices[community]?.compact ?? 1;
    const projected = screenPoint([p.x, p.y, worldDepth(p.depth, this.depthScale, fit)],
      this.opticalCamera(), this.width, this.height);
    return projected.depth > .01 ? projected : { x: -1e8, y: -1e8 };
  }
  private zoomAt(factor: number, x = this.width / 2, y = this.height / 2): void {
    if (!Number.isFinite(factor) || factor <= 0) return;
    this.approach = null;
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
    if (this.projectVisit) return null;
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
    const frame = this.slices[this.localCommunity]?.frame;
    if (this.projectVisit && frame) this.axes = inDiskFrame(this.axes, frame);
    this.depthScale = depthWeights(this.pose.zoom);
    this.homeFit = this.slices[this.localCommunity]?.at(diskOpening(this.pose.zoom)) ?? 1;
    this.targetDepth = worldDepth([this.pose.z, this.pose.communityOffset, this.pose.projectOffset], this.depthScale, this.homeFit);
    this.canvas.dataset.zoom = String(this.pose.zoom);
    this.canvas.dataset.target = JSON.stringify([this.pose.x, this.pose.y, this.targetDepth]);
    this.canvas.dataset.camera = JSON.stringify([this.pose.yaw, this.pose.pitch, this.perspective()]);
    this.canvas.dataset.depth = this.depthMetric;
    this.canvas.dataset.galaxyLight = this.galaxyLight;
    const output = this.canvas.parentElement?.parentElement?.querySelector<HTMLOutputElement>("[data-graph-magnification]");
    if (output) output.value = `${magnification.format(this.pose.zoom)}×`;
    if (this.width && this.height && !this.disposed && !this.pending && !this.gl.isContextLost())
      this.pending = requestAnimationFrame(this.render);
  }
  private render = (time: number) => {
    this.pending = 0;
    if (this.disposed || this.gl.isContextLost()) return;
    if (this.canvas.parentElement?.hidden) { this.approach = null; return; }
    const gl = this.gl;
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    if (this.projectVisit) {
      this.drawSystem(this.projectVisit, time);
      return;
    }
    const map = this.map;
    if (!map) return;
    gl.clearColor(.071, .047, .109, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    this.drawWeb(map);
    gl.blendFunc(gl.ONE, gl.ONE);
    if ((!this.observatory || this.web === "a") && this.pose.zoom > 1.25 && this.pose.zoom < 5) {
      this.bindProjection(map.galaxies.shader, map.galaxies.vao);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, map.galaxies.count);
    }
    map.galaxies.draw({ cam: this.opticalCamera(), width: this.width, height: this.height, time: 0,
      dpr: this.dpr, selected: this.selected }, this.pose.zoom, this.depthScale, this.scope, this.scopeLevel,
      this.scene.galaxies[this.localCommunity]?.id, this.observatory && this.web !== "a", this.galaxyLight,
      this.continuous && this.web !== "a");
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    this.drawPoints(map.points);
    const labelBounds = this.layoutLabels();
    this.layoutPassages(labelBounds);
    this.indicator.refresh();
  };
  private drawWeb(map: MapLayers): void {
    const gl = this.gl;
    if (this.web === "a" && map.pink) {
      const { field, knots, texture } = map.pink;
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      this.bindProjection(field.shader, field.vao);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      if (this.pose.zoom < 4.35) {
        this.bindProjection(knots.shader, knots.vao);
        gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, knots.count);
      }
    } else if (map.density) {
      const id = this.scene.galaxies[this.localCommunity]?.id;
      const geometry = this.web === "c" ? this.passages.map(p => this.passageGeometry(p)) : [];
      map.density.draw({ width: this.width, height: this.height, scale: this.scale(), zoom: this.pose.zoom,
        target: [this.pose.x, this.pose.y, this.targetDepth], ...this.axes, perspective: this.perspective(),
        depthWeights: this.depthScale, ...(id ? { home: id } : {}), homeFit: this.homeFit, noiseSeed: this.grain,
        observatory: this.observatory, continuous: this.continuous, crisp: this.crisp }, geometry);
    }
    this.canvas.dataset.web = this.web;
    this.canvas.dataset.clouds = this.continuous && this.web !== "a" ? "continus" : "noyaux";
    this.canvas.dataset.detail = this.crisp && this.continuous && this.web !== "a" ? "fin" : "standard";
  }
  private passageGeometry(p: Passage): WebPassageGeometry {
    if (this.observatory) {
      const supported = (side: "left" | "right"): V3 => {
        let x = 0, y = 0, z = 0;
        for (const link of p.links) {
          const point = this.byId.get(link[side].id) ?? link[side];
          const index = this.neighbourhoods.get(point.id) ?? -1;
          const fit = index === this.localCommunity ? this.homeFit : this.slices[index]?.compact ?? 1;
          x += point.x * link.weight;
          y += point.y * link.weight;
          z += worldDepth(point.depth, this.depthScale, fit) * link.weight;
        }
        return [x / p.weight, y / p.weight, z / p.weight];
      };
      return { start: supported("left"), end: supported("right"), width: Math.max(.013, p.width) };
    }
    const end = ({ x, y, depth }: Passage["leftAnchor"], region: string): V3 => {
      const index = this.neighbourhoods.get(region) ?? -1;
      const fit = index === this.localCommunity ? this.homeFit : this.slices[index]?.compact ?? 1;
      return [x, y, worldDepth(depth, this.depthScale, fit)];
    };
    return { start: end(p.leftAnchor, p.left.id), end: end(p.rightAnchor, p.right.id), width: Math.max(.013, p.width) };
  }
  private layoutPassages(labelBounds: Box[]): void {
    if (this.web !== "c") return;
    const labels = this.canvas.parentElement?.querySelectorAll<HTMLButtonElement>("[data-web-passage]");
    if (!labels) return;
    const scale = this.scale();
    const position = (point: Readonly<V3>): readonly [number, number] => {
      const offset: V3 = [point[0] - this.pose.x, point[1] - this.pose.y, point[2] - this.targetDepth];
      return [this.width / 2 + dot(offset, this.axes.right) * scale, this.height / 2 - dot(offset, this.axes.up) * scale];
    };
    for (const [index, label] of labels.entries()) {
      const passage = this.passages[index];
      if (!passage) continue;
      const { start, end } = this.passageGeometry(passage);
      const a = position(start), b = position(end), visible = visibleSegment(a, b, this.width, this.height);
      const badge = visible && [.5, .36, .64, .22, .78, .08, .92]
        .map(part => visible[0] + part * (visible[1] - visible[0]))
        .map(t => ({ x: a[0] + (b[0] - a[0]) * t - 14, y: a[1] + (b[1] - a[1]) * t - 14, w: 28, h: 28 }))
        .find(box => !labelBounds.some(other => this.overlap(box, other, 4)));
      label.hidden = !badge;
      if (!badge) continue;
      labelBounds.push(badge);
      label.style.transform = `translate(${badge.x.toFixed(2)}px, ${badge.y.toFixed(2)}px)`;
    }
  }
  private drawSystem(project: SystemPoint, time: number): void {
    let { x, y } = this.project(project);
    let radius = Math.min(this.width, this.height) * .145 * this.pose.zoom / systemZoom;
    if (this.approach) {
      this.approach.start ??= time;
      const t = fade(0, 380, time - this.approach.start);
      x += (this.approach.u * this.width - x) * (1 - t);
      y += (this.approach.v * this.height - y) * (1 - t);
      radius = 4 * (radius / 4) ** t;
      if (t < 1) this.pending = requestAnimationFrame(this.render);
      else this.approach = null;
    }
    this.system?.draw(this.width, this.height, x, y, radius, this.axes);
  }
  private opticalCamera(): Camera {
    const perspective = this.perspective(), distance = perspective || 1;
    return { target: [this.pose.x, this.pose.y, this.targetDepth], ...this.axes,
      orthographic: !perspective, clipDepth: 8, distance, aspect: this.width / this.height, focal: this.scale() * 2 * distance / this.height };
  }
  private bindProjection(shader: Shader, vao: WebGLVertexArrayObject): void {
    const gl = this.gl, { right, up, back } = this.axes;
    gl.useProgram(shader.program);
    gl.bindVertexArray(vao);
    const u = (name: string) => shader.at(name);
    gl.uniform3f(u("target"), this.pose.x, this.pose.y, this.targetDepth);
    gl.uniform3f(u("right"), ...right);
    gl.uniform3f(u("up"), ...up);
    gl.uniform3f(u("back"), ...back);
    gl.uniform1f(u("perspective"), this.perspective());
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
  private drawPoints({ shader, vao, count }: Ink): void {
    const gl = this.gl;
    this.bindProjection(shader, vao);
    gl.uniform1f(shader.at("dpr"), this.dpr);
    gl.uniform1f(shader.at("quietMarkers"), Number(this.quietMarkers));
    gl.uniform1f(shader.at("observatory"), Number(this.observatory));
    gl.drawArrays(gl.POINTS, 0, count);
  }
  private layoutLabels(): Box[] {
    const active = document.activeElement instanceof HTMLButtonElement ? document.activeElement.dataset.mark : undefined;
    const priority = (p: { point: Place }) => p.point.id === active;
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
      if (this.observatory && this.scene.galaxies[this.localCommunity]?.id === p.point.id &&
        p.point.id === this.selected && !priority(p)) continue;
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
        (this.continuous && /-simulation-[1-3]$/.test(p.point.id)) ||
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
    return boxes;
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
    mark.button.toggleAttribute("data-followed", this.followed.has(point.id));
    if (this.followed.has(point.id)) mark.button.setAttribute("aria-description", "Contient une proposition de Mon univers");
    else mark.button.removeAttribute("aria-description");
    mark.button.dataset.kind = point.kind;
    mark.anchor.dataset.kind = point.kind;
    return mark;
  }
  private values(p: SystemPoint): number[] {
    const [z, communityOffset, projectOffset] = p.depth;
    const community = this.neighbourhoods.get(p.id) ?? -1;
    const compactOffset = projectOffset * (this.slices[community]?.compact ?? 1);
    return [p.x, p.y, z, ...categoryRgb(p.category), this.strength(p), communityOffset, compactOffset, community, ...this.span(p.community)];
  }
  private sideWeight() {
    const normal = this.slices[this.localCommunity]?.frame.normal;
    return normal ? fade(.35, 1, Math.hypot(dot(this.axes.right, normal), dot(this.axes.up, normal))) : 0;
  }
  private profileFocus() {
    return .82 * this.sideWeight() * fade(2, 5, this.pose.zoom);
  }
  private createMap(): MapLayers {
    const points = this.ink(pointsFragment);
    this.upload(points, this.scene.projects.flatMap(p => this.values(p)));
    const repaint = () => { if (!this.projectVisit) this.invalidate(); };
    const galaxies = galaxyInk(this.resources, this.slices, this.span, this.events.signal, repaint);
    return { points, galaxies };
  }
  private prepareWeb(map: MapLayers): void {
    if (this.web === "a") {
      if (!map.pink) {
        const knots = [...this.scene.groups, ...this.scene.clusters];
        map.pink = cosmicWeb(this.resources, knots, this.span, this.events.signal, () => {
          if (!this.projectVisit && this.web === "a") this.invalidate();
        });
      }
    } else {
      map.density ??= discoveryWeb(this.resources, this.scene, this.events.signal);
      if (this.continuous) map.density.prepareVolume();
      if (this.web === "c" && this.passages.length) map.density.preparePassages();
    }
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

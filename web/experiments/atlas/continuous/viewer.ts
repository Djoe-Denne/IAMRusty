import type { Place } from "../catalogue";
import { Resources, screenVertex, type Ink } from "../gpu";
import { ground } from "../observatory";
import { clamp, defaultView, lerp, mix3, type Camera, type V3 } from "../space";
import { cosmicField } from "./cosmos";
import { OpenBranch } from "./disclosure";
import { onSurface } from "./geology";
import { attachGestures } from "./gestures";
import { WorldLabels } from "./labels";
import { clusterMemberAt, fly, frameSite, overviewDistance, position, underPointer, worldCamera, zoomPose, type Bookmarks, type Pose } from "./navigation";
import { stoneField } from "./stone";
import { skyLineage } from "./sky-hierarchy";
import { atlasWorld, spread, type Site, type World, type WorldPlate } from "./world";

export class WorldViewer {
  private readonly world: World;
  private readonly labels = new WorldLabels();
  private readonly branch = new OpenBranch();
  private readonly res: Resources;
  private paper: Ink | null = null;
  private readonly magnification: HTMLElement | null;
  private stone: ReturnType<typeof stoneField> | null = null;
  private sky: ReturnType<typeof cosmicField> | null = null;
  private readonly resize: ResizeObserver;
  private readonly detach: () => void;
  private pose: Pose;
  private here: Site | null = null;
  private visit: object | null = null;
  private flight: { from: Pose; to: Pose; since: number } | null = null;
  private dolly: Pose | null = null;
  private selected: string | null = null;
  private width = 1;
  private height = 1;
  private dpr = 1;
  private frame = 0;
  private dirty = true;
  private motion = true;
  private active = true;
  private clock = 0;
  private tick = 0;
  constructor(private readonly canvas: HTMLCanvasElement, readonly plate: WorldPlate,
    private readonly bookmarks: Bookmarks, enter: (id: string) => void, private readonly reportCut: (tool: number) => void) {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: true, depth: true, stencil: false });
    if (!gl) throw new Error("WebGL 2 indisponible.");
    this.world = atlasWorld();
    this.pose = { ...defaultView(plate), ...(plate === "sillage" ? { yaw: 0, pitch: 0 } : {}), target: [0, 0, 0] };
    this.magnification = canvas.parentElement?.querySelector<HTMLElement>("[data-magnification]") ?? null;
    this.res = new Resources(gl);
    this.resize = new ResizeObserver(this.measure); this.resize.observe(canvas);
    this.detach = attachGestures(canvas, this, enter, () => plate === "sillage");
    document.addEventListener("visibilitychange", this.visibility);
    this.measure();
  }
  private measure = () => {
    this.width = Math.max(1, this.canvas.clientWidth); this.height = Math.max(1, this.canvas.clientHeight);
    this.dpr = Math.min(window.devicePixelRatio || 1, 1.6, Math.sqrt(2_100_000 / (this.width * this.height)));
    this.canvas.width = Math.round(this.width * this.dpr); this.canvas.height = Math.round(this.height * this.dpr);
    this.labels.measure(); this.invalidate();
  };
  private visibility = () => {
    if (document.hidden) { cancelAnimationFrame(this.frame); this.frame = 0; this.tick = 0; }
    else this.invalidate();
  };
  private schedule() {
    if (this.active && this.here && !document.hidden && !this.frame) this.frame = requestAnimationFrame(this.render);
  }
  private invalidate() { this.dirty = true; this.schedule(); }
  private save() {
    if (!this.visit) return;
    const record = this.bookmarks.get(this.visit) ?? {};
    record[this.plate] = this.flight?.to ?? this.pose; this.bookmarks.set(this.visit, record);
  }
  mountPlace(node: Place, visit: object, layer: HTMLElement, animate: boolean) {
    const site = this.world.byId.get(node.id);
    if (!site) return;
    if (!this.paper) {
      this.paper = this.res.ink(screenVertex, ground);
      if (this.plate === "strates") this.stone = stoneField(this.res, this.world);
      else this.sky = cosmicField(this.res, this.world);
    }
    this.labels.bind(layer, this.world);
    if (this.here === site && this.visit === visit) { this.invalidate(); return; }
    this.save();
    const to = this.bookmarks.get(visit)?.[this.plate] ?? frameSite(this.world, site, this.plate, this.pose.tool, this.width / this.height);
    this.dolly = null;
    const now = performance.now();
    this.flight = animate && this.motion && this.here ? { from: this.pose, to, since: now } : null;
    this.branch.visit(node, this.flight !== null, now, this.plate === "sillage" ? skyLineage(node, this.world.groups) : undefined);
    if (this.flight) this.canvas.parentElement?.setAttribute("aria-busy", "true");
    else this.canvas.parentElement?.removeAttribute("aria-busy");
    if (!this.flight) this.pose = to;
    this.visit = visit; this.here = site; this.invalidate();
  }
  configure(active: boolean, motion: boolean) {
    this.active = active; this.motion = motion;
    if (!active || !motion) {
      this.pose = this.flight?.to ?? this.dolly ?? this.pose;
      this.branch.finish();
      this.interrupt();
    }
    if (!active) { cancelAnimationFrame(this.frame); this.frame = 0; this.tick = 0; this.labels.clear(); this.save(); }
    this.invalidate();
  }
  select(id: string | null) { this.selected = id; this.invalidate(); }
  private interrupt(manual = false) {
    if (manual && this.flight && this.pose.tool !== this.flight.to.tool) this.reportCut(this.pose.tool);
    this.flight = null; this.dolly = null;
    this.canvas.parentElement?.removeAttribute("aria-busy");
  }
  get tool() { return this.flight?.to.tool ?? this.pose.tool; }
  setTool(value: number) {
    this.interrupt();
    const tool = clamp(value), [x, y, z] = this.pose.target;
    const top = onSurface(this.world, x, z, tool)[1], old = onSurface(this.world, x, z, this.pose.tool)[1];
    this.pose = { ...this.pose, tool, target: [x, y + top - old, z] }; this.invalidate();
  }
  pick(x: number, y: number) {
    if (this.plate === "sillage" && this.here && ["atlas", "domain", "cluster"].includes(this.here.node.kind)) {
      const member = clusterMemberAt(this.world, this.here, this.camera(), this.width, this.height, x, y);
      if (member) return member.owner;
      const pin = this.labels.pick(x, y, 7);
      if (pin) return pin;
    }
    return this.labels.pick(x, y);
  }
  private camera() { return worldCamera(this.pose, this.width / this.height, this.plate); }
  orientSky(view: "face" | "profile") {
    if (this.plate !== "sillage") return;
    this.interrupt(true);
    this.pose = { ...this.pose, yaw: view === "face" ? 0 : -Math.PI / 2, pitch: 0 };
    this.invalidate();
  }
  zoom(delta: number, x?: number, y?: number, mark?: string) {
    if (!this.here) return;
    const from = this.dolly ?? this.pose;
    this.interrupt(true);
    const cam = worldCamera(from, this.width / this.height, this.plate);
    const named = mark ? this.world.byId.get(mark) : undefined;
    const pivot = named ? position(this.world, named, this.plate, from.tool) : x === undefined || y === undefined ? from.target :
      underPointer(this.world, this.here, this.plate, cam, this.width, this.height, x, y, from.tool);
    const next = zoomPose(from, delta, pivot, this.plate, this.world.dense ? .005 : .024);
    if (this.motion) this.dolly = next; else this.pose = next;
    this.invalidate();
  }
  orbit(dx: number, dy: number) {
    this.interrupt(true);
    // A phone-width drag turns the planar sky as much as a desktop-width drag.
    // Fixed per-pixel gains barely disclose depth in a small face-on field.
    const turn = 2 * Math.PI / Math.max(1, this.width);
    this.pose = { ...this.pose, yaw: this.pose.yaw - dx * (this.plate === "sillage" ? turn : .005),
      pitch: clamp(this.pose.pitch + dy * (this.plate === "sillage" ? turn : .004),
        this.plate === "strates" ? .33 : -1.42, 1.45) }; this.invalidate();
  }
  pan(dx: number, dy: number) {
    // Two-finger translation follows the pinch in the same event. Translate
    // both poses so a pending smooth zoom is not cancelled by that pan.
    const zooming = this.dolly;
    this.interrupt(true);
    const cam = this.camera(), scale = cam.distance * 2 / (this.height * cam.focal);
    const [x, y, z] = this.pose.target;
    let target: V3;
    if (this.plate === "strates") {
      const slope = Math.max(.18, Math.sin(this.pose.pitch));
      const px = clamp(x + scale * (-dx * cam.right[0] + dy * cam.up[0] / (slope * slope)), -3.2 * spread.strates, 3.2 * spread.strates);
      const pz = clamp(z + scale * (-dx * cam.right[2] + dy * cam.up[2] / (slope * slope)), -1.92 * spread.strates, 1.92 * spread.strates);
      target = onSurface(this.world, px, pz, this.pose.tool);
      target[1] += y - onSurface(this.world, x, z, this.pose.tool)[1];
    } else target = [x + scale * (-dx * cam.right[0] + dy * cam.up[0]),
      y + scale * (-dx * cam.right[1] + dy * cam.up[1]), z + scale * (-dx * cam.right[2] + dy * cam.up[2])];
    if (zooming) this.dolly = { ...zooming, target: [zooming.target[0] + target[0] - x,
      zooming.target[1] + target[1] - y, zooming.target[2] + target[2] - z] };
    this.pose = { ...this.pose, target }; this.invalidate();
  }
  private backdrop(cam: Camera) {
    const gl = this.res.gl;
    gl.bindVertexArray(null); gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.disable(gl.SCISSOR_TEST); gl.disable(gl.BLEND); gl.disable(gl.DEPTH_TEST);
    gl.depthMask(true); gl.clear(gl.DEPTH_BUFFER_BIT);
    this.paper?.use(cam, this.clock, 1, this.pose.tool, this.dpr);
    if (this.paper) {
      gl.uniform1i(this.paper.at("uPlate"), this.plate === "strates" ? 1 : 3);
      gl.uniform1f(this.paper.at("uGroundScale"), spread.strates);
    }
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
  private render = (now: number) => {
    this.frame = 0;
    if (!this.active || !this.here || !this.paper) return;
    const dt = this.tick ? clamp(now - this.tick, 0, 60) : 16;
    if (this.motion && this.tick) this.clock += dt / 1000;
    this.tick = now;
    if (this.branch.moving) { this.branch.sample(now); this.dirty = true; }
    if (this.flight) {
      const t = clamp((now - this.flight.since) / 1050);
      this.pose = t === 1 ? this.flight.to : fly(this.world, this.plate, this.flight.from, this.flight.to, t);
      if (t === 1) this.interrupt();
      this.dirty = true;
    } else if (this.dolly) {
      const goal = this.dolly, t = 1 - Math.exp(-dt / 52);
      if (Math.abs(Math.log(goal.distance / this.pose.distance)) < .00004) {
        this.pose = goal; this.dolly = null;
      } else {
        // The target and distance use the same fraction so the cursor's rock or
        // star stays on its ray between wheel events as well as at rest.
        this.pose = { ...this.pose, distance: lerp(this.pose.distance, goal.distance, t),
          target: mix3(this.pose.target, goal.target, t) };
      }
      this.dirty = true;
    }
    const cam = this.camera(); this.backdrop(cam);
    this.stone?.(cam, this.height, this.pose.tool, this.branch.weights);
    this.sky?.(cam, this.width, this.height, this.clock, this.dpr, this.selected, this.branch.weights);
    if (this.dirty) {
      this.labels.project(this.world, this.plate, cam, this.width, this.height, this.pose.tool, this.selected,
        this.branch.weights.get(this.here.node) ?? 0);
      const data = this.canvas.dataset;
      data.distance = String(this.pose.distance); data.target = JSON.stringify(this.pose.target); data.cut = String(this.pose.tool);
      if (this.magnification) this.magnification.textContent = ` · ${(overviewDistance(this.plate) / this.pose.distance).toFixed(2).replace(".", ",")}×`;
      this.dirty = false;
    }
    if (this.flight || this.dolly || this.branch.moving || (this.motion && this.sky && this.here.node.kind !== "atlas")) this.schedule(); else this.tick = 0;
  };
  dispose() {
    this.save(); this.interrupt(); this.active = false; cancelAnimationFrame(this.frame);
    this.resize.disconnect(); this.detach(); document.removeEventListener("visibilitychange", this.visibility);
    this.res.gl.bindVertexArray(null); this.res.dispose();
  }
}

import { largeEdition, lineage } from "./catalogue";
import { attachLabel, attachPoint, placeLabel, type LabelBox } from "./label-layout";
import { contrepoint } from "./contrepoint";
import { fragmentHeader, noise, rayHeader, Resources, screenVertex, type Draw, type Ink } from "./gpu";
import { sillage } from "./sillage";
import { camera, clamp, defaultView, landmark, lerp, mix3, origin, project, sub, type Camera, type Field, type View } from "./space";
import { strates } from "./strates";

export const ground = fragmentHeader + rayHeader + noise + `
uniform int uPlate;
uniform float uGroundScale;
float stars(vec2 p,float scale,float chance) {
  p*=scale; vec2 cell=floor(p); vec3 k=vec3(cell,scale);
  vec2 spot=vec2(hash3(k+.3),hash3(k+3.1))*.82+.09;
  float magnitude=hash3(k+5.);
  return step(chance,magnitude)*exp(-dot(fract(p)-spot,fract(p)-spot)*250.)*(.25+.75*magnitude);
}
void main() {
  vec3 rd=ray();
  vec3 col; float speck=hash3(vec3(gl_FragCoord.xy,1.))-.5;
  if(uPlate==0 || uPlate==3) {
    vec2 sky=rd.xy/(.7+abs(rd.z));
    float mist=noise3(rd*5.7+vec3(3.,1.,0.))*.65+noise3(rd*15.)*.35;
    float veil=exp(-5.*abs(rd.y+.35-.20*rd.x-.25*mist));
    // The continuous edition gets its points of light from the world renderer.
    float pin=uPlate==0 ? stars(sky,310.,.91)+stars(sky,139.,.94) : 0.;
    col=vec3(.022,.035,.057)+veil*mist*vec3(.053,.081,.099)+pin*vec3(.49,.54,.56);
  } else if(uPlate==1) {
    vec3 eye=uTarget+uBack*uDistance;
    vec3 floorP=eye+rd*((-.73-eye.y)/min(-.001,rd.y));
    float shade=exp(-.63*pow(length((floorP.xz/max(1.,uGroundScale)-vec2(.28,.28))/vec2(2.84,1.66)),3.));
    col=mix(vec3(.905,.892,.835),vec3(.53,.54,.46),shade*.66);
    col+=.014*noise3(vec3(uv*83.,3.));
  } else {
    float haze=noise3(vec3(uv*2.7,.3))*.014;
    col=vec3(.058,.041,.067)+vec3(.028,.014,.024)*exp(-dot(uv,uv))+haze;
  }
  ink=vec4(col+speck*(uPlate==1?.019:.010),1.);
}`;

interface Scene { field: Field; resources: Resources; draw: Draw }
interface Travel { previous: Scene; from: View; start: number; outward: boolean }
const renderers = { sillage, strates, contrepoint };
const sceneKey = (f: Field) => `${f.plate}/${f.node.id}`;
const smooth = (t: number) => t * t * (3 - 2 * t);

export class Observatory {
  readonly gl: WebGL2RenderingContext;
  private readonly library: Resources;
  private readonly paper: Ink;
  private readonly resize: ResizeObserver;
  private scene: Scene | null = null;
  private travel: Travel | null = null;
  private view = defaultView("sillage");
  private markers: HTMLButtonElement[] = [];
  private markerSizes: { width: number; height: number }[] = [];
  private selection = -1;
  private frame = 0;
  private lastTick = 0;
  private clock = 0;
  private motion = true;
  private active = true;
  private dpr = 1;
  private width = 1;
  private height = 1;
  private disposed = false;
  constructor(private readonly canvas: HTMLCanvasElement, private readonly views: Map<string, View>) {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: true, depth: true, stencil: false });
    if (!gl) throw new Error("WebGL 2 indisponible.");
    this.gl = gl;
    this.library = new Resources(gl);
    try { this.paper = this.library.ink(screenVertex, ground); }
    catch (error) { this.library.dispose(); throw error; }
    this.resize = new ResizeObserver(this.measure);
    this.resize.observe(canvas);
    document.addEventListener("visibilitychange", this.visibility);
    this.measure();
  }
  private measure = () => {
    this.width = Math.max(1, this.canvas.clientWidth);
    this.height = Math.max(1, this.canvas.clientHeight);
    this.dpr = Math.min(window.devicePixelRatio || 1, 1.6, Math.sqrt(2_100_000 / (this.width * this.height)));
    this.canvas.width = Math.round(this.width * this.dpr);
    this.canvas.height = Math.round(this.height * this.dpr);
    this.measureMarkers();
    this.invalidate();
  };
  private visibility = () => {
    this.lastTick = 0;
    if (document.hidden) {
      cancelAnimationFrame(this.frame); this.frame = 0;
      this.finishTravel();
    }
    else this.invalidate();
  };
  private invalidate() {
    if (!this.frame && !this.disposed && !document.hidden && this.active) this.frame = requestAnimationFrame(this.render);
  }
  configure(active: boolean, motion: boolean) {
    this.active = active;
    this.motion = motion;
    if (!motion || !active) this.finishTravel();
    if (!active) { cancelAnimationFrame(this.frame); this.frame = 0; this.lastTick = 0; }
    this.invalidate();
  }
  private finishTravel() {
    this.travel?.previous.resources.dispose();
    this.travel = null;
    this.canvas.parentElement?.removeAttribute("aria-busy");
  }
  mount(field: Field, outward: boolean, layer: HTMLElement, animate: boolean) {
    this.markers = Array.from(layer.querySelectorAll("button[data-mark]"));
    this.measureMarkers();
    if (this.scene && sceneKey(this.scene.field) === sceneKey(field)) { this.invalidate(); return; }
    const resources = new Resources(this.gl, this.library);
    let draw: Draw;
    try { draw = renderers[field.plate](resources, field); }
    catch (error) { resources.dispose(); throw error; }
    this.finishTravel();
    const old = this.scene;
    if (old) {
      this.views.set(sceneKey(old.field), { ...this.view });
      if (animate && this.motion && old.field.plate === field.plate && this.active && !document.hidden) {
        this.travel = { previous: old, from: this.view, start: performance.now(), outward };
        this.canvas.parentElement?.setAttribute("aria-busy", "true");
      } else old.resources.dispose();
    }
    this.scene = { field, resources, draw };
    const initial = defaultView(field.plate);
    if (field.node.kind === "project") initial.distance *= field.plate === "contrepoint" ? 0.83 : 0.72;
    this.view = { ...(this.views.get(sceneKey(field)) ?? initial) };
    this.selection = -1;
    this.invalidate();
  }
  select(id: string | null) {
    this.selection = this.scene?.field.anchors.findIndex(a => a.node.id === id) ?? -1;
    this.invalidate();
  }
  orbit(dx: number, dy: number) {
    this.view.yaw = clamp(this.view.yaw - dx * 0.005, -1.08, 1.08);
    this.view.pitch = clamp(this.view.pitch + dy * 0.004, 0.09, 1.22);
    this.invalidate();
  }
  zoom(delta: number) {
    this.view.distance = clamp(this.view.distance * Math.exp(delta * 0.0008), 3.6, 10.1);
    this.invalidate();
  }
  get tool() { return this.view.tool; }
  setTool(value: number) { this.view.tool = clamp(value); this.invalidate(); }
  pick(x: number, y: number) {
    if (!this.scene || this.travel) return null;
    const { field } = this.scene;
    const cam = camera(this.view, this.width / this.height, field.plate);
    let best = 1, id: string | null = null;
    for (const a of field.anchors) {
      const [u, v, d] = project(landmark(field, a, this.tool), cam);
      const radius = Math.max(24, Math.min(110, this.height * cam.focal * a.radius / (d * 2.8)));
      const distance = Math.hypot(u * this.width - x, v * this.height - y) / radius;
      if (distance < best) { best = distance; id = a.node.id; }
    }
    return id;
  }
  private measureMarkers() {
    const laid = this.width <= 480 || largeEdition;
    for (const mark of this.markers) {
      mark.toggleAttribute("data-laid", laid);
      if (laid) mark.removeAttribute("data-flip");
    }
    this.markerSizes = laid ? this.markers.map(m => {
      const el = (m.hasAttribute("data-dot") && m.querySelector<HTMLElement>(".flag")) || m;
      return { width: Math.max(24, el.offsetWidth), height: Math.max(24, el.offsetHeight) };
    }) : [];
  }
  private positionMarkers(field: Field, cam: Camera, alpha: number) {
    const occupied: LabelBox[] = [];
    this.markers.forEach((element, index) => {
      const a = field.anchors[index];
      if (!a) return;
      const [x, y, depth] = project(landmark(field, a, this.tool), cam);
      const visible = depth > 0.1 && x > 0.01 && x < 0.99 && y > 0.035 && y < 0.94;
      element.style.visibility = visible && alpha > 0.4 ? "visible" : "hidden";
      element.style.opacity = String(alpha);
      const size = this.markerSizes[index];
      if (size) {
        const named = !largeEdition || index === this.selection || index % Math.ceil(this.markers.length / 10) === 0;
        const box = named ? placeLabel(x * this.width, y * this.height, size.width, size.height, this.width, this.height, occupied) : undefined;
        element.toggleAttribute("data-dot", largeEdition && !box);
        if (box) { occupied.push(box); attachLabel(element, box, x * this.width, y * this.height); }
        else if (largeEdition) attachPoint(element, x * this.width, y * this.height, this.width);
        else element.style.visibility = "hidden";
        return;
      }
      const flip = (1 - x) * this.width < Math.min(163, this.width * 0.42);
      if (flip !== element.hasAttribute("data-flip")) element.toggleAttribute("data-flip", flip);
      element.style.transform = `translate(${(x * this.width).toFixed(1)}px,${(y * this.height).toFixed(1)}px)`;
    });
  }
  private paint(scene: Scene, cam: Camera, alpha: number, view: View, selection: number) {
    if (alpha < 0.006) return;
    this.gl.clear(this.gl.DEPTH_BUFFER_BIT);
    scene.draw(cam, this.clock, alpha, view.tool, selection, this.dpr);
  }
  private passage(scene: Scene, trip: Travel, progress: number, aspect: number) {
    const parent = trip.outward ? scene : trip.previous, child = trip.outward ? trip.previous : scene;
    const pv = trip.outward ? this.view : trip.from, cv = trip.outward ? trip.from : this.view;
    const t = smooth(trip.outward ? 1 - progress : progress);
    const family = lineage(child.field.node);
    const anchor = parent.field.anchors.find(a => family.includes(a.node)) ?? parent.field.anchors[0];
    const focus = anchor ? landmark(parent.field, anchor, pv.tool) : origin;
    const s = 0.22, arch = Math.sin(Math.PI * t);
    const turn = { sillage: 0.12, strates: -0.07, contrepoint: 0.26 }[parent.field.plate];
    const view = { ...pv, yaw: lerp(pv.yaw, cv.yaw, t) + arch * turn, pitch: lerp(pv.pitch, cv.pitch, t),
      distance: pv.distance * (cv.distance * s / pv.distance) ** t };
    const pc = camera(view, aspect, parent.field.plate, mix3(origin, focus, t));
    const q = sub(pc.target, focus);
    const cc: Camera = { ...pc, target: [q[0] / s, q[1] / s, q[2] / s], distance: pc.distance / s };
    const appear = smooth(clamp((t - 0.15) / 0.7));
    this.paint(parent, pc, 1 - appear, pv, -1);
    this.paint(child, cc, appear, cv, -1);
    this.positionMarkers(scene.field, trip.outward ? pc : cc, trip.outward ? 1 - appear : appear);
  }
  private render = (now: number) => {
    this.frame = 0;
    const scene = this.scene;
    if (!scene || !this.active || this.disposed || document.hidden) return;
    if (this.motion && this.lastTick) this.clock += Math.min(0.06, (now - this.lastTick) / 1000);
    this.lastTick = now;
    const gl = this.gl, aspect = this.width / this.height;
    const cam = camera(this.view, aspect, scene.field.plate);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.BLEND);
    this.paper.use(cam, this.clock, 1, this.tool, this.dpr);
    gl.uniform1i(this.paper.at("uPlate"), { sillage: 0, strates: 1, contrepoint: 2 }[scene.field.plate]);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (this.travel && now - this.travel.start >= 1180) this.finishTravel();
    if (this.travel) this.passage(scene, this.travel, clamp((now - this.travel.start) / 1180), aspect);
    else {
      this.paint(scene, cam, 1, this.view, this.selection);
      this.positionMarkers(scene.field, cam, 1);
    }
    if (this.travel || (this.motion && scene.field.plate !== "strates")) this.invalidate();
  };
  dispose() {
    if (this.scene) this.views.set(sceneKey(this.scene.field), { ...this.view });
    this.disposed = true;
    cancelAnimationFrame(this.frame);
    this.resize.disconnect();
    document.removeEventListener("visibilitychange", this.visibility);
    this.finishTravel();
    this.scene?.resources.dispose();
    this.library.dispose();
  }
}

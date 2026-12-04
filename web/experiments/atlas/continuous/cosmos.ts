import { shared, type Place } from "../catalogue";
import { fragmentHeader, noise, screenVertex, type Ink, type Resources } from "../gpu";
import { seed, type Camera, type V3 } from "../space";
import { clusterLight } from "./cluster-light";
import { diskProfileGLSL } from "./disk-profile";
import { skyRayHeader as rayHeader, worldVertex } from "./projection";
import { skyChildren } from "./sky-hierarchy";
import type { Site, World } from "./world";

// This frame and the two-armed backbone are also the world's system-placement
// frame. Neither time, selection, the camera, nor a sibling's ordinal enters it.
const disk = diskProfileGLSL + `
uniform vec3 uCenter;
uniform float uRadius, uPhase, uSelected;
mat3 diskFrame() {
  float a=diskRotation(uPhase);
  return mat3(vec3(cos(a),sin(a),0.),vec3(0.,0.,1.),vec3(-sin(a),cos(a),0.));
}
float turn(float r) { return uPhase+4.8*sqrt(r+.04); }
`;

const random = `
float rnd(uint x) {
  x^=x>>16; x*=2246822519u; x^=x>>13; x*=3266489917u; x^=x>>16;
  return float(x)/4294967296.;
}
`;

const gasFragment = fragmentHeader + rayHeader + disk + noise + `
uniform float uDetail, uCloud;
void main() {
  vec3 ro=transpose(diskFrame())*(rayOrigin()-uCenter)/uRadius;
  vec3 rd=transpose(diskFrame())*ray();
  float b=dot(ro,rd);
  vec3 closest=ro-rd*b;
  float h=1.85-dot(closest,closest);
  if(h<=0.) discard;
  float lo=max(0.,-b-sqrt(h)), hi=-b+sqrt(h);
  if(uOrthographic>.5) hi=min(hi,2.*uClipDepth/uRadius);
  if(hi<=lo) discard;
  float stepSize=(hi-lo)/28., trans=1.;
  vec3 light=vec3(0.);
  for(int j=0;j<28;j++) {
    vec3 p=ro+(lo+(float(j)+.5)*stepSize)*rd;
    float r=length(p.xz), angle=atan(p.z,p.x);
    vec3 q=p*4.6+vec3(uPhase,0.,0.);
    float cloud=.66*noise3(q+1.6*noise3(q*1.7))+.34*noise3(q*3.8);
    float envelope=1.-smoothstep(.72,1.3,length(p));
    if(uCloud>.5) {
      // One lobe per real child, not an invented light at a cluster's centre.
      float mist=envelope*envelope*smoothstep(.22,.82,cloud)*.36;
      vec3 pigment=mix(vec3(.12,.27,.32),vec3(.55,.53,.36),cloud);
      light+=trans*stepSize*mist*pigment;
      trans*=exp(-stepSize*mist*.8);
    } else {
      float height=abs(p.y-diskWarp(r,angle,uPhase))/diskHeight(r,.058);
      if(height>4. || r>diskEdge) continue;
      float arm=pow(.5+.5*cos(2.*(angle-turn(r))+2.1*(cloud-.5)),4.);
      float density=exp(-height*height*.85-r*1.8)*(1.-smoothstep(.82,1.3,r));
      float smoke=density*(.14+1.7*arm)*smoothstep(.19,.85,cloud);
      float core=exp(-r*r*48.-abs(p.y)*12.);
      vec3 cold=mix(vec3(.10,.29,.37),vec3(.42,.64,.68),cloud);
      vec3 warm=mix(vec3(.57,.25,.10),vec3(.96,.72,.40),cloud);
      vec3 pigment=mix(cold,warm,smoothstep(.47,.98,1.-r+cloud*.25));
      // A narrow displaced lane absorbs rather than emitting a second arm.
      float lane=pow(.5+.5*cos(2.*(angle-turn(r))+.48),14.);
      float absorption=density*(pow(1.-cloud,3.)*19.+lane*2.7);
      light+=trans*stepSize*(smoke*pigment*6.8+core*vec3(1.,.72,.39)*2.8);
      trans*=exp(-stepSize*(smoke*.8+absorption));
    }
  }
  // Gas gives energy to the resolved grains; it is never drawn twice as a proxy.
  float energy=mix(1.,.69,uDetail);
  ink=vec4((1.-exp(-light*1.55))*uAlpha*energy*(1.+.08*uSelected),0.);
}`;

const grainVertex = worldVertex + disk + random + `
out vec3 vColor;
out float vBright;
void main() {
  uint id=uint(gl_VertexID)*11u+uint(uPhase*991.);
  float r=.012+pow(rnd(id+1u),1.28)*1.24;
  float scatter=(rnd(id+2u)+rnd(id+3u)-1.)*(.44+.48*r);
  float angle=turn(r)+3.141593*floor(2.*rnd(id+4u))+scatter;
  if(rnd(id+5u)<.16) angle=rnd(id+6u)*6.283185;
  float y=(rnd(id+7u)+rnd(id+8u)-1.)*diskHeight(r,stellarRim);
  y+=diskWarp(r,angle,uPhase);
  vec3 local=vec3(cos(angle)*r,y,sin(angle)*r);
  gl_Position=projectWorld(uCenter+diskFrame()*local*uRadius);
  float rare=pow(rnd(id+9u),22.);
  gl_PointSize=clamp((.72+rare*2.6)*uDpr,.7,7.*uDpr);
  vBright=(.045+.15*rnd(id)+rare*.56)*uAlpha;
  vColor=mix(vec3(.35,.68,.77),vec3(1.,.84,.61),clamp(1.05-r+.2*rnd(id),0.,1.));
  if(gl_Position.w<=.001) { gl_Position=vec4(2.,2.,2.,1.); vBright=0.; }
}`;

const pointFragment = fragmentHeader + `
in vec3 vColor;
in float vBright;
void main() {
  vec2 p=gl_PointCoord*2.-1.; float d=dot(p,p);
  if(d>1.) discard;
  ink=vec4(vColor*exp(-3.8*d)*vBright,0.);
}`;

export const stellarDiameter = `
float stellarDiameter(float pixels) { return clamp(pixels*.42,1.4,86.); }
`;
const coreVertex = worldVertex + disk + stellarDiameter + `
uniform float uPixels, uPoint;
out vec3 vColor;
out float vBright;
void main() {
  gl_Position=projectWorld(uCenter);
  gl_PointSize=(uPoint>.5 ? uPixels : stellarDiameter(uPixels))*uDpr;
  vColor=vec3(1.,.69,.32);
  vBright=uAlpha*(.8+.15*uSelected);
}`;

export const stellarProfile = `
vec3 stellarColor(vec3 rim, float d) { return mix(rim,vec3(1.,.94,.76),exp(-d*70.)); }
float stellarEnergy(float d) { return exp(-d*9.)*.42+exp(-d*65.)*.85; }
`;
const coreFragment = fragmentHeader + stellarProfile + `
in vec3 vColor;
in float vBright;
void main() {
  vec2 p=gl_PointCoord*2.-1.; float d=dot(p,p);
  if(d>1.) discard;
  ink=vec4(stellarColor(vColor,d)*stellarEnergy(d)*vBright,0.);
}`;

const orbitVertex = worldVertex + disk + `
uniform float uTally;
uniform mat3 uHostFrame;
out vec3 vColor;
out float vBright;
void main() {
  float i=float(gl_VertexID);
  // Fixed indexed seats: appending an observation does not redistribute history.
  float a=uPhase+i*2.39996323;
  float radius=.77+.075*floor(i/24.);
  if(uTally<.5) { a=uPhase+i/192.*6.283185; radius=.77; }
  vec3 p=vec3(cos(a)*radius,.055+.10*sin(a),sin(a)*radius*.79);
  gl_Position=projectWorld(uCenter+uHostFrame*(diskFrame()*p)*uRadius);
  gl_PointSize=2.7*uDpr;
  vColor=mix(vec3(.70,.40,.16),vec3(1.,.84,.53),uTally);
  vBright=uAlpha*mix(.24,.88,uTally);
}`;

const orbitFragment = fragmentHeader + `
in vec3 vColor;
in float vBright;
uniform float uTally;
void main() {
  float light=1.;
  if(uTally>.5) {
    vec2 p=gl_PointCoord*2.-1.; float d=dot(p,p);
    if(d>1.) discard;
    light=exp(-d*2.5);
  }
  ink=vec4(vColor*vBright*light,0.);
}`;

const threadVertex = worldVertex + `
uniform vec3 uStart, uEnd;
uniform float uActive, uPhase;
out float vLight;
void main() {
  float t=float(gl_VertexID)/79., strand=float(gl_InstanceID);
  vec3 chord=uEnd-uStart;
  vec3 axis=normalize(chord);
  vec3 helper=abs(axis.y)>.9 ? vec3(1.,0.,0.) : vec3(0.,1.,0.);
  vec3 side=normalize(cross(axis,helper)), other=cross(axis,side);
  float envelope=sin(3.141593*t);
  float width=length(chord)*.018;
  float phi=strand*2.399963+uPhase;
  vec3 p=mix(uStart,uEnd,t)+envelope*width*
    (side*(1.9*sin(t*4.+uPhase)+cos(phi))+other*(sin(phi)+sin(t*5.+uPhase)));
  gl_Position=projectWorld(p);
  float pulse=pow(.5+.5*cos(t*19.-uTime*.22+uPhase),10.);
  vLight=uAlpha*(.027+.045*pulse+.042*uActive)*(.38+.62*envelope);
}`;
const threadFragment = fragmentHeader + `
in float vLight;
void main() { ink=vec4(vec3(.48,.72,.74)*vLight,0.); }
`;

function smooth(lo: number, hi: number, value: number) {
  const t = Math.max(0, Math.min(1, (value - lo) / (hi - lo)));
  return t * t * (3 - 2 * t);
}

interface Extent {
  pixels: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

// Conservative projected cube around a sphere, including off-axis perspectives.
// Near-plane intersections use the whole viewport rather than dropping context.
export function extent(cam: Camera, center: V3, radius: number, width: number, height: number, out: Extent) {
  const x = center[0] - cam.target[0], y = center[1] - cam.target[1], z = center[2] - cam.target[2];
  const depth = cam.distance - x * cam.back[0] - y * cam.back[1] - z * cam.back[2];
  if (cam.orthographic) {
    const along = cam.distance - depth;
    if (Math.abs(along) > (cam.clipDepth ?? cam.distance) + radius) return false;
    const pixels = cam.focal * height * .5 / cam.distance;
    const px = width * .5 + (x * cam.right[0] + y * cam.right[1] + z * cam.right[2]) * pixels;
    const py = height * .5 + (x * cam.up[0] + y * cam.up[1] + z * cam.up[2]) * pixels;
    const r = radius * pixels;
    out.pixels = 2 * r;
    if (px + r < 0 || px - r > width || py + r < 0 || py - r > height) return false;
    out.x = Math.max(0, px - r - 2); out.y = Math.max(0, py - r - 2);
    out.width = Math.min(width, px + r + 2) - out.x; out.height = Math.min(height, py + r + 2) - out.y;
    return true;
  }
  out.pixels = radius * cam.focal * height / Math.max(.001, depth);
  if (depth + radius <= .001) return false;
  if (depth - radius <= .001) {
    out.x = 0; out.y = 0; out.width = width; out.height = height;
    return true;
  }
  const cx = x * cam.right[0] + y * cam.right[1] + z * cam.right[2];
  const cy = x * cam.up[0] + y * cam.up[1] + z * cam.up[2];
  const sx = cam.focal / cam.aspect, sy = cam.focal;
  const left = Math.min((cx - radius) / (depth - radius), (cx - radius) / (depth + radius)) * sx;
  const right = Math.max((cx + radius) / (depth - radius), (cx + radius) / (depth + radius)) * sx;
  const bottom = Math.min((cy - radius) / (depth - radius), (cy - radius) / (depth + radius)) * sy;
  const top = Math.max((cy + radius) / (depth - radius), (cy + radius) / (depth + radius)) * sy;
  if (right < -1 || left > 1 || top < -1 || bottom > 1) return false;
  out.x = Math.max(0, (left + 1) * width * .5 - 2);
  out.y = Math.max(0, (bottom + 1) * height * .5 - 2);
  out.width = Math.min(width, (right + 1) * width * .5 + 2) - out.x;
  out.height = Math.min(height, (top + 1) * height * .5 + 2) - out.y;
  return true;
}

export interface LightSite { node: { id: string }; sky: V3; skyRadius: number; diskPhase: number }
export interface SkyView { cam: Camera; width: number; height: number; time: number; dpr: number; selected: string | null }

export function seat(ink: Ink, site: LightSite, radius: number, selected: string | null) {
  const gl = ink.gl;
  gl.uniform3fv(ink.at("uCenter"), site.sky);
  gl.uniform1f(ink.at("uRadius"), radius);
  gl.uniform1f(ink.at("uPhase"), site.diskPhase);
  gl.uniform1f(ink.at("uSelected"), Number(site.node.id === selected));
}

export function systemOrbit(res: Resources, vao: WebGLVertexArrayObject) {
  const gl = res.gl, orbit = res.ink(orbitVertex, orbitFragment);
  const identity = new Float32Array([1, 0, 0, 0, 1, 0, 0, 0, 1]);
  return (view: SkyView, system: LightSite, detail: number, observations: number, hostFrame = identity) => {
    gl.bindVertexArray(vao);
    orbit.use(view.cam, view.time, detail, 0, view.dpr);
    seat(orbit, system, system.skyRadius, view.selected);
    gl.uniformMatrix3fv(orbit.at("uHostFrame"), false, hostFrame);
    gl.uniform1f(orbit.at("uTally"), 0);
    gl.drawArrays(gl.LINE_LOOP, 0, 192);
    if (observations > 0) {
      gl.uniform1f(orbit.at("uTally"), 1);
      gl.drawArrays(gl.POINTS, 0, Math.floor(observations));
    }
  };
}

export function resolvedSky(res: Resources) {
  const gl = res.gl, vao = res.vao();
  const gas = res.ink(screenVertex, gasFragment), grains = res.ink(grainVertex, pointFragment);
  const box: Extent = { pixels: 0, x: 0, y: 0, width: 0, height: 0 };
  function disks<T extends LightSite>(view: SkyView, sites: readonly T[], visibility: (site: T) => number) {
    const { cam, width, height, time, dpr, selected } = view;
    gl.bindVertexArray(vao);
    gl.enable(gl.SCISSOR_TEST);
    gas.use(cam, time, 1, 0, dpr);
    // Keep the original painter order: broad mist, absorbing disks, then grains.
    for (const mist of [true, false]) {
      gl.uniform1f(gas.at("uCloud"), Number(mist));
      for (const site of sites) {
        const opening = visibility(site);
        if (opening <= .001) continue;
        const radius = site.skyRadius * (mist ? 2.15 : 1);
        if (!extent(cam, site.sky, radius * 1.37, width, height, box)) continue;
        const resolved = smooth(18, 68, box.pixels / ((mist ? 2.15 : 1) * 1.37));
        if (resolved <= .002) continue;
        const opacity = mist ? (1 - smooth(95, 490, box.pixels)) * .58 : smooth(.65, 3, box.pixels) * .86;
        if (opacity <= .001) continue;
        gl.scissor(Math.floor(box.x * dpr), Math.floor(box.y * dpr),
          Math.ceil((box.x + box.width) * dpr) - Math.floor(box.x * dpr),
          Math.ceil((box.y + box.height) * dpr) - Math.floor(box.y * dpr));
        seat(gas, site, radius, selected);
        gl.uniform1f(gas.at("uAlpha"), opening * resolved * opacity);
        gl.uniform1f(gas.at("uDetail"), mist ? 0 : smooth(12, 150, box.pixels));
        gl.drawArrays(gl.TRIANGLES, 0, 3);
      }
    }
    gl.disable(gl.SCISSOR_TEST);
    grains.use(cam, time, 1, 0, dpr);
    for (const site of sites) {
      const opening = visibility(site);
      if (opening <= .001 || !extent(cam, site.sky, site.skyRadius * 1.37, width, height, box)) continue;
      const resolved = smooth(18, 68, box.pixels / 1.37), detail = smooth(12, 150, box.pixels);
      if (resolved <= .002 || detail < .002) continue;
      seat(grains, site, site.skyRadius, selected);
      gl.uniform1f(grains.at("uAlpha"), opening * resolved * detail);
      gl.drawArrays(gl.POINTS, 0, 5200);
    }
  }
  return { vao, disks, orbitAt: systemOrbit(res, vao) };
}

interface Edge { a: Site; b: Site; weight: number; phase: number }
function siblingEdges(sites: readonly Site[], dense: boolean): Edge[] {
  const edges: Edge[] = [];
  for (const [i, a] of sites.entries()) {
    for (let j = i + 1; j < sites.length; j++) {
      const b = sites[j];
      if (!b) continue;
      const weight = shared(a.node, b.node).length;
      if (weight) edges.push({ a, b, weight, phase: (seed(a.node.id + ":" + b.node.id) % 6283) / 1000 });
    }
  }
  if (!dense) return edges;
  // Only actual siblings of the opened parent are considered. Short genuine
  // connections preserve local reading at high fan-out; shared-method strength
  // and a stable seed break ties without inventing relationships.
  const distance = (edge: Edge) => (edge.a.sky[0] - edge.b.sky[0]) ** 2
    + (edge.a.sky[1] - edge.b.sky[1]) ** 2 + (edge.a.sky[2] - edge.b.sky[2]) ** 2;
  edges.sort((a, b) => distance(a) - distance(b) || b.weight - a.weight || a.phase - b.phase);
  const degree = new Map<Site, number>();
  return edges.filter(edge => {
    const a = degree.get(edge.a) ?? 0, b = degree.get(edge.b) ?? 0;
    if (a >= 3 || b >= 3) return false;
    degree.set(edge.a, a + 1); degree.set(edge.b, b + 1);
    return true;
  });
}

export function cosmicField(res: Resources, world: World) {
  const gl = res.gl;
  const material = resolvedSky(res);
  const core = res.ink(coreVertex, coreFragment);
  const thread = res.ink(threadVertex, threadFragment);
  const vao = material.vao;
  const dense = world.dense;
  const branches = new Map<Place, { sites: Site[]; edges?: Edge[] }>();
  const branch = (node: Place) => {
    let result = branches.get(node);
    if (!result) {
      const sites = skyChildren(node, world.groups).map(child => world.byId.get(child.id)).filter((site): site is Site => !!site);
      sites.sort((a, b) => a.node.id < b.node.id ? -1 : a.node.id > b.node.id ? 1 : 0);
      result = { sites };
      branches.set(node, result);
      // Repeated visits never retain an ever-growing graph of the corpus.
      if (branches.size > 8) {
        const oldest = branches.keys().next();
        if (!oldest.done) branches.delete(oldest.value);
      }
    }
    return result;
  };
  const root = world.sites[0]?.node;
  const domains = root ? branch(root).sites : [];
  // Cache only the two structural levels, never the folded project corpus.
  const families = domains.flatMap(domain => domain.node.children.flatMap(node => {
    const site = world.byId.get(node.id);
    return site ? [site] : [];
  }));
  const clusters = clusterLight(res, families);
  const box: Extent = { pixels: 0, x: 0, y: 0, width: 0, height: 0 };
  const childOpening = new Map<Place, number>();
  const parentOf = (node: Place) => world.groups.ofFamily.get(node) ?? node.parent;
  // A virtual group folds its actual families, never an invented central galaxy.
  // Ancestor peer fades also apply during an interrupted cross-branch flight.
  const peerVisibility = (node: Place, opened: ReadonlyMap<Place, number>) => {
    let alpha = 1;
    for (let child: Place | null = node; child; child = parentOf(child)) {
      const parent = parentOf(child);
      if (parent) alpha *= 1 - Math.max(0, (childOpening.get(parent) ?? 0) - (opened.get(child) ?? 0));
    }
    return alpha;
  };
  return (cam: Camera, width: number, height: number, time: number, dpr: number, selected: string | null,
    opened: ReadonlyMap<Place, number>) => {
    if (width <= 0 || height <= 0) return;
    gl.bindVertexArray(vao);
    gl.disable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    gl.disable(gl.SCISSOR_TEST);

    // Once a child opens, fade its peers and the parent-level threads.
    // The chosen galaxy still surrounds its own stars at their true positions.
    childOpening.clear();
    for (const [node, weight] of opened) {
      const parent = parentOf(node);
      // Sum complementary cross-branch weights: using the maximum would
      // briefly resurrect unrelated folded groups halfway through a crossing.
      if (parent) childOpening.set(parent, Math.min(1, (childOpening.get(parent) ?? 0) + weight));
    }
    const parents = [...opened.keys()].filter(node =>
      (opened.get(node) ?? 0) > 0 && (node.kind === "domain" || node.kind === "cluster" || node.kind === "study"));
    parents.sort((a, b) => {
      const rank = (node: Place) => node.kind === "domain" ? 0 : node.kind === "cluster" ? 1 : 2;
      if (a.kind !== b.kind) return rank(a) - rank(b);
      const aa = `${a.parent?.id ?? ""}/${a.id}`, bb = `${b.parent?.id ?? ""}/${b.id}`;
      return aa < bb ? -1 : aa > bb ? 1 : 0;
    });
    // Sorted parents and siblings preserve the original canonical painter order,
    // without scanning folded branches even in the small specimen.
    const galaxies = parents.filter(node => node.kind === "domain").flatMap(node => node.children.flatMap(child => {
      const site = world.byId.get(child.id);
      return site ? [site] : [];
    }));
    const systems = parents.filter(node => node.kind === "study").flatMap(node => branch(node).sites);
    const inside = (site: Site) => {
      // Families are visible while their group is folded; projects are not.
      const parent = site.node.kind === "study" ? site.node.parent : parentOf(site.node);
      if (!parent) return 0;
      return (opened.get(parent) ?? 0) * peerVisibility(site.node, opened);
    };

    // Every overview light is a real family at its permanent address. Opening
    // its domain resolves that same light, not a proxy at the domain centre.
    clusters(cam, height, time, dpr, family => {
      const domain = family.node.parent;
      if (!domain?.parent) return 0;
      const domainPeer = (childOpening.get(domain.parent) ?? 0) - (opened.get(domain) ?? 0);
      const folded = (opened.get(domain.parent) ?? 0) * (1 - domainPeer) * (1 - (opened.get(domain) ?? 0));
      const opening = inside(family);
      if (folded + opening <= .001) return 0;
      // Include the local atmospheric halo without changing the galaxy radius.
      if (!extent(cam, family.sky, family.skyRadius * 3.4, width, height, box)) return 0;
      const resolved = smooth(18, 68, box.pixels / 3.4);
      return folded + opening * (1 - resolved);
    });
    gl.bindVertexArray(vao);

    // Only the opened branch lends its light to its real children. Subpixel
    // filtering within those structures still follows projected size.
    thread.use(cam, time, 1, 0, dpr);
    for (const parent of parents) {
      const opening = (opened.get(parent) ?? 0) * (1 - (childOpening.get(parent) ?? 0)) * peerVisibility(parent, opened);
      if (opening <= 0) continue;
      const group = branch(parent);
      group.edges ??= siblingEdges(group.sites, dense);
      for (const edge of group.edges) {
        gl.uniform1f(thread.at("uAlpha"), opening);
        gl.uniform3fv(thread.at("uStart"), edge.a.sky);
        gl.uniform3fv(thread.at("uEnd"), edge.b.sky);
        gl.uniform1f(thread.at("uPhase"), edge.phase);
        gl.uniform1f(thread.at("uActive"), Number(edge.a.node.id === selected || edge.b.node.id === selected));
        gl.drawArraysInstanced(gl.LINE_STRIP, 0, 80, 3 + Math.min(4, edge.weight));
      }
    }

    const view = { cam, width, height, time, dpr, selected };
    material.disks(view, galaxies, inside);

    for (const system of systems) {
      const opening = inside(system);
      if (opening <= 0) continue;
      // Tally rings grow append-only, so include the outermost ring in culling.
      const tallyRadius = .9 + .075 * Math.floor(Math.max(0, system.node.observations - 1) / 24);
      if (!extent(cam, system.sky, system.skyRadius * Math.max(1.1, tallyRadius), width, height, box)) continue;
      const pixels = box.pixels / Math.max(1.1, tallyRadius);
      const resolved = smooth(1.1, 9, pixels);
      // The unresolved amber knot is already at this exact system centre.
      // Resolution changes its energy/extent, never its position or identity.
      const proxy = smooth(.035, .45, pixels) * (.28 + .72 * resolved);
      if (proxy < .002) continue;
      core.use(cam, time, opening * proxy, 0, dpr);
      gl.uniform1f(core.at("uPoint"), 0);
      seat(core, system, system.skyRadius, selected);
      gl.uniform1f(core.at("uPixels"), pixels);
      gl.drawArrays(gl.POINTS, 0, 1);
      const detail = (opened.get(system.node) ?? 0) * smooth(8, 48, pixels);
      if (detail < .002) continue;
      material.orbitAt(view, system, detail, system.node.observations);
    }
    gl.bindVertexArray(null);
  };
}

import { fragmentHeader, noise, type Resources } from "../gpu";
import { seed, type Camera, type V3 } from "../space";
import { worldVertex } from "./projection";
import type { Site } from "./world";

const population = `
layout(location=0) in vec3 aCenter;
layout(location=1) in float aRadius;
layout(location=2) in float aPhase;
layout(location=3) in float aAlpha;
out float vAlpha;
out float vPhase;
mat3 frame() {
  float a=aPhase*.74, b=.16+.64*sin(aPhase*1.7);
  vec3 x=vec3(cos(a),0.,sin(a)), n=vec3(-sin(a),0.,cos(a));
  return mat3(x,vec3(0.,cos(b),0.)-n*sin(b),n*cos(b)+vec3(0.,sin(b),0.));
}
float random(float n) { return fract(sin(n*127.1+aPhase*311.7)*43758.5453); }
`;

// Camera-facing quads avoid implementation-dependent point-size caps. Their
// centres and physical radii come only from real family sites, never domains.
const envelopeVertex = worldVertex + population + `
out vec2 vLocal;
out vec2 vAxis;
out float vFlatten;
out float vPixels;
uniform float uHeight;
void main() {
  vec2 corner=vec2((gl_VertexID==1 || gl_VertexID==2 || gl_VertexID==4) ? 1. : -1.,
    (gl_VertexID==2 || gl_VertexID==4 || gl_VertexID==5) ? 1. : -1.);
  vLocal=corner*3.4;
  mat3 basis=frame();
  vec2 axis=vec2(dot(basis[0],uRight),dot(basis[0],uUp));
  vAxis=length(axis)>.01 ? normalize(axis) : vec2(1.,0.);
  vFlatten=max(.26,abs(dot(basis[1],uBack)));
  vPixels=aRadius*uFocal*uHeight/max(.001,uDistance-dot(aCenter-uTarget,uBack));
  vPhase=aPhase; vAlpha=aAlpha;
  gl_Position=projectWorld(aCenter+(uRight*vLocal.x+uUp*vLocal.y)*aRadius);
  if(aAlpha<=.001) gl_Position=vec4(2.,2.,2.,1.);
}`;

const envelopeFragment = fragmentHeader + noise + `
in vec2 vLocal;
in vec2 vAxis;
in float vFlatten;
in float vPixels;
in float vAlpha;
in float vPhase;
void main() {
  vec2 p=vec2(dot(vLocal,vAxis),dot(vLocal,vec2(-vAxis.y,vAxis.x))/vFlatten);
  float r=length(p);
  float cloud=noise3(vec3(p*5.,vPhase));
  float fine=noise3(vec3(p*17.,vPhase+3.));
  // Unequal stellar lobes and an absorbing lane, not a row of spiral icons.
  float lobes=.68+.32*sin(p.x*5.+vPhase+cloud*3.);
  float lane=1.-.78*exp(-pow((p.y+.12*sin(p.x*5.+vPhase))/.095,2.));
  float veil=exp(-r*r*2.7)*(.30+.70*cloud)*lobes*lane;
  // Integrate a subpixel nucleus instead of letting it disappear between
  // samples. This conserves its energy without enlarging the physical galaxy.
  float variance=.032+pow(.8/max(.1,vPixels),2.);
  float nucleus=exp(-r*r/variance)*.032/variance;
  vec3 cold=vec3(.58,.27,.87), warm=vec3(1.,.53,.27);
  vec3 pigment=mix(cold,warm,clamp(.24+.43*sin(vPhase)+.5*cloud,0.,1.));
  float reach=length(vLocal);
  float atmosphere=noise3(vec3(vLocal*2.7,vPhase+7.));
  float halo=exp(-reach*reach*.52)*(.35+.65*atmosphere);
  vec3 light=veil*pigment*1.42+exp(-r*r*7.)*pigment*.52
    +nucleus*vec3(1.,.86,.67)*2.8;
  light+=halo*mix(vec3(.38,.17,.65),pigment,atmosphere)*.27;
  light+=veil*smoothstep(.57,.84,fine)*vec3(.76,.57,.90)*.38;
  ink=vec4(light*vAlpha*(1.-smoothstep(2.4,3.4,reach)),0.);
}`;

const grainVertex = worldVertex + population + `
out vec3 vColor;
out float vBright;
uniform float uHeight;
void main() {
  float id=float(gl_VertexID)+1.;
  float r=.025+pow(random(id),.72)*1.3;
  float turn=aPhase+4.8*sqrt(r+.04);
  float angle=turn+3.141593*floor(2.*random(id+131.))
    +(random(id+271.)+random(id+397.)-1.)*(.44+.48*r);
  if(random(id+521.)<.23) angle=random(id+653.)*6.283185;
  float y=(random(id+787.)+random(id+919.)-1.)*.11;
  vec3 local=vec3(cos(angle)*r,y,sin(angle)*r);
  gl_Position=projectWorld(aCenter+frame()*local*aRadius);
  float rare=pow(random(id+1031.),14.);
  float depth=max(.001,uDistance-dot(aCenter-uTarget,uBack));
  float pixels=aRadius*uFocal*uHeight/depth;
  gl_PointSize=(.72+rare*1.8)*uDpr;
  vBright=aAlpha*(.16+rare*.80)*smoothstep(.15,2.,pixels);
  vColor=mix(vec3(.63,.43,.94),vec3(1.,.76,.46),random(id+1171.));
  if(gl_Position.w<=.001 || aAlpha<=.001) {
    gl_Position=vec4(2.,2.,2.,1.); vBright=0.;
  }
}`;

const grainFragment = fragmentHeader + `
in vec3 vColor;
in float vBright;
void main() {
  vec2 p=gl_PointCoord*2.-1.; float d=dot(p,p);
  if(d>1.) discard;
  ink=vec4(vColor*exp(-d*3.8)*vBright,0.);
}`;

const filamentVertex = worldVertex + `
layout(location=0) in vec3 aStart;
layout(location=1) in vec3 aEnd;
layout(location=2) in vec4 aLight;
out vec3 vWorld;
out float vAcross;
out float vAlpha;
out float vPhase;
out float vCross;
void main() {
  int vertex=gl_VertexID%6;
  float strand=floor(float(gl_VertexID)/192.);
  float segment=floor(float(gl_VertexID%192)/6.);
  float end=(vertex==1 || vertex==2 || vertex==4) ? 1. : 0.;
  float t=(segment+end)/32.;
  float across=(vertex==2 || vertex==4 || vertex==5) ? 1. : -1.;
  vec3 chord=aEnd-aStart;
  float reach=length(chord), phase=aLight.y;
  vec3 axis=chord/max(.0001,reach);
  vec3 helper=abs(axis.y)>.9 ? vec3(1.,0.,0.) : vec3(0.,1.,0.);
  vec3 side=normalize(cross(axis,helper)), other=cross(axis,side);
  // The curve is permanent world-space gas. Two wisps branch and rejoin at
  // the same real endpoints; camera motion cannot move either endpoint.
  float envelope=sin(3.141593*t);
  vec3 p=mix(aStart,aEnd,t)+envelope*reach*.035*
    (side*(sin(t*5.+phase)+strand*.65*sin(t*9.+phase))
      +other*.57*sin(t*7.+phase));
  vec3 facing=cross(axis,uBack);
  facing=length(facing)>.001 ? normalize(facing) : uRight;
  float width=aLight.x*(.72+.28*sin(t*17.+phase))*(1.-strand*.43);
  vWorld=p+facing*across*width;
  gl_Position=projectWorld(vWorld);
  vAcross=across; vAlpha=aLight.z*(1.-strand*.46);
  vPhase=phase; vCross=aLight.w;
}`;

const filamentFragment = fragmentHeader + noise + `
in vec3 vWorld;
in float vAcross;
in float vAlpha;
in float vPhase;
in float vCross;
void main() {
  float cloud=noise3(vWorld*3.7+vec3(vPhase));
  float fine=noise3(vWorld*15.3+vec3(vPhase+9.));
  float lane=vAcross+.18*sin(cloud*7.+vPhase);
  float broad=exp(-lane*lane*4.8), spine=exp(-lane*lane*42.);
  float dust=.35+.65*smoothstep(.18,.82,cloud);
  vec3 violet=vec3(.51,.22,.79), copper=vec3(1.,.48,.24);
  vec3 light=broad*violet*.36+spine*mix(violet,copper,cloud)*.62;
  light*=dust*(.65+.35*fine)*(1.-smoothstep(.72,1.,abs(vAcross)));
  ink=vec4(light*vAlpha*mix(.78,.43,vCross),0.);
}`;

interface Seat { site: Site; index: number }
interface Group { seats: Seat[]; center: V3; methods: Map<string, Seat[]> }
interface Filament { a: Seat; b: Seat; phase: number; distance: number; cross: boolean }

const separation = (a: V3, b: V3) =>
  (a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2;

function connection(a: Seat, b: Seat, cross: boolean): Filament {
  const ids = [a.site.node.id, b.site.node.id].sort();
  return { a, b, cross, distance: separation(a.site.sky, b.site.sky),
    phase: seed(ids.join("/filament/")) / 4294967296 * Math.PI * 2 };
}

function components<T>() {
  const parents = new Map<T, T>();
  const root = (value: T) => {
    let next = parents.get(value);
    while (next !== undefined && next !== value) {
      value = next;
      next = parents.get(value);
    }
    return value;
  };
  return (a: T, b: T) => {
    const aa = root(a), bb = root(b);
    if (aa === bb) return false;
    parents.set(aa, bb);
    return true;
  };
}

function localFilaments(group: Group): Filament[] {
  const candidates: Filament[] = [];
  for (const [i, a] of group.seats.entries()) {
    for (let j = i + 1; j < group.seats.length; j++) {
      const b = group.seats[j];
      if (!b) continue;
      for (const method of a.site.node.methods) {
        if (!b.site.node.methods.has(method)) continue;
        const edge = connection(a, b, false);
        if (edge.distance > .000001) candidates.push(edge);
        break;
      }
    }
  }
  candidates.sort((a, b) => a.distance - b.distance || a.phase - b.phase);
  const join = components<Seat>();
  const chosen = new Set<Filament>();
  const degree = new Map<Seat, number>();
  const add = (edge: Filament) => {
    chosen.add(edge);
    degree.set(edge.a, (degree.get(edge.a) ?? 0) + 1);
    degree.set(edge.b, (degree.get(edge.b) ?? 0) + 1);
  };
  // A sparse spanning forest supplies branching, then a few short cycles
  // enclose voids. All candidate edges have an actual shared method.
  for (const edge of candidates) if (join(edge.a, edge.b)) add(edge);
  for (const edge of candidates) {
    if (chosen.size >= Math.floor(group.seats.length * 1.25)) break;
    if (chosen.has(edge) || (degree.get(edge.a) ?? 0) >= 3 || (degree.get(edge.b) ?? 0) >= 3) continue;
    add(edge);
  }
  return [...chosen];
}

function nearest(seats: readonly Seat[], center: V3) {
  let best: Seat | undefined, distance = Infinity;
  for (const seat of seats) {
    const next = separation(seat.site.sky, center);
    if (next < distance) { best = seat; distance = next; }
  }
  return best;
}

function interclusterFilaments(groups: readonly Group[]): Filament[] {
  const candidates: { edge: Filament; a: Group; b: Group }[] = [];
  for (const [i, a] of groups.entries()) {
    for (let j = i + 1; j < groups.length; j++) {
      const b = groups[j];
      if (!b) continue;
      let best: Filament | undefined;
      // Method-indexed boundary representatives: two linear nearest queries,
      // never the Cartesian product of families in different domains.
      for (const [method, source] of a.methods) {
        const destination = b.methods.get(method);
        if (!destination) continue;
        const aa = nearest(source, b.center), bb = nearest(destination, a.center);
        if (!aa || !bb) continue;
        const edge = connection(aa, bb, true);
        if (edge.distance <= .000001) continue;
        if (!best || edge.distance < best.distance ||
          (edge.distance === best.distance && edge.phase < best.phase)) best = edge;
      }
      if (best) candidates.push({ edge: best, a, b });
    }
  }
  candidates.sort((a, b) => a.edge.distance - b.edge.distance || a.edge.phase - b.edge.phase);
  const join = components<Group>();
  return candidates.filter(candidate => join(candidate.a, candidate.b)).map(candidate => candidate.edge);
}

function network(families: readonly Site[]) {
  const grouped = new Map<Site["node"]["parent"], Group>();
  for (const [index, site] of families.entries()) {
    let group = grouped.get(site.node.parent);
    if (!group) {
      group = { seats: [], center: [0, 0, 0], methods: new Map() };
      grouped.set(site.node.parent, group);
    }
    const seat = { site, index };
    group.seats.push(seat);
    for (const method of site.node.methods) {
      let seats = group.methods.get(method);
      if (!seats) { seats = []; group.methods.set(method, seats); }
      seats.push(seat);
    }
    group.center[0] += site.sky[0]; group.center[1] += site.sky[1]; group.center[2] += site.sky[2];
  }
  const groups = [...grouped.values()];
  for (const group of groups) {
    const count = group.seats.length;
    group.center[0] /= count; group.center[1] /= count; group.center[2] /= count;
  }
  return groups.flatMap(localFilaments).concat(interclusterFilaments(groups));
}

function filamentLight(res: Resources, families: readonly Site[]) {
  const gl = res.gl;
  const ink = res.ink(filamentVertex, filamentFragment);
  const edges = network(families);
  const rows = new Float32Array(edges.length * 10);
  const vao = res.vao();
  const buffer = res.buffer(gl.ARRAY_BUFFER, rows);
  for (const [location, size, offset] of [[0, 3, 0], [1, 3, 12], [2, 4, 24]] as const) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, 40, offset);
    gl.vertexAttribDivisor(location, 1);
  }
  gl.bindVertexArray(null);
  return (cam: Camera, time: number, dpr: number, alphas: Float32Array) => {
    let count = 0;
    for (const edge of edges) {
      const alpha = Math.min(alphas[edge.a.index] ?? 0, alphas[edge.b.index] ?? 0);
      if (alpha <= .001) continue;
      const radius = (edge.a.site.skyRadius + edge.b.site.skyRadius) * .5;
      const length = Math.sqrt(edge.distance);
      const width = edge.cross ? Math.min(length * .028, radius * .8 + length * .006)
        : Math.min(length * .16, radius * .96);
      const offset = count++ * 10;
      rows.set(edge.a.site.sky, offset);
      rows.set(edge.b.site.sky, offset + 3);
      rows[offset + 6] = width; rows[offset + 7] = edge.phase;
      rows[offset + 8] = alpha; rows[offset + 9] = Number(edge.cross);
    }
    if (!count) return;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, rows, 0, count * 10);
    ink.use(cam, time, 1, 0, dpr);
    gl.drawArraysInstanced(gl.TRIANGLES, 0, 384, count);
    gl.bindVertexArray(null);
  };
}

export function clusterLight(res: Resources, families: readonly Site[]) {
  const gl = res.gl;
  const envelope = res.ink(envelopeVertex, envelopeFragment);
  const grains = res.ink(grainVertex, grainFragment);
  const vao = res.vao();
  const seats = new Float32Array(families.length * 6);
  const alphas = new Float32Array(families.length);
  const buffer = res.buffer(gl.ARRAY_BUFFER, seats);
  for (const [location, size, offset] of [[0, 3, 0], [1, 1, 12], [2, 1, 16], [3, 1, 20]] as const) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, 24, offset);
    gl.vertexAttribDivisor(location, 1);
  }
  gl.bindVertexArray(null);
  let filaments: ReturnType<typeof filamentLight> | undefined;

  // Compact visible rows into fixed-capacity buffers. A settled ancestor with
  // 500 folded families submits zero grains, not 500 offscreen instances.
  return (cam: Camera, height: number, time: number, dpr: number, visibility: (site: Site) => number) => {
    let count = 0;
    for (const [i, family] of families.entries()) {
      const alpha = visibility(family);
      alphas[i] = alpha;
      if (alpha <= .001) continue;
      const offset = count++ * 6;
      seats.set(family.sky, offset);
      seats[offset + 3] = family.skyRadius; seats[offset + 4] = family.diskPhase;
      seats[offset + 5] = alpha;
    }
    if (!count) return;
    // A project reached directly has no overview links. Build their graph
    // only when there are two visible endpoints and keep it for this renderer.
    if (count > 1) {
      filaments ??= filamentLight(res, families);
      filaments(cam, time, dpr, alphas);
    }
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, seats, 0, count * 6);
    envelope.use(cam, time, 1, 0, dpr);
    gl.uniform1f(envelope.at("uHeight"), height);
    gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, count);
    grains.use(cam, time, 1, 0, dpr);
    gl.uniform1f(grains.at("uHeight"), height);
    gl.drawArraysInstanced(gl.POINTS, 0, 96, count);
    gl.bindVertexArray(null);
  };
}

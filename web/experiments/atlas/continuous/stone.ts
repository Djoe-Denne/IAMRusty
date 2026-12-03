import { fragmentHeader, noise, Resources, type Ink } from "../gpu";
import { type Camera } from "../space";
import { chartAt, elevation, ripples } from "./geology";
import { worldVertex } from "./projection";
import { spread, type World } from "./world";
import type { Place } from "../catalogue";
import { reliefBinsShader, reliefGrid } from "./relief-grid";

function surface(dense: boolean) { return `
uniform highp sampler2D uSites;
uniform int uCount;
${dense ? reliefBinsShader : ""}
vec3 reliefSample(vec2 p) {
  float u=p.x+.13*sin(p.y*2.1+.68)+.048*cos(p.y*4.4-p.x);
  float v=p.y+.10*sin(p.x*1.85-.68), warp=1.55*sin(v*2.1+.68);
  float weights=1., stone=.11;
  vec2 dStone=vec2(0.), dWeights=vec2(0.);
  ${dense ? "int bin=reliefBin(p); int count=int(texelFetch(uBins,ivec2(0,bin),0).x);" : "int count=uCount;"}
  for(int i=0;i<count;i++) {
    vec4 c=${dense ? "texelFetch(uBins,ivec2(i+1,bin),0)" : "texelFetch(uSites,ivec2(i,0),0)"};
    vec2 scale=c.z*vec2(1.,1.19), d=(p-c.xy)*scale;
    float d2=dot(d,d);
    if(d2<1e-10) return vec3(c.w,0.,0.);
    float w=max(0.,1.-.68*d2), weight=w*w*w/d2;
    vec2 gradient=-2.*d*scale*(2.04*w*w+weight)/d2;
    weights+=weight; stone+=c.w*weight;
    dWeights+=gradient; dStone+=c.w*gradient;
  }
  float phase;
  vec2 slope=vec2(0.);
  float dWarp=3.255*cos(v*2.1+.68);
  ${ripples.map(([kx, kz, amplitude]) => {
    const k = `vec2(${String(kx)},${String(kz)})`, a = String(amplitude);
    return `phase=dot(${k},vec2(u,v))+warp; stone+=${a}*sin(phase); slope+=${a}*cos(phase)*(${k}+vec2(0.,dWarp));`;
  }).join("\n")}
  float t=sin(p.y*4.4-p.x);
  vec2 dx=vec2(1.+.048*t,.185*cos(p.x*1.85-.68)), dz=vec2(.273*cos(p.y*2.1+.68)-.2112*t,1.);
  float height=stone/weights;
  return vec3(height,(vec2(dot(slope,dx),dot(slope,dz))+dStone-height*dWeights)/weights);
}`; }
const vertex = (dense: boolean) => worldVertex + surface(dense) + `
layout(location=0) in vec4 aGrid;
uniform vec2 uFocus;
uniform float uSpan;
out vec3 vWorld;
out vec3 vNormal;
out float vTop;
flat out float vWall;
float sampleAxis(float t,float f) {
  float edge=t<0.?-1.-f:1.-f;
  float core=min(uSpan,1.-abs(f));
  return f+core*t+(abs(edge)-core)*t*t*t;
}
void main() {
  float u=sampleAxis(aGrid.x,uFocus.x), v=sampleAxis(aGrid.y,uFocus.y);
  float x=${spread.strates.toFixed(2)}*(u*(3.15-.24*v*v+.09*sin(v*5.+.68))+.15*v);
  float z=${spread.strates.toFixed(2)}*v*(1.87-.27*pow(u*u,2.)+.085*sin(u*7.-.68));
  vec3 sampleRock=reliefSample(vec2(x,z)); float h=sampleRock.x; vTop=h; vWall=aGrid.z;
  vNormal=vec3(-sampleRock.y,1.,-sampleRock.z);
  vWorld=vec3(x,mix(min(h,1.94-2.02*uTool),-.63+.065*sin(x*3.+z),aGrid.w),z);
  gl_Position=projectWorld(vWorld);
}`;

// Each band has a fixed world-space phase. Its footprint can attenuate contrast,
// never shift the bed, recolour a whole level, or rephase the next octave.
const rock = fragmentHeader + noise + `
in vec3 vWorld;
in vec3 vNormal;
in float vTop;
flat in float vWall;
uniform float uTool;
// Integral of a periodic stripe centred on integer phase. Integrating a
// symmetric pixel footprint preserves both its centre and its mean coverage
// when framebuffer resolution changes, even for the thinnest quartz seams.
float stripeIntegral(float phase,float radius) {
  float cell=phase+radius;
  return floor(cell)*(2.*radius)+min(fract(cell),2.*radius);
}
float line(float phase,float radius) {
  float width=max(.0002,fwidth(phase)), p=fract(phase+.5)-.5;
  return clamp((stripeIntegral(p+.5*width,radius)-stripeIntegral(p-.5*width,radius))/width,0.,1.);
}
float textureBand(vec3 p,float frequency) {
  float width=max(length(dFdx(p)),length(dFdy(p)))*frequency;
  return (noise3(p*frequency)-.5)*(1.-smoothstep(.35,1.15,width));
}
void main() {
  vec3 p=vWorld;
  float fold=.126*sin(1.72*p.x+2.4*p.z)+.074*sin(3.2*p.x-p.z+.49*sin(p.z*3.1));
  float bed=p.y+fold+.082*noise3(vec3(p.x*.9,p.z*1.4,1.37));
  float mineral=.50+.27*sin(bed*16.+.8*sin(1.6*p.z))+.22*sin(bed*32.5-1.11);
  vec3 bone=vec3(.88,.846,.735), shale=vec3(.245,.352,.305), ochre=vec3(.626,.305,.155);
  vec3 col=mix(bone,shale,smoothstep(.15,.83,mineral)*.92);
  col=mix(col,ochre,.71*smoothstep(.78,.97,mineral+.11*sin(p.x*2.7)));
  float grain=textureBand(p,8.)+.52*textureBand(p,38.)+.27*textureBand(p,178.)+.14*textureBand(p,720.);
  float bedding=bed*5.7+.13*sin(3.1*p.z+.6*p.x);
  col=mix(col,vec3(.31,.185,.115),.56*line(bedding,.057));
  col=mix(col,vec3(.97,.871,.675),.91*line(bedding-.046,.026));
  col=mix(col,bone,.38*line(bed*39.+.2*sin(7.*p.x),.055));
  col=mix(col,shale,.22*line(bed*153.+.3*sin(16.*p.z),.075));
  col+=grain*.084;
  float cut=smoothstep(.0008,.012,vTop-p.y)*(1.-vWall);
  vec3 normal=vWall>.5 ? normalize(cross(dFdx(p),dFdy(p))) : normalize(mix(vNormal,vec3(0.,1.,0.),cut));
  float lit=dot(normal,normalize(vec3(-.62,.76,-.28)));
  col*=.69+.36*max(lit,0.)+.043*clamp(p.y+.4,0.,1.);
  col=mix(col,shale*.60,.29*(1.-vWall)*(1.-cut)*line(p.y*12.,.033));
  col=mix(col,col*vec3(1.09,.94,.81),cut*.78);
  float lip=abs(vTop-(1.94-2.02*uTool));
  col=mix(col,vec3(.94,.68,.39),.72*(1.-smoothstep(.002,.011+fwidth(vTop),lip))*(1.-vWall));
  ink=vec4(col,1.);
}`;

function grid(res: Resources) {
  const gl = res.gl, vao = res.vao(), cols = 224, rows = 160;
  const verts: number[] = [], indices: number[] = [];
  function add(i: number, j: number, wall: number, base: number) {
    const index = verts.length / 4;
    verts.push(2 * i / cols - 1, 2 * j / rows - 1, wall, base);
    return index;
  }
  for (let j = 0; j <= rows; j++) for (let i = 0; i <= cols; i++) {
    const a = add(i, j, 0, 0);
    if (i < cols && j < rows) indices.push(a, a + cols + 1, a + 1, a + 1, a + cols + 1, a + cols + 2);
  }
  let prev = -1;
  function edge(i: number, j: number) {
    const a = add(i, j, 1, 0);
    add(i, j, 1, 1);
    if (prev >= 0) indices.push(prev, a, prev + 1, prev + 1, a, a + 1);
    prev = a;
  }
  for (let i = 0; i < cols; i++) edge(i, 0);
  for (let j = 0; j < rows; j++) edge(cols, j);
  for (let i = cols; i > 0; i--) edge(i, rows);
  for (let j = rows; j >= 0; j--) edge(0, j);
  res.buffer(gl.ARRAY_BUFFER, new Float32Array(verts));
  gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 4, gl.FLOAT, false, 0, 0);
  res.buffer(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(indices));
  return { vao, count: indices.length };
}

function engravings(res: Resources, world: World, bindRelief: (ink: Ink) => void) {
  if (!world.dense) return specimenEngravings(res, world);
  const gl = res.gl, vao = res.vao();
  // Procedural marks retain every observation without a corpus-sized vertex
  // buffer or a per-visit allocation. Their height samples the identical rock.
  const ink = res.ink(worldVertex + surface(true) + `
uniform vec2 uLand;
uniform float uHeight, uPhase, uScale;
out float vRead;
void main(){
  float i=floor(float(gl_VertexID)/2.), angle=uPhase+i*2.39996323;
  float r=mix(.127,.138,float(gl_VertexID%2))*uScale;
  vec2 xz=uLand+r*vec2(cos(angle),sin(angle));
  vec3 p=vec3(xz.x,min(reliefSample(xz).x,1.94-2.02*uTool)+.00045,xz.y);
  gl_Position=projectWorld(p); vRead=smoothstep(2.,7.,.012*uScale*uFocal*uHeight/(2.*max(.001,gl_Position.w))); }`,
  fragmentHeader + `uniform float uAlpha; in float vRead; void main(){ink=vec4(.30,.16,.065,.75*uAlpha*vRead);}`);
  return (cam: Camera, tool: number, height: number, opened: ReadonlyMap<Place, number>) => {
    ink.use(cam, 0, 1, tool, 1); gl.uniform1f(ink.at("uHeight"), height);
    bindRelief(ink);
    gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false); gl.bindVertexArray(vao);
    for (const [node, opacity] of opened) {
      if (node.kind !== "project" || opacity <= 0) continue;
      const site = world.byId.get(node.id);
      if (!site) continue;
      gl.uniform2f(ink.at("uLand"), ...site.land);
      gl.uniform1f(ink.at("uPhase"), site.diskPhase);
      gl.uniform1f(ink.at("uScale"), site.landRadius / .17);
      gl.uniform1f(ink.at("uAlpha"), opacity);
      gl.drawArrays(gl.LINES, 0, 2 * Math.max(0, Math.floor(node.observations)));
    }
    gl.depthMask(true);
  };
}

// Preserve the authored specimen's CPU-rounded mark vertices and shader. Keep
// just the last opened project's marks in one reusable GL buffer, not the corpus.
function specimenEngravings(res: Resources, world: World) {
  const gl = res.gl, vao = res.vao(), buffer = res.buffer(gl.ARRAY_BUFFER, new Float32Array(0));
  let cached: Place | undefined, observations = -1;
  gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
  const ink = res.ink(worldVertex + `
layout(location=0) in vec3 aMark;
uniform float uHeight;
out float vRead;
void main(){ vec3 p=aMark; p.y=min(p.y,1.94-2.02*uTool)+.00045;
  gl_Position=projectWorld(p); vRead=smoothstep(2.,7.,.012*uFocal*uHeight/(2.*max(.001,gl_Position.w))); }`,
  fragmentHeader + `uniform float uAlpha; in float vRead; void main(){ink=vec4(.30,.16,.065,.75*uAlpha*vRead);}`);
  return (cam: Camera, tool: number, height: number, opened: ReadonlyMap<Place, number>) => {
    ink.use(cam, 0, 1, tool, 1); gl.uniform1f(ink.at("uHeight"), height);
    gl.enable(gl.BLEND); gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false); gl.bindVertexArray(vao);
    for (const [node, opacity] of opened) {
      if (node.kind !== "project" || opacity <= 0) continue;
      const site = world.byId.get(node.id);
      if (!site) continue;
      if (cached !== node || observations !== node.observations) {
        const data = new Float32Array(6 * node.observations);
        for (let i = 0; i < node.observations; i++) {
          const angle = site.diskPhase + i * 2.39996323;
          let offset = i * 6;
          for (const r of [.127, .138]) {
            const x = site.land[0] + r * Math.cos(angle), z = site.land[1] + r * Math.sin(angle);
            data.set([x, elevation(world, x, z), z], offset); offset += 3;
          }
        }
        gl.bindBuffer(gl.ARRAY_BUFFER, buffer); gl.bufferData(gl.ARRAY_BUFFER, data, gl.DYNAMIC_DRAW);
        cached = node; observations = node.observations;
      }
      gl.uniform1f(ink.at("uAlpha"), opacity); gl.drawArrays(gl.LINES, 0, 2 * node.observations);
    }
    gl.depthMask(true);
  };
}

export function stoneField(res: Resources, world: World) {
  const dense = world.dense, bins = dense ? reliefGrid(world) : null;
  const gl = res.gl, ink = res.ink(vertex(dense), rock), mesh = grid(res);
  const texture = bins ? res.floatTexture(bins.data, bins.width, bins.cells.length) : res.floatRow(world.relief);
  const bindRelief = (program: Ink) => {
    gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, texture);
    if (bins) {
      gl.uniform1i(program.at("uBins"), 0);
      gl.uniform4f(program.at("uBinBounds"), ...bins.bounds);
    } else {
      gl.uniform1i(program.at("uSites"), 0); gl.uniform1i(program.at("uCount"), world.relief.length / 4);
    }
  };
  const marks = engravings(res, world, bindRelief);
  return (cam: Camera, height: number, tool: number, opened: ReadonlyMap<Place, number>) => {
    const focus = chartAt(cam.target[0], cam.target[2]);
    ink.use(cam, 0, 1, tool, 1);
    gl.uniform2f(ink.at("uFocus"), ...focus);
    gl.uniform1f(ink.at("uSpan"), Math.max(.001, cam.distance * .10 / spread.strates * Math.sqrt(640 / height)));
    bindRelief(ink);
    gl.disable(gl.BLEND); gl.enable(gl.DEPTH_TEST); gl.depthMask(true); gl.depthFunc(gl.LEQUAL);
    gl.bindVertexArray(mesh.vao); gl.drawElements(gl.TRIANGLES, mesh.count, gl.UNSIGNED_INT, 0);
    marks(cam, tool, height, opened); gl.bindVertexArray(null);
  };
}

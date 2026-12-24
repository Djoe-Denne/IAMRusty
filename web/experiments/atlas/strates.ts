import { fragmentHeader, noise, Resources, vertexHeader, type Draw } from "./gpu";
import { relief, type Field } from "./space";

const vertex = vertexHeader + `
layout(location=0) in vec3 position;
layout(location=1) in float wall;
out vec3 vWorld; out float vHeight; flat out float vWall;
void main() {
  vHeight=position.y; vWorld=position;
  vWorld.y=min(position.y,1.94-uTool*2.02);
  vWall=wall; gl_Position=projectWorld(vWorld);
}`;
const fragment = fragmentHeader + noise + `
in vec3 vWorld; in float vHeight; flat in float vWall;
uniform float uSeed,uAlpha,uTool,uMarked,uNotches;
uniform vec3 uMark;
float stroke(float value) {
  float d=abs(fract(value+.5)-.5);
  return 1.-smoothstep(.012,.035+fwidth(value)*.78,d);
}
void main() {
  vec3 p=vWorld; float h=p.y;
  vec3 n=normalize(cross(dFdx(p),dFdy(p))); if(n.y<0. && vWall<.5) n=-n;
  float warp=noise3(vec3(p.x*.9,p.z*1.4,uSeed*.07));
  float detail=noise3(p*vec3(5.,2.,7.)+warp*2.);
  float grain=hash3(vec3(gl_FragCoord.xy,.4));
  float bed=h+.11*sin(p.x*1.72+p.z*2.4+uSeed)+.075*sin(p.x*3.2-p.z+detail*2.)+.085*warp;
  float fold=sin(bed*36.+1.8*detail);
  vec3 bone=vec3(.87,.825,.69), shale=vec3(.23,.36,.33), ochre=vec3(.66,.32,.16);
  float mineral=smoothstep(.28,.83,warp*.68+detail*.36+.19*sin(bed*9.));
  vec3 col=mix(bone,shale,mineral*.86);
  col=mix(col,ochre,.64*smoothstep(.79,1.,sin(bed*12.+detail))*(.32+.68*warp));
  col*=.89+.10*fold+.055*grain;
  float top=1.-vWall, cut=smoothstep(.003,.035,vHeight-h)*top;
  float light=dot(n,normalize(vec3(-.64,.72,-.28)));
  col*=.63+.43*max(light,0.)+.12*clamp(h+.55,0.,1.);
  col=mix(col,shale*.62,.5*stroke(h*12.)*top*(1.-cut));
  col=mix(col,vec3(.91,.84,.64),.33*stroke(bed*32.)*(.65+.35*vWall));
  col=mix(col,vec3(.39,.205,.13),.30*cut*(1.-stroke(bed*26.)));
  col=mix(col,vec3(.93,.65,.32),.58*(1.-smoothstep(.009,.039,abs(vHeight-(1.94-uTool*2.02))))*top);
  float survey=exp(-3.5*length(p.xz-uMark.xz))*uMarked;
  col+=survey*vec3(.10,.045,.008);
  if(vWall>.5 && uNotches>0.) {
    float angle=atan(p.z,p.x);
    float notch=stroke(angle*uNotches/6.283185)*smoothstep(-.46,-.38,h)*(1.-smoothstep(-.24,-.16,h));
    col=mix(col,vec3(.21,.15,.09),notch*.92);
  }
  ink=vec4(col,uAlpha);
}`;

function slab(field: Field) {
  const cols = 178, rows = 102, vertices: number[] = [], indices: number[] = [];
  function point(col: number, row: number, wall: number, floor: boolean) {
    const u = col / cols * 2 - 1, v = row / rows * 2 - 1, k = field.seed * 0.06;
    const core = field.node.kind === "project";
    const x = core ? 1.53 * u * Math.sqrt(1 - 0.5 * v * v) : u * (3.15 - 0.24 * v * v + 0.09 * Math.sin(v * 5 + k)) + 0.15 * v;
    const z = core ? 1.53 * v * Math.sqrt(1 - 0.5 * u * u) : v * (1.87 - 0.27 * u ** 4 + 0.085 * Math.sin(u * 7 - k));
    const y = floor ? -0.63 + 0.065 * Math.sin(x * 3 + z) : relief(field, x, z);
    const index = vertices.length / 4;
    vertices.push(x, y, z, wall);
    return index;
  }
  for (let r = 0; r <= rows; r++) {
    for (let c = 0; c <= cols; c++) {
      const i = point(c, r, 0, false);
      if (c < cols && r < rows) indices.push(i, i + cols + 1, i + 1, i + 1, i + cols + 1, i + cols + 2);
    }
  }
  const outline: [number, number][] = [];
  for (let c = 0; c < cols; c++) outline.push([c, 0]);
  for (let r = 0; r < rows; r++) outline.push([cols, r]);
  for (let c = cols; c > 0; c--) outline.push([c, rows]);
  for (let r = rows; r > 0; r--) outline.push([0, r]);
  outline.push([0, 0]);
  let prev = -1;
  for (const [c, r] of outline) {
    const top = point(c, r, 1, false);
    const low = point(c, r, 1, true);
    if (prev >= 0) indices.push(prev, top, prev + 1, prev + 1, top, low);
    prev = top;
  }
  return { vertices: new Float32Array(vertices), indices: new Uint32Array(indices) };
}
export function strates(res: Resources, field: Field): Draw {
  const gl = res.gl, ink = res.ink(vertex, fragment);
  const mesh = slab(field), vao = res.vao(), count = mesh.indices.length;
  res.buffer(gl.ARRAY_BUFFER, mesh.vertices);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 16, 0);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 1, gl.FLOAT, false, 16, 12);
  res.buffer(gl.ELEMENT_ARRAY_BUFFER, mesh.indices);
  gl.bindVertexArray(null);
  return (cam, time, alpha, tool, selected, dpr) => {
    ink.use(cam, time, alpha, tool, dpr);
    const mark = field.anchors[selected];
    gl.uniform3fv(ink.at("uMark"), mark?.pos ?? [0, 0, 0]);
    gl.uniform1f(ink.at("uMarked"), Number(Boolean(mark)));
    gl.uniform1f(ink.at("uSeed"), field.seed * 0.07);
    gl.uniform1f(ink.at("uNotches"), field.node.kind === "project" ? field.node.observations : 0);
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.bindVertexArray(vao);
    gl.drawElements(gl.TRIANGLES, count, gl.UNSIGNED_INT, 0);
    gl.bindVertexArray(null);
  };
}

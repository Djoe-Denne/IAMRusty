import { fragmentHeader, screenVertex, type Resources } from "../gpu";
import { seed } from "../space";
import { graphProjection } from "./galaxy";
import dust from "./cosmic-dust.webp?inline";
import type { GraphRegion } from "./scene";

// Sample a world-space volume rather than pinning a photograph to the viewport.
const fieldFragment = fragmentHeader + `
in vec2 uv;
uniform sampler2D material;
uniform vec3 right, up, target;
uniform vec2 viewport;
uniform float scale, zoom;
void main() {
  vec3 p=target+(right*uv.x*viewport.x+up*uv.y*viewport.y)*.5/scale;
  vec3 w=pow(abs(cross(right,up)),vec3(4.));
  w/=dot(w,vec3(1.));
  mat2 weave=mat2(.168,.046,-.046,.168);
  vec3 cloud=texture(material,weave*p.xy+.27).rgb*w.z
    +texture(material,weave*p.zy+.32).rgb*w.x+texture(material,weave*p.xz+.57).rgb*w.y;
  float near=smoothstep(1.25,4.7,zoom);
  ink=vec4(mix(cloud,vec3(.027,.016,.053)+cloud*.095,near),1.);
}`;

const knotVertex = graphProjection + `
layout(location=1) in vec3 style;
out vec2 p;
flat out vec2 variation;
flat out float extent;
void main() {
  vec2 corner=vec2((gl_VertexID==1 || gl_VertexID==2 || gl_VertexID==4) ? 1. : -1.,
    (gl_VertexID==2 || gl_VertexID==4 || gl_VertexID==5) ? 1. : -1.);
  p=corner; variation=style.yz; extent=scale*style.x;
  gl_Position=vec4((graphPixel(style.z)+p*extent)*2./viewport,0.,1.);
}`;

// Warm intersections mark real groups. Smaller, cooler condensations appear at
// their child cluster centres. The branching dust is not a map of project links.
const knotFragment = fragmentHeader + `
in vec2 p;
flat in vec2 variation;
flat in float extent;
uniform sampler2D material;
uniform float zoom;
void main() {
  float cluster=variation.y, phase=variation.x, r=length(p);
  mat2 rotate=mat2(cos(phase),sin(phase),-sin(phase),cos(phase));
  float dust=texture(material,.5+rotate*p*.085).r;
  float threads=.84*pow(smoothstep(.22,.85,dust),3.6)*exp(-r*2.8);
  float core=exp(-r*43.)*(1.-smoothstep(3.,7.,r*extent));
  float alpha=clamp(threads+.16*exp(-r*r*80.)+core,0.,1.);
  vec3 strands=mix(vec3(.87,.41,.42),vec3(1.,.585,.26),exp(-r*4.));
  vec3 gold=mix(strands,vec3(1.,.96,.68),core);
  vec3 lilac=mix(vec3(.53,.37,.77),vec3(.94,.84,1.),core);
  float lod=mix(1.-smoothstep(1.22,2.08,zoom),
    smoothstep(1.12,1.9,zoom)*(1.-smoothstep(2.6,4.35,zoom)),cluster);
  ink=vec4(mix(gold,lilac,cluster),alpha*(1.-smoothstep(.72,1.,r))*lod);
}`;

export function cosmicWeb(resources: Resources, regions: readonly GraphRegion[], span: (id: string) => readonly number[], signal: AbortSignal, repaint: () => void) {
  const gl = resources.gl;
  const field = { shader: resources.ink(screenVertex, fieldFragment), vao: resources.vao() };
  const knots = { shader: resources.ink(knotVertex, knotFragment), vao: resources.vao(), count: regions.length };
  const data = regions.flatMap(r => {
    const radius = r.kind === "group" ? Math.max(.60, r.radius * 1.35) : Math.max(.12, r.radius * .8);
    return [r.x, r.y, ...r.depth, 0, radius, seed(r.id) / 4294967296 * Math.PI * 2, Number(r.kind === "cluster"), ...span(r.id)];
  });
  resources.buffer(gl.ARRAY_BUFFER, new Float32Array(data));
  for (const [location, size, offset] of [[0, 3, 0], [5, 3, 3], [1, 3, 6], [6, 2, 9]] as const) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, 44, offset * 4);
    gl.vertexAttribDivisor(location, 1);
  }
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([19, 10, 34, 255]));
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  signal.addEventListener("abort", () => { gl.deleteTexture(texture); }, { once: true });
  const image = new Image();
  image.addEventListener("load", () => {
    if (gl.isContextLost()) return;
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    repaint();
  }, { once: true, signal });
  image.src = dust;
  return { field, knots, texture };
}

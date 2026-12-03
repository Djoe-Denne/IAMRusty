import { envelopeFragment } from "../continuous/cluster-light";
import { resolvedSky, type LightSite, type SkyView } from "../continuous/cosmos";
import type { Resources } from "../gpu";
import { seed, type V3 } from "../space";
import type { Depth } from "./depth";
import type { GraphRegion, Place } from "./scene";

export const galaxyRadius = (galaxy: GraphRegion) => .042 + .42 * Math.min(.20, galaxy.radius);
export const systemRadius = .081;
const phase = (id: string) => seed(id) / 4294967296 * Math.PI * 2;
const height = (depth: Depth, weights: Depth) => depth[0] + depth[1] * weights[1] + depth[2] * weights[2];

export const graphProjection = `#version 300 es
precision highp float;
layout(location=0) in vec3 position;
layout(location=5) in vec3 localDepth;
layout(location=6) in vec2 branch;
uniform vec3 target, right, up;
uniform vec2 viewport, depthScale, scope;
uniform float scopeLevel, scale, zoom;
vec2 graphPixel(float level) {
  if(level>scopeLevel && (branch.y<scope.x || branch.x>scope.y)) return vec2(1e8);
  vec3 q=vec3(position.xy,position.z+dot(localDepth.xy,depthScale))-target;
  return vec2(dot(q,right),dot(q,up))*scale;
}`;

// Use the original Sillage's distant galaxy material at the graph's addresses.
const envelopeVertex = graphProjection + `
layout(location=1) in vec2 style;
out vec2 vLocal, vAxis;
out float vFlatten, vPixels, vPhase, vAlpha;
void main() {
  vec2 corner=vec2((gl_VertexID==1 || gl_VertexID==2 || gl_VertexID==4) ? 1. : -1.,
    (gl_VertexID==2 || gl_VertexID==4 || gl_VertexID==5) ? 1. : -1.);
  vLocal=corner*3.4; vPhase=style.y; vPixels=2.*style.x*scale;
  vec3 major=vec3(cos(vPhase*.74),sin(vPhase*.74),0.);
  vec2 axis=vec2(dot(major,right),dot(major,up));
  vAxis=length(axis)>.01 ? normalize(axis) : vec2(1.,0.);
  vFlatten=max(.26,abs(cross(right,up).z));
  vAlpha=smoothstep(1.25,2.,zoom)*(1.-smoothstep(18.,68.,vPixels));
  gl_Position=vec4((graphPixel(2.)+vLocal*style.x*scale)*2./viewport,0.,1.);
  if(vAlpha<=.001) gl_Position=vec4(2.,2.,2.,1.);
}`;

function smooth(from: number, to: number, value: number) {
  const t = Math.max(0, Math.min(1, (value - from) / (to - from)));
  return t * t * (3 - 2 * t);
}

export function galaxyInk(resources: Resources, galaxies: readonly GraphRegion[], span: (id: string) => readonly number[]) {
  const gl = resources.gl, material = resolvedSky(resources);
  const shader = resources.ink(envelopeVertex, envelopeFragment), vao = resources.vao();
  const sites = galaxies.map(node => ({
    node, sky: [node.x, node.y, 0] as V3, skyRadius: galaxyRadius(node), diskPhase: phase(node.id),
    compactRadius: galaxyRadius(node), memberRadius: Math.max(galaxyRadius(node), Math.min(.56, node.radius)),
    branch: span(node.id)[0] ?? 0, light: 0,
  }));
  const data = sites.flatMap(({ node, compactRadius, diskPhase }) => [
    node.x, node.y, ...node.depth, 0, compactRadius, diskPhase, ...span(node.id),
  ]);
  resources.buffer(gl.ARRAY_BUFFER, new Float32Array(data));
  for (const [location, size, offset] of [[0, 3, 0], [5, 3, 3], [1, 2, 6], [6, 2, 8]] as const) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, 40, offset * 4);
    gl.vertexAttribDivisor(location, 1);
  }
  function draw(view: SkyView, zoom: number, weights: Depth, scope: readonly [number, number], scopeLevel: number, place?: Place) {
    if (zoom <= 1.25) return;
    const opening = smooth(1.25, 2, zoom), close = smooth(3.55, 6.4, zoom);
    const home = place?.kind === "project" ? place.community : place?.kind === "galaxy" ? place.id : null;
    for (const site of sites) {
      site.sky[2] = height(site.node.depth, weights);
      const local = site.node.id === home;
      site.skyRadius = site.compactRadius + (local ? close * (site.memberRadius - site.compactRadius) : 0);
      const outside = scopeLevel < 2 && (site.branch < scope[0] || site.branch > scope[1]);
      site.light = outside ? 0 : opening * (home && !local ? 1 - close : 1);
    }
    material.disks(view, sites, site => site.light);
    if (place?.kind === "project" && close > .002) {
      const star: LightSite = { node: place, sky: [place.x, place.y, height(place.depth, weights)],
        skyRadius: systemRadius, diskPhase: phase(place.id) };
      // This catalogue contains projects and metrics, not observation tallies.
      material.orbitAt(view, star, close, 0);
    }
  }
  return { shader, vao, count: sites.length, draw };
}

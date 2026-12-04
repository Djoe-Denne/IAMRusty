import { systemOrbit, type LightSite, type SkyView } from "../continuous/cosmos";
import { fragmentHeader, type Resources } from "../gpu";
import type { V3 } from "../space";
import { worldDepth, type Depth } from "./depth";
import { diskPhase, type GalaxySlice } from "./galaxy-slice";
import { greenheckGalaxy } from "./greenheck-galaxy";
import { galaxyLuminosity, stellarPopulation } from "./population";
import type { Place } from "./scene";

export const systemRadius = .081;

export const graphProjection = `#version 300 es
precision highp float;
layout(location=0) in vec3 position;
layout(location=5) in vec3 localDepth;
layout(location=6) in vec2 branch;
uniform vec3 target, right, up;
uniform vec2 viewport, depthScale, scope;
uniform float scopeLevel, scale, zoom;
vec2 graphPixel(float level, float projectGain) {
  if(level>scopeLevel && (branch.y<scope.x || branch.x>scope.y)) return vec2(1e8);
  vec3 q=vec3(position.xy,position.z+localDepth.x*depthScale.x+localDepth.y*depthScale.y*projectGain)-target;
  return vec2(dot(q,right),dot(q,up))*scale;
}
vec2 graphPixel(float level) { return graphPixel(level,1.); }`;

// Integrate a small unresolved nucleus until individual sprites cover pixels.
const envelopeVertex = graphProjection + `
layout(location=1) in vec2 style;
layout(location=2) in vec3 normal;
out vec2 vLocal, vAxis;
out float vFlatten, vPixels, vAlpha;
void main() {
  vec2 corner=vec2((gl_VertexID==1 || gl_VertexID==2 || gl_VertexID==4) ? 1. : -1.,
    (gl_VertexID==2 || gl_VertexID==4 || gl_VertexID==5) ? 1. : -1.);
  vLocal=corner*3.4; vPixels=2.*style.x*scale;
  vec2 axis=vec2(-dot(normal,up),dot(normal,right));
  vAxis=length(axis)>.01 ? normalize(axis) : vec2(1.,0.);
  vFlatten=max(.26,abs(dot(cross(right,up),normal)));
  vAlpha=style.y*smoothstep(1.25,2.,zoom)*(1.-smoothstep(4.,24.,vPixels));
  gl_Position=vec4((graphPixel(2.)+vLocal*style.x*scale)*2./viewport,0.,1.);
  if(vAlpha<=.001) gl_Position=vec4(2.,2.,2.,1.);
}`;

const envelopeFragment = fragmentHeader + `
in vec2 vLocal, vAxis;
in float vFlatten, vPixels, vAlpha;
void main() {
  vec2 p=vec2(dot(vLocal,vAxis),dot(vLocal,vec2(-vAxis.y,vAxis.x))/vFlatten);
  float rr=dot(p,p), variance=.08+pow(.8/max(.1,vPixels),2.);
  vec3 core=vec3(1.,.79,.70)*exp(-rr/variance)*.08/variance;
  vec3 haze=vec3(.39,.46,.74)*exp(-rr*2.7)*.46;
  ink=vec4((core+haze)*vAlpha,0.);
}`;

function smooth(from: number, to: number, value: number) {
  const t = Math.max(0, Math.min(1, (value - from) / (to - from)));
  return t * t * (3 - 2 * t);
}
export const diskOpening = (zoom: number) => smooth(3.55, 6.4, zoom);

export function galaxyInk(resources: Resources, slices: readonly GalaxySlice[], span: (id: string) => readonly number[],
  signal: AbortSignal, repaint: () => void) {
  const gl = resources.gl, material = greenheckGalaxy(resources, signal, repaint);
  const orbitAt = systemOrbit(resources, material.vao);
  const shader = resources.ink(envelopeVertex, envelopeFragment), vao = resources.vao();
  const sites = slices.map(({ galaxy: node, frame, phase, compactSize, radiusAt }) => ({
    node, frame, radiusAt, compactSize, sky: [node.x, node.y, 0] as V3, skyRadius: compactSize, diskPhase: phase,
    starCount: stellarPopulation(node.count), luminosity: galaxyLuminosity(node.count), branch: span(node.id)[0] ?? 0, light: 0,
  }));
  const data = sites.flatMap(({ node, skyRadius, frame, luminosity }) => [
    node.x, node.y, ...node.depth, 0, skyRadius, luminosity, ...frame.normal, ...span(node.id),
  ]);
  resources.buffer(gl.ARRAY_BUFFER, new Float32Array(data));
  for (const [location, size, offset] of [[0, 3, 0], [5, 3, 3], [1, 2, 6], [2, 3, 8], [6, 2, 11]] as const) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, 52, offset * 4);
    gl.vertexAttribDivisor(location, 1);
  }
  function draw(view: SkyView, zoom: number, weights: Depth, scope: readonly [number, number], scopeLevel: number, homeFit: number, place?: Place) {
    if (zoom <= 1.25) return;
    const opening = smooth(1.25, 2, zoom), close = diskOpening(zoom);
    const home = place?.kind === "project" ? place.community : place?.kind === "galaxy" ? place.id : null;
    for (const site of sites) {
      site.sky[2] = worldDepth(site.node.depth, weights);
      const local = site.node.id === home;
      site.skyRadius = local ? site.radiusAt(close) : site.compactSize;
      const outside = scopeLevel < 2 && (site.branch < scope[0] || site.branch > scope[1]);
      const systemContext = local && place?.kind === "project" ? 1 - .77 * close : 1;
      site.light = outside ? 0 : opening * (home && !local ? 1 - close : systemContext);
    }
    material.draw(view, sites, home, zoom >= 5.4);
    if (place?.kind === "project" && close > .002) {
      const star: LightSite = { node: place, sky: [place.x, place.y, worldDepth(place.depth, weights, homeFit)],
        skyRadius: systemRadius, diskPhase: diskPhase(place.id) };
      // This catalogue contains projects and metrics, not observation tallies.
      orbitAt(view, star, close, 0, sites.find(site => site.node.id === home)?.frame.matrix);
    }
  }
  return { shader, vao, count: sites.length, draw };
}

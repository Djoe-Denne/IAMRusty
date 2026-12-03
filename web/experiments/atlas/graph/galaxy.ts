import { noise, type Resources } from "../gpu";
import { seed } from "../space";
import type { GraphCluster } from "./scene";

export const galaxyRadius = (cluster: GraphCluster) => .042 + .42 * Math.min(.20, cluster.radius);

// Galaxies and project cores use the same published addresses and depth scale.
export const graphProjection = `#version 300 es
precision highp float;
layout(location=0) in vec3 position;
layout(location=5) in vec3 localDepth;
uniform vec3 target, right, up;
uniform vec2 viewport, depthScale;
uniform float scale, zoom;
vec2 graphPixel() {
  vec3 q=vec3(position.xy,position.z+dot(localDepth.xy,depthScale))-target;
  return vec2(dot(q,right),dot(q,up))*scale;
}`;

const galaxyVertex = graphProjection + `
layout(location=1) in vec2 style;
out vec2 sky;
flat out vec2 axis;
flat out float phase, radiusPx, flatten, contextFade;
uniform float profileFocus, localCommunity;
void main() {
  vec2 corner=vec2((gl_VertexID==1 || gl_VertexID==2 || gl_VertexID==4) ? 1. : -1.,
    (gl_VertexID==2 || gl_VertexID==4 || gl_VertexID==5) ? 1. : -1.);
  sky=corner*2.35;
  phase=style.y;
  vec3 major=vec3(cos(phase),sin(phase),0.);
  vec2 projected=vec2(dot(major,right),dot(major,up));
  axis=length(projected)>.01 ? normalize(projected) : vec2(0.,1.);
  flatten=mix(.28,.65+.16*sin(phase*2.),abs(cross(right,up).z));
  contextFade=1.-profileFocus*step(.5,abs(localDepth.z-localCommunity));
  radiusPx=style.x*scale;
  gl_Position=vec4((graphPixel()+sky*radiusPx)*2./viewport,0.,1.);
}`;

// Unequal arms, dust and soft nuclei reuse the noise of the earlier Sillage.
const galaxyFragment = `#version 300 es
precision highp float;
in vec2 sky;
flat in vec2 axis;
flat in float phase, radiusPx, flatten, contextFade;
uniform float zoom;
out vec4 ink;
` + noise + `
void main() {
  vec2 p=vec2(dot(sky,axis),dot(sky,vec2(-axis.y,axis.x))/flatten);
  float r=length(p);
  float cloud=noise3(vec3(p*5.,phase));
  float winding=atan(p.y,p.x)*2.-5.2*sqrt(r+.04)+phase;
  float arms=pow(.5+.5*cos(winding+(cloud-.5)*1.45),3.3);
  float dust=1.-.55*exp(-pow((p.y+.11*sin(p.x*4.+phase))/.09,2.));
  float disc=exp(-r*r*1.35)*(.23+.77*arms)*(.45+.55*cloud)*dust;
  float variance=.026+pow(.78/max(radiusPx,.1),2.);
  float core=exp(-r*r/variance)*.026/variance;
  float halo=exp(-dot(sky,sky)*.92)*(.45+.55*noise3(vec3(sky*2.7,phase+7.)));
  vec2 grainCell=floor(p*31.);
  float spark=pow(hash3(vec3(grainCell,phase)),17.)*
    (1.-smoothstep(.10,.43,length(fract(p*31.)-.5)));
  vec3 purple=vec3(.49,.23,.90), rose=vec3(.99,.48,.78);
  vec3 pigment=mix(purple,rose,clamp(.17+.5*cloud+.23*sin(phase),0.,1.));
  vec3 light=vec3(.15,.065,.32)*halo*.75+pigment*disc*1.42+
    vec3(1.,.80,.93)*(core*.95+spark*disc*.8);
  float veil=mix(1.,.085,smoothstep(1.7,8.,zoom))*(1.-smoothstep(8.,13.,zoom));
  ink=vec4(clamp(light,0.,1.),veil*contextFade*(1.-smoothstep(1.65,2.35,length(sky))));
}`;

export function galaxyInk(resources: Resources, clusters: readonly GraphCluster[]) {
  const gl = resources.gl, shader = resources.ink(galaxyVertex, galaxyFragment), vao = resources.vao();
  const data = clusters.flatMap((cluster, index) => [
    cluster.x, cluster.y, ...cluster.depth, index, galaxyRadius(cluster), seed(cluster.id) / 4294967296 * Math.PI * 2,
  ]);
  resources.buffer(gl.ARRAY_BUFFER, new Float32Array(data));
  for (const [location, size, offset] of [[0, 3, 0], [5, 3, 3], [1, 2, 6]] as const) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, 32, offset * 4);
    gl.vertexAttribDivisor(location, 1);
  }
  return { shader, vao, count: clusters.length };
}

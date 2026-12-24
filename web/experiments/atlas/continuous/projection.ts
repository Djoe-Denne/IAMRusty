import { dot, sub, type Camera, type V3 } from "../space";

// Perspective keeps its near plane; orthographic sky clips symmetrically about
// the target, independently of zoom scale. CSS picking uses that same interval.
export const worldVertex = `#version 300 es
precision highp float;
uniform vec3 uTarget,uRight,uUp,uBack;
uniform float uDistance,uAspect,uFocal,uTime,uAlpha,uTool,uDpr;
uniform float uOrthographic,uClipDepth;
float worldDepth(vec3 p) {
  return (uOrthographic>.5 ? uClipDepth : uDistance)-dot(p-uTarget,uBack);
}
float worldScale(vec3 p) {
  return uOrthographic>.5 ? uDistance : worldDepth(p);
}
vec4 projectWorld(vec3 p) {
  vec3 q=p-uTarget;
  if(uOrthographic>.5)
    return vec4(dot(q,uRight)*uFocal/(uAspect*uDistance),dot(q,uUp)*uFocal/uDistance,
      -dot(q,uBack)/uClipDepth,1.);
  float d=worldDepth(p);
  return vec4(dot(q,uRight)*uFocal/uAspect,dot(q,uUp)*uFocal,d-.002,d);
}
`;
// Parallel sky rays originate on the same near clipping plane used by vertices.
// Gas and CPU picking therefore share both their pixel ray and depth interval.
export const skyRayHeader = `
in vec2 uv;
uniform vec3 uTarget,uRight,uUp,uBack;
uniform float uDistance,uAspect,uFocal,uTime,uAlpha,uTool,uOrthographic,uClipDepth;
vec3 ray() {
  return uOrthographic>.5 ? -uBack : normalize(-uBack*uFocal+uRight*uv.x*uAspect+uUp*uv.y);
}
vec3 rayOrigin() {
  if(uOrthographic>.5)
    return uTarget+uBack*uClipDepth+(uRight*uv.x*uAspect+uUp*uv.y)*uDistance/uFocal;
  return uTarget+uBack*uDistance;
}
`;
export const eyeDepth = (cam: Camera) => cam.orthographic ? cam.clipDepth ?? cam.distance : cam.distance;
export function screenPoint(p: V3, cam: Camera, width: number, height: number) {
  const q = sub(p, cam.target), rawDepth = eyeDepth(cam) - dot(q, cam.back);
  const depth = cam.orthographic && rawDepth > 2 * eyeDepth(cam) ? -1 : rawDepth;
  const pixels = .5 * height * cam.focal / Math.max(.001, cam.orthographic ? cam.distance : depth);
  return { x: .5 * width + dot(q, cam.right) * pixels, y: .5 * height - dot(q, cam.up) * pixels, depth, pixels };
}

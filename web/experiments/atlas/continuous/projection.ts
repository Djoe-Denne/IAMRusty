import { dot, sub, type Camera, type V3 } from "../space";

// The near plane sits inside the smallest system; CSS picking uses the same depth.
export const worldVertex = `#version 300 es
precision highp float;
uniform vec3 uTarget,uRight,uUp,uBack;
uniform float uDistance,uAspect,uFocal,uTime,uAlpha,uTool,uDpr;
vec4 projectWorld(vec3 p) {
  vec3 q=p-uTarget; float d=uDistance-dot(q,uBack);
  return vec4(dot(q,uRight)*uFocal/uAspect,dot(q,uUp)*uFocal,d*1.00002-.002,d);
}
`;
export function screenPoint(p: V3, cam: Camera, width: number, height: number) {
  const q = sub(p, cam.target), depth = cam.distance - dot(q, cam.back);
  const pixels = .5 * height * cam.focal / Math.max(.001, depth);
  return { x: .5 * width + dot(q, cam.right) * pixels, y: .5 * height - dot(q, cam.up) * pixels, depth, pixels };
}

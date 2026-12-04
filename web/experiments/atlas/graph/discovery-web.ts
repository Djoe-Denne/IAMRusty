import { fragmentHeader, noise, screenVertex, type Ink, type Resources } from "../gpu";
import { seed, type V3 } from "../space";
import type { Depth } from "./depth";
import { galaxySlice } from "./galaxy-slice";
import { mapViewGLSL } from "./framing";
import { continuousGas } from "./continuous-gas";
import { categoryRgb, type GraphScene, type SystemPoint } from "./scene";

export type WebVariant = "a" | "b" | "c";

export interface WebPassageGeometry {
  start: Readonly<V3>;
  end: Readonly<V3>;
  width: number;
}

export interface WebView {
  width: number;
  height: number;
  scale: number;
  zoom: number;
  target: Readonly<V3>;
  right: Readonly<V3>;
  up: Readonly<V3>;
  back: Readonly<V3>;
  perspective: number;
  depthWeights: Depth;
  home?: string;
  homeFit: number;
  noiseSeed: number;
  observatory: boolean;
  continuous: boolean;
  crisp: boolean;
}

const skyFragment = fragmentHeader + noise + `
in vec2 uv;
uniform vec2 viewport;
uniform vec3 target, right, up;
float stars(vec2 pixel, float cell, float chance, float layer) {
  vec2 q = pixel / cell;
  vec2 id = floor(q);
  vec3 key = vec3(id, layer);
  vec2 centre = vec2(hash3(key + 3.1), hash3(key + 9.7)) * .72 + .14;
  float radius = length((fract(q) - centre) * cell);
  float luminance = hash3(key + 17.4);
  return step(chance, luminance) * (1. - smoothstep(.1, 1.35, radius))
    * mix(.26, .9, pow(luminance, 13.));
}
void main() {
  vec2 p = uv * viewport * .5;
  vec2 parallax = vec2(dot(target, right), dot(target, up)) * 84.;
  vec3 base = mix(vec3(.015,.031,.047), vec3(.025,.069,.083),
    (1. - smoothstep(.05, 1.55, length((uv + vec2(.15,.16)) * vec2(.66,1.)))) * .6);
  float starDensity = noise3(vec3(p / 126., 3.2));
  float distant = stars(p + parallax, 6.5, mix(.95,.86,starDensity), 4.);
  float near = stars(p + parallax * 2.1, 22., .87, 7.);
  ink = vec4(base + distant * vec3(.29,.48,.56) + near * vec3(.64,.73,.77), 1.);
}`;

const projection = `#version 300 es
precision highp float;
${mapViewGLSL}
vec2 pixel(vec3 world) {
  return mapPixel(world - target);
}
vec2 corner() {
  return vec2((gl_VertexID == 1 || gl_VertexID == 2 || gl_VertexID == 4) ? 1. : -1.,
              (gl_VertexID == 2 || gl_VertexID == 4 || gl_VertexID == 5) ? 1. : -1.);
}
`;

const densityVertex = projection + `
layout(location=0) in vec3 position;
layout(location=1) in vec4 depth; // galaxy offset, date offset, compact fit, galaxy index
layout(location=2) in vec3 xyCovariance;
layout(location=3) in vec3 planeCovariance;
layout(location=4) in vec4 dateCovariance;
layout(location=5) in vec3 style; // reference area, strength, collective band
layout(location=6) in vec3 category;
uniform vec2 depthWeights;
uniform float home, homeFit, zoom;
uniform float observatory;
out vec2 local;
out vec3 worldOffset;
flat out vec3 tint;
flat out float peak;
void main() {
  local = corner() * 2.8;
  worldOffset = position;
  tint = mix(mix(vec3(.54, .58, .77), category, .36),
    mix(vec3(.28,.65,.70), category, .57), observatory);
  float collective = 1. - smoothstep(3., 9., zoom);
  float fine = mix(.48, 1., smoothstep(1., 3.8, zoom));
  float strength = style.y * mix(fine, collective, style.z) * mix(1., 1.48, observatory);
  if (strength <= 0.) {
    peak = 0.;
    gl_Position = vec4(2., 2., 0., 1.);
    return;
  }

  float dateGain = depthWeights.y * (depth.w == home ? homeFit : depth.z);
  vec3 center = position;
  center.z += depth.x * depthWeights.x + depth.y * dateGain;
  float xx = xyCovariance.x, xy = xyCovariance.y, yy = xyCovariance.z;
  float xz = planeCovariance.x + dateGain * dateCovariance.x;
  float yz = planeCovariance.y + dateGain * dateCovariance.y;
  float zz = planeCovariance.z + dateGain * (2. * dateCovariance.z + dateGain * dateCovariance.w);
  mat3 covariance = mat3(xx, xy, xz, xy, yy, yz, xz, yz, zz);

  // Orthographic projection gives another Gaussian. Factor its covariance
  // to stamp only a small parallelogram rather than sampling the whole view.
  float pixelVariance = (.60 / scale) * (.60 / scale);
  vec3 covRight = covariance * right;
  float a = sqrt(dot(right, covRight) + pixelVariance);
  float b = dot(up, covRight) / a;
  float c = sqrt(max(pixelVariance, dot(up, covariance * up) + pixelVariance - b * b));
  float extent = mix(1., mix(1.09, 1.37, 1. - smoothstep(1.3, 5., zoom)), observatory);
  vec2 offset = vec2(a * local.x, b * local.x + c * local.y) * extent;
  worldOffset = center + right * offset.x + up * offset.y;
  gl_Position = vec4((pixel(center) + offset * mapScale(center - target)) * 2. / viewport, 0., 1.);
  peak = strength * clamp(style.x / (a * c), .28, 1.35);
}`;

const densityFragment = fragmentHeader + noise + `
in vec2 local;
in vec3 worldOffset;
flat in vec3 tint;
flat in float peak;
uniform float noiseSeed;
uniform float observatory;
void main() {
  float radius2 = dot(local, local);
  if (radius2 >= 7.84) discard;
  vec3 p = worldOffset + noiseSeed * vec3(1.37, 2.63, 3.71);
  float grain = mix(.87, 1.08, noise3(p * 28.));
  if (observatory > .5) {
    float folds = noise3(p * 46.);
    float wisps = noise3(p * 144. + folds * 1.8);
    float dust = noise3(p * 325. + wisps * 1.1);
    float ridge = pow(1. - abs(2. * wisps - 1.), 4.);
    grain = (.25 + .98 * smoothstep(.25, .75, folds)) * (.44 + .65 * ridge + .29 * dust);
  }
  float density = exp(-.5 * radius2) * (1. - smoothstep(4.84, 7.84, radius2)) * peak * grain;
  ink = vec4(tint * density, 0.);
}`;

const ribbonVertex = projection + `
layout(location=0) in vec3 startPoint;
layout(location=1) in vec3 endPoint;
layout(location=2) in float worldWidth;
uniform float observatory;
out vec2 local;
out vec3 world;
flat out vec3 shape;
void main() {
  vec2 quad = corner();
  float t = (quad.x + 1.) * .5;
  vec2 startPixel = pixel(startPoint), endPixel = pixel(endPoint);
  vec2 delta = endPixel - startPixel;
  float projectedLength = length(delta);
  vec2 across = vec2(-delta.y, delta.x) / max(projectedLength, .001);

  // The cross-section has a smaller vertical thickness. Rotate its world
  // axes into the screen normal so the ribbon keeps a shallow profile.
  vec3 segment = endPoint - startPoint;
  vec3 direction = segment / max(length(segment), .00001);
  vec3 lateral = vec3(-direction.y, direction.x, 0.);
  float horizontal = length(lateral);
  lateral = horizontal > .0001 ? lateral / horizontal : vec3(1., 0., 0.);
  vec3 normal = cross(direction, lateral);
  vec3 screenAcross = across.x * right + across.y * up;
  vec2 projectedWidth = vec2(dot(lateral, screenAcross), .34 * dot(normal, screenAcross));
  float halfWidth = .5 * worldWidth * length(projectedWidth) * mapScale((startPoint + endPoint) * .5 - target);
  float reach = halfWidth * mix(1.18, 2.45, observatory) + .75;

  local = vec2(t, quad.y);
  world = mix(startPoint, endPoint, t);
  shape = vec3(halfWidth, reach, smoothstep(.75, 2.5, projectedLength));
  vec2 p = mix(startPixel, endPixel, t) + across * quad.y * reach;
  gl_Position = vec4(p * 2. / viewport, 0., 1.);
}`;

const ribbonFragment = fragmentHeader + noise + `
uniform float noiseSeed;
uniform float observatory;
in vec2 local;
in vec3 world;
flat in vec3 shape;
void main() {
  float taper = smoothstep(0., .14, local.x) * (1. - smoothstep(.86, 1., local.x));
  float variation = noise3(world * 9. + noiseSeed * vec3(37.1, 73.3, 101.7));
  float halfWidth = shape.x * mix(.25, 1., taper) * mix(.86, 1.10, variation);
  float lateral = local.y * shape.y / max(.8, halfWidth);
  if (observatory > .5) {
    float bend = sin(local.x * 6.283) * .74 + (variation - .5) * .56;
    lateral = (lateral - bend * taper) * 1.44;
  }
  float across = abs(lateral);
  float edge = exp(-2.2 * across * across) * (1. - smoothstep(.60, 1.09, across));
  float subpixel = min(1., halfWidth / .8);
  float alpha = .31 * shape.z * taper * edge * subpixel * mix(.84, 1., variation);
  if (observatory > .5) {
    float threads = pow(1. - abs(2. * noise3(world * 61. + vec3(lateral * 2.7)) - 1.), 2.4);
    alpha *= mix(.24, .93, threads);
  }
  ink = vec4(mix(vec3(.58,.81,.83), vec3(.55,.89,.84), observatory), alpha);
}`;

// Fixed world-space floors keep isolated points round and resolve both bands
// in profile. The measured neighbourhood can stretch, but never relocate, a kernel.
const bandwidths = [
  { xy: .038, z: .032, reach: .16, spread: .62, strength: .023, neighbours: 16, collective: 1 },
  { xy: .010, z: .012, reach: .050, spread: .80, strength: .039, neighbours: 7, collective: 0 },
] as const;
type Bandwidth = typeof bandwidths[number];

interface Neighbour {
  x: number;
  y: number;
  plane: number;
  date: number;
  distance2: number;
}

function localNeighbours(point: SystemPoint, members: readonly SystemPoint[], compactFit: number) {
  return members.map(member => {
    const x = member.x - point.x, y = member.y - point.y;
    const plane = member.depth[0] - point.depth[0], date = member.depth[2] - point.depth[2];
    const z = plane + date * compactFit * .4;
    return { x, y, plane, date, distance2: x * x + y * y + z * z };
  }).sort((a, b) => a.distance2 - b.distance2);
}

function localCovariance(neighbours: readonly Neighbour[], band: Bandwidth) {
  const reach2 = band.reach ** 2, variance = (band.reach * .55) ** 2;
  let weight = 0, meanX = 0, meanY = 0, meanPlane = 0, meanDate = 0;
  let xx = 0, xy = 0, yy = 0, xp = 0, yp = 0, pp = 0, xd = 0, yd = 0, pd = 0, dd = 0;
  for (const [i, { x, y, plane, date, distance2 }] of neighbours.entries()) {
    if (i >= band.neighbours || distance2 > reach2) break;
    const w = Math.exp(-.5 * distance2 / variance);
    weight += w;
    meanX += w * x; meanY += w * y; meanPlane += w * plane; meanDate += w * date;
    xx += w * x * x; xy += w * x * y; yy += w * y * y;
    xp += w * x * plane; yp += w * y * plane; pp += w * plane * plane;
    xd += w * x * date; yd += w * y * date; pd += w * plane * date; dd += w * date * date;
  }
  const divisor = weight || 1;
  meanX /= divisor; meanY /= divisor; meanPlane /= divisor; meanDate /= divisor;
  const covariance = (moment: number, left: number, right: number) => band.spread * (moment / divisor - left * right);
  return [
    covariance(xx, meanX, meanX) + band.xy ** 2, covariance(xy, meanX, meanY), covariance(yy, meanY, meanY) + band.xy ** 2,
    covariance(xp, meanX, meanPlane), covariance(yp, meanY, meanPlane), covariance(pp, meanPlane, meanPlane) + band.z ** 2,
    covariance(xd, meanX, meanDate), covariance(yd, meanY, meanDate), covariance(pd, meanPlane, meanDate), covariance(dd, meanDate, meanDate),
  ];
}

const densityAttributes = [[0, 3], [1, 4], [2, 3], [3, 3], [4, 4], [5, 3], [6, 3]] as const;
const densityStride = 23;

function bindInstances(gl: WebGL2RenderingContext, attributes: readonly (readonly [number, number])[], stride: number) {
  let offset = 0;
  for (const [location, size] of attributes) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, stride * 4, offset * 4);
    gl.vertexAttribDivisor(location, 1);
    offset += size;
  }
}

function bindView(shader: Ink, view: WebView) {
  const gl = shader.gl;
  gl.useProgram(shader.program);
  gl.uniform3f(shader.at("target"), ...view.target);
  gl.uniform3f(shader.at("right"), ...view.right);
  gl.uniform3f(shader.at("up"), ...view.up);
  gl.uniform3f(shader.at("back"), ...view.back);
  gl.uniform1f(shader.at("perspective"), view.perspective);
  gl.uniform2f(shader.at("viewport"), view.width, view.height);
  gl.uniform1f(shader.at("scale"), view.scale);
  gl.uniform1f(shader.at("observatory"), Number(view.observatory));
}

function passagesInk(resources: Resources) {
  const gl = resources.gl, shader = resources.ink(ribbonVertex, ribbonFragment), vao = resources.vao();
  const batchSize = 64, stride = 7, data = new Float32Array(batchSize * stride);
  const buffer = resources.buffer(gl.ARRAY_BUFFER, data);
  gl.bufferData(gl.ARRAY_BUFFER, data.byteLength, gl.DYNAMIC_DRAW);
  bindInstances(gl, [[0, 3], [1, 3], [2, 1]], stride);

  return (view: WebView, passages: readonly WebPassageGeometry[]) => {
    bindView(shader, view);
    gl.uniform1f(shader.at("noiseSeed"), seed(String(view.noiseSeed)) / 0x100000000);
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    for (let first = 0; first < passages.length; first += batchSize) {
      let count = 0;
      const last = Math.min(first + batchSize, passages.length);
      for (let i = first; i < last; i++) {
        const passage = passages[i];
        if (!passage || !Number.isFinite(passage.width) || passage.width <= 0) continue;
        const offset = count * stride;
        data.set(passage.start, offset);
        data.set(passage.end, offset + 3);
        data[offset + 6] = passage.width;
        count++;
      }
      if (!count) continue;
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, data, 0, count * stride);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, count);
    }
  };
}

export function discoveryWeb(resources: Resources, scene: GraphScene, signal: AbortSignal) {
  const gl = resources.gl, density = resources.ink(densityVertex, densityFragment);
  const galaxies = new Map(scene.galaxies.map((galaxy, index) =>
    [galaxy.id, { index, fit: galaxySlice(galaxy).compact, members: galaxy.members }] as const));
  const count = scene.projects.length * bandwidths.length;
  const data = new Float32Array(count * densityStride);
  let offset = 0;
  for (const point of scene.projects) {
    const galaxy = galaxies.get(point.community), fit = galaxy?.fit ?? 1;
    const neighbours = localNeighbours(point, galaxy?.members ?? [point], fit);
    const category = categoryRgb(point.category);
    // Galaxy offset is shared by members. The remaining depth covariance is
    // stored in plane/date components so changing the viewer's fit stays exact.
    for (const band of bandwidths) {
      data.set([
        point.x, point.y, ...point.depth, fit, galaxy?.index ?? -1,
        ...localCovariance(neighbours, band), band.xy ** 2, band.strength, band.collective, ...category,
      ], offset);
      offset += densityStride;
    }
  }
  const vao = resources.vao();
  resources.buffer(gl.ARRAY_BUFFER, data);
  bindInstances(gl, densityAttributes, densityStride);
  let ribbons: ReturnType<typeof passagesInk> | undefined;
  let sky: { shader: Ink; vao: WebGLVertexArrayObject } | undefined;
  let volume: ReturnType<typeof continuousGas> | undefined;

  return {
    preparePassages() { ribbons ??= passagesInk(resources); },
    prepareVolume() {
      volume ??= continuousGas(resources, scene, new Map([...galaxies].map(([id, galaxy]) => [id, galaxy.fit])), signal);
    },
    draw(view: WebView, passages: readonly WebPassageGeometry[]) {
      try {
        if (view.observatory) {
          sky ??= { shader: resources.ink(screenVertex, skyFragment), vao: resources.vao() };
          gl.blendFunc(gl.ONE, gl.ZERO);
          bindView(sky.shader, view);
          gl.bindVertexArray(sky.vao);
          gl.drawArrays(gl.TRIANGLES, 0, 3);
        }
        if (view.continuous && volume) volume(view);
        else {
          // RGB emission sums across projects and bands; preserve framebuffer alpha.
          gl.blendFuncSeparate(gl.ONE, gl.ONE, gl.ZERO, gl.ONE);
          bindView(density, view);
          gl.uniform2f(density.at("depthWeights"), view.depthWeights[1], view.depthWeights[2]);
          gl.uniform1f(density.at("home"), (view.home ? galaxies.get(view.home)?.index : undefined) ?? -2);
          gl.uniform1f(density.at("homeFit"), view.homeFit);
          gl.uniform1f(density.at("noiseSeed"), seed(String(view.noiseSeed)) / 0x100000000);
          gl.uniform1f(density.at("zoom"), view.zoom);
          gl.bindVertexArray(vao);
          gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, count);
        }
        if (ribbons && passages.length) {
          gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
          ribbons(view, passages);
        }
      } finally {
        gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
      }
    },
  };
}

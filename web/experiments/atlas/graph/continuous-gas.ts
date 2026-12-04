import { fragmentHeader, screenVertex, type Resources } from "../gpu";
import type { V3 } from "../space";
import { catalogue } from "./catalogue";
import { depthWeights, worldDepth } from "./depth";
import type { WebView } from "./discovery-web";
import { categoryRgb, type GraphScene } from "./scene";
import { dustDetail } from "./dust-detail";

const cells = 64;
const channels = 4;
const transfer = fragmentHeader + `
in vec2 uv;
uniform highp sampler3D field, detail;
uniform vec3 minimum, span, target, right, up, back;
uniform vec2 viewport;
uniform float scale, perspective, gain;
uniform bool crisp;
vec3 dustMaterial(vec3 world, vec3 sampleAt, vec4 matter, out float structure) {
  vec3 p = world * vec3(4.0, 3.7, 1.65);
  vec3 drift = texture(detail,world*.82 + vec3(.07,.21,.53)).rgb - .5;
  vec3 turbulent = p + drift * .49;
  vec4 coarse = texture(detail,turbulent);
  vec4 fine = texture(detail,turbulent*2.8 + vec3(.71,.34,.19));
  float fold = abs(coarse.g - .50 + .18*(fine.a - .5));
  float sheet = 1. - smoothstep(.035,.22,fold);
  float fibre = 1. - smoothstep(.032,.16,abs(fine.g - .49 + .19*(coarse.r - .5)));
  float folds = smoothstep(.34,.69,.78*coarse.r + .22*fine.a);
  float lanes = smoothstep(.24,.63,.61*coarse.a + .39*fine.r);
  structure = .13 + .78*folds + 1.10*sheet*mix(.37,1.,fibre);
  structure *= .40 + .60*lanes;
  float shoulder = texture(field,sampleAt - vec3(-.72,.44,.53)*.028/span).a;
  float edge = smoothstep(-.065,.044,matter.a - shoulder + (fine.a-.50)*.13);
  float lit = clamp(.75*edge + .34*sheet*fibre,0.,1.);
  vec3 tint = matter.rgb / matter.a;
  vec3 shadow = tint * vec3(.60,.74,1.14);
  vec3 litDust = mix(tint,vec3(.80,.73,.68),.38);
  return mix(shadow,litDust,lit) * mix(.35,1.27,lanes);
}
void main() {
  vec3 offset = (right * uv.x * viewport.x + up * uv.y * viewport.y) * .5 / scale;
  vec3 origin = perspective > 0. ? target + back * perspective : target + offset + back * 4.;
  vec3 direction = perspective > 0. ? normalize(offset - back * perspective) : -back;
  vec3 safeDirection = mix(vec3(1e-5), direction, greaterThan(abs(direction),vec3(1e-5)));
  vec3 a = (minimum - origin) / safeDirection;
  vec3 b = (minimum + span - origin) / safeDirection;
  vec3 lo = min(a,b), hi = max(a,b);
  float start = max(0.,max(lo.x,max(lo.y,lo.z)));
  float end = min(hi.x,min(hi.y,hi.z));
  if(end<=start) { ink=vec4(0.); return; }
  int samples=crisp ? 72 : 42;
  float delta = (end - start) / float(samples);
  float phase = crisp ? .5 : fract(dot(gl_FragCoord.xy,vec2(.754877666,.569840296)));
  vec3 sampleAt = (origin + direction * (start + delta * phase) - minimum) / span;
  vec3 stepBy = direction * delta / span;
  vec3 emission = vec3(0.);
  float transmission = 1.;
  for(int n=0;n<72;n++) {
    if(n>=samples) break;
    vec4 matter = texture(field, sampleAt);
    if(matter.a>.012) {
      vec3 world = minimum + sampleAt * span;
      float fold = sin(dot(world,vec3(89.,54.,-64.)) + 2.6*sin(dot(world,vec3(34.,-43.,12.))));
      float structure = .72 + .28*pow(abs(fold),2.);
      vec3 tint = matter.rgb / matter.a;
      vec3 light = tint * (.68 + .52 * matter.a);
      if(crisp) light = dustMaterial(world,sampleAt,matter,structure);
      float density = matter.a * smoothstep(.012,.22,matter.a) * structure;
      float absorb = 1. - exp(-density * delta * gain);
      emission += transmission * absorb * light;
      transmission *= 1. - absorb;
      if(transmission<.04) break;
    }
    sampleAt += stepBy;
  }
  ink=vec4(emission,1.-transmission);
}`;

const composite = fragmentHeader + `
in vec2 uv;
uniform sampler2D gas;
void main() { ink = texture(gas, uv*.5+.5); }
`;

type Seat = { position: V3; colour: V3 };
type Field = { minimum: V3; span: V3; pixels: Uint8Array<ArrayBuffer> };
type Deposit = (position: V3, colour: V3, weight: number) => void;
const mix = (a: number, b: number, t: number) => a + (b - a) * t;
const axes = [0, 1, 2] as const;

function boxBlur(input: Float32Array, output: Float32Array, stride: number, radius: number) {
  const length = cells ** 3;
  const width = 2 * radius + 1;
  for (let start = 0; start < length; start++) {
    if (Math.floor(start / stride) % cells !== 0) continue;
    for (let channel = 0; channel < channels; channel++) {
      const base = start * channels + channel;
      const step = stride * channels;
      let sum = 0;
      for (let i = 0; i <= radius; i++) sum += input[base + i * step] ?? 0;
      for (let i = 0; i < cells; i++) {
        output[base + i * step] = sum / width;
        if (i - radius >= 0) sum -= input[base + (i - radius) * step] ?? 0;
        if (i + radius + 1 < cells) sum += input[base + (i + radius + 1) * step] ?? 0;
      }
    }
  }
}

function weaveRegions(scene: GraphScene, seats: ReadonlyMap<string, Seat>, deposit: Deposit, home: string | undefined) {
  const parents = new Map(scene.clusters.map(cluster => [cluster.id, cluster.parent] as const));
  const groups = new Map(scene.galaxies.map(galaxy => [galaxy.id, parents.get(galaxy.parent ?? "")] as const));
  const connections = new Map<string, { left: V3; right: V3; colour: V3; weight: number; count: number }>();
  for (const point of scene.projects) {
    const a = seats.get(point.id), group = groups.get(point.community);
    if (!a || !group) continue;
    const record = catalogue.byId.get(point.id);
    const left = home && record?.kind === "project" ? record.family : point.community;
    for (const { project: related, weight } of catalogue.neighbours.get(point.id) ?? []) {
      const right = home ? related.family : related.community;
      const sameRegion = home ? related.community === home : groups.get(related.community) === group;
      if (left >= right || !sameRegion || weight < .27) continue;
      const b = seats.get(related.id);
      if (!b) continue;
      const key = `${left}/${right}`;
      const pair = connections.get(key) ?? { left: [0, 0, 0], right: [0, 0, 0], colour: [0, 0, 0], weight: 0, count: 0 };
      for (const axis of axes) {
        pair.left[axis] += a.position[axis] * weight;
        pair.right[axis] += b.position[axis] * weight;
        pair.colour[axis] += (a.colour[axis] + b.colour[axis]) * weight / 2;
      }
      pair.weight += weight;
      pair.count++;
      connections.set(key, pair);
    }
  }
  for (const pair of connections.values()) {
    if (pair.count < 3) continue;
    const average = ([x, y, z]: V3): V3 => [x / pair.weight, y / pair.weight, z / pair.weight];
    const a = average(pair.left), b = average(pair.right);
    const dx = b[0] - a[0], dy = b[1] - a[1], dz = b[2] - a[2];
    const distance = Math.hypot(dx, dy, dz);
    if (distance > (home ? .35 : .92) || distance < (home ? .023 : .05)) continue;
    const planar = Math.max(.001, Math.hypot(dx, dy));
    const colour = average(pair.colour);
    const steps = Math.ceil(distance / (home ? .007 : .017));
    for (let i = 0; i <= steps; i++) {
      const t = i / steps;
      const taper = Math.sin(t * Math.PI);
      const bend = Math.sin(t * 2 * Math.PI) * (home ? .024 : .065) * taper;
      deposit([mix(a[0], b[0], t) - bend * dy / planar, mix(a[1], b[1], t) + bend * dx / planar,
        mix(a[2], b[2], t) + (home ? .012 : .032) * taper], colour, (.52 + Math.min(.95, pair.weight * .15)) * (.34 + .66 * taper));
    }
  }
}

function fieldFor(scene: GraphScene, home: string | undefined, zoom: number, homeFit: number,
  fits: ReadonlyMap<string, number>, crisp: boolean): Field {
  const members = scene.galaxies.find(galaxy => galaxy.id === home)?.members ?? scene.projects;
  const weights = depthWeights(zoom);
  const seats = new Map<string, Seat>(members.map(point => {
    const fit = point.community === home ? homeFit : fits.get(point.community) ?? 1;
    return [point.id, { position: [point.x, point.y, worldDepth(point.depth, weights, fit)], colour: categoryRgb(point.category) }];
  }));
  const radius = home ? .018 : .045;
  const minimum: V3 = [Infinity, Infinity, Infinity], maximum: V3 = [-Infinity, -Infinity, -Infinity];
  for (const { position } of seats.values()) for (const axis of axes) {
    minimum[axis] = Math.min(minimum[axis], position[axis]);
    maximum[axis] = Math.max(maximum[axis], position[axis]);
  }
  for (const axis of axes) {
    minimum[axis] -= radius * 4;
    maximum[axis] += radius * 4;
  }
  const span: V3 = [maximum[0] - minimum[0], maximum[1] - minimum[1], maximum[2] - minimum[2]];
  let field = new Float32Array(cells ** 3 * channels);
  let buffer = new Float32Array(field.length);
  function deposit(position: V3, colour: V3, weight: number) {
    const grid = axes.map(axis => Math.min(cells - 1, Math.max(0, Math.floor((position[axis] - minimum[axis]) * cells / span[axis]))));
    const i = channels * ((grid[0] ?? 0) + cells * ((grid[1] ?? 0) + cells * (grid[2] ?? 0)));
    field[i] = (field[i] ?? 0) + colour[0] * weight;
    field[i + 1] = (field[i + 1] ?? 0) + colour[1] * weight;
    field[i + 2] = (field[i + 2] ?? 0) + colour[2] * weight;
    field[i + 3] = (field[i + 3] ?? 0) + weight;
  }
  for (const seat of seats.values()) deposit(seat.position, seat.colour, 500 / scene.projects.length);

  // Diffuse support along nearby, documented links within each galaxy.
  // Broader cross-region passages use their own explicit interaction.
  const woven = new Set<string>();
  const used = new Map<string, number>();
  for (const point of members) {
    const a = seats.get(point.id);
    if (!a) continue;
    for (const { project: related, weight } of catalogue.neighbours.get(point.id) ?? []) {
      if ((used.get(point.id) ?? 0) >= 3 || weight < .45) break;
      if ((used.get(related.id) ?? 0) >= 3 || related.community !== point.community) continue;
      const b = seats.get(related.id);
      if (!b) continue;
      const delta = Math.hypot(a.position[0] - b.position[0], a.position[1] - b.position[1], a.position[2] - b.position[2]);
      if (delta > (home ? .14 : .22) || delta < radius * .65) continue;
      const key = point.id < related.id ? `${point.id}/${related.id}` : `${related.id}/${point.id}`;
      if (woven.has(key)) continue;
      woven.add(key);
      used.set(point.id, 1 + (used.get(point.id) ?? 0));
      used.set(related.id, 1 + (used.get(related.id) ?? 0));
      const steps = Math.max(2, Math.ceil(delta / (radius * .46)));
      for (let i = 1; i < steps; i++) {
        const t = i / steps;
        deposit([mix(a.position[0], b.position[0], t), mix(a.position[1], b.position[1], t), mix(a.position[2], b.position[2], t)],
          [mix(a.colour[0], b.colour[0], t), mix(a.colour[1], b.colour[1], t), mix(a.colour[2], b.colour[2], t)], .40 * weight);
      }
    }
  }
  weaveRegions(scene, seats, deposit, home);
  for (let pass = 0; pass < 2; pass++) for (const axis of axes) {
    const reach = Math.min(6, Math.max(1, Math.round(radius * cells / span[axis])));
    boxBlur(field, buffer, cells ** axis, reach);
    [field, buffer] = [buffer, field];
  }
  let peak = 0;
  for (let at = 3; at < field.length; at += channels) peak = Math.max(peak, field[at] ?? 0);
  const pixels = new Uint8Array(field.length);
  for (let at = 0; at < field.length; at += channels) {
    const value = field[at + 3] ?? 0;
    if (value <= 0 || peak <= 0) continue;
    const cell = at / channels;
    const x = minimum[0] + span[0] * (cell % cells) / cells;
    const y = minimum[1] + span[1] * (Math.floor(cell / cells) % cells) / cells;
    const z = minimum[2] + span[2] * Math.floor(cell / (cells * cells)) / cells;
    const twist = Math.sin((x * 49 + y * 31 - z * 57) + 2.9 * Math.sin(x * 31 - y * 42 + z * 18));
    const folds = .57 + .43 * Math.pow(.5 + .5 * twist, 1.6);
    const density = Math.min(1, Math.pow(value / peak, crisp ? .72 : .62) * (crisp ? 1 : folds));
    pixels[at + 3] = Math.round(density * 255);
    const gas = [.19, .45, .55];
    for (const channel of axes) {
      pixels[at + channel] = Math.round(255 * density * mix(gas[channel] ?? 0, (field[at + channel] ?? 0) / value, .56));
    }
  }
  return { minimum, span, pixels };
}

export function continuousGas(resources: Resources, scene: GraphScene, fits: ReadonlyMap<string, number>, signal: AbortSignal) {
  const gl = resources.gl, program = resources.ink(screenVertex, transfer), result = resources.ink(screenVertex, composite);
  const vao = resources.vao(), volume = gl.createTexture(), screen = gl.createTexture(), frame = gl.createFramebuffer();
  let detail: WebGLTexture | null = null;
  signal.addEventListener("abort", () => {
    gl.deleteFramebuffer(frame); gl.deleteTexture(volume); gl.deleteTexture(screen); gl.deleteTexture(detail);
  }, { once: true });
  let loaded: { key: string; minimum: V3; span: V3 } | undefined;
  let width = 0, height = 0;
  return (view: WebView) => {
    const home = view.zoom >= 4 ? view.home : undefined;
    const zoom = Math.max(1, Math.min(7, Math.round(view.zoom)));
    const key = `${home ?? ""}/${String(zoom)}/${String(view.crisp)}`;
    gl.activeTexture(gl.TEXTURE1);
    if (view.crisp && !detail) detail = dustDetail(gl);
    gl.bindTexture(gl.TEXTURE_3D, detail ?? volume);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_3D, volume);
    if (loaded?.key !== key) {
      const { minimum, span, pixels } = fieldFor(scene, home, zoom, view.homeFit, fits, view.crisp);
      gl.texImage3D(gl.TEXTURE_3D, 0, gl.RGBA8, cells, cells, cells, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      gl.texParameteri(gl.TEXTURE_3D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_3D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_3D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_3D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_3D, gl.TEXTURE_WRAP_R, gl.CLAMP_TO_EDGE);
      loaded = { key, minimum, span };
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
    gl.bindTexture(gl.TEXTURE_2D, screen);
    const area = Math.max(1, gl.drawingBufferWidth * gl.drawingBufferHeight);
    const sampling = view.crisp ? Math.min(1, Math.sqrt(1050000 / area)) : .5;
    const nextWidth = Math.max(1, Math.ceil(gl.drawingBufferWidth * sampling));
    const nextHeight = Math.max(1, Math.ceil(gl.drawingBufferHeight * sampling));
    if (width !== nextWidth || height !== nextHeight) {
      width = nextWidth; height = nextHeight;
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, screen, 0);
    }
    gl.bindTexture(gl.TEXTURE_2D, null);
    gl.viewport(0, 0, width, height);
    gl.bindVertexArray(vao);
    gl.disable(gl.BLEND);
    gl.useProgram(program.program);
    gl.uniform1i(program.at("field"), 0);
    gl.uniform1i(program.at("detail"), 1);
    gl.uniform1i(program.at("crisp"), Number(view.crisp));
    gl.uniform3f(program.at("minimum"), ...loaded.minimum);
    gl.uniform3f(program.at("span"), ...loaded.span);
    gl.uniform3f(program.at("target"), ...view.target);
    gl.uniform3f(program.at("right"), ...view.right);
    gl.uniform3f(program.at("up"), ...view.up);
    gl.uniform3f(program.at("back"), ...view.back);
    gl.uniform2f(program.at("viewport"), view.width, view.height);
    gl.uniform1f(program.at("scale"), view.scale);
    gl.uniform1f(program.at("perspective"), view.perspective);
    gl.uniform1f(program.at("gain"), view.crisp ? home ? 31 : 14 : home ? 18 : 7.7);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.bindTexture(gl.TEXTURE_2D, screen);
    gl.useProgram(result.program);
    gl.uniform1i(result.at("gas"), 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
}

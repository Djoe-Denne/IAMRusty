import type { Camera } from "./space";

export const vertexHeader = `#version 300 es
precision highp float;
uniform vec3 uTarget, uRight, uUp, uBack;
uniform float uDistance, uAspect, uFocal, uTime, uAlpha, uTool, uDpr;
vec4 projectWorld(vec3 p) {
  vec3 q = p-uTarget;
  float d = uDistance-dot(q,uBack);
  return vec4(dot(q,uRight)*uFocal/uAspect, dot(q,uUp)*uFocal, d*1.0003-0.045, d);
}
`;
export const screenVertex = `#version 300 es
precision highp float;
out vec2 uv;
void main() {
  vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  uv=p*2.-1.; gl_Position=vec4(uv,0.,1.);
}`;
export const fragmentHeader = `#version 300 es
precision highp float;
out vec4 ink;
`;
export const rayHeader = `
in vec2 uv;
uniform vec3 uTarget, uRight, uUp, uBack;
uniform float uDistance, uAspect, uFocal, uTime, uAlpha, uTool;
vec3 ray() { return normalize(-uBack*uFocal + uRight*uv.x*uAspect + uUp*uv.y); }
`;
export const noise = `
float hash3(vec3 p) {
  p=fract(p*vec3(.1031,.1030,.0973)); p+=dot(p,p.yxz+33.33);
  return fract((p.x+p.y)*p.z);
}
float noise3(vec3 p) {
  vec3 i=floor(p), f=fract(p); f=f*f*(3.-2.*f);
  vec2 a=vec2(0.,1.);
  return mix(mix(mix(hash3(i+a.xxx),hash3(i+a.yxx),f.x),mix(hash3(i+a.xyx),hash3(i+a.yyx),f.x),f.y),
             mix(mix(hash3(i+a.xxy),hash3(i+a.yxy),f.x),mix(hash3(i+a.xyy),hash3(i+a.yyy),f.x),f.y),f.z);
}
`;

export class Ink {
  private readonly locations = new Map<string, WebGLUniformLocation | null>();
  constructor(readonly gl: WebGL2RenderingContext, readonly program: WebGLProgram) {}
  at(name: string) {
    if (!this.locations.has(name)) this.locations.set(name, this.gl.getUniformLocation(this.program, name));
    return this.locations.get(name) ?? null;
  }
  use(cam: Camera, time: number, alpha: number, tool: number, dpr: number) {
    const g = this.gl;
    g.useProgram(this.program);
    g.uniform3fv(this.at("uTarget"), cam.target);
    g.uniform3fv(this.at("uRight"), cam.right);
    g.uniform3fv(this.at("uUp"), cam.up);
    g.uniform3fv(this.at("uBack"), cam.back);
    g.uniform1f(this.at("uDistance"), cam.distance);
    g.uniform1f(this.at("uFocal"), cam.focal);
    g.uniform1f(this.at("uAspect"), cam.aspect);
    g.uniform1f(this.at("uTime"), time);
    g.uniform1f(this.at("uAlpha"), alpha);
    g.uniform1f(this.at("uTool"), tool);
    g.uniform1f(this.at("uDpr"), dpr);
    g.uniform1f(this.at("uOrthographic"), Number(cam.orthographic === true));
    g.uniform1f(this.at("uClipDepth"), cam.clipDepth ?? cam.distance);
  }
}
export type Draw = (cam: Camera, time: number, alpha: number, tool: number, selected: number, dpr: number) => void;
// One owner per level; an incoming and an outgoing owner coexist only during travel.
export class Resources {
  private readonly cleanup: (() => void)[] = [];
  private readonly programs = new Map<string, Ink>();
  constructor(readonly gl: WebGL2RenderingContext, private readonly library?: Resources) {}
  ink(vertex: string, fragment: string): Ink {
    if (this.library) return this.library.ink(vertex, fragment);
    const key = vertex + fragment;
    const cached = this.programs.get(key);
    if (cached) return cached;
    const gl = this.gl, program = gl.createProgram();
    this.cleanup.push(() => { gl.deleteProgram(program); });
    for (const [kind, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const) {
      const shader = gl.createShader(kind);
      if (!shader) throw new Error("Shader indisponible.");
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
        const info = gl.getShaderInfoLog(shader);
        gl.deleteShader(shader);
        throw new Error(info ?? "Compilation GLSL impossible.");
      }
      gl.attachShader(program, shader);
      gl.deleteShader(shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program) ?? "Échec de liaison GLSL.");
    const result = new Ink(gl, program);
    this.programs.set(key, result);
    return result;
  }
  vao() {
    const value = this.gl.createVertexArray();
    this.cleanup.push(() => { this.gl.deleteVertexArray(value); });
    this.gl.bindVertexArray(value);
    return value;
  }
  buffer(target: number, data: Float32Array<ArrayBuffer> | Uint32Array<ArrayBuffer>) {
    const value = this.gl.createBuffer();
    this.cleanup.push(() => { this.gl.deleteBuffer(value); });
    this.gl.bindBuffer(target, value);
    this.gl.bufferData(target, data, this.gl.STATIC_DRAW);
    return value;
  }
  floatRow(data: Float32Array<ArrayBuffer>) {
    return this.floatTexture(data, Math.max(1, data.length / 4), 1);
  }
  floatTexture(data: Float32Array<ArrayBuffer>, width: number, height: number) {
    const gl = this.gl, texture = gl.createTexture();
    this.cleanup.push(() => { gl.deleteTexture(texture); });
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA32F, width, height, 0,
      gl.RGBA, gl.FLOAT, data.length ? data : new Float32Array(4));
    return texture;
  }
  dispose() {
    this.programs.clear();
    for (const release of this.cleanup.splice(0).reverse()) release();
  }
}

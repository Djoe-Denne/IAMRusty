import { fragmentHeader, noise, type Resources, screenVertex } from "../gpu";
import { seed, type V3 } from "../space";
import type { DiskFrame } from "./disk-frame";
import type { cameraAxes } from "./framing";
import { categoryRgb, type SystemPoint } from "./scene";

export const systemZoom = 32;
export const systemView = { yaw: -.30, pitch: 1.03 };

// Turn relative to the parent galaxy's plane rather than world XY.
export function inDiskFrame(axes: ReturnType<typeof cameraAxes>, frame: DiskFrame) {
  const turn = ([x, y, z]: V3): V3 => [
    x * frame.axis[0] + y * frame.across[0] + z * frame.normal[0],
    x * frame.axis[1] + y * frame.across[1] + z * frame.normal[1],
    x * frame.axis[2] + y * frame.across[2] + z * frame.normal[2],
  ];
  return { right: turn(axes.right), up: turn(axes.up), back: turn(axes.back) };
}

// One opaque pass. The orbital curves are paths in the galaxy's plane; the
// stellar surface is sampled on a sphere, so its features turn with the camera.
const fragment = fragmentHeader + noise + `
in vec2 uv;
uniform vec2 viewport, centre;
uniform float starRadius, phase, energy;
uniform vec3 tint, right, up, back, diskNormal;

float distantLights(vec2 px) {
  vec2 cell=floor(px/32.);
  vec3 key=vec3(cell,phase);
  vec2 site=vec2(hash3(key),hash3(key+7.13))*.82+.09;
  float radius=length((fract(px/32.)-site)*32.);
  float strength=hash3(key+16.8);
  return smoothstep(.47,.99,strength)*exp(-radius*radius*1.9)*.58;
}

vec3 photosphere(vec3 n) {
  vec3 s=right*n.x+up*n.y+back*n.z;
  vec3 p=s+vec3(phase,.37*phase,1.27*phase);
  float field=noise3(p*3.4);
  vec3 flow=vec3(field,noise3(p*3.4+7.7),noise3(p*3.4-3.1));
  float belts=noise3(p*8.+flow*2.7);
  float convection=noise3(p*33.+flow*4.+belts*1.8);
  float fine=noise3(p*77.+flow*2.);
  float lanes=1.-smoothstep(.015,.20,abs(convection-.49));
  float spots=smoothstep(.64,.82,belts)*smoothstep(.46,.72,field);
  float heat=clamp(.24+.54*belts+.32*convection+.23*fine-.22*lanes-.60*spots,0.,1.);
  vec3 ember=mix(vec3(.66,.16,.038),tint*.70,.15);
  vec3 gold=mix(vec3(1.,.64,.20),tint,.21);
  vec3 color=mix(ember,gold,smoothstep(.10,.56,heat));
  color=mix(color,vec3(1.,.96,.79),smoothstep(.48,.91,heat));
  return color*(.57+.43*pow(n.z,.52))*(.88+.12*energy);
}

float corona(vec2 p, float r) {
  float gap=max(0.,r-1.);
  vec2 dir=p/max(r,.001);
  float ray=noise3(vec3(dir*9.5,phase))*.65+noise3(vec3(dir*33.,phase+.7))*.35;
  float stream=exp(-gap*(4.4-1.9*ray))*(.10+.47*pow(ray,3.));
  // Low arches lift off the limb and turn back into it.
  float arch=1.+.21*smoothstep(.50,.73,ray);
  float loops=exp(-abs(r-arch)*94.)*smoothstep(.50,.70,ray)*.42;
  return .72*exp(-gap*24.)+stream+loops;
}

float track(vec2 plane, float flatten, float radius) {
  vec2 q=vec2(plane.x,plane.y/flatten);
  float r=length(q);
  float gradient=length(vec2(q.x,q.y/flatten))/max(.001,r);
  float dist=abs(r-radius)/max(1.,gradient);
  return 1.-smoothstep(.32,1.36,dist);
}

void main() {
  vec2 pixel=uv*viewport*.5-centre;
  vec2 p=pixel/starRadius;
  float r=length(p);
  float stars=distantLights(uv*viewport*.5-centre*.12);
  vec3 sky=mix(vec3(.018,.026,.046),vec3(.049,.044,.067),exp(-r*.53));
  sky+=stars*vec3(.79,.85,1.);
  vec3 fire=mix(vec3(1.,.42,.09),tint,.14);
  if(r<3.6) sky+=fire*corona(p,r)*(.76+.24*energy);

  vec3 normal=vec3(dot(diskNormal,right),dot(diskNormal,up),dot(diskNormal,back));
  vec2 major=length(normal.xy)>.0001 ? normalize(vec2(normal.y,-normal.x)) : vec2(1.,0.);
  vec2 plane=vec2(dot(pixel,major),dot(pixel,vec2(-major.y,major.x)));
  float flatten=max(abs(normal.z),.006);
  float front=.5-.5*clamp(plane.y/(max(flatten,.08)*starRadius*2.6),-1.,1.)*sign(normal.z);
  float inner=track(plane,flatten,starRadius*1.60);
  float middle=track(plane,flatten,starRadius*2.33);
  float outer=track(plane,flatten,starRadius*3.12);
  vec3 orbits=inner*vec3(.70,.56,.40)+middle*vec3(.54,.65,.76)+outer*vec3(.49,.57,.72);
  sky+=orbits*(.55+.45*front);

  float edge=clamp((1.-r)*starRadius+.5,0.,1.);
  if(edge>0.) {
    vec3 n=vec3(p,sqrt(max(0.,1.-r*r)));
    sky=mix(sky,photosphere(n),edge);
  }
  ink=vec4(sky,1.);
}`;

export function stellarSystem(resources: Resources) {
  const gl = resources.gl, program = resources.ink(screenVertex, fragment), vao = resources.vao();
  return {
    select(project: SystemPoint, normal: V3, strength: number) {
      gl.useProgram(program.program);
      gl.uniform3fv(program.at("tint"), categoryRgb(project.category));
      gl.uniform3fv(program.at("diskNormal"), normal);
      gl.uniform1f(program.at("phase"), (seed(project.id) % 65521) / 4096);
      gl.uniform1f(program.at("energy"), strength);
    },
    draw(width: number, height: number, x: number, y: number, radius: number, axes: ReturnType<typeof cameraAxes>) {
      gl.useProgram(program.program);
      gl.bindVertexArray(vao);
      gl.uniform2f(program.at("viewport"), width, height);
      gl.uniform2f(program.at("centre"), x - width / 2, height / 2 - y);
      gl.uniform1f(program.at("starRadius"), radius);
      gl.uniform3fv(program.at("right"), axes.right);
      gl.uniform3fv(program.at("up"), axes.up);
      gl.uniform3fv(program.at("back"), axes.back);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },
  };
}

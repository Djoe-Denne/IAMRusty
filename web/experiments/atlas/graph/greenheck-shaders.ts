// WebGL2 port of dgreenheck/webgpu-galaxy's galaxy.js (MIT, 2025).
// Source revision and license: ../public/greenheck-license.txt.
import { diskProfileGLSL } from "../continuous/disk-profile";
import { worldVertex } from "../continuous/projection";
import { fragmentHeader } from "../gpu";

const particle = worldVertex + diskProfileGLSL + `
uniform vec3 uCenter;
uniform mat3 uDiskFrame;
uniform float uRadius, uPhase, uPixelRadius, uLuminosity;
const float tau=6.28318;

// Greenheck's TSL hash is also responsible for the knots along the arms.
float randomAt(float seed) {
  float p=fract(seed*.1031), h=p+19.19;
  return fract(h*(h+47.43)*p);
}
void spiral(float id, float radialPower, float thickness, out float r, out float sparsity) {
  r=pow(randomAt(id+1.),radialPower);
  float arm=floor(randomAt(id+2.)*2.);
  float angleOffset=(randomAt(id+3.)-.5)*1.8;
  float radiusOffset=(randomAt(id+4.)-.5)*2.25;
  float angle=arm*tau*.5+r*1.75*tau+angleOffset;
  float signedRadius=r+radiusOffset/13.;
  float rr=abs(signedRadius);
  // A fixed instant of the demo's differential rotation, shared by gas and
  // stars. Orbiting the map or pausing on a project never advances this clock.
  angle-=1.2/(1.+1.3*rr);
  // The graph uses the same warped vertical envelope for matter and projects.
  float height=diskWarp(rr,angle,uPhase)+(2.*randomAt(id+5.)-1.)*diskHeight(rr,stellarRim)*thickness;
  float azimuth=angle+diskRotation(uPhase);
  vec3 local=vec3(cos(azimuth)*signedRadius,sin(azimuth)*signedRadius,height);
  gl_Position=projectWorld(uCenter+uDiskFrame*local*uRadius);
  sparsity=min(1.,.5*(abs(radiusOffset)/1.135+abs(angleOffset)/.91));
}
`;

export const starVertex = particle + `
uniform float uSampleArea;
out vec3 light;
void main() {
  // A stable permutation samples the whole population even at distant LOD.
  float id=float((gl_VertexID%1000)*1000+gl_VertexID/1000)+floor(uPhase*997.);
  float r,sparsity;
  spiral(id,.5,1.,r,sparsity);
  // Keep the emitted area of all represented stars at distant detail levels;
  // a subpixel star must neither disappear nor become a full-bright pixel.
  float diameter=uPixelRadius*(.06/13.)*sqrt(uSampleArea);
  gl_PointSize=max(1.,diameter);
  float coverage=min(1.,diameter*diameter);
  vec3 dense=vec3(.00913,.23455,1.), sparse=vec3(1.,.44520,.25415);
  light=mix(dense,sparse,sparsity)*(.3*uLuminosity*uAlpha*coverage);
}`;

export const starFragment = fragmentHeader + `
in vec3 light;
void main() {
  float d=length(gl_PointCoord*2.-1.);
  float circle=(1.-smoothstep(0.,1.,d))*(1.-smoothstep(.3,1.,d));
  ink=vec4(light*circle,0.);
}`;

export const cloudVertex = particle + `
out vec2 rotation;
out vec3 light;
void main() {
  float id=float(gl_VertexID)+10000.+floor(uPhase*997.);
  float r,sparsity;
  spiral(id,.7,.88,r,sparsity);
  float size=(randomAt(id+6.)*.5+.7)*(1.-r*.5);
  float turn=randomAt(id+7.)*tau;
  rotation=vec2(cos(turn),sin(turn));
  gl_PointSize=max(1.,uPixelRadius*(3./13.)*size);
  light=vec3(1.,.7011,.6172)*(1.-.3*r)*(.02*uAlpha*uLuminosity);
}`;

export const cloudFragment = fragmentHeader + `
uniform sampler2D uCloudMap;
in vec2 rotation;
in vec3 light;
void main() {
  vec2 p=gl_PointCoord-.5;
  vec2 uv=vec2(dot(p,rotation),dot(p,vec2(-rotation.y,rotation.x)))+.5;
  ink=vec4(light*texture(uCloudMap,uv).a,0.);
}`;

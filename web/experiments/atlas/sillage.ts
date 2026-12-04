import { shared } from "./catalogue";
import { fragmentHeader, noise, rayHeader, Resources, screenVertex, vertexHeader, type Draw } from "./gpu";
import type { Field } from "./space";

const disk = `
uniform vec3 uCenter;
uniform float uRadius, uPhase, uActivity, uSelected;
mat3 diskFrame() {
  float a=uPhase*.74, b=.16+.64*sin(uPhase*1.7);
  vec3 x=vec3(cos(a),0.,sin(a)), n=vec3(-sin(a),0.,cos(a));
  return mat3(x, vec3(0.,cos(b),0.)-n*sin(b), n*cos(b)+vec3(0.,sin(b),0.));
}
float turn(float r) { return uPhase + 4.8*sqrt(r+.04) - uTime*(.007+.013*uActivity)/(r+.33); }
`;
const dust = fragmentHeader + rayHeader + disk + noise + `
void main() {
  mat3 basis=transpose(diskFrame());
  vec3 ro=basis*(uTarget+uBack*uDistance-uCenter)/uRadius;
  vec3 rd=basis*ray();
  float b=dot(ro,rd), h=b*b-dot(ro,ro)+1.85;
  if(h<=0.) discard;
  float nearT=max(0.,-b-sqrt(h)), farT=-b+sqrt(h);
  if(farT<=nearT) discard;
  float stepSize=(farT-nearT)/32., trans=1.;
  float t=nearT+stepSize*(.35+.3*hash3(vec3(floor(gl_FragCoord.xy),.5)));
  vec3 light=vec3(0.);
  for(int j=0;j<32;j++,t+=stepSize) {
    vec3 p=ro+t*rd; float r=length(p.xz);
    float angle=atan(p.z,p.x);
    float arch=angle-turn(r);
    float w=.036*sin(2.*angle+r*3.+uPhase)*r;
    float height=abs(p.y-w)/(.072+.12*exp(-5.*r));
    if(height>3.9 || r>1.3) continue;
    vec3 q=p*4.6+vec3(uPhase,0.,0.);
    float cloud=.66*noise3(q+1.6*noise3(q*1.7))+.34*noise3(q*3.8);
    float arm=pow(.5+.5*cos(arch*2.+3.3*(cloud-.5)),3.);
    float density=exp(-height*height*.85)*exp(-r*1.8)*(1.-smoothstep(.85,1.3,r));
    float smoke=density*(.2+1.6*arm)*smoothstep(.19,.85,cloud);
    float core=exp(-r*r*39.-abs(p.y)*10.);
    vec3 cold=mix(vec3(.11,.29,.45),vec3(.39,.55,.66),cloud);
    vec3 ember=mix(vec3(.61,.20,.10),vec3(1.0,.62,.34),cloud);
    vec3 pigment=mix(cold,ember,smoothstep(.72,.99,1.-r+.14*sin(uPhase)+cloud*.31));
    light+=trans*stepSize*(smoke*pigment*7.7 + core*vec3(1.,.62,.31)*3.1);
    trans*=exp(-stepSize*(smoke*.9+density*pow(1.-cloud,4.)*24.));
  }
  ink=vec4((1.-exp(-light*1.65))*(1.+.12*uSelected)*uAlpha,0.);
}`;

const starVertex = vertexHeader + disk + `
out vec3 vColor; out float vBright;
float rnd(uint x) {
  x^=x>>16; x*=2246822519u; x^=x>>13; x*=3266489917u; x^=x>>16;
  return float(x)/4294967296.;
}
void main() {
  uint id=uint(gl_VertexID)*11u+uint(uPhase*991.);
  float p=rnd(id+1u),r=.012+pow(p,1.28)*1.24;
  float scatter=(rnd(id+2u)+rnd(id+3u)-1.)*(.92+.84*r);
  float angle=turn(r)+3.141593*floor(2.*rnd(id+4u))+scatter;
  if(rnd(id+5u)<.20) angle=rnd(id+6u)*6.28318;
  float z=(rnd(id+7u)+rnd(id+8u)-1.)*(.085+.15*exp(-5.*r));
  vec3 p3=vec3(cos(angle)*r,z+.036*sin(2.*angle+r*3.+uPhase)*r,sin(angle)*r);
  gl_Position=projectWorld(uCenter+diskFrame()*p3*uRadius);
  float rare=pow(rnd(id+9u),17.);
  gl_PointSize=clamp((.9+rare*3.2)*uDpr*6.2/gl_Position.w,.8,11.);
  vBright=(.086+.31*rnd(id)+rare*.72)*uAlpha;
  vColor=mix(vec3(.35,.68,.87),vec3(1.,.78,.53),clamp(1.06-r+.25*rnd(id),0.,1.));
}`;
const stars = fragmentHeader + `
in vec3 vColor; in float vBright;
void main() {
  vec2 p=gl_PointCoord*2.-1.; float d=dot(p,p);
  if(d>1.) discard;
  ink=vec4(vColor*exp(-3.2*d)*vBright,0.);
}`;
const threadVertex = vertexHeader + `
uniform vec3 uStart, uEnd;
uniform float uWeight, uActive;
out float vLight;
void main() {
  float t=float(gl_VertexID)/127., i=float(gl_InstanceID);
  float a=sin(3.141593*t), phi=i*2.39996;
  vec3 chord=uEnd-uStart;
  vec3 side=normalize(cross(chord,vec3(0.,1.,0.)));
  float spread=.065+uWeight*.027;
  vec3 p=mix(uStart,uEnd,t)+side*a*(.33+.32*sin(6.28*t+uStart.x)+spread*cos(phi+t*5.));
  p.y+=a*(.31+.28*sin(6.28*t+uEnd.z)+spread*sin(phi+t*7.));
  gl_Position=projectWorld(p);
  float pulse=pow(.5+.5*cos(17.*t-uTime*(.27+.11*uWeight)+phi*.14),8.);
  vLight=(.025+.055*pulse+.060*uActive)*(.35+.65*a)*uAlpha;
}`;
const threadFragment = fragmentHeader + `in float vLight;
void main(){ink=vec4(vec3(.62,.80,.85)*vLight,0.);}`;

const orbitVertex = vertexHeader + disk + `
uniform float uCount, uGrains;
out float vGrain;
void main() {
  float phase=float(gl_VertexID)/uCount*6.283185+uPhase;
  vec3 p=vec3(1.05*cos(phase)-.13,.14*sin(phase)+.055,.79*sin(phase));
  gl_Position=projectWorld(uCenter+diskFrame()*p*uRadius);
  gl_PointSize=3.5*uDpr; vGrain=uGrains;
}`;
const orbitFragment = fragmentHeader + `in float vGrain; uniform float uAlpha;
void main() {
  float light=.18;
  if(vGrain>.5) {vec2 p=gl_PointCoord*2.-1.; if(dot(p,p)>1.) discard; light=.88;}
  ink=vec4(vec3(.98,.64,.34)*light*uAlpha,0.);
}`;

export function sillage(res: Resources, field: Field): Draw {
  const gl = res.gl;
  const gas = res.ink(screenVertex, dust);
  const grain = res.ink(starVertex, stars);
  const thread = res.ink(threadVertex, threadFragment);
  const orbit = field.node.kind === "project" ? res.ink(orbitVertex, orbitFragment) : null;
  const edges = field.anchors.flatMap((a, i) => field.anchors.slice(i + 1).flatMap((b, k) => {
    const weight = shared(a.node, b.node).length;
    return weight ? [{ a, b, i, j: i + k + 1, weight }] : [];
  }));
  return (cam, time, alpha, tool, selected, dpr) => {
    gl.disable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    thread.use(cam, time, alpha, tool, dpr);
    for (const edge of edges) {
      gl.uniform3fv(thread.at("uStart"), edge.a.pos);
      gl.uniform3fv(thread.at("uEnd"), edge.b.pos);
      gl.uniform1f(thread.at("uWeight"), edge.weight);
      gl.uniform1f(thread.at("uActive"), Number(edge.i === selected || edge.j === selected));
      gl.drawArraysInstanced(gl.LINE_STRIP, 0, 128, 9 + 3 * edge.weight);
    }
    for (const ink of [gas, grain]) {
      ink.use(cam, time, alpha, tool, dpr);
      field.anchors.forEach((a, i) => {
        gl.uniform3fv(ink.at("uCenter"), a.pos);
        gl.uniform1f(ink.at("uRadius"), a.radius);
        gl.uniform1f(ink.at("uPhase"), a.phase);
        gl.uniform1f(ink.at("uActivity"), a.activity);
        gl.uniform1f(ink.at("uSelected"), Number(i === selected));
        if (ink === gas) gl.drawArrays(gl.TRIANGLES, 0, 3);
        else gl.drawArrays(gl.POINTS, 0, 2300 + 1300 * a.node.projects);
      });
    }
    const specimen = field.anchors[0];
    if (orbit && specimen) {
      orbit.use(cam, time, alpha, tool, dpr);
      gl.uniform3fv(orbit.at("uCenter"), specimen.pos);
      gl.uniform1f(orbit.at("uPhase"), specimen.phase);
      gl.uniform1f(orbit.at("uRadius"), specimen.radius);
      gl.uniform1f(orbit.at("uCount"), 256);
      gl.uniform1f(orbit.at("uGrains"), 0);
      gl.drawArrays(gl.LINE_LOOP, 0, 256);
      gl.uniform1f(orbit.at("uCount"), specimen.node.observations);
      gl.uniform1f(orbit.at("uGrains"), 1);
      gl.drawArrays(gl.POINTS, 0, specimen.node.observations);
    }
  };
}

import { fragmentHeader, Resources, vertexHeader, type Draw } from "./gpu";
import type { Field } from "./space";

// Draw a family of continuous threads, not a row of individual point sprites.
// Each strand meets its siblings at the right selvage (the selectable landmark).
const vertex = vertexHeader + `
uniform vec3 uEnd;
uniform float uPhase,uActivity,uBand,uBands,uThreads,uSelected;
out float vSilk,vThread,vPulse,vFace;
void main() {
  float s=float(gl_VertexID)/191., v=(float(gl_InstanceID)+.5)/uThreads;
  float band=uBands>1.?uBand/(uBands-1.):.5;
  float arch=sin(s*3.141593), wing=pow(arch,.72);
  float phase=uPhase*.43+band*2.1;
  float twist=(s*1.98+band*.80+.15*sin(s*7.+phase))*6.28318;
  float beating=sin(uTime*(.31+.53*uActivity)+s*8.+phase);
  float tension=.23+.77*exp(-9.*abs(uTool-band));
  float spread=(v-.5)*wing*(1.12+.46*sin(s*7.+phase))*(1.+tension*.28);
  vec3 start=vec3(-3.85+.22*cos(phase),.62-.75*band,-.05+.71*band);
  vec3 p=mix(start,uEnd,s);
  p.y+=wing*(.69*sin(twist*.72+phase)+.31*cos(s*5.-3.*band)+.13*tension*beating);
  p.z+=wing*(.86*cos(twist*.61-phase)+.33*sin(s*8.+2.*band));
  p.y+=spread*(sin(twist)+.32*sin(v*8.+s*5.));
  p.z+=spread*(cos(twist)*1.46+.33*cos(v*5.-s*6.));
  p.x+=wing*(.49*cos(twist*.69+phase)+spread*.55);
  gl_Position=projectWorld(p);
  vFace=.5+.5*sin(twist+v*3.4);
  vThread=v; vSilk=(.17+.25*tension+.17*uSelected)*uAlpha;
  vPulse=pow(.5+.5*cos(15.*s-uTime*(.36+.7*uActivity)-v*2.+phase),10.);
}`;
const fragment = fragmentHeader + `
in float vSilk,vThread,vPulse,vFace;
void main() {
  vec3 pewter=vec3(.36,.54,.60), pearl=vec3(.95,.83,.68), madder=vec3(.89,.27,.25);
  vec3 dye=mix(pewter,pearl,smoothstep(.12,.89,vFace));
  float band=smoothstep(.65,.74,vThread)*(1.-smoothstep(.82,.94,vThread));
  dye=mix(dye,madder,band*.92);
  ink=vec4(dye*vSilk*(.59+.60*vFace+.75*vPulse),0.);
}`;
export function contrepoint(res: Resources, field: Field): Draw {
  const gl = res.gl, ink = res.ink(vertex, fragment);
  return (cam, time, alpha, tool, selected, dpr) => {
    ink.use(cam, time, alpha, tool, dpr);
    gl.disable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    gl.uniform1f(ink.at("uBands"), field.anchors.length);
    field.anchors.forEach((anchor, index) => {
      const count = 48 + 11 * anchor.node.projects;
      gl.uniform3fv(ink.at("uEnd"), anchor.pos);
      gl.uniform1f(ink.at("uThreads"), count);
      gl.uniform1f(ink.at("uActivity"), anchor.activity);
      gl.uniform1f(ink.at("uPhase"), anchor.phase);
      gl.uniform1f(ink.at("uBand"), index);
      gl.uniform1f(ink.at("uSelected"), Number(index === selected));
      gl.drawArraysInstanced(gl.LINE_STRIP, 0, 192, count);
    });
  };
}

import { fragmentHeader, screenVertex, type Resources } from "../gpu";

// Bloom only the galaxy light. Project stars, their focus rings and the web
// are drawn to the normal framebuffer and never brighten a neighbouring label.
const bloom = fragmentHeader + `
in vec2 uv;
uniform sampler2D uLight;
vec3 bright(vec2 p,float level) {
  vec3 c=textureLod(uLight,p,level).rgb;
  float l=dot(c,vec3(.2126,.7152,.0722));
  return c*smoothstep(.1,.2,l);
}
void main() {
  vec2 p=uv*.5+.5;
  vec3 radiance=textureLod(uLight,p,0.).rgb;
  radiance+=.2*(.55*bright(p,2.)+.30*bright(p,3.)+.15*bright(p,4.));
  vec3 mapped=radiance/(1.+radiance);
  vec3 srgb=mix(12.92*mapped,1.055*pow(mapped,vec3(1./2.4))-.055,step(vec3(.0031308),mapped));
  ink=vec4(srgb,0.);
}`;

export function galaxyBloom(res: Resources, signal: AbortSignal) {
  const gl = res.gl, shader = res.ink(screenVertex, bloom);
  const texture = gl.createTexture(), buffer = gl.createFramebuffer();
  signal.addEventListener("abort", () => { gl.deleteFramebuffer(buffer); gl.deleteTexture(texture); }, { once: true });
  let hdr = Boolean(gl.getExtension("EXT_color_buffer_float"));
  let width = 0, height = 0;
  const clear = new Float32Array(4);
  function allocate() {
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, hdr ? gl.RGBA16F : gl.RGBA8, width, height, 0, gl.RGBA, hdr ? gl.HALF_FLOAT : gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
  }
  function begin() {
    gl.bindFramebuffer(gl.FRAMEBUFFER, buffer);
    if (width !== gl.drawingBufferWidth || height !== gl.drawingBufferHeight) {
      width = gl.drawingBufferWidth; height = gl.drawingBufferHeight;
      allocate();
      if (hdr && gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
        hdr = false;
        allocate();
      }
    }
    gl.clearBufferfv(gl.COLOR, 0, clear);
  }
  function composite() {
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.useProgram(shader.program);
    gl.uniform1i(shader.at("uLight"), 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
  return { begin, composite };
}

const size = 32;

function hash(x: number, y: number, z: number, salt: number) {
  const h = Math.imul(x + salt, 374761393) ^ Math.imul(y, 668265263) ^ Math.imul(z, 1274126177);
  return ((Math.imul(h ^ (h >>> 13), 1274126177) ^ (h >>> 7)) >>> 0) / 4294967296;
}

const mix = (a: number, b: number, t: number) => a + (b - a) * t;
const ease = (t: number) => t * t * (3 - 2 * t);

function noise(x: number, y: number, z: number, period: number, salt: number) {
  const i = Math.floor(x), j = Math.floor(y), k = Math.floor(z);
  const a = ease(x - i), b = ease(y - j), c = ease(z - k), mask = period - 1;
  const sample = (dx: number, dy: number, dz: number) => hash((i + dx) & mask, (j + dy) & mask, (k + dz) & mask, salt);
  const row = (dy: number, dz: number) => mix(sample(0, dy, dz), sample(1, dy, dz), a);
  return mix(mix(row(0, 0), row(1, 0), b), mix(row(0, 1), row(1, 1), b), c);
}

function buildTile() {
  const pixels = new Uint8Array(size ** 3 * 4);
  let at = 0;
  for (let z = 0; z < size; z++) for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const u = x / size, v = y / size, w = z / size;
    const band = (period: number, salt: number) => noise(u * period, v * period, w * period, period, salt);
    pixels[at++] = Math.round(255 * (.68 * band(8, 41) + .32 * band(16, 11)));
    pixels[at++] = Math.round(255 * band(8, 157));
    pixels[at++] = Math.round(255 * band(4, 223));
    pixels[at++] = Math.round(255 * (.64 * band(8, 51) + .36 * band(16, 173)));
  }
  return pixels;
}

let noiseTile: Uint8Array<ArrayBuffer> | undefined;
export function dustDetail(gl: WebGL2RenderingContext) {
  noiseTile ??= buildTile();
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_3D, texture);
  gl.texImage3D(gl.TEXTURE_3D, 0, gl.RGBA8, size, size, size, 0, gl.RGBA, gl.UNSIGNED_BYTE, noiseTile);
  gl.texParameteri(gl.TEXTURE_3D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_3D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  return texture;
}

import { hmac } from 'k6/crypto';

// RFC 6238, the fixed SHA-1/6-digit/30-second provisioning profile. Secrets
// and codes remain in VU memory only; never in checks, names or summaries.
export function codeAt(secret, step) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  const key = new Uint8Array(20);
  let accumulator = 0;
  let bits = 0;
  let index = 0;
  for (const character of secret) {
    accumulator = (accumulator << 5) | alphabet.indexOf(character);
    bits += 5;
    if (bits >= 8) { bits -= 8; key[index++] = (accumulator >>> bits) & 255; }
  }
  const counter = new Uint8Array(8);
  for (let i = 7; i >= 0; i--) { counter[i] = step % 256; step = Math.floor(step / 256); }
  const digest = new Uint8Array(hmac('sha1', key.buffer, counter.buffer, 'binary'));
  const offset = digest[19] & 15;
  const binary = ((digest[offset] & 127) * 16777216) + (digest[offset + 1] << 16)
    + (digest[offset + 2] << 8) + digest[offset + 3];
  return String(binary % 1000000).padStart(6, '0');
}

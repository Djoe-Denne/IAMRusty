import encoding from 'k6/encoding';

// PKCE verifiers and compact JWS signing inputs use ASCII.
export function asciiBytes(input) {
  const bytes = new Uint8Array(input.length);
  for (let i = 0; i < input.length; i++) {
    const code = input.charCodeAt(i);
    if (code > 127) throw new Error('BROWSER_NON_ASCII_INPUT');
    bytes[i] = code;
  }
  return bytes.buffer;
}

export async function browserPublicJwk(publicKey) {
  // k6 2.3.0's JWK export drops leading zeroes. The uncompressed P-256
  // point keeps both coordinates at the 32 bytes required by RFC 7518.
  const point = new Uint8Array(await crypto.subtle.exportKey('raw', publicKey));
  if (point.length !== 65 || point[0] !== 4) throw new Error('BROWSER_PUBLIC_POINT_INVALID');
  return {
    kty: 'EC', crv: 'P-256',
    x: encoding.b64encode(point.slice(1, 33).buffer, 'rawurl'),
    y: encoding.b64encode(point.slice(33).buffer, 'rawurl'),
  };
}

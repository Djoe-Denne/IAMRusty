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

function der(tag, value) {
  const size = value.length;
  if (size > 65535) throw new Error('BROWSER_RSA_DER_LENGTH');
  const length = size < 128 ? [size]
    : size < 256 ? [0x81, size]
      : [0x82, Math.trunc(size / 256), size % 256];
  return [tag, ...length, ...value];
}

function rsaInteger(encoded) {
  if (typeof encoded !== 'string' || encoded.length > 16384 || !/^[A-Za-z0-9_-]+$/.test(encoded)) {
    throw new Error('BROWSER_RSA_KEY_FIELD');
  }
  const bytes = new Uint8Array(encoding.b64decode(encoded, 'rawurl'));
  if (bytes.length === 0 || bytes[0] === 0) throw new Error('BROWSER_RSA_KEY_INTEGER');
  const value = bytes[0] < 128 ? bytes : [0, ...bytes];
  return der(0x02, value);
}

export function rsaPublicSpki(key) {
  // k6 2.3.0 imports an RSA JWK as an rsa.PublicKey value, but verify
  // requires a pointer. SPKI import preserves n and e and returns the
  // representation accepted by the pinned verifier.
  // AlgorithmIdentifier: rsaEncryption (1.2.840.113549.1.1.1), NULL.
  const identifier = [0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86,
    0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
  const publicKey = der(0x30, [...rsaInteger(key.n), ...rsaInteger(key.e)]);
  const keyBits = der(0x03, [0, ...publicKey]);
  return new Uint8Array(der(0x30, [...identifier, ...keyBits])).buffer;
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

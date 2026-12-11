// Chromium transport, with the signing key retained only in this k6 VU.
// No platform access token and no injected authenticated browser fixture.
import encoding from 'k6/encoding';

export function safeBody(value) {
  if (value === null || typeof value !== 'object') return true;
  return Object.entries(value).every(([key, child]) =>
    !/^(?:access_token|refresh_token|id_token|authorization|token|preparation_token|registration_token)$/i.test(key)
    && safeBody(child));
}

export function header(headers, name) {
  const key = Object.keys(headers).find((candidate) => candidate.toLowerCase() === name.toLowerCase());
  return key === undefined ? undefined : headers[key];
}

export function authorization(url, provider, callback) {
  if (typeof url !== 'string' || !url.startsWith(provider + '?') || url.includes('#')) return false;
  const params = Object.create(null);
  try {
    for (const field of url.slice(provider.length + 1).split('&')) {
      const equal = field.indexOf('=');
      if (equal < 1) return false;
      const key = decodeURIComponent(field.slice(0, equal).replace(/\+/g, ' '));
      if (Object.prototype.hasOwnProperty.call(params, key)) return false;
      params[key] = decodeURIComponent(field.slice(equal + 1).replace(/\+/g, ' '));
    }
  } catch { return false; }
  return params.response_type === 'code' && Boolean(params.client_id) && Boolean(params.state)
    && params.redirect_uri === callback && params.code_challenge_method === 'S256'
    && /^[A-Za-z0-9_-]{43}$/.test(params.code_challenge)
    && !Object.prototype.hasOwnProperty.call(params, 'fixture_account');
}

export async function browserOAuth(page, origin) {
  const keys = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
  const exported = await crypto.subtle.exportKey('jwk', keys.publicKey);
  const jwk = { kty: exported.kty, crv: exported.crv, x: exported.x, y: exported.y };
  async function send(path, body, proof, method = 'POST') {
    // k6 serializes a present undefined property as null across page.evaluate.
    const request = { url: origin + path, proof, method, ...(body === undefined ? {} : { body }) };
    return page.evaluate(async ({ url, body, proof, method }) => {
      const response = await fetch(url, {
        method, credentials: 'same-origin', redirect: 'error',
        headers: { 'Content-Type': 'application/json', ...(proof ? { DPoP: proof } : {}) },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      let value = null, isJSON = false;
      try { value = await response.json(); isJSON = true; } catch { /* 204 is intentionally empty. */ }
      return { status: response.status, body: value,
        isJSON, contentType: response.headers.get('content-type') || '',
        principalHeaders: Array.from(response.headers.keys()).some((name) => name.startsWith('x-principal-')),
        noStore: /(?:^|,)\s*no-store\s*(?:,|$)/i.test(response.headers.get('cache-control') || '') };
    }, request);
  }
  async function signed(operation, route, body = {}, pending = true, method = 'POST') {
    const starts = ['github_start', 'github_signup_start'].includes(operation);
    const challenge = await send(`/iam/api/browser/${pending ? 'challenge' : 'session-challenge'}`,
      { operation, ...(starts ? { public_jwk: jwk } : {}) });
    const value = challenge.body;
    if (challenge.status !== 200 || !challenge.noStore || !safeBody(value)
        || typeof value?.nonce !== 'string' || !value.nonce.length
        || typeof value.key_id !== 'string' || !value.key_id.length
        || !Number.isInteger(value.expires_in) || value.expires_in < 1 || value.expires_in > 60) {
      throw new Error('BROWSER_OAUTH_CHALLENGE_FAILED');
    }
    const part = (item) => encoding.b64encode(JSON.stringify(item), 'rawurl');
    const path = '/iam/api/browser/' + route;
    const unsigned = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk })}.${part({
      htm: method, htu: origin + path, iat: Math.floor(Date.now() / 1000),
      jti: crypto.randomUUID(), nonce: value.nonce,
    })}`;
    const bytes = new Uint8Array(Array.from(unsigned, (character) => character.charCodeAt(0)));
    const signature = await crypto.subtle.sign(
      { name: 'ECDSA', hash: 'SHA-256' }, keys.privateKey, bytes);
    if (signature.byteLength !== 64) throw new Error('BROWSER_OAUTH_SIGNATURE_FAILED');
    return send(path, method === 'GET' ? undefined : body,
      `${unsigned}.${encoding.b64encode(signature, 'rawurl')}`, method);
  }
  return { signed, send };
}

// Chromium transport, with the signing key retained only in this k6 VU.
// No platform access token and no injected authenticated browser fixture.
import encoding from 'k6/encoding';
import { browserPublicJwk } from './browser-key.js';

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

// Exercise the browser's front channel only. Do not synthesize a callback,
// read an assertion, or use an unrelated transport failure as a witness.
export async function observeProviderInterruption(page, origin, protocol, reason) {
  const provider = {
    saml: /^https:\/\/localhost:18447\/simplesaml\/[^?#]+\?(?:[^#]*&)?SAMLRequest=/,
    oidc: /^https:\/\/work-dex\.aiforall-local-full\.svc\.cluster\.local:18449\/dex\/auth\?/,
  }[protocol];
  const expected = { aborted: 'net::ERR_ABORTED', addressunreachable: 'net::ERR_ADDRESS_UNREACHABLE' }[reason];
  if (!(provider instanceof RegExp) || typeof expected !== 'string') throw new Error('UNSUPPORTED_INTERRUPTION');
  const navigation = req => req.method() === 'GET' && req.isNavigationRequest() && provider.test(req.url());
  let started = 0;
  let interrupted = 0;
  let failed = 0;
  let invalid = false;
  page.on('response', res => {
    if (res.url() === `${origin}/iam/api/browser/enterprise/start` && res.request().method() === 'POST') {
      started++;
      if (res.status() !== 200) invalid = true;
    }
  });
  page.on('request', req => {
    if (req.url().startsWith(`${origin}/iam/api/auth/`) || req.url() === `${origin}/iam/api/browser/complete`) {
      invalid = true;
    }
  });
  page.on('requestfailed', req => {
    if (!navigation(req)) return;
    failed++;
    if (req.failure()?.errorText !== expected) invalid = true;
  });
  await page.route(provider, async route => {
    if (!navigation(route.request())) invalid = true;
    await route.abort(reason);
    interrupted++;
  });
  return () => !invalid && started === 1 && interrupted === 1 && failed === 1;
}

// A confirmed logout leaves the old reference inert. Cookie absence alone
// cannot prove that the edge would reject a fresh account challenge.
export async function confirmedBrowserLogout(page, context, origin, receipt) {
  if (receipt.status !== 204 || !receipt.private) return false;
  const refs = (await context.cookies()).filter(cookie => cookie.name === '__Host-oodhive_session');
  if (refs.length !== 1 || !refs[0].httpOnly || !refs[0].secure || refs[0].path !== '/') return false;
  return page.evaluate(async expected => {
    if (location.origin !== expected) return false;
    const response = await fetch('/iam/api/browser/session-challenge', {
      method: 'POST', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ operation: 'account' }),
    });
    if (response.status !== 403 || !/(?:^|,)\s*no-store\s*(?:,|$)/i.test(response.headers.get('cache-control') || '')
        || /json/i.test(response.headers.get('content-type') || '')
        || Array.from(response.headers.keys()).some(name => name.startsWith('x-principal-'))) return false;
    const text = await response.text();
    try { JSON.parse(text); return false; } catch { return true; }
  }, origin);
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

// Challenge issuance and protected requests can both share the reserved IAM
// fallback lane (25 ms minimum). Match browser-session.js's 50 ms spacing on
// established-session operations even on a fast runner.
const CHECK_SPACING_MS = 50;
let nextEstablishedAt = 0;

function pause(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function spacedEstablished(action) {
  const remaining = nextEstablishedAt - Date.now();
  if (remaining > 0) await pause(Math.min(remaining, CHECK_SPACING_MS));
  try {
    return await action();
  } finally {
    nextEstablishedAt = Date.now() + CHECK_SPACING_MS;
  }
}

export async function browserOAuth(page, origin) {
  const keys = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
  const jwk = await browserPublicJwk(keys.publicKey);
  async function send(path, body, proof, method = 'POST', rawBody = undefined) {
    // k6 serializes a present undefined property as null across page.evaluate.
    const request = {
      url: origin + path, proof, method,
      ...(body === undefined ? {} : { body }),
      ...(rawBody === undefined ? {} : { rawBody }),
    };
    return page.evaluate(async ({ url, body, rawBody, proof, method }) => {
      const encoded = rawBody !== undefined ? rawBody : (body === undefined ? undefined : JSON.stringify(body));
      const response = await fetch(url, {
        method, credentials: 'same-origin', redirect: 'error',
        headers: { 'Content-Type': 'application/json', ...(proof ? { DPoP: proof } : {}) },
        ...(encoded === undefined ? {} : { body: encoded }),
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
    const issue = () => send(`/iam/api/browser/${pending ? 'challenge' : 'session-challenge'}`,
      { operation, ...(starts ? { public_jwk: jwk } : {}) });
    const challenge = pending ? await issue() : await spacedEstablished(issue);
    const value = challenge.body;
    if (challenge.status !== 200 || !challenge.noStore || !safeBody(value)
        || typeof value?.nonce !== 'string' || !value.nonce.length
        || typeof value.key_id !== 'string' || !value.key_id.length
        || !Number.isInteger(value.expires_in) || value.expires_in < 1 || value.expires_in > 60) {
      throw new Error('BROWSER_OAUTH_CHALLENGE_FAILED');
    }
    const part = (item) => encoding.b64encode(JSON.stringify(item), 'rawurl');
    const path = '/iam/api/browser/' + route;
    const claims = {
      htm: method, htu: origin + path, iat: Math.floor(Date.now() / 1000),
      jti: crypto.randomUUID(), nonce: value.nonce,
    };
    const serialized = (method === 'GET' || body === undefined) ? undefined : JSON.stringify(body);
    if (['POST', 'PUT', 'PATCH', 'DELETE'].includes(method)) {
      const text = serialized ?? '';
      const out = [];
      for (let i = 0; i < text.length; i += 1) {
        let code = text.charCodeAt(i);
        if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
          const low = text.charCodeAt(i + 1);
          if (low >= 0xdc00 && low <= 0xdfff) {
            code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
            i += 1;
          }
        }
        if (code < 0x80) out.push(code);
        else if (code < 0x800) out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
        else if (code < 0x10000) {
          out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
        } else {
          out.push(
            0xf0 | (code >> 18),
            0x80 | ((code >> 12) & 0x3f),
            0x80 | ((code >> 6) & 0x3f),
            0x80 | (code & 0x3f),
          );
        }
      }
      const digest = await crypto.subtle.digest('SHA-256', new Uint8Array(out));
      claims.payload_hash = encoding.b64encode(digest, 'rawurl');
    }
    const unsigned = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk })}.${part(claims)}`;
    const bytes = new Uint8Array(Array.from(unsigned, (character) => character.charCodeAt(0)));
    const signature = await crypto.subtle.sign(
      { name: 'ECDSA', hash: 'SHA-256' }, keys.privateKey, bytes);
    if (signature.byteLength !== 64) throw new Error('BROWSER_OAUTH_SIGNATURE_FAILED');
    const submit = () => send(path, method === 'GET' ? undefined : body,
      `${unsigned}.${encoding.b64encode(signature, 'rawurl')}`, method, serialized);
    return operation === 'account' ? spacedEstablished(submit) : submit();
  }
  return { signed, send };
}

// Backend HTTP qualification only: no IndexedDB/browser-capability claim.
// Uses the campaign's pinned k6 WebCrypto, not a platform Bearer credential.
import { sleep } from 'k6';
import http from 'k6/http';
import encoding from 'k6/encoding';
import { browserPublicJwk } from './browser-key.js';
import { campaignTarget } from './campaign-target.js';

// Challenge issuance and protected requests can both use the same reserved
// IAM lane (25 ms minimum). Share the recovery scenario's 50 ms margin across
// this VU's browsers, counting from the last response, even on a fast runner.
// Newly minted sessions also wait 150 ms so logical replication lands on the
// ext-authz subscriber replica before the first session-challenge.
const CHECK_SPACING_MS = 50;
const SESSION_VISIBILITY_MS = 150;
let nextCheckAt = 0;

function spacedCheck(request) {
  const remaining = nextCheckAt - Date.now();
  if (remaining > 0) sleep(Math.min(remaining, SESSION_VISIBILITY_MS) / 1000);
  const response = request();
  nextCheckAt = Date.now() + CHECK_SPACING_MS;
  return response;
}

export function browserFixture(caseId) {
  const target = campaignTarget();
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || !__ENV.K6_BROWSER_FIXTURE_FILE
        || __ENV.K6_ORIGIN !== target.origin || __ENV.K6_RUN_ID !== target.run_id
        || !__ENV.K6_SUMMARY_PATH) throw new Error();
    const text = open(__ENV.K6_BROWSER_FIXTURE_FILE);
    if (text.length > 4096) throw new Error();
    const account = JSON.parse(text);
    const binding = caseId === 'auth-browser-password-binding';
    const fields = binding ? 'email,id,password,phases' : 'email,id,password';
    if (!account || Object.keys(account).sort().join(',') !== fields
        || typeof account.id !== 'string'
        || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(account.id)
        || account.email !== `${target.run_id}-${caseId}@example.invalid`
        || typeof account.password !== 'string' || account.password.length < 1
        || account.password.length > 256) throw new Error();
    if (binding) {
      const { port, tickets } = account.phases;
      if (Object.keys(account.phases).sort().join(',') !== 'port,tickets'
          || !Number.isInteger(port) || port < 1024 || port > 65535
          || !Array.isArray(tickets) || tickets.length !== 2 || new Set(tickets).size !== 2
          || !tickets.every(item => typeof item === 'string' && /^[\w-]{43}$/.test(item))) throw new Error();
      const { phases, ...identity } = account;
      return { origin: target.origin, account: identity, phases };
    }
    return { origin: target.origin, account };
  } catch { throw new Error('BROWSER_FIXTURE_INVALID'); }
}

export function json(response) {
  try { return response.json(); } catch { return null; }
}

export function header(response, name) {
  const key = Object.keys(response.headers).find((candidate) =>
    candidate.toLowerCase() === name.toLowerCase());
  return key === undefined ? undefined : response.headers[key];
}

export function tokenless(response) {
  const value = json(response);
  function safe(item) {
    if (item === null || typeof item !== 'object') return true;
    return Object.entries(item).every(([key, child]) =>
      !/^(?:access_token|refresh_token|id_token|authorization|token)$/i.test(key) && safe(child));
  }
  return value !== null && safe(value);
}

export function noStore(response) {
  return /(?:^|,)\s*no-store\s*(?:,|$)/i.test(header(response, 'Cache-Control') || '');
}

export function iamSessionRefused(response) {
  return response.status === 401 && json(response)?.error?.code === 'session_unavailable'
    && tokenless(response) && noStore(response) && header(response, 'Set-Cookie') === undefined;
}

// Check/Envoy does not return IAM's JSON error envelope. Principal response
// headers must be absent; independent upstream non-invocation is hosted evidence.
export function edgeRefused(response) {
  return response.status === 403 && typeof response.body === 'string' && json(response) === null
    && !/json/i.test(header(response, 'Content-Type') || '')
    && !Object.keys(response.headers).some((name) => name.toLowerCase().startsWith('x-principal-'))
    && header(response, 'Set-Cookie') === undefined;
}

export function logoutConfirmed(response) {
  return response.status === 204 && noStore(response) && header(response, 'Set-Cookie') === undefined;
}

export function identity(response, account, finalized = false) {
  const body = json(response);
  const user = finalized ? body?.user : body;
  return response.status === 200 && user?.id === account.id && user.email === account.email
    && (!finalized || (body.state === 'authenticated' && body.return_to === '/'))
    && tokenless(response) && noStore(response);
}

export function record(contract, name, condition, required = false) {
  const passed = contract.check(Boolean(condition), { [name]: (value) => value });
  if (required && !passed) throw new Error('BROWSER_CASE_PREREQUISITE_FAILED');
}

function bytes(text) {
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
  return new Uint8Array(out);
}

export async function browserSession(origin, fixtureSessionCookie) {
  const jar = new http.CookieJar();
  if (fixtureSessionCookie !== undefined) {
    // This jar carries only the run-owned cookie; it never receives the owner's key.
    jar.set(origin, '__Host-oodhive_session', fixtureSessionCookie, { path: '/', secure: true });
  }
  const keys = await crypto.subtle.generateKey(
    { name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
  const jwk = await browserPublicJwk(keys.publicKey);

  function send(method, path, body, name, proof, operationId, rawBody, extraTags) {
    const longRequest = path === '/iam/api/browser/logout'
      || body?.action === 'confirm'
      || path.endsWith('/private-content');
    const serialized = rawBody !== undefined ? rawBody : (body === undefined ? null : JSON.stringify(body));
    return http.request(method, `${origin}${path}`, serialized, {
      jar, redirects: 0, timeout: longRequest ? '15s' : '7s',
      responseType: 'text', tags: extraTags ? { name, ...extraTags } : { name },
      headers: {
        Origin: origin, 'Sec-Fetch-Site': 'same-origin', 'Content-Type': 'application/json',
        ...(proof ? { DPoP: proof } : {}),
        ...(operationId ? { 'Idempotency-Key': operationId } : {}),
      },
    });
  }

  async function prepare(operation, method, path, name, pending = false, body = undefined) {
    const payload = operation === 'request' ? { operation, method, target: path }
      : { operation, ...(['password', 'signup'].includes(operation) ? { public_jwk: jwk } : {}) };
    const issuedBefore = Date.now();
    const issue = (isRetry = false) => send(
      'POST',
      `/iam/api/browser/${pending ? 'challenge' : 'session-challenge'}`,
      payload,
      `${name}-challenge`,
      undefined,
      undefined,
      undefined,
      isRetry ? { transient_retry: 'true' } : undefined,
    );
    let response = pending ? issue() : spacedCheck(issue);
    for (let attempt = 0; response.status === 503 && attempt < 3; attempt += 1) {
      sleep(0.15 * (attempt + 1));
      response = pending ? issue(true) : spacedCheck(() => issue(true));
    }
    const challenge = json(response);
    if (response.status !== 200 || !noStore(response) || !tokenless(response)
        || typeof challenge?.nonce !== 'string' || !challenge.nonce.length
        || typeof challenge.key_id !== 'string' || !challenge.key_id.length
        || !Number.isInteger(challenge.expires_in) || challenge.expires_in <= 0
        || challenge.expires_in > 60) throw new Error('BROWSER_CHALLENGE_FAILED');
    const part = (value) => encoding.b64encode(JSON.stringify(value), 'rawurl');
    const claims = {
      htm: method, htu: `${origin}${path}`, iat: Math.floor(Date.now() / 1000),
      jti: crypto.randomUUID(), nonce: challenge.nonce,
    };
    const serialized = body === undefined ? undefined : JSON.stringify(body);
    if (['POST', 'PUT', 'PATCH', 'DELETE'].includes(method)) {
      const digest = await crypto.subtle.digest('SHA-256', bytes(serialized ?? ''));
      claims.payload_hash = encoding.b64encode(digest, 'rawurl');
    }
    const unsigned = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk })}.${part(claims)}`;
    const signature = await crypto.subtle.sign(
      { name: 'ECDSA', hash: 'SHA-256' }, keys.privateKey, bytes(unsigned));
    if (signature.byteLength !== 64) throw new Error('BROWSER_SIGNATURE_INVALID');
    return { method, path, proof: `${unsigned}.${encoding.b64encode(signature, 'rawurl')}`,
      body, serialized,
      // Conservative lower bound, measured before sending the challenge.
      validUntil: issuedBefore + challenge.expires_in * 1000 };
  }

  function submit(prepared, body, name) {
    const rawBody = body === prepared.body ? prepared.serialized : undefined;
    return send(prepared.method, prepared.path, body, name, prepared.proof, undefined, rawBody);
  }

  async function operation(operation, method, path, body, name, pending = false) {
    const prepared = await prepare(operation, method, path, name, pending, body);
    const request = () => submit(prepared, body, name);
    // Explicitly staged proofs use submit directly at the scenario's own deadline.
    const response = operation === 'account' || operation === 'request' ? spacedCheck(request) : request();
    if (pending && response.status === 200) {
      nextCheckAt = Math.max(nextCheckAt, Date.now() + SESSION_VISIBILITY_MS);
    }
    return response;
  }

  return {
    prepare, submit,
    signup(account, name) {
      return operation('signup', 'POST', '/iam/api/browser/signup',
        { email: account.email, password: account.password }, name, true);
    },
    completeSignup(username, name) {
      return operation('signup_complete', 'POST', '/iam/api/browser/signup/complete',
        { username }, name, true);
    },
    password(account, name) {
      return operation('password', 'POST', '/iam/api/browser/password',
        { email: account.email, password: account.password }, name, true);
    },
    mfa(code, name) {
      return operation('mfa', 'POST', '/iam/api/browser/mfa', { code }, name, true);
    },
    authenticator(body, name) {
      return operation('authenticator', 'POST', '/iam/api/browser/authenticator', body, name);
    },
    recovery(body, name) {
      return operation('mfa', 'POST', '/iam/api/browser/mfa', body, name, true);
    },
    account(name) {
      return operation('account', 'GET', '/iam/api/browser/account', undefined, name);
    },
    renew(name) {
      return operation('renew', 'POST', '/iam/api/browser/renew', {}, name);
    },
    logout(name) {
      return operation('logout', 'POST', '/iam/api/browser/logout', {}, name);
    },
    resource(method, path, body, name) {
      return operation('request', method, path, body, name);
    },
    async workReference(path, body, name, operationId) {
      const request = await prepare('request', 'POST', path, name, false, body);
      return spacedCheck(() => send('POST', path, body, name, request.proof, operationId, request.serialized));
    },
    githubLink(stage, name) {
      if (!['start', 'complete', 'confirm'].includes(stage)) throw new Error('BROWSER_LINK_STAGE_INVALID');
      return operation(`github_link_${stage}`, 'POST', `/iam/api/browser/github/link/${stage}`, {}, name);
    },
    githubCallback(url, name) {
      // Only a previously validated provider redirect may use the owner's jar.
      // No automatic following: a callback is not the settings shell.
      if (typeof url !== 'string'
          || !url.startsWith(`${origin}/iam/api/auth/github/callback?`)
          || url.includes('#') || url.length > 4096) throw new Error('BROWSER_CALLBACK_INVALID');
      return http.get(url, { jar, redirects: 0, timeout: '7s', responseType: 'text', tags: { name } });
    },
    oauthCookie() {
      const cookies = jar.cookiesForURL(`${origin}/iam/api/auth/github/callback`)['__Host-iam-oauth-browser'];
      return cookies?.length === 1 ? cookies[0] : undefined;
    },
    accountChallenge(name) {
      return spacedCheck(() => send('POST', '/iam/api/browser/session-challenge', { operation: 'account' }, name));
    },
    accountWithoutProof(name) {
      return send('GET', '/iam/api/browser/account', undefined, name);
    },
    renewWithoutProof(name) {
      return send('POST', '/iam/api/browser/renew', {}, name);
    },
    sessionCookie() {
      // Cookie values stay in this VU's memory and are never logged or exported.
      const cookies = jar.cookiesForURL(`${origin}/iam/api/browser/account`)['__Host-oodhive_session'];
      return cookies?.length === 1 ? cookies[0] : undefined;
    },
  };
}

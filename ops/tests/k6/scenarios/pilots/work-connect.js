// Isolated bridge qualification. The test is the OIDC client, never a platform user.
import { browser } from 'k6/browser';
import { check } from 'k6';
import { Counter } from 'k6/metrics';
import encoding from 'k6/encoding';
import http from 'k6/http';

const target = JSON.parse(open(__ENV.K6_CAMPAIGN_FILE));
if (target.version !== 1 || target.profile !== 'work-connect-disposable'
    || !/^[a-f0-9]{32}$/.test(target.run_id) || target.run_id !== __ENV.K6_RUN_ID
    || !/^https:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/.test(target.origin)
    || target.origin !== __ENV.K6_ORIGIN || !__ENV.K6_SUMMARY_PATH) {
  throw new Error('WORK_TARGET_INVALID');
}
const fixture = JSON.parse(open(__ENV.WORK_CONNECT_FIXTURE_FILE));
if (fixture.run_id !== target.run_id || !fixture.password
    || ![fixture.northwind, fixture.northwindsso].every((v) => /^[A-Za-z0-9_-]{32,128}$/.test(v))) {
  throw new Error('WORK_FIXTURE_INVALID');
}
const finished = new Counter('work_connect_finished');
export const options = {
  scenarios: { bridge: { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '90s', options: { browser: { type: 'chromium' } } } },
  thresholds: { checks: ['rate==1'], iterations: ['count==1'],
    http_reqs: ['count==6'], work_connect_finished: ['count==1'] },
  systemTags: ['name', 'method', 'status', 'check', 'scenario', 'group'],
  maxRedirects: 0,
};

function expect(label, condition) {
  if (!check(Boolean(condition), { [label]: (ok) => ok })) throw new Error('WORK_CHECK_FAILED');
}

function random() {
  return encoding.b64encode(crypto.getRandomValues(new Uint8Array(32)).buffer, 'rawurl');
}

function ascii(input) {
  return Uint8Array.from(input, (letter) => letter.charCodeAt(0)).buffer;
}

async function verify(token, issuer, slug, nonce, keys) {
  const parts = token.split('.');
  const decode = (s) => JSON.parse(encoding.b64decode(s, 'rawurl', 's'));
  const header = decode(parts[0]);
  const key = keys.find((candidate) => candidate.kid === header.kid);
  expect(`${slug}-public-key`, parts.length === 3 && header.alg === 'RS256'
    && key && key.kty === 'RSA' && !key.d);
  const algorithm = { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' };
  const publicKey = await crypto.subtle.importKey('jwk', key, algorithm, false, ['verify']);
  const valid = await crypto.subtle.verify(algorithm, publicKey,
    encoding.b64decode(parts[2], 'rawurl'), ascii(`${parts[0]}.${parts[1]}`));
  expect(`${slug}-signature`, valid);
  const claims = decode(parts[1]);
  const audience = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
  expect(`${slug}-identity`, audience.length === 1 && audience[0] === slug
    && claims.iss === issuer && claims.nonce === nonce && claims.exp * 1000 > Date.now()
    && /^[A-Za-z0-9_-]{43}$/.test(claims.sub) && !claims.roles && !claims.groups);
  return claims.sub;
}

async function journey(slug, cancel) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    const issuer = `${target.origin}/work-connect/${slug}`;
    const callback = `${target.origin}/fixture/${slug}/callback`;
    const nonce = random(), state = random(), verifier = random();
    const challenge = encoding.b64encode(await crypto.subtle.digest('SHA-256', ascii(verifier)), 'rawurl');
    const query = `client_id=${slug}&response_type=code&scope=openid&state=${state}&nonce=${nonce}`
      + `&redirect_uri=${encodeURIComponent(callback)}&code_challenge=${challenge}&code_challenge_method=S256`;
    await page.goto(`${issuer}/authorize?${query}`, { timeout: 15000 });
    const returned = new RegExp(`/fixture/${slug}/callback\\?`);
    if (slug === 'northwind') {
      expect(cancel ? 'cancel-origin' : 'directory-origin', page.url().startsWith(`${issuer}/authorize?`));
      if (!cancel) {
        await page.locator('#user').fill('alex');
        await page.locator('#password').fill(fixture.password);
      }
      await Promise.all([page.waitForURL(returned, { timeout: 15000 }),
        page.locator(`button[value="${cancel ? 'cancel' : 'login'}"]`).click()]);
    } else {
      await page.waitForURL(returned, { timeout: 15000 });
    }
    const result = await page.evaluate(() => ({
      endpoint: location.origin + location.pathname,
      fields: Array.from(new URLSearchParams(location.search).entries()),
    }));
    const fields = Object.fromEntries(result.fields);
    expect(cancel ? 'cancel-return' : `${slug}-return`, result.endpoint === callback
      && fields.state === state && result.fields.length === 2);
    if (cancel) {
      expect('cancel-no-code', fields.error === 'access_denied' && !fields.code);
      return null;
    }
    expect(`${slug}-code`, /^[A-Za-z0-9_-]{43}$/.test(fields.code));
    const metadata = http.get(`${issuer}/.well-known/openid-configuration`, { tags: { name: 'discovery' } }).json();
    expect(`${slug}-discovery`, metadata.issuer === issuer && metadata.token_endpoint === `${issuer}/token`
      && metadata.jwks_uri === `${issuer}/jwks`);
    const keys = http.get(`${issuer}/jwks`, { tags: { name: 'jwks' } }).json().keys;
    const response = http.post(`${issuer}/token`, { grant_type: 'authorization_code',
      code: fields.code, redirect_uri: callback, code_verifier: verifier }, {
      headers: { Authorization: `Basic ${encoding.b64encode(`${slug}:${fixture[slug]}`)}` },
      redirects: 0, tags: { name: 'work-token' },
    });
    expect(`${slug}-exchange`, response.status === 200 && !response.json().refresh_token);
    return await verify(response.json().id_token, issuer, slug, nonce, keys);
  } finally {
    await context.close();
  }
}

export default async function () {
  try {
    await journey('northwind', true);
    const directory = await journey('northwind', false);
    const assertion = await journey('northwindsso', false);
    expect('separate-authorities', directory !== assertion);
    finished.add(1);
  } catch {
    throw new Error('WORK_BROWSER_FAILED');
  }
}

export function handleSummary(data) {
  const passed = data.metrics.work_connect_finished?.values.count === 1
    && data.metrics.checks?.values.rate === 1 && data.metrics.http_reqs?.values.count === 6;
  return { [__ENV.K6_SUMMARY_PATH]: JSON.stringify({ run_id: target.run_id, passed }) };
}

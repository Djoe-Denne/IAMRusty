// Isolated bridge qualification. The test is the OIDC client, never a platform user.
import { browser } from 'k6/browser';
import { scenarioContract } from '../../lib/case-contract.js';
import { asciiBytes } from '../../lib/browser-key.js';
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
const contract = scenarioContract('work-connect-browser');
export const options = {
  scenarios: { 'work-connect-browser': { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '90s', gracefulStop: '3s', options: { browser: { type: 'chromium' } } } },
  thresholds: contract.thresholds,
  systemTags: ['name', 'method', 'status', 'check', 'scenario', 'group'],
  maxRedirects: 0,
};

function expect(label, condition) {
  if (!contract.check(Boolean(condition), { [label]: (ok) => ok })) throw new Error('WORK_CHECK_FAILED');
}

function random() {
  return encoding.b64encode(crypto.getRandomValues(new Uint8Array(32)).buffer, 'rawurl');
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
    encoding.b64decode(parts[2], 'rawurl'), asciiBytes(`${parts[0]}.${parts[1]}`));
  expect(`${slug}-signature`, valid);
  const claims = decode(parts[1]);
  const audience = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
  expect(`${slug}-identity`, audience.length === 1 && audience[0] === slug
    && claims.iss === issuer && claims.nonce === nonce && claims.exp * 1000 > Date.now()
    && /^[A-Za-z0-9_-]{43}$/.test(claims.sub) && !claims.roles && !claims.groups);
  return claims.sub;
}

async function waitForReturn(page, callback) {
  await page.waitForFunction((expected) => location.origin + location.pathname === expected
    && document.title === 'WorkConnect pilot return', { timeout: 15000 }, callback);
}

async function submitDirectory(page, issuer, callback, cancel) {
  let postCount = 0;
  let postStatus;
  let redirectMatches = false;
  let callbackResponses = 0;
  const locationReads = [];
  if (cancel) {
    page.on('response', (response) => {
      if (response.url() === `${issuer}/ldap` && response.request().method() === 'POST') {
        postCount += 1;
        postStatus = response.status();
        locationReads.push(response.headerValue('location').then((location) => {
          redirectMatches = typeof location === 'string' && location.startsWith(`${callback}?`);
        }));
      }
      if (response.url().startsWith(`${callback}?`) && response.request().method() === 'GET'
          && response.status() === 200) {
        callbackResponses += 1;
      }
    });
  }

  const clicked = await page.locator(`button[value="${cancel ? 'cancel' : 'login'}"]`)
    .click({ timeout: 15000 }).then(() => true, () => false);
  // Observe the rendered callback even if the redirect completed during
  // the click. Never navigate to the callback from the test itself.
  const landed = clicked && await waitForReturn(page, callback).then(() => true, () => false);
  await Promise.allSettled(locationReads);
  if (cancel && !contract.check({ clicked, postCount, postStatus, redirectMatches, callbackResponses }, {
    'cancel-click': (result) => result.clicked,
    'cancel-post': (result) => result.postCount === 1,
    'cancel-redirect': (result) => result.postStatus === 303,
    'cancel-redirect-target': (result) => result.redirectMatches,
    'cancel-callback-response': (result) => result.callbackResponses === 1,
  })) {
    throw new Error('WORK_CANCEL_SUBMISSION_FAILED');
  }
  if (!landed) {
    throw new Error('WORK_DIRECTORY_RETURN_FAILED');
  }
}

async function journey(slug, cancel) {
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    const issuer = `${target.origin}/work-connect/${slug}`;
    const callback = `${target.origin}/fixture/${slug}/callback`;
    const nonce = random(), state = random(), verifier = random();
    const challenge = encoding.b64encode(await crypto.subtle.digest('SHA-256', asciiBytes(verifier)), 'rawurl');
    const query = `client_id=${slug}&response_type=code&scope=openid&state=${state}&nonce=${nonce}`
      + `&redirect_uri=${encodeURIComponent(callback)}&code_challenge=${challenge}&code_challenge_method=S256`;
    const entry = await page.goto(`${issuer}/authorize?${query}`, { timeout: 15000 });
    if (slug === 'northwind') {
      expect(cancel ? 'cancel-origin' : 'directory-origin',
        entry?.status() === 200 && page.url().startsWith(`${issuer}/authorize?`));
      if (!cancel) {
        await page.locator('#user').fill('alex');
        await page.locator('#password').fill(fixture.password);
      }
      await submitDirectory(page, issuer, callback, cancel);
    } else {
      await waitForReturn(page, callback);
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
  contract.start();
  try {
    expect('browser-version', __ENV.K6_EXPECTED_BROWSER_VERSION === '156.0.8078.73'
      && browser.version() === __ENV.K6_EXPECTED_BROWSER_VERSION);
    await journey('northwind', true);
    const directory = await journey('northwind', false);
    const assertion = await journey('northwindsso', false);
    expect('separate-authorities', directory !== assertion);
    contract.finish();
  } catch {
    throw new Error('WORK_BROWSER_FAILED');
  }
}

export function handleSummary(data) {
  return contract.summary(data);
}

import { browser } from 'k6/browser';
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { authorization, browserOAuth, header, safeBody } from '../../lib/browser-oauth.js';

// Real Chromium -> IAM -> OAuthConnect -> approved synthetic provider.
// Independent parent counters and database correspondence remain mandatory.
const target = campaignTarget();
const contract = scenarioContract('auth-oauth-browser');
const origin = target.origin;
const sessionName = '__Host-oodhive_session';
const oauthName = '__Host-iam-oauth-browser';
const signupCallback = '/iam/api/auth/github/signup-callback';
const loginCallback = '/iam/api/auth/github/callback';

export const options = {
  scenarios: { 'auth-oauth-browser': { executor: 'per-vu-iterations', vus: 1, iterations: 1,
    maxDuration: '90s', gracefulStop: '3s', options: { browser: { type: 'chromium' } } } },
  thresholds: contract.thresholds,
  systemTags: ['name', 'check', 'scenario', 'group'],
};

function expect(name, condition) {
  if (!contract.check(Boolean(condition), { [name]: (value) => value })) throw new Error('AUTH_OAUTH_FAILED');
}

function privateResult(response, status = 200) {
  return response.status === status && response.noStore && safeBody(response.body);
}

function cookieValid(cookie) {
  return cookie && cookie.domain === '127.0.0.1' && cookie.path === '/'
    && cookie.httpOnly && cookie.secure && String(cookie.sameSite) === 'Lax' && Boolean(cookie.value);
}

export default async function () {
  contract.start();
  let context, page;
  try {
    if (!__ENV.K6_CAMPAIGN_FILE || __ENV.K6_ORIGIN !== origin
        || !/^[a-f0-9]{32}$/.test(target.run_id) || __ENV.K6_RUN_ID !== target.run_id
        || !__ENV.K6_SUMMARY_PATH) throw new Error('AUTH_INPUT_INVALID');
    const email = `${target.run_id}@example.invalid`;
    context = await browser.newContext();
    expect('browser-version', __ENV.K6_EXPECTED_BROWSER_VERSION === '156.0.8078.73'
      && browser.version() === __ENV.K6_EXPECTED_BROWSER_VERSION);
    page = await context.newPage();
    // Establish same-origin fetch context; no shell UI or application JS is used.
    await page.goto(origin + '/login', { timeout: 15000 });
    const client = await browserOAuth(page, origin);
    const providers = [], callbacks = [], iamRequests = [], pending = [], nonces = [];
    let observationFailed = false;
    page.on('request', (request) => {
      const url = request.url();
      const provider = url === target.provider || url.startsWith(target.provider + '?');
      if (!provider && !url.startsWith(origin + '/iam/api/')) return;
      const row = { url, method: request.method(), headers: null };
      (provider ? providers : iamRequests).push(row);
      pending.push(request.allHeaders().then((headers) => { row.headers = headers; })
        .catch(() => { observationFailed = true; }));
    });
    page.on('response', (response) => {
      const path = [signupCallback, loginCallback].find((item) => response.url().startsWith(origin + item + '?'));
      if (!path) return;
      const row = { path, status: response.status(), headers: null };
      callbacks.push(row);
      pending.push(response.allHeaders().then((headers) => { row.headers = headers; })
        .catch(() => { observationFailed = true; }));
    });
    const cookies = async (name) => (await context.cookies()).filter((cookie) => cookie.name === name);
    const start = await client.signed('github_signup_start', 'github/signup/start');
    expect('registration-start', privateResult(start)
      && Object.keys(start.body).join(',') === 'authorization_url'
      && authorization(start.body.authorization_url, target.provider, origin + signupCallback));
    expect('registration-no-session', (await cookies(sessionName)).length === 0);
    const oauth = await cookies(oauthName);
    expect('oauth-cookie-attributes', oauth.length === 1 && cookieValid(oauth[0]));
    nonces.push(oauth[0].value);
    await page.goto(start.body.authorization_url, { timeout: 15000 });
    expect('registration-shell', page.url() === origin + '/signup/complete');
    const prepared = await client.signed('github_signup_complete', 'github/signup/complete');
    expect('registration-required', privateResult(prepared) && prepared.body?.state === 'signup_required'
      && prepared.body.email === email && prepared.body.email_required === false
      && typeof prepared.body.username_suggestion === 'string');
    expect('preparation-no-session', (await cookies(sessionName)).length === 0);
    const confirmed = await client.signed('github_signup_confirm', 'github/signup/confirm',
      { username: target.run_id });
    const user = confirmed.body?.user;
    expect('registration-completed', privateResult(confirmed) && confirmed.body?.state === 'authenticated'
      && confirmed.body.return_to === '/' && user?.email === email && user.username === target.run_id
      && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(user.id));
    const session = await cookies(sessionName);
    expect('session-cookie-attributes', session.length === 1 && cookieValid(session[0]));
    const noProof = await client.send('/iam/api/browser/account', undefined, undefined, 'GET');
    expect('session-proof-required', noProof.status === 403 && noProof.body === null
      && !noProof.isJSON && !/json/i.test(noProof.contentType) && !noProof.principalHeaders);
    const account = await client.signed('account', 'account', undefined, false, 'GET');
    expect('registration-account', privateResult(account) && account.body?.id === user.id && account.body.email === email);
    const logout = await client.signed('logout', 'logout', {}, false);
    expect('registration-logout', logout.status === 204 && logout.noStore);
    const retired = await client.send('/iam/api/browser/session-challenge', { operation: 'account' });
    expect('logout-session-retired', retired.status === 403 && retired.noStore
      && retired.body === null && !retired.principalHeaders);
    const login = await client.signed('github_start', 'github/start', { return_to: '/status' });
    expect('login-start', privateResult(login)
      && authorization(login.body?.authorization_url, target.provider, origin + loginCallback));
    const loginOAuth = await cookies(oauthName);
    expect('login-oauth-cookie', loginOAuth.length === 1 && cookieValid(loginOAuth[0]));
    nonces.push(loginOAuth[0].value);
    await page.goto(login.body.authorization_url, { timeout: 15000 });
    expect('login-shell', page.url() === origin + '/login/complete');
    const afterCallback = await cookies(sessionName);
    expect('callback-no-session', afterCallback.length === 1 && afterCallback[0].value === session[0].value);
    const completed = await client.signed('complete', 'complete');
    expect('login-identity', privateResult(completed) && completed.body?.state === 'authenticated'
      && completed.body.return_to === '/status' && completed.body.user?.id === user.id
      && completed.body.user?.email === email);
    const loggedIn = await client.signed('account', 'account', undefined, false, 'GET');
    expect('login-account', privateResult(loggedIn) && loggedIn.body?.id === user.id && loggedIn.body.email === email);
    await Promise.all(pending);
    expect('oauth-observations', !observationFailed
      && [...providers, ...callbacks, ...iamRequests].every((row) => row.headers !== null));
    expect('provider-authorizations', providers.length === 2
      && providers.every((row, index) => row.method === 'GET'
        && authorization(row.url, target.provider, origin + [signupCallback, loginCallback][index])));
    expect('provider-no-credentials', providers.every((row) =>
      header(row.headers, 'authorization') === undefined && header(row.headers, 'cookie') === undefined));
    expect('oauth-callback-headers', callbacks.length === 2
      && callbacks.every((row, index) => row.path === [signupCallback, loginCallback][index]
        && row.status === 303 && header(row.headers, 'location') === ['/signup/complete', '/login/complete'][index]
        && /no-store/i.test(header(row.headers, 'cache-control') || '')
        && !String(header(row.headers, 'set-cookie') || '').includes(sessionName + '=')));
    const finalLogout = await client.signed('logout', 'logout', {}, false);
    expect('final-logout', finalLogout.status === 204 && finalLogout.noStore);
    const refused = await client.send('/iam/api/browser/session-challenge', { operation: 'account' });
    expect('logout-session-refused', refused.status === 403 && refused.noStore
      && refused.body === null && !refused.principalHeaders);
    await Promise.all(pending);
    expect('oauth-iam-cardinality', iamRequests.length === 23);
    expect('browser-no-bearer', !observationFailed && iamRequests.every((row) =>
      row.headers !== null && header(row.headers, 'authorization') === undefined));
    const callbackRequests = iamRequests.filter((row) =>
      [signupCallback, loginCallback].some((path) => row.url.startsWith(origin + path + '?')));
    expect('callback-request-headers', callbackRequests.length === 2
      && callbackRequests.every((row, index) => row.method === 'GET'
        && String(header(row.headers, 'cookie') || '').split(/;\s*/)
          .includes(`${oauthName}=${nonces[index]}`)));
  } catch {
    // Browser errors may include private URLs, codes, cookies or bodies.
    throw new Error('AUTH_OAUTH_FAILED');
  } finally {
    try {
      try { if (page) await page.close(); } finally { if (context) await context.close(); }
    } catch { throw new Error('AUTH_OAUTH_CLEANUP_FAILED'); }
  }
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }

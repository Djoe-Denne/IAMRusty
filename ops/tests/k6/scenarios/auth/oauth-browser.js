import { browser } from 'k6/browser';
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';
import { authorization, browserOAuth, header, safeBody } from '../../lib/browser-oauth.js';
import { observationGauges, observationSummary, recordObservation } from '../../lib/summary.js';

// Real Chromium -> IAM -> OAuthConnect -> approved synthetic provider.
// Independent parent counters and database correspondence remain mandatory.
const target = campaignTarget();
const contract = scenarioContract('auth-oauth-browser');
const origin = target.origin;
const sessionName = '__Host-oodhive_session';
const oauthName = '__Host-iam-oauth-browser';
const entryGauges = observationGauges('oauth_entry', ['status', 'navigation', 'expected_url']);
const entryOutcomes = ['response', 'timeout', 'certificate', 'connection', 'protocol', 'other',
  'refused', 'reset', 'closed', 'empty'];
const logoutGauges = observationGauges('oauth_test_logout', ['phase', 'status', 'no_store']);
const logoutPhases = { origin: 1, final: 2 };
const logoutPhaseNames = Object.fromEntries(
  Object.entries(logoutPhases).map(([name, value]) => [value, name]),
);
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

// Never report the exception, URL, response body or browser headers.
function navigationFailure(error) {
  const message = String(error);
  if (/timeout|timed out/i.test(message)) return 'timeout';
  if (/ERR_CERT_|certificate/i.test(message)) return 'certificate';
  if (/ERR_CONNECTION_REFUSED|connection refused/i.test(message)) return 'refused';
  if (/ERR_CONNECTION_RESET|connection reset/i.test(message)) return 'reset';
  if (/ERR_CONNECTION_CLOSED|connection closed/i.test(message)) return 'closed';
  if (/ERR_EMPTY_RESPONSE/i.test(message)) return 'empty';
  if (/ERR_CONNECTION_/i.test(message)) return 'connection';
  if (/ERR_(?:HTTP2|SSL)_PROTOCOL_ERROR/i.test(message)) return 'protocol';
  return 'other';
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
    expect('browser-version', __ENV.K6_EXPECTED_BROWSER_VERSION === '159.0.8154.112'
      && browser.version() === __ENV.K6_EXPECTED_BROWSER_VERSION);
    page = await context.newPage();
    // Establish same-origin fetch context; no shell UI or application JS is used.
    let navigation = 'response';
    const entry = await page.goto(origin + '/login', { timeout: 15000 }).catch((error) => {
      navigation = navigationFailure(error);
      return null;
    });
    const expectedUrl = page.url() === origin + '/login';
    recordObservation(entryGauges, {
      status: entry?.status() ?? 0, expected_url: expectedUrl, navigation: entryOutcomes.indexOf(navigation),
    });
    expect('login-entry-ready', entry?.status() === 200 && expectedUrl);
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

    for (const returnTo of ['/status', '/']) {
      const direct = returnTo === '/';
      const signer = await browserOAuth(page, origin);
      const beforeLogin = await cookies(sessionName);
      const login = await signer.signed('github_start', 'github/start', { return_to: returnTo });
      expect(direct ? 'direct-login-start' : 'login-start', privateResult(login)
        && authorization(login.body?.authorization_url, target.provider, origin + loginCallback));
      const loginOAuth = await cookies(oauthName);
      expect(direct ? 'direct-login-oauth-cookie' : 'login-oauth-cookie',
        loginOAuth.length === 1 && cookieValid(loginOAuth[0]));
      nonces.push(loginOAuth[0].value);
      await page.goto(login.body.authorization_url, { timeout: 15000 });
      expect(direct ? 'direct-login-shell' : 'login-shell', page.url() === origin + '/login/complete');
      const afterCallback = await cookies(sessionName);
      expect(direct ? 'direct-callback-no-session' : 'callback-no-session',
        beforeLogin.length === 1 && afterCallback.length === 1 && afterCallback[0].value === beforeLogin[0].value);
      const completed = await signer.signed('complete', 'complete');
      expect(direct ? 'direct-login-identity' : 'login-identity',
        privateResult(completed) && completed.body?.state === 'authenticated'
        && completed.body.return_to === returnTo && completed.body.user?.id === user.id
        && completed.body.user?.email === email);
      const loggedIn = await signer.signed('account', 'account', undefined, false, 'GET');
      expect(direct ? 'direct-login-account' : 'login-account',
        privateResult(loggedIn) && loggedIn.body?.id === user.id && loggedIn.body.email === email);
      const signedOut = await signer.signed('logout', 'logout', {}, false);
      const phase = direct ? 'final' : 'origin';
      recordObservation(logoutGauges,
        { phase, status: signedOut.status, no_store: signedOut.noStore },
        { phase: (value) => logoutPhases[value] });
      expect(direct ? 'final-logout' : 'origin-logout', signedOut.status === 204 && signedOut.noStore);
      const refused = await signer.send('/iam/api/browser/session-challenge', { operation: 'account' });
      expect(direct ? 'logout-session-refused' : 'origin-logout-session-refused',
        refused.status === 403 && refused.noStore && refused.body === null && !refused.principalHeaders);
    }
    await Promise.all(pending);
    expect('oauth-observations', !observationFailed
      && [...providers, ...callbacks, ...iamRequests].every((row) => row.headers !== null));
    const expectedCallbacks = [signupCallback, loginCallback, loginCallback];
    expect('provider-authorizations', providers.length === expectedCallbacks.length
      && providers.every((row, index) => row.method === 'GET'
        && authorization(row.url, target.provider, origin + expectedCallbacks[index])));
    expect('provider-no-credentials', providers.every((row) =>
      header(row.headers, 'authorization') === undefined && header(row.headers, 'cookie') === undefined));
    expect('oauth-callback-headers', callbacks.length === expectedCallbacks.length
      && callbacks.every((row, index) => row.path === expectedCallbacks[index]
        && row.status === 303 && header(row.headers, 'location') === (index === 0 ? '/signup/complete' : '/login/complete')
        && /no-store/i.test(header(row.headers, 'cache-control') || '')
        && !String(header(row.headers, 'set-cookie') || '').includes(sessionName + '=')));
    expect('oauth-iam-cardinality', iamRequests.length === 33);
    expect('browser-no-bearer', !observationFailed && iamRequests.every((row) =>
      row.headers !== null && header(row.headers, 'authorization') === undefined));
    const callbackRequests = iamRequests.filter((row) =>
      [signupCallback, loginCallback].some((path) => row.url.startsWith(origin + path + '?')));
    expect('callback-request-headers', callbackRequests.length === expectedCallbacks.length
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

export function handleSummary(data) {
  const summary = contract.summary(data);
  const entry = observationSummary(data, entryGauges,
    { navigation: value => entryOutcomes[value] }, ['expected_url']);
  if (entry) {
    summary[`${__ENV.K6_SUMMARY_PATH}.entry.json`] = JSON.stringify({
      case: 'auth-oauth-browser', run_id: __ENV.K6_RUN_ID, ...entry,
    });
  }
  const logout = observationSummary(data, logoutGauges,
    { phase: (value) => logoutPhaseNames[value] }, ['no_store']);
  if (logout) {
    summary[`${__ENV.K6_SUMMARY_PATH}.logout.json`] = JSON.stringify({
      case: 'auth-oauth-browser', run_id: __ENV.K6_RUN_ID, ...logout,
    });
  }
  return summary;
}

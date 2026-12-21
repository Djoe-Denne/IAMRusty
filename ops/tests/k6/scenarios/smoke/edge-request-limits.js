import http from 'k6/http';
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';

const target = campaignTarget();
const contract = scenarioContract('edge-request-limits');

export const options = {
  scenarios: {
    'edge-request-limits': {
      executor: 'per-vu-iterations', vus: 1, iterations: 1,
      maxDuration: '40s', gracefulStop: '2s',
    },
  },
  thresholds: contract.thresholds,
  systemTags: ['name', 'method', 'status', 'check', 'scenario', 'group'],
  maxRedirects: 0,
  noConnectionReuse: true,
};

function request(name, headers = {}, body = null, method = 'GET') {
  return http.request(method, `${target.origin}/iam/health`, body, {
    headers, timeout: '5s', redirects: 0, tags: { name },
  });
}

export default function () {
  if (!target.secureCookie || __ENV.K6_ORIGIN !== target.origin || __ENV.K6_RUN_ID !== target.run_id) {
    throw new Error('ISOLATED_INGRESS_REQUIRED');
  }
  contract.start();
  // Use one read-only route with a known response. No account or mail fixtures.
  contract.check(request('declared-host', { 'X-Example': 'ok' }), {
    'declared-host-and-header': (r) => r.status === 200 && r.body === 'OK',
  });
  contract.check(request('unknown-host', { Host: 'unlisted.invalid' }), {
    'unknown-host-rejected': (r) => r.status === 404,
  });
  contract.check(request('underscore-header', { X_Example: 'ok' }), {
    'underscore-header-rejected': (r) => r.status === 400,
  });
  const json = { 'Content-Type': 'application/json' };
  const atLimit = '{}'.padEnd(16 * 1024, ' ');
  contract.check(request('body-at-limit', json, atLimit), {
    'body-at-limit-accepted': (r) => r.status === 200 && r.body === 'OK',
  });
  contract.check(request('body-over-limit', json, `${atLimit} `), {
    'body-over-limit-rejected': (r) => r.status === 413,
  });
  // POST has no health exemption. The size limit must run before Check.
  contract.check(request('protected-over-limit', json, `${atLimit} `, 'POST'), {
    'protected-body-over-limit-rejected': (r) => r.status === 413,
  });
  // Verify a fresh connection through the same forward to the Web sidecar
  // before the independent Chromium OAuth case opens this entry point.
  contract.check(http.get(`${target.origin}/login`, {
    redirects: 0, timeout: '5s', tags: { name: 'login-after-refusals' },
  }), {
    'login-available-after-refusals': (r) => r.status === 200
      && r.url === `${target.origin}/login` && /^text\/html\b/i.test(r.headers['Content-Type'] || ''),
  });
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }

import http from 'k6/http';
import { scenarioContract } from '../../lib/case-contract.js';
import { campaignTarget } from '../../lib/campaign-target.js';

const target = campaignTarget();
const contract = scenarioContract('iam-request-shape');

export const options = {
  scenarios: {
    'iam-request-shape': {
      executor: 'per-vu-iterations', vus: 1, iterations: 1,
      maxDuration: '20s', gracefulStop: '2s',
    },
  },
  thresholds: contract.thresholds,
  systemTags: ['name', 'method', 'status', 'check', 'scenario', 'group'],
  maxRedirects: 0,
};

function submit(body) {
  return http.post(`${target.origin}/iam/api/auth/password/reset-request`, JSON.stringify(body), {
    headers: { 'Content-Type': 'application/json' },
    tags: { name: 'recovery-shape' }, redirects: 0, timeout: '7s',
  });
}

export default function () {
  if (!target.secureCookie || __ENV.K6_ORIGIN !== target.origin || __ENV.K6_RUN_ID !== target.run_id) {
    throw new Error('ISOLATED_INGRESS_REQUIRED');
  }
  contract.start();
  // This reserved synthetic address has no fixture account or mailbox.
  const email = `shape-${target.run_id}@example.invalid`;
  const accepted = submit({ email });
  contract.check(accepted, {
    'declared-recovery-shape': (r) => r.status === 200 && typeof r.json('message') === 'string'
      && !r.body.includes(email),
  });
  const refused = submit({ email, undeclared: 'inert-marker' });
  contract.check(refused, {
    'unknown-field-refused': (r) => r.status === 422 && r.json('error.error_code') === 'invalid_json_data'
      && !r.body.includes(email) && !r.body.includes('inert-marker'),
  });
  contract.finish();
}

export function handleSummary(data) { return contract.summary(data); }

// No remote imports and no export of raw metrics, URLs, tags or exceptions.
import { Counter, Gauge } from 'k6/metrics';

export const started = new Counter('case_started');
export const completed = new Counter('case_completed');
export const baseline = new Counter('selftest_baseline');

export function project(data, phase, caseId, expectedRequests) {
  const count = (name) => data.metrics[name]?.values?.count ?? null;
  const checks = {};
  function visit(group) {
    for (const c of group.checks ?? []) {
      if (Object.prototype.hasOwnProperty.call(checks, c.name)) {
        throw new Error('SUMMARY_DUPLICATE_CHECK');
      }
      checks[c.name] = { passes: c.passes, fails: c.fails };
    }
    for (const child of group.groups ?? []) visit(child);
  }
  visit(data.root_group);
  const rawRequests = count('http_reqs');
  const transientRetries = count('http_reqs{transient_retry:true}') ?? 0;
  const nominalRequests = rawRequests === null
    ? (phase === 'HTTP' && expectedRequests !== 0 ? null : 0)
    : rawRequests - transientRetries;
  const value = {
    version: 1, run_id: __ENV.K6_RUN_ID, phase,
    cases: [caseId], expected: 1,
    started: count('case_started'), completed: count('case_completed'),
    iterations: count('iterations'),
    // No HTTP samples are normal for a browser-only or explicitly zero-request case.
    // Subtract bounded transient 503 challenge retries so evidence.py still
    // enforces exact nominal request cardinality.
    requests: nominalRequests,
    checks,
  };
  if (__ENV.K6_INTERNAL_NEGATIVE === 'false-check') value.negative_baseline = count('selftest_baseline');
  if (__ENV.K6_INTERNAL_NEGATIVE === 'missing-summary') return {};
  return { [__ENV.K6_SUMMARY_PATH]: JSON.stringify(value) };
}

// VU globals are not shared with handleSummary. Gauges carry only bounded
// numeric observations across that runtime boundary; the latest sample wins.
const observationIdentifier = /^[a-z][a-z0-9_]*$/;

export function observationGauges(prefix, fields) {
  if (!observationIdentifier.test(prefix) || !Array.isArray(fields) || !fields.length) {
    throw new Error('OBSERVATION_DEFINITION_INVALID');
  }
  const gauges = Object.create(null);
  for (const field of fields) {
    if (!observationIdentifier.test(field) || Object.prototype.hasOwnProperty.call(gauges, field)) {
      throw new Error('OBSERVATION_DEFINITION_INVALID');
    }
    const name = `${prefix}_${field}`;
    gauges[field] = { name, gauge: new Gauge(name) };
  }
  return gauges;
}

export function recordObservation(gauges, observation, encoders = {}) {
  const samples = Object.entries(gauges).map(([field, target]) => {
    const encode = Object.prototype.hasOwnProperty.call(encoders, field)
      ? encoders[field] : (value) => value;
    let value = encode(observation[field]);
    if (typeof value === 'boolean') value = Number(value);
    if (!Number.isInteger(value)) throw new Error('OBSERVATION_VALUE_INVALID');
    return [target, value];
  });
  for (const [target, value] of samples) target.gauge.add(value);
}

export function observationSummary(data, gauges, decoders = {}, booleanFields = []) {
  const booleans = new Set(booleanFields);
  const observation = {};
  for (const [field, target] of Object.entries(gauges)) {
    const value = data.metrics[target.name]?.values?.value;
    if (!Number.isInteger(value) || (booleans.has(field) && value !== 0 && value !== 1)) return null;
    const decode = Object.prototype.hasOwnProperty.call(decoders, field) ? decoders[field] : null;
    const projected = decode ? decode(value) : booleans.has(field) ? Boolean(value) : value;
    if (projected === undefined) return null;
    observation[field] = projected;
  }
  return observation;
}

function validHttpStatus(status) {
  return Number.isInteger(status) && (status === 0 || (status >= 100 && status <= 599));
}

// Track per-check sanitized HTTP status codes across the VU -> handleSummary boundary
// without ever throwing on failure or exporting URLs, headers, tokens, or response bodies.
export function createFailureTracker(caseId, checkNames) {
  const gauges = Object.create(null);
  for (const name of checkNames) {
    const metric = `fail_status_${name.replace(/-/g, '_')}`;
    if (!observationIdentifier.test(metric) || Object.prototype.hasOwnProperty.call(gauges, name)) {
      throw new Error('FAILURE_TRACKER_DEFINITION_INVALID');
    }
    gauges[name] = { metric, gauge: new Gauge(metric) };
  }
  return {
    observe(contract, name, condition, response) {
      const passed = contract.check(Boolean(condition), { [name]: (value) => value });
      if (!passed && response && validHttpStatus(response.status)
          && Object.prototype.hasOwnProperty.call(gauges, name)) {
        gauges[name].gauge.add(response.status);
      }
      return passed;
    },
    attach(summary, data) {
      const statuses = {};
      for (const [name, target] of Object.entries(gauges)) {
        const value = data.metrics[target.metric]?.values?.value;
        if (validHttpStatus(value)) statuses[name] = value;
      }
      if (Object.keys(statuses).length > 0 && __ENV.K6_SUMMARY_PATH) {
        summary[`${__ENV.K6_SUMMARY_PATH}.failures.json`] = JSON.stringify({
          case: caseId, run_id: __ENV.K6_RUN_ID, statuses,
        });
      }
      return summary;
    },
  };
}

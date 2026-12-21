// k6-only synchronization with the hosted parent. Never expose a ticket to a
// Web page, attach the operator's cookies, or follow a redirect with the body.
import http from 'k6/http';

const phases = ['administration', 'membership', 'rename', 'disable', 'enable', 'outage', 'restore', 'managed', 'resume'];

export function directoryPhase(fixture, phase) {
  return applyPhase(fixture, phase, phases);
}

const adPhases = ['unticketed', 'renamed', 'disabled', 'mutable', 'mismatch', 'rechecked', 'moved',
  'outage', 'restored', 'sealed', 'interrupted', 'resumed', 'recreated'];

export function adPhase(fixture, phase) {
  return applyPhase(fixture, phase, adPhases);
}

function applyPhase(fixture, phase, sequence) {
  const index = sequence.indexOf(phase);
  const { port, tickets } = fixture.directory_phases || {};
  if (index < 0 || !Number.isInteger(port) || port < 1024 || port > 65535
      || !Array.isArray(tickets) || tickets.length !== sequence.length
      || !tickets.every((value) => typeof value === 'string' && /^[\w-]{43}$/.test(value))
      || new Set(tickets).size !== tickets.length) return false;
  const response = http.post(`http://127.0.0.1:${port}/phase`, tickets[index], {
    jar: new http.CookieJar(), redirects: 0, timeout: ['managed', 'interrupted'].includes(phase) ? '210s' : phase === 'membership' ? '85s' : '30s', responseType: 'none',
    headers: { 'Content-Type': 'application/octet-stream' }, tags: { name: 'directory-phase' },
  });
  return response.status === 204;
}

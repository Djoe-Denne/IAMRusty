// k6-only synchronization with the hosted parent. Never expose a ticket to a
// Web page, attach the operator's cookies, or follow a redirect with the body.
import http from 'k6/http';

const phases = ['administration', 'membership', 'rename', 'disable', 'enable', 'outage', 'restore', 'managed', 'resume'];

export function directoryPhase(fixture, phase) {
  const index = phases.indexOf(phase);
  const { port, tickets } = fixture.directory_phases || {};
  if (index < 0 || !Number.isInteger(port) || port < 1024 || port > 65535
      || !Array.isArray(tickets) || tickets.length !== phases.length
      || !tickets.every((value) => typeof value === 'string' && /^[\w-]{43}$/.test(value))
      || new Set(tickets).size !== tickets.length) return false;
  const response = http.post(`http://127.0.0.1:${port}/phase`, tickets[index], {
    jar: new http.CookieJar(), redirects: 0, timeout: phase === 'managed' ? '210s' : phase === 'membership' ? '85s' : '30s', responseType: 'none',
    headers: { 'Content-Type': 'application/octet-stream' }, tags: { name: 'directory-phase' },
  });
  return response.status === 204;
}

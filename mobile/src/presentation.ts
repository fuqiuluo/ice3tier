import type {Peer, PingResult} from '../specs/NativeIce3tier';
import type {en} from './strings';

// Only normalize punctuation inserted by an IME in a URL. Tokens are opaque.
export function normalizeAddress(text: string) {
  return text
    .replace(/：/g, ':')
    .replace(/／/g, '/')
    .replace(/[。．]/g, '.');
}

export function relayEstimate(peer: Peer) {
  return peer.outbound && peer.vnet && peer.path === 'relay' ? peer.latency : null;
}

// Route discovery can happen during a probe. Only a different target or permission change cancels it.
export function measurementKey(peer: Peer, running: boolean) {
  return JSON.stringify([peer.id, peer.ip, running, peer.outbound, peer.vnet]);
}

export function resultForRoute(result: PingResult | null, routeKey: string) {
  // The retry hint still applies when the next status update shows the new route.
  if (result?.outcome === 'route_changed') return result;
  return result?.routeKey === routeKey ? result : null;
}

export function pingLabel(result: PingResult, t: typeof en) {
  if (result.outcome === 'cancelled') return '';
  if (result.outcome === 'done') {
    return result.rttMs == null ? t.unreachable : result.rttMs.toFixed(1) + ' ms';
  }
  return Object.prototype.hasOwnProperty.call(t.pingErrors, result.outcome)
    ? t.pingErrors[result.outcome as keyof typeof t.pingErrors]
    : t.ping_failed;
}

export function errorLabel(error: string, t: typeof en) {
  return Object.prototype.hasOwnProperty.call(t.errors, error)
    ? t.errors[error as keyof typeof t.errors]
    : error;
}

export function routeLabel(p: Peer, t: typeof en) {
  if (!p.outbound) return t.inbound_only;
  if (!p.vnet) return t.no_vnet;
  if (p.path === 'relay') return t.relay;
  if (p.path !== 'direct') return t.idle;
  return p.latency == null ? t.direct : t.direct + ' · ' + p.latency + ' ms';
}

export function bytes(n: number) {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1000 && i < units.length - 1) {
    n /= 1000;
    i++;
  }
  return n.toFixed(i && n < 10 ? 1 : 0) + ' ' + units[i];
}

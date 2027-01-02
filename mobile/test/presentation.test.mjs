import assert from 'node:assert/strict';
import test from 'node:test';
import {
  bytes,
  errorLabel,
  measurementKey,
  normalizeAddress,
  pingLabel,
  relayEstimate,
  resultForRoute,
  routeLabel,
} from '../src/presentation.ts';
import {en, zh} from '../src/strings.ts';

const peer = {
  id: '17',
  name: 'nas',
  ip: '10.0.0.1',
  outbound: true,
  vnet: true,
  path: 'relay',
  routeKey: 'relay-5',
  latency: 63,
};

test('an in-flight measurement belongs to a node and permission state, not just an IP', () => {
  const key = measurementKey(peer, true);
  for (const change of [{id: '18'}, {outbound: false}, {vnet: false}]) {
    assert.notEqual(measurementKey({...peer, ...change}, true), key);
  }
  assert.notEqual(measurementKey(peer, false), key);
  assert.equal(measurementKey({...peer, latency: 94}, true), key);
  assert.equal(measurementKey({...peer, routeKey: 'relay-9'}, true), key);
});

test('completed measurements stay only on the route actually measured', () => {
  const sample = {routeKey: peer.routeKey, outcome: 'done', rttMs: 12};
  assert.equal(resultForRoute(sample, peer.routeKey), sample);
  assert.equal(resultForRoute(sample, 'relay-9'), null);
  assert.equal(resultForRoute(sample, 'direct'), null);
  assert.equal(resultForRoute(null, peer.routeKey), null);
});

test('absent RTT preserves the cause and cancellation stays silent', () => {
  for (const t of [en, zh]) {
    const outcomes = [
      'refused',
      'connect_timeout',
      'unsupported',
      'unknown_node',
      'not_allowed',
      'myself',
      'busy',
      'unreachable',
      'done',
    ];
    const labels = outcomes.map((outcome) => pingLabel({outcome, rttMs: null}, t));
    assert.equal(new Set(labels).size, outcomes.length);
    assert.equal(pingLabel({outcome: 'cancelled', rttMs: null}, t), '');
    assert.equal(pingLabel({outcome: 'done', rttMs: 0}, t), '0.0 ms');
    assert.equal(pingLabel({outcome: 'future', rttMs: null}, t), t.ping_failed);
  }
});

test('login failures follow the current locale while native messages pass through', () => {
  assert.match(errorLabel('login.https', en), /HTTPS/);
  assert.match(errorLabel('login.denied', en), /denied/);
  assert.match(errorLabel('login.denied', zh), /拒绝/);
  assert.equal(errorLabel('VPN permission required', en), 'VPN permission required');
});

test('address entry accepts full-width punctuation from Chinese keyboards', () => {
  assert.equal(normalizeAddress('https：／／join。example．com：8443'), 'https://join.example.com:8443');
});

test('relay latency is an estimate and never appears as a measured result', () => {
  assert.equal(routeLabel(peer, zh), '中继');
  assert.equal(relayEstimate(peer), 63);
  assert.equal(relayEstimate({...peer, latency: null}), null);
  const direct = {...peer, path: 'direct', latency: 0};
  assert.equal(routeLabel(direct, en), 'Direct · 0 ms');
  assert.equal(relayEstimate(direct), null);
});

test('a stale path cannot hide access restrictions or an unavailable adapter', () => {
  for (const [change, label] of [
    [{outbound: false}, zh.inbound_only],
    [{vnet: false}, zh.no_vnet],
    [{path: ''}, zh.idle],
  ]) {
    const device = {...peer, ...change};
    assert.equal(routeLabel(device, zh), label);
    assert.equal(relayEstimate(device), null);
  }
});

test('traffic counters support bytes and large transfers', () => {
  assert.equal(bytes(0), '0 B');
  assert.equal(bytes(1234), '1.2 KB');
  assert.equal(bytes(12_000_000_000), '12 GB');
});

/**
 * Unit coverage for `findBestEndpointMatch` — the URL→endpoint matcher behind
 * `linkClientCallsToEndpoints`.
 *
 * Regression for GH#2210: a conflicting HTTP method used to score the same as
 * an unknown one (1.0), so an explicit `fetch('/v1/orders', { method: 'POST' })`
 * was linked to GET /v1/orders with confidence 1 whenever GET came first in
 * the endpoint list.
 */

import { describe, expect, it } from 'vitest';
import { findBestEndpointMatch } from '../../src/topology/topology-endpoints.js';
import type { EndpointRow } from '../../src/topology/topology-types.js';

type EndpointWithService = EndpointRow & { service_name: string };

function ep(id: number, method: string | null, path: string): EndpointWithService {
  return {
    id,
    contract_id: 1,
    service_id: 1,
    method,
    path,
    operation_id: null,
    request_schema: null,
    response_schema: null,
    metadata: null,
    service_name: 'catalog',
  };
}

describe('findBestEndpointMatch — method awareness (GH#2210)', () => {
  const getOrders = ep(1, 'GET', '/v1/orders');
  const postOrders = ep(2, 'POST', '/v1/orders');

  it('matches the endpoint whose method equals the call method', () => {
    const match = findBestEndpointMatch('/v1/orders', 'POST', [getOrders, postOrders]);
    expect(match?.id).toBe(postOrders.id);
    expect(match?.confidence).toBe(1);
  });

  it('never awards full confidence to a conflicting method when a matching endpoint exists', () => {
    // Both iteration orders must land on POST — the old first-wins tie picked GET.
    const forward = findBestEndpointMatch('/v1/orders', 'POST', [getOrders, postOrders]);
    const reversed = findBestEndpointMatch('/v1/orders', 'POST', [postOrders, getOrders]);
    expect(forward?.id).toBe(postOrders.id);
    expect(reversed?.id).toBe(postOrders.id);
  });

  it('keeps a conflicting exact match as a last resort, at reduced confidence', () => {
    // No POST endpoint exists — the call still links (recall over silence for
    // stale contracts), but clearly demoted below partial matches.
    const match = findBestEndpointMatch('/v1/orders', 'POST', [getOrders]);
    expect(match?.id).toBe(getOrders.id);
    expect(match?.confidence).toBeGreaterThan(0);
    expect(match?.confidence).toBeLessThan(0.7);
  });

  it('demotes a conflicting exact match below a non-conflicting partial match', () => {
    // POST /v1/orders: exact-but-conflicting GET /v1/orders vs partial
    // GET /orders (suffix match, 0.7) — a verb conflict must not win over a
    // path-similar endpoint that carries no contradiction.
    const match = findBestEndpointMatch('/v1/orders', 'POST', [
      ep(3, 'GET', '/v1/orders'),
      ep(4, 'GET', '/orders'),
    ]);
    expect(match?.id).toBe(4);
    expect(match?.confidence).toBe(0.7);
  });

  it('prefers GET deterministically for a methodless call when both verbs exist', () => {
    const forward = findBestEndpointMatch('/v1/orders', null, [getOrders, postOrders]);
    const reversed = findBestEndpointMatch('/v1/orders', null, [postOrders, getOrders]);
    expect(forward?.id).toBe(getOrders.id);
    expect(reversed?.id).toBe(getOrders.id);
    expect(forward?.confidence).toBe(1);
  });

  it('matches a methodless call to a POST-only endpoint at full confidence', () => {
    const match = findBestEndpointMatch('/v1/orders', null, [postOrders]);
    expect(match?.id).toBe(postOrders.id);
    expect(match?.confidence).toBe(1);
  });

  it('matches an explicit-method call to an endpoint with an unknown method', () => {
    const match = findBestEndpointMatch('/v1/orders', 'POST', [ep(5, null, '/v1/orders')]);
    expect(match?.id).toBe(5);
    expect(match?.confidence).toBe(1);
  });

  it('still normalizes path params and skips generic roots', () => {
    const match = findBestEndpointMatch('/v1/orders/{id}', null, [ep(6, 'GET', '/v1/orders/{*}')]);
    expect(match?.id).toBe(6);
    expect(findBestEndpointMatch('/', null, [getOrders])).toBeNull();
  });
});

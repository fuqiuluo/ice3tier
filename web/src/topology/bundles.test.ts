import { describe, expect, it } from 'vitest'

import { type NodeId, type RouteMatrix } from '@/api/types'
import { direct, makeEntry, noRoute, viaRelays } from '@/test/fixtures'

import { bundleKind, bundlesBetween, bundleWidth, mergeHops, summariesInside } from './bundles'
import { buildTopology, pointId } from './graph'
import { pairStates, type Summary } from './pairs'

/** 1、2 在西边，3、4 在东边，5 是中间的中继，6 不在图上。4 离线。 */
const VERTEX: Record<NodeId, string> = { 1: 'west', 2: 'west', 3: 'east', 4: 'east', 5: 'hub' }
const vertexOf = (node: NodeId) => VERTEX[node] ?? null
const matrixOf = (entries: RouteMatrix['entries']): RouteMatrix => ({
  nodes: [1, 2, 3, 4, 5, 6].map((id) => ({ id, name: `n${id}`, virtual_ip: `10.66.0.${id}`, online: id !== 4 })),
  entries,
})
const OLD = { stale: true, age_secs: 900 }

describe('点和点之间、点里面', () => {
  const pairs = [
    ...pairStates(
      matrixOf([
        makeEntry(1, 2, direct(), { rtt_ms: 2 }),
        makeEntry(1, 3, direct(), { rtt_ms: 100 }),
        makeEntry(3, 1, viaRelays(5), { rtt_ms: 180 }),
        makeEntry(2, 3, viaRelays(5), { rtt_ms: 200 }),
        makeEntry(4, 1, direct(), { rtt_ms: 90, ...OLD }),
        makeEntry(1, 5, noRoute, { rtt_ms: null }),
        makeEntry(3, 6, direct(), { rtt_ms: 1 }),
      ]),
    ).values(),
  ]

  it('同一对两个方向走法不一样时只算一对；离线节点留下的、不在图上的不算', () => {
    const bundles = bundlesBetween(pairs, vertexOf)
    expect(bundles.map((bundle) => [bundle.source, bundle.target])).toEqual([
      ['east', 'west'],
      ['hub', 'west'],
    ])
    expect(bundles[0]?.summary).toEqual({ direct: 1, relayed: 1, unreachable: 0, stale: 0, rtt: 150 })
    expect(bundles[1]?.summary).toEqual({ direct: 0, relayed: 0, unreachable: 1, stale: 0, rtt: null })
  })

  it('点里面的不可达也数得出来', () => {
    expect(summariesInside(pairs, vertexOf).get('west')).toMatchObject({ direct: 1, unreachable: 0, rtt: 2 })
    const blocked = pairStates(matrixOf([makeEntry(1, 2, noRoute), makeEntry(2, 1, noRoute)])).values()
    const inside = summariesInside(blocked, vertexOf)
    expect(inside.get('west')).toMatchObject({ unreachable: 1, rtt: null })
    expect(inside.has('east')).toBe(false)
  })
})

describe('一条合并的线怎么画', () => {
  const kind = (extra: Partial<Summary>) =>
    bundleKind({ direct: 0, relayed: 0, unreachable: 0, stale: 0, rtt: null, ...extra })

  it('一半以上经中继才按中继画；没有一对有路时是不可达；只剩过期的是过期', () => {
    expect(kind({ direct: 2, relayed: 2 })).toBe('direct')
    expect(kind({ direct: 1, relayed: 2 })).toBe('relay')
    expect(kind({ direct: 1, unreachable: 5 })).toBe('direct')
    expect(kind({ unreachable: 1, stale: 3 })).toBe('none')
    expect(kind({ stale: 3 })).toBe('stale')
  })

  it('越多越粗，有上限；只有一对时和单独的一条一样', () => {
    const widths = [1, 4, 16, 10_000].map(bundleWidth)
    expect(widths[0]).toBe(1.6)
    expect([...widths].sort((a, b) => a - b)).toEqual(widths)
    expect(widths[3]).toBe(5)
  })
})

describe('mergeHops：选中的一对的路画在合并之后的点上', () => {
  it('两头在同一个点里的一段不画，剩下的重新数段', () => {
    const matrix = matrixOf([makeEntry(1, 3, viaRelays(2)), makeEntry(3, 1, direct())])
    const { highlight } = buildTopology(matrix, new Set(), { a: 1, b: 3 })
    expect(highlight).toHaveLength(3)
    const vertices = new Map(Object.entries(VERTEX).map(([id, vertex]) => [pointId(Number(id)), vertex]))
    const hops = mergeHops(highlight, (id) => vertices.get(id) ?? null)
    expect(hops.map((hop) => [hop.source, hop.target, hop.direction, hop.kind, hop.step])).toEqual([
      ['west', 'east', 'forward', 'relay', 0],
      ['east', 'west', 'reverse', 'direct', 0],
    ])
  })
})

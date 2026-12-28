import { type NodeId } from '@/api/types'

import { type HighlightHop, type LooseHop } from './graph'
import { type PairState, summarize, type Summary } from './pairs'

/**
 * 把几个节点合成一个点之后，点和点之间、点里面的节点对各是什么样。实时图按国家或地区合并（`regions.ts`），
 * 地球上按画出来挨得多近合并（`globe.ts`），都用这里的。从节点对的状态算，不从画出来的线算。纯函数。
 */

/** 节点在哪个点里；不在图上的（不知道在哪里的节点，地球上画不出来）是 `null`。 */
export type VertexOf = (node: NodeId) => string | null

/** 两个点之间全部的节点对，画成一条线。 */
export interface Bundle {
  id: string
  source: string
  target: string
  pairs: PairState[]
  summary: Summary
}

/** 点和点之间：有节点对的两个点之间一条。 */
export function bundlesBetween(pairs: Iterable<PairState>, vertexOf: VertexOf): Bundle[] {
  const groups = new Map<string, { source: string; target: string; pairs: PairState[] }>()
  for (const pair of pairs) {
    const [a, b] = [vertexOf(pair.a), vertexOf(pair.b)]
    if (a === null || b === null || a === b) continue
    const [source, target] = a < b ? [a, b] : [b, a]
    const key = `${source}|${target}`
    const group = groups.get(key) ?? { source, target, pairs: [] }
    group.pairs.push(pair)
    groups.set(key, group)
  }
  return [...groups]
    .flatMap(([key, group]): Bundle[] => {
      const summary = summarize(group.pairs)
      return summary === null ? [] : [{ id: `bundle:${key}`, ...group, summary }]
    })
    .sort((a, b) => a.id.localeCompare(b.id))
}

/** 每个点里面的节点对；里面没有节点对的点不在内。 */
export function summariesInside(pairs: Iterable<PairState>, vertexOf: VertexOf): Map<string, Summary> {
  const groups = new Map<string, PairState[]>()
  for (const pair of pairs) {
    const vertex = vertexOf(pair.a)
    if (vertex === null || vertex !== vertexOf(pair.b)) continue
    const group = groups.get(vertex) ?? []
    group.push(pair)
    groups.set(vertex, group)
  }
  return new Map(
    [...groups].flatMap(([vertex, group]) => {
      const summary = summarize(group)
      return summary === null ? [] : [[vertex, summary] as const]
    }),
  )
}

export type BundleKind = 'direct' | 'relay' | 'stale' | 'none'

/** 一条合并的线算哪一种：看现在有路的，一半以上经中继才按中继画；没有一对有路时是不可达，再没有就是过期。 */
export function bundleKind({ direct, relayed, unreachable }: Summary): BundleKind {
  if (direct + relayed === 0) return unreachable > 0 ? 'none' : 'stale'
  return relayed > direct ? 'relay' : 'direct'
}

/** 线多粗：一对和单独的一条一样，越多越粗，但涨得慢。 */
export function bundleWidth(pairs: number): number {
  return Math.min(5, 1.6 + Math.log2(Math.max(1, pairs)) * 0.6)
}

/** 选中的那一对的路画在合并之后的点上：两头在同一个点里的一段不画，剩下的按原来的先后重新数段。 */
export function mergeHops(hops: readonly HighlightHop[], vertexOf: (point: string) => string | null): LooseHop[] {
  const steps = { forward: 0, reverse: 0 }
  return hops.flatMap(({ id, source, target, direction, kind, stale }): LooseHop[] => {
    const [a, b] = [vertexOf(source), vertexOf(target)]
    if (a === null || b === null || a === b) return []
    const step = steps[direction]
    steps[direction] += 1
    return [{ id, source: a, target: b, direction, kind, stale, step }]
  })
}

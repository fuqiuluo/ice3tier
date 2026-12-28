import { type MatrixEntry, type NodeId, type RouteMatrix } from '@/api/types'

import { hopsOf } from './route'

/**
 * 一对节点现在是什么状态。实时图、地球、中继详情页都从这里取，不各自从格子或者画出来的线再推一遍。纯函数。
 *
 * 路由矩阵里一对节点最多有两格，两个方向各报各的，可能一格过期、一格没有过期，也可能走法不一样。按这个顺序定：
 *
 * 1. 一端离线时，"没有路"不算数：连不上离线的节点是理所当然的，说明不了什么。
 * 2. 剩下的里面有没过期的，就只看没过期的：过期的是节点重连之前的样子。都过期时才看过期的。
 * 3. 其中有直连就算直连；有路但都经中继算经中继；都是"没有路"算不可达。
 * 4. 代表这一对的是和状态同一种走法的格子里延迟最低的那一格，经谁、多少延迟都从它取：算直连时不拿另一个方向经中继的数，
 *    两个方向经不同的中继时，也不拿一个方向的中继配另一个方向的延迟。
 *
 * 两端都没有报、或者只剩不算数的，就没有这一对。
 *
 * 只属于一个方向的东西不在这里合并：`relay_leg` 是发送方到它自己第一个中继那一段的传输，另一个方向说的是另一段，
 * 一格过期了，也没有别的格子能顶替它。
 *
 * 总览的"不可达的节点对"比这里严：有一个方向报没有路就算。这里另一个方向有路时照画那条路。
 */
export interface PairState {
  key: string
  /** 编号小的那个节点。 */
  a: NodeId
  b: NodeId
  /** 节点报的原样：a 到 b 的那一格，和 b 到 a 的那一格。 */
  forward: MatrixEntry | null
  reverse: MatrixEntry | null
  /** 按上面的顺序，说了算的那几格。 */
  counted: readonly MatrixEntry[]
  status: 'direct' | 'relay' | 'none'
  stale: boolean
  /** 过期，而且有一端离线：只是那个节点离线之前的样子。 */
  leftover: boolean
  /** 代表这一对的那一格；没有路时是 `null`。 */
  best: MatrixEntry | null
  /** `best` 的延迟。 */
  rtt: number | null
}

/** 不分方向，编号小的在前。 */
export const pairKey = (x: NodeId, y: NodeId): string => (x < y ? `${x}-${y}` : `${y}-${x}`)

export const touches = (pair: PairState, node: NodeId): boolean => pair.a === node || pair.b === node

const hasRoute = (entry: MatrixEntry) => hopsOf(entry.from, entry.to, entry.route) !== null

/** 几格里延迟最低的那一格，没有数的排在后面；一格都没有时是 `null`。 */
export function fastest(entries: readonly MatrixEntry[]): MatrixEntry | null {
  const [first] = [...entries].sort((x, y) => (x.rtt_ms ?? Infinity) - (y.rtt_ms ?? Infinity))
  return first ?? null
}

function stateOf(forward: MatrixEntry | null, reverse: MatrixEntry | null, online: ReadonlySet<NodeId>) {
  const cells = [forward, reverse].filter((entry) => entry !== null)
  const [first] = cells
  if (first === undefined) return null
  const [a, b] = first.from < first.to ? [first.from, first.to] : [first.to, first.from]
  const reachable = online.has(a) && online.has(b)
  const meaningful = reachable ? cells : cells.filter(hasRoute)
  const fresh = meaningful.filter((entry) => !entry.stale)
  const counted = fresh.length > 0 ? fresh : meaningful
  if (counted.length === 0) return null
  const stale = fresh.length === 0
  const status = counted.some((entry) => entry.route.via === 'direct')
    ? 'direct'
    : counted.some(hasRoute)
      ? 'relay'
      : 'none'
  const best = status === 'none' ? null : fastest(counted.filter((entry) => entry.route.via === status))
  const state: PairState = {
    key: pairKey(a, b),
    a,
    b,
    forward,
    reverse,
    counted,
    status,
    stale,
    leftover: stale && !reachable,
    best,
    rtt: best?.rtt_ms ?? null,
  }
  return state
}

/** 矩阵里的全部节点对，键是 {@link pairKey}。 */
export function pairStates(matrix: RouteMatrix): Map<string, PairState> {
  const online = new Set(matrix.nodes.filter((node) => node.online).map((node) => node.id))
  const cells = new Map<string, { forward: MatrixEntry | null; reverse: MatrixEntry | null }>()
  for (const entry of matrix.entries) {
    const key = pairKey(entry.from, entry.to)
    const both = cells.get(key) ?? { forward: null, reverse: null }
    if (entry.from < entry.to) both.forward = entry
    else both.reverse = entry
    cells.set(key, both)
  }
  const states = new Map<string, PairState>()
  for (const [key, { forward, reverse }] of cells) {
    const state = stateOf(forward, reverse, online)
    if (state !== null) states.set(key, state)
  }
  return states
}

/** 几对节点放在一起。每一对只算进一类：过期的不管原来怎么走都算过期，其余的按现在的走法。 */
export interface Summary {
  direct: number
  relayed: number
  /** 两端都在线、现在没有路。 */
  unreachable: number
  stale: number
  /** 现在有路的各对延迟的中位数；都没有数时是 `null`。 */
  rtt: number | null
}

function median(values: readonly number[]): number | null {
  if (values.length === 0) return null
  const sorted = [...values].sort((a, b) => a - b)
  const middle = sorted.length >> 1
  const high = sorted[middle] ?? 0
  return sorted.length % 2 === 1 ? high : Math.round(((sorted[middle - 1] ?? 0) + high) / 2)
}

/** 离线节点留下的不算。一对都没有时是 `null`。 */
export function summarize(pairs: Iterable<PairState>): Summary | null {
  const live = [...pairs].filter((pair) => !pair.leftover)
  if (live.length === 0) return null
  const now = live.filter((pair) => !pair.stale)
  const count = (status: PairState['status']) => now.filter((pair) => pair.status === status).length
  return {
    direct: count('direct'),
    relayed: count('relay'),
    unreachable: count('none'),
    stale: live.length - now.length,
    rtt: median(now.flatMap((pair) => (pair.rtt === null ? [] : [pair.rtt]))),
  }
}

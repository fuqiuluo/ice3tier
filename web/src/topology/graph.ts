import {
  type DirectKind,
  type EntryLanes,
  type LegTransport,
  type MatrixEntry,
  type MatrixNode,
  type NodeId,
  type RouteMatrix,
} from '@/api/types'

import { type Pair } from './pair'
import { fastest, pairKey, type PairState, pairStates, touches } from './pairs'
import { cellKey, hopsOf, indexEntries } from './route'

/**
 * 把路由矩阵整理成拓扑图要画的点和线。纯函数，不依赖画图的库，方便测试。
 *
 * - 每个节点一个点，按名字排，位置不随数据变。relay 少、别的节点多时 relay 排在中间一圈、其余排在外面一圈；
 *   不然全部排成一圈。
 *   两圈都横向拉宽成椭圆（画布是宽的）；外圈转一个角度，让外圈的点不和里圈的点对齐，线就少从点上穿过。
 * - 一条线笔直连过去会压到别的点时，弯成一道弧绕开（`bend`）。
 * - 画不画线、是不是过期、通不通，都按那一对节点的状态（`pairs.ts`），不看单独的格子。
 * - 两个节点之间每一种连法一条线，直连一条，经某几个 relay 一条（线连着这两个节点，写着经谁）。
 *   两个方向走同一种连法时合成一条，不一样时各一条、带方向，并排弯开。不可达的一对画一条表示不可达的线。
 * - 选中了一个节点时只画它的线。选中了一对（A、B）时只画这两个方向的路，一段一段带方向；这一对不可达时画那条不可达的线。
 */

/** 节点卡片的大小：relay 和别的节点一样大，靠卡片上的标签分。 */
export const NODE_BOX = { width: 176, height: 56 } as const
export const RELAY_BOX = NODE_BOX

export const NODE_GAP = 30
const RELAY_GAP = 48
/** 外圈和里圈之间至少留这么宽，线才看得清。 */
const RING_GAP = 190
const MIN_OUTER = 170
/** 横向拉宽：圆变成椭圆，配合宽的画布。 */
export const STRETCH_X = 1.6
/** 不拉宽，就是圆：画布不比高宽多少时（手机）用它，缩进画布时点才不至于太小。 */
export const STRETCH_NONE = 1
/** 线离别的卡片至少这么远，近了就弯开。 */
const LINE_CLEARANCE = 18

export const pointId = (id: NodeId): string => `n:${id}`

/** 图上的一个框：编号、中心的坐标、大小。 */
export interface Box {
  id: string
  /** 中心的坐标。 */
  x: number
  y: number
  width: number
  height: number
}

export interface TopoPoint extends Box {
  node: MatrixNode
  relay: boolean
  /** 选中的 A 或 B。 */
  picked: 'a' | 'b' | null
}

/**
 * 两个节点之间的一种连法。`source` 是编号小的那个节点；`forward` 是 source 到 target 这个方向走它，`reverse` 反过来。
 */
export interface TopoLink {
  id: string
  source: string
  target: string
  /** `lane` 是 ice3proxy：两个节点之间单独的 TCP 连接，带它们之间的 TCP 流。 */
  kind: 'direct' | 'relay' | 'lane'
  /** 经过的 relay，从 source 一侧数起；直连是空的。 */
  relays: NodeId[]
  forward: boolean
  reverse: boolean
  /**
   * 经的 relay 就是两端之一（一端自己是 relay，另一端在它上面有会话）：中间没有别的节点，流量直接走这条会话。
   * 发送方就是那个 relay 时，节点报不出到 relay 那一段的传输和延迟。
   */
  session: boolean
  /** 那一对节点的状态是过期的。 */
  stale: boolean
  /** 离线节点留下的：图上平时不画，停在它的一端上才画。 */
  leftover: boolean
  /** 走它的方向里最低的全程延迟，只看说了算的（见 `PairState.counted`）。 */
  rtt: number | null
  /** 直连是怎么建立的（两个方向里先报出来的那个），只看说了算的。 */
  directKind: DirectKind | null
  /**
   * 经 relay 时到第一个 relay 那一段的传输；有一头走 TCP 就是 TCP。不知道是 `null`。
   * 两个方向说的是两头各自的那一段，所以过期的那一头也算：没有别的地方说得出它那一段走什么。
   */
  transport: LegTransport | null
  /** 走它的格子（一个方向算一格），source 到 target 的在前；过期的也在里面。 */
  entries: MatrixEntry[]
  /** 经 relay 时每一段（从 source 数起）两头之间直连的延迟；那两头之间不是直连、没有数时是 `null`。直连是空的。 */
  legs: { from: NodeId; to: NodeId; rtt: number | null; stale: boolean }[]
  /** ice3proxy 的连接：两头各自报的里取大的（同一批连接两头都看得到，不相加）。不是 `lane` 时是 `null`。 */
  lanes: EntryLanes | null
  /** 同一对节点之间的第几条、一共几条：几条时各自弯开。 */
  index: number
  siblings: number
  /** 绕开别的卡片要弯多少（见 `bendAround`）；0 是直线。 */
  bend: number
}

export interface Unreachable {
  id: string
  source: string
  target: string
  stale: boolean
  bend: number
}

export interface HighlightHop {
  id: string
  source: string
  target: string
  direction: 'forward' | 'reverse'
  kind: 'direct' | 'relay'
  stale: boolean
  /** 两个方向走同一段时各自弯向一侧。 */
  index: number
  siblings: number
  /** 这个方向的第几段，从 0 起。 */
  step: number
  bend: number
}

/** 选中了什么：一个节点，或者一对。 */
export type Focus = { kind: 'node'; id: NodeId } | { kind: 'pair'; a: NodeId; b: NodeId }

export interface TopologyShape {
  points: TopoPoint[]
  /** 真正选中的 A 和 B：不在这个网络里的（刚被删掉，或者地址里写错了）不算，两个是同一个节点时只算 A。 */
  picked: Pair
  /** 全部节点对的状态。选中了一个节点时，它离线之前留下的那些也算数（不是 `leftover`）：点它就是要看这些。 */
  pairs: ReadonlyMap<string, PairState>
  /** 要画线的节点对：没有选时是全部，选中一个节点时是它的。选中一对时只画它的路（`highlight`），这里没有；它不可达时才在这里。 */
  drawn: PairState[]
  /** `drawn` 里每一对的线。 */
  links: TopoLink[]
  unreachable: Unreachable[]
  focus: Focus | null
  /** 选中的那一对两个方向的路。没有选、矩阵里没有这个方向、或者这一对不可达时是空的。 */
  highlight: HighlightHop[]
  forward: MatrixEntry | null
  reverse: MatrixEntry | null
  /** 选中之后跟它有关的点，图上其余的变暗。没有选时是空的。 */
  involved: Set<string>
  /** 排的时候横向拉宽了多少（`STRETCH_X` 或 `STRETCH_NONE`）。 */
  stretch: number
}

/** 一圈放 `count` 个框，半径至少要多大。 */
export function ring(count: number, width: number, gap: number, minRadius: number): number {
  if (count <= 1) return minRadius
  // 相邻两个点的中心相距 2r·sin(π/n)，要放得下一个点再加上间隔。
  return Math.max(minRadius, Math.ceil((width + gap) / (2 * Math.sin(Math.PI / count))))
}

const TOP = -Math.PI / 2

function angleOf(count: number, index: number, start: number): number {
  return start + (2 * Math.PI * index) / Math.max(1, count)
}

function place(count: number, radius: number, index: number, stretch: number, start = TOP): { x: number; y: number } {
  if (count === 1 && radius === 0) return { x: 0, y: 0 }
  // 从 start 开始顺时针排，横向拉宽。
  const angle = angleOf(count, index, start)
  return { x: Math.round(radius * stretch * Math.cos(angle)), y: Math.round(radius * Math.sin(angle)) }
}

/** 两个角度相差多少（0 到 π）。 */
function angleGap(a: number, b: number): number {
  const gap = Math.abs(a - b) % (2 * Math.PI)
  return gap > Math.PI ? 2 * Math.PI - gap : gap
}

/**
 * 外圈从哪个角度开始排：离里圈每个点的方向都尽量远（里圈的点挡在外圈的点和圆心之间时，线会从它上面穿过）；
 * 一样远时挑外圈的点更靠左右两边的（画布是宽的，上下没那么多地方）。
 */
function outerStart(outer: number, inner: number): number {
  if (outer === 0) return TOP
  const innerAngles = inner <= 1 ? [] : Array.from({ length: inner }, (_, index) => angleOf(inner, index, TOP))
  const step = (2 * Math.PI) / outer
  let best = { start: TOP, gap: -1, upright: Number.POSITIVE_INFINITY }
  for (let k = 0; k < 24; k += 1) {
    const start = TOP + (step * k) / 24
    const angles = Array.from({ length: outer }, (_, index) => angleOf(outer, index, start))
    const gap = Math.min(Math.PI, ...angles.flatMap((angle) => innerAngles.map((other) => angleGap(angle, other))))
    const upright = angles.reduce((total, angle) => total + Math.abs(Math.sin(angle)), 0)
    if (gap > best.gap + 1e-6 || (Math.abs(gap - best.gap) <= 1e-6 && upright < best.upright - 1e-6)) {
      best = { start, gap, upright }
    }
  }
  return best.start
}

export const byName = (a: MatrixNode, b: MatrixNode) => a.name.localeCompare(b.name, undefined, { numeric: true })

/**
 * relay 少、别的节点多时，relay 是中心：排在里圈，别的节点围着它。relay 和别的节点差不多多时（大家多半互相直连），
 * 全部排成一圈：点都在圈上，两点之间的线不会从第三个点上穿过。
 */
function asHub(relays: number, others: number): boolean {
  return relays > 0 && others >= Math.max(3, 2 * relays)
}

function layout(matrix: RouteMatrix, relays: ReadonlySet<NodeId>, chosen: Pair, stretch: number): TopoPoint[] {
  const hub = asHub(
    matrix.nodes.filter((node) => relays.has(node.id)).length,
    matrix.nodes.filter((node) => !relays.has(node.id)).length,
  )
  const inner = hub ? matrix.nodes.filter((node) => relays.has(node.id)).sort(byName) : []
  const outer = (hub ? matrix.nodes.filter((node) => !relays.has(node.id)) : [...matrix.nodes]).sort(byName)
  const innerRadius = inner.length <= 1 ? 0 : ring(inner.length, RELAY_BOX.width, RELAY_GAP, 110)
  const outerRadius = ring(
    outer.length,
    NODE_BOX.width,
    NODE_GAP,
    inner.length === 0 ? MIN_OUTER : innerRadius + RING_GAP,
  )
  const picked = (id: NodeId): TopoPoint['picked'] => (chosen.a === id ? 'a' : chosen.b === id ? 'b' : null)
  const start = outerStart(outer.length, inner.length)
  return [
    ...inner.map((node, index) => ({
      id: pointId(node.id),
      node,
      relay: true,
      ...place(inner.length, innerRadius, index, stretch),
      ...RELAY_BOX,
      picked: picked(node.id),
    })),
    ...outer.map((node, index) => ({
      id: pointId(node.id),
      node,
      relay: relays.has(node.id),
      ...place(outer.length, outer.length === 1 && inner.length === 0 ? 0 : outerRadius, index, stretch, start),
      ...NODE_BOX,
      picked: picked(node.id),
    })),
  ]
}

/**
 * 一条线笔直连过去会不会压到别的卡片；会的话弯多少。返回的是二次贝塞尔曲线控制点离两端中点的距离，
 * 沿"从坐标小的一端指向大的一端"的方向左手边的法线算（和 `curveBetween` 一个方向），负数弯向另一边。
 * 只看压得最深的那一张卡片；弯开之后曲线在它那里离它至少 `LINE_CLEARANCE`。
 */
export function bendAround(points: readonly Box[], sourceId: string, targetId: string): number {
  const source = points.find((point) => point.id === sourceId)
  const target = points.find((point) => point.id === targetId)
  if (source === undefined || target === undefined) return 0
  const [low, high] =
    source.x < target.x || (source.x === target.x && source.y < target.y) ? [source, target] : [target, source]
  const dx = high.x - low.x
  const dy = high.y - low.y
  const length = Math.hypot(dx, dy)
  if (length === 0) return 0
  const nx = -dy / length
  const ny = dx / length
  let bend = 0
  for (const point of points) {
    if (point === source || point === target) continue
    const along = ((point.x - low.x) * dx + (point.y - low.y) * dy) / (length * length)
    if (along <= 0.05 || along >= 0.95) continue
    const side = (point.x - low.x) * nx + (point.y - low.y) * ny
    // 卡片在法线方向上伸出多远。
    const reach = (Math.abs(nx) * point.width) / 2 + (Math.abs(ny) * point.height) / 2
    const short = reach + LINE_CLEARANCE - Math.abs(side)
    if (short <= 0) continue
    // 曲线在 along 处离直线 2·t·(1−t)·控制点的距离；朝卡片的另一边弯。
    const needed = (short / (2 * along * (1 - along))) * (side >= 0 ? -1 : 1)
    if (Math.abs(needed) > Math.abs(bend)) bend = needed
  }
  const limit = length * 0.9
  return Math.round(Math.max(-limit, Math.min(limit, bend)))
}

/** 高亮的一段，还没有排开。 */
export type LooseHop = Omit<HighlightHop, 'index' | 'siblings' | 'bend'>

/** 两个方向走同一段（例如两边都是直连）时，一条往一侧弯，一条往另一侧弯，不叠在一起；再绕开别的卡片。 */
export function spreadHops(hops: readonly LooseHop[], boxes: readonly Box[]): HighlightHop[] {
  const keyOf = (hop: LooseHop) => [hop.source, hop.target].sort().join('|')
  const uses = new Map<string, number>()
  for (const hop of hops) uses.set(keyOf(hop), (uses.get(keyOf(hop)) ?? 0) + 1)
  const seen = new Map<string, number>()
  return hops.map((hop) => {
    const key = keyOf(hop)
    const index = seen.get(key) ?? 0
    seen.set(key, index + 1)
    return { ...hop, index, siblings: uses.get(key) ?? 1, bend: bendAround(boxes, hop.source, hop.target) }
  })
}

function highlightOf(
  forward: MatrixEntry | null,
  reverse: MatrixEntry | null,
  known: ReadonlySet<NodeId>,
  points: readonly TopoPoint[],
): HighlightHop[] {
  const legs = [
    { direction: 'forward' as const, entry: forward },
    { direction: 'reverse' as const, entry: reverse },
  ]
  const hops: LooseHop[] = []
  for (const { direction, entry } of legs) {
    if (entry === null) continue
    const path = hopsOf(entry.from, entry.to, entry.route)
    // 无路可走，或者经过一个不在这个网络里的节点：没有可画的。
    if (!path?.every((id) => known.has(id))) continue
    for (let step = 0; step < path.length - 1; step += 1) {
      const from = path[step] ?? 0
      const to = path[step + 1] ?? 0
      hops.push({
        id: `hl:${direction}:${step}`,
        source: pointId(from),
        target: pointId(to),
        direction,
        kind: entry.route.via === 'direct' ? 'direct' : 'relay',
        stale: entry.stale,
        step,
      })
    }
  }
  return spreadHops(hops, points)
}

/** 一格画成哪一种连法：经过的 relay 从 `first` 那一头数起，两个方向经同一串 relay 时是同一种。没有路是 `null`。 */
function methodOf(entry: MatrixEntry, first: NodeId): { key: string; relays: NodeId[] } | null {
  if (hopsOf(entry.from, entry.to, entry.route) === null) return null
  const passed = entry.route.via === 'relay' ? entry.route.relays : []
  const relays = entry.from === first ? [...passed] : [...passed].reverse()
  return { key: entry.route.via === 'direct' ? 'direct' : relays.join('.'), relays }
}

type Line = Omit<TopoLink, 'index' | 'siblings' | 'bend'>

/** 一对节点的线：说了算的格子每一种连法一条，直连在前。经过一个不在这个网络里的节点（刚被删掉）的路画不出来。 */
function linesOf(pair: PairState, pairs: ReadonlyMap<string, PairState>, known: ReadonlySet<NodeId>): Line[] {
  const methods = new Map<string, NodeId[]>()
  for (const entry of pair.counted) {
    const method = methodOf(entry, pair.a)
    if (method?.relays.every((id) => known.has(id))) methods.set(method.key, method.relays)
  }
  const lines = [...methods].map(([key, relays]): Line => {
    const kind = key === 'direct' ? 'direct' : 'relay'
    // 没有说了算、但走法一样的那一格也在这条线上：它的方向和它那一头的传输没有别的来源。
    const uses = (entry: MatrixEntry | null) => entry !== null && methodOf(entry, pair.a)?.key === key
    const entries = [pair.forward, pair.reverse].filter((entry) => entry !== null).filter(uses)
    const counted = entries.filter((entry) => pair.counted.includes(entry))
    const transports = entries.map((entry) => entry.relay_leg ?? null)
    const session = kind === 'relay' && relays.every((id) => id === pair.a || id === pair.b)
    return {
      id: `link:${pair.key}:${key}`,
      source: pointId(pair.a),
      target: pointId(pair.b),
      kind,
      relays,
      forward: uses(pair.forward),
      reverse: uses(pair.reverse),
      session,
      stale: pair.stale,
      leftover: pair.leftover,
      rtt: fastest(counted)?.rtt_ms ?? null,
      directKind: counted.find((entry) => entry.direct != null)?.direct ?? null,
      transport: transports.includes('tcp') ? 'tcp' : (transports.find((leg) => leg !== null) ?? null),
      entries,
      legs: kind === 'direct' || session ? [] : legsOf([pair.a, ...relays, pair.b], pairs),
      lanes: null,
    }
  })
  const lane = laneOf(pair)
  return [
    ...lines.sort((x, y) => Number(x.kind === 'relay') - Number(y.kind === 'relay') || x.id.localeCompare(y.id)),
    ...(lane === null ? [] : [lane]),
  ]
}

/** 一条路每一段两头之间直连的延迟。经的 relay 就是终点自己时（连对端自己的 relay），没有"自己到自己"那一段。 */
function legsOf(path: readonly NodeId[], pairs: ReadonlyMap<string, PairState>): TopoLink['legs'] {
  return path
    .slice(1)
    .map((to, step) => {
      const from = path[step] ?? 0
      const pair = pairs.get(pairKey(from, to))
      const direct = pair?.status === 'direct' ? pair : undefined
      return { from, to, rtt: direct?.rtt ?? null, stale: direct?.stale ?? false }
    })
    .filter((leg) => leg.from !== leg.to)
}

/** ice3proxy：两个节点之间有连接（在用的、空闲的、或者控制连接）时另有一条线。连接是两头共用的，两个方向都算。 */
function laneOf(pair: PairState): Line | null {
  const reports = [pair.forward, pair.reverse].flatMap((entry) =>
    entry?.lanes == null || entry.stale ? [] : [entry.lanes],
  )
  const lanes = {
    control: reports.some((report) => report.control),
    in_use: Math.max(0, ...reports.map((report) => report.in_use)),
    idle: Math.max(0, ...reports.map((report) => report.idle)),
  }
  if (!lanes.control && lanes.in_use === 0 && lanes.idle === 0) return null
  return {
    id: `link:${pair.key}:lane`,
    source: pointId(pair.a),
    target: pointId(pair.b),
    kind: 'lane',
    relays: [],
    forward: true,
    reverse: true,
    session: false,
    stale: false,
    leftover: false,
    rtt: null,
    directKind: null,
    transport: 'tcp',
    entries: [],
    legs: [],
    lanes,
  }
}

function focusOf(chosen: Pair): Focus | null {
  if (chosen.a !== null && chosen.b !== null) return { kind: 'pair', a: chosen.a, b: chosen.b }
  const id = chosen.a ?? chosen.b
  return id === null ? null : { kind: 'node', id }
}

/**
 * `relays` 是启用了 relay 的节点（取自节点列表）。路由里作为中间一跳出现过的节点也当作 relay 画：
 * 它可能刚被关掉，但路还是经它走的。`picked` 是选中的 A 和 B，不在这个网络里的当作没有选。
 */
export function buildTopology(
  matrix: RouteMatrix,
  relays: ReadonlySet<NodeId>,
  picked: Pair | null,
  stretch: number = STRETCH_X,
): TopologyShape {
  const known = new Set(matrix.nodes.map((node) => node.id))
  const relayIds = new Set([...relays].filter((id) => known.has(id)))
  for (const entry of matrix.entries) {
    if (entry.route.via === 'relay') for (const id of entry.route.relays) if (known.has(id)) relayIds.add(id)
  }
  const existing = (id: NodeId | null | undefined) => (id != null && known.has(id) ? id : null)
  const a = existing(picked?.a)
  const b = existing(picked?.b)
  const chosen: Pair = { a, b: b === a ? null : b }
  const focus = focusOf(chosen)
  const points = layout(matrix, relayIds, chosen, stretch)
  const pairs = pairStates(matrix)
  if (focus?.kind === 'node') {
    for (const [key, pair] of pairs) if (touches(pair, focus.id)) pairs.set(key, { ...pair, leftover: false })
  }

  const chosenPair = focus?.kind === 'pair' ? pairs.get(pairKey(focus.a, focus.b)) : undefined
  const blocked = chosenPair?.status === 'none'

  const drawn = [...pairs.values()].flatMap((pair) => {
    if (!known.has(pair.a) || !known.has(pair.b)) return []
    if (focus === null) return [pair]
    if (focus.kind === 'pair') return blocked && pair === chosenPair ? [pair] : []
    return touches(pair, focus.id) ? [pair] : []
  })
  const links = drawn.flatMap((pair) => {
    const lines = linesOf(pair, pairs, known)
    return lines.map((line, index) => ({
      ...line,
      index,
      siblings: lines.length,
      bend: bendAround(points, line.source, line.target),
    }))
  })
  const unreachable = drawn.flatMap((pair): Unreachable[] => {
    if (pair.status !== 'none') return []
    const [source, target] = [pointId(pair.a), pointId(pair.b)]
    return [{ id: `none:${pair.key}`, source, target, stale: pair.stale, bend: bendAround(points, source, target) }]
  })

  const index = indexEntries(matrix.entries)
  const cell = (from: NodeId, to: NodeId) => index.get(cellKey(from, to)) ?? null
  const [forward, reverse] = focus?.kind === 'pair' ? [cell(focus.a, focus.b), cell(focus.b, focus.a)] : [null, null]
  const highlight = blocked ? [] : highlightOf(forward, reverse, known, points)
  const involved = new Set<string>()
  if (focus !== null) {
    for (const id of focus.kind === 'pair' ? [focus.a, focus.b] : [focus.id]) involved.add(pointId(id))
    for (const line of [...links, ...unreachable, ...highlight]) {
      involved.add(line.source)
      involved.add(line.target)
    }
    for (const link of links) for (const relay of link.relays) involved.add(pointId(relay))
  }

  return {
    points,
    picked: chosen,
    pairs,
    drawn,
    links: links.sort((a, b) => a.id.localeCompare(b.id)),
    unreachable: unreachable.sort((a, b) => a.id.localeCompare(b.id)),
    focus,
    highlight,
    forward,
    reverse,
    involved,
    stretch,
  }
}

/** 布局的指纹：有哪些框、各在哪里。不变时画布不用重新缩放，拖开的卡片也还算数。 */
export function layoutSignature(boxes: readonly Box[]): string {
  return boxes.map((box) => `${box.id}@${box.x},${box.y}`).join(' ')
}

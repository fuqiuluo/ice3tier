import { type MatrixNode } from '@/api/types'

import { type Bundle, type BundleKind, bundleKind, bundlesBetween, mergeHops, summariesInside } from './bundles'
import { type LatLon } from './countries'
import { byName, pointId, type TopologyShape } from './graph'
import { textWidth } from './labels'
import { type Summary } from './pairs'

/**
 * 地球视图的几何：点在球上的哪里、画出来在画布的哪里、离得近的合成一个、名字往哪边写。纯函数。
 *
 * 球和弧线由 cobe 画（WebGL），节点的点和名字是盖在上面的网页元素，所以这里要和它用一样的投影
 * （它的 `phi`、`theta`、`scale`，球的半径是画布高度的 0.4 倍）。cobe 的版本因此是写死的，换版本时要核对这里。
 */

const RADIANS = Math.PI / 180
/** 不放大时球的半径占画布高度的多少。 */
const RADIUS = 0.4

type Vector = readonly [number, number, number]

const vectorOf = ({ lat, lon }: LatLon): Vector => [
  Math.cos(lat * RADIANS) * Math.cos(lon * RADIANS),
  Math.sin(lat * RADIANS),
  -Math.cos(lat * RADIANS) * Math.sin(lon * RADIANS),
]

const placeOf = ([x, y, z]: Vector): LatLon => ({
  lat: Math.atan2(y, Math.hypot(x, z)) / RADIANS,
  lon: Math.atan2(-z, x) / RADIANS,
})

/** 地球转到哪里、放大多少。`phi`、`theta` 是弧度，`theta` 是正对着的纬度。 */
export interface View {
  phi: number
  theta: number
  scale: number
}

export interface Size {
  width: number
  height: number
}

/** 把 `at` 转到正中。 */
export function facing(at: LatLon): Pick<View, 'phi' | 'theta'> {
  return { phi: -Math.PI / 2 - at.lon * RADIANS, theta: at.lat * RADIANS }
}

/** 球的半径，像素。 */
export const radiusOf = (scale: number, size: Size): number => size.height * RADIUS * scale

export interface Projected {
  x: number
  y: number
  /** 在朝着我们的这一面；转到背面的看不见。 */
  visible: boolean
}

/** 球面上的一点画在画布的哪里，左上角是原点。 */
export function project(at: LatLon, view: View, size: Size): Projected {
  const [x, y, z] = vectorOf(at)
  const turnedX = Math.cos(view.phi) * x + Math.sin(view.phi) * z
  const turnedZ = Math.cos(view.phi) * z - Math.sin(view.phi) * x
  const up = Math.cos(view.theta) * y - Math.sin(view.theta) * turnedZ
  const toward = Math.sin(view.theta) * y + Math.cos(view.theta) * turnedZ
  const radius = radiusOf(view.scale, size)
  return { x: size.width / 2 + turnedX * radius, y: size.height / 2 - up * radius, visible: toward > 0 }
}

/** 拖动 `dx`、`dy` 像素之后的样子：指着的地方跟着手走。不翻过两极。 */
export function dragged(view: View, dx: number, dy: number, size: Size): View {
  const radius = Math.max(1, radiusOf(view.scale, size))
  const limit = 80 * RADIANS
  return {
    ...view,
    phi: view.phi + dx / radius,
    theta: Math.max(-limit, Math.min(limit, view.theta + dy / radius)),
  }
}

/** 地球上的一个节点。 */
export interface Place extends LatLon {
  node: MatrixNode
  /** 城市的名字；只知道国家、画在国家中心的是 `null`。 */
  city: string | null
  country: string | null
}

/** 画成一个点的几个节点。 */
export interface Cluster extends LatLon {
  id: string
  places: Place[]
}

function dot(a: Vector, b: Vector): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/**
 * 挨得近的合成一个点：每次合并最近的两个，直到哪两个之间都至少隔 `angle` 弧度。
 * 合成的点在它们的重心。编号取里面的一个坐标，不取节点：节点换了地方，原来那个点还是那个点。
 */
export function clusterPlaces(places: readonly Place[], angle: number): Cluster[] {
  const spots = new Map<string, { places: Place[]; sum: Vector; at: Vector }>()
  // 同一个坐标的（同一个城市、同一个国家的中心）先合起来，后面要比的就少了。
  for (const place of places) {
    const key = `${place.lat},${place.lon}`
    const vector = vectorOf(place)
    const spot = spots.get(key)
    if (spot === undefined) spots.set(key, { places: [place], sum: vector, at: vector })
    else {
      spot.places.push(place)
      spot.sum = [spot.sum[0] + vector[0], spot.sum[1] + vector[1], spot.sum[2] + vector[2]]
    }
  }
  const groups = [...spots.values()]
  const near = Math.cos(angle)
  for (;;) {
    let best = { a: -1, b: -1, close: near }
    for (let a = 0; a < groups.length; a += 1) {
      for (let b = a + 1; b < groups.length; b += 1) {
        const [first, second] = [groups[a], groups[b]]
        if (first === undefined || second === undefined) continue
        const close = dot(first.at, second.at)
        if (close > best.close) best = { a, b, close }
      }
    }
    const [first, second] = [groups[best.a], groups[best.b]]
    if (first === undefined || second === undefined) break
    first.places.push(...second.places)
    first.sum = [first.sum[0] + second.sum[0], first.sum[1] + second.sum[1], first.sum[2] + second.sum[2]]
    const length = Math.hypot(...first.sum) || 1
    first.at = [first.sum[0] / length, first.sum[1] / length, first.sum[2] / length]
    groups.splice(best.b, 1)
  }
  return groups
    .map((group) => ({
      id: `c:${group.places.map((place) => `${place.lat},${place.lon}`).sort()[0] ?? ''}`,
      places: group.places.sort((a, b) => byName(a.node, b.node)),
      ...placeOf(group.at),
    }))
    .sort((a, b) => b.places.length - a.places.length || a.id.localeCompare(b.id, undefined, { numeric: true }))
}

/** 两个点画出来至少隔这么多像素，近了就合并。 */
export const CLUSTER_GAP = 34

export const MAX_SCALE = 8

/** 放大到球的直径是画布短边的九成：整个球都看得见，也没有小到浪费地方。 */
export const minScale = (size: Size): number => (0.45 * Math.min(size.width, size.height)) / (RADIUS * size.height)

export const clampScale = (scale: number, size: Size): number => Math.max(minScale(size), Math.min(MAX_SCALE, scale))

/** 画布的大小变了：球和画布短边的比例不变。 */
export const refit = (scale: number, before: Size, after: Size): number =>
  clampScale((scale * minScale(after)) / minScale(before), after)

/** 放大到 `scale` 时，挨得多近（弧度）的合成一个点。 */
export const gapAngle = (scale: number, size: Size): number => CLUSTER_GAP / radiusOf(scale, size)

/** 从 `scale` 起一倍一倍地放大，到多大时这几个节点才不在一个点里；放到最大也分不开时是 `null`。 */
export function splitScale(places: readonly Place[], scale: number, size: Size): number | null {
  for (let next = scale; next < MAX_SCALE;) {
    next = Math.min(MAX_SCALE, next * 2)
    if (clusterPlaces(places, gapAngle(next, size)).length > 1) return next
  }
  return null
}

/**
 * 刚打开时看哪里：节点的重心在正中，放大到最边上的节点也看得见。节点都在一个城市时不放到最大，还看得出是哪个国家。
 */
export function homeView(places: readonly LatLon[], size: Size): View {
  const whole = minScale(size)
  if (places.length === 0) return { ...facing({ lat: 20, lon: 100 }), scale: whole }
  const vectors = places.map(vectorOf)
  const sum = vectors.reduce<Vector>((total, v) => [total[0] + v[0], total[1] + v[1], total[2] + v[2]], [0, 0, 0])
  const length = Math.hypot(...sum)
  // 正好分在球的两头时没有重心，看第一个。
  const middle: Vector = length < 1e-6 ? (vectors[0] ?? [1, 0, 0]) : [sum[0] / length, sum[1] / length, sum[2] / length]
  const widest = Math.max(...vectors.map((vector) => Math.acos(Math.max(-1, Math.min(1, dot(vector, middle))))))
  const spread = Math.sin(Math.min(widest, Math.PI / 2))
  const scale = whole * Math.max(1, Math.min(4, 0.8 / Math.max(spread, 1e-3)))
  return { ...facing(placeOf(middle)), scale }
}

/** 地球上的一条弧线。 */
export interface Arc {
  id: string
  /** 两头的点的编号。 */
  source: string
  target: string
  kind: BundleKind
}

export interface GlobeLinks {
  arcs: Arc[]
  /** 点和点之间的节点对，不管选中了什么：点开一个点时写它到别处各是什么样。 */
  bundles: Bundle[]
  /** 每个点里面的节点对。 */
  inside: Map<string, Summary>
}

/** 后画的盖在先画的上面：整条的先画，断开得越多的越后，同一段上的几种才都看得见。 */
const PAINT_ORDER = { direct: 0, relay: 1, stale: 2, none: 3 } as const

/**
 * 点和点之间的弧线：两个点之间的节点对合成一条，选中一个节点时只有它的。选中了一对时只画它走的路（经过的每一段），
 * 两段在同一个点里的不画。弧线按画的先后排。
 */
export function globeLinks(shape: TopologyShape, clusters: readonly Cluster[]): GlobeLinks {
  const vertices = new Map<string, string>()
  for (const cluster of clusters) {
    for (const place of cluster.places) vertices.set(pointId(place.node.id), cluster.id)
  }
  const vertexOf = (node: number) => vertices.get(pointId(node)) ?? null
  const arcs = new Map<string, Arc>()
  for (const { id, source, target, summary } of bundlesBetween(shape.drawn, vertexOf)) {
    arcs.set(id, { id, source, target, kind: bundleKind(summary) })
  }
  for (const hop of mergeHops(shape.highlight, (id) => vertices.get(id) ?? null)) {
    const [source, target] = hop.source < hop.target ? [hop.source, hop.target] : [hop.target, hop.source]
    const kind = hop.stale ? 'stale' : hop.kind
    // 两个方向走同一段时画一条；走法不一样时各画各的，弧线完全重合，靠先后让两种都露出来。
    const id = `path:${source}|${target}:${kind}`
    arcs.set(id, { id, source, target, kind })
  }
  return {
    arcs: [...arcs.values()].sort((a, b) => PAINT_ORDER[a.kind] - PAINT_ORDER[b.kind]),
    bundles: bundlesBetween(shape.pairs.values(), vertexOf),
    inside: summariesInside(shape.pairs.values(), vertexOf),
  }
}

/** 弧线分成几段画（占全长的哪一截）：直连是整条，经中继是虚线，不可达、过期的是更碎的点线。 */
export function dashesOf(kind: Arc['kind']): [number, number][] {
  if (kind === 'direct') return [[0, 1]]
  const [count, filled] = kind === 'relay' ? [16, 0.62] : [28, 0.4]
  return Array.from({ length: count }, (_, index) => [index / count, (index + filled) / count])
}

export interface Tag {
  id: string
  x: number
  y: number
  /** 名字和数字一共多宽。 */
  width: number
}

/** 名字离点多远、多高。 */
const TAG_OFFSET = 12
const TAG_HEIGHT = 24

/** 名字的宽度：字，加上数字的圆标和两头的留白。 */
export function tagWidth(text: string, badge: string | null): number {
  return Math.ceil(textWidth(text) + 18 + (badge === null ? 0 : textWidth(badge) + 16))
}

/** 一个名字占的地方：左右两头，和正中的高度。 */
interface Span {
  left: number
  right: number
  y: number
}

/**
 * 每个点的名字写在哪一边：先试右边，和别的名字、别的点压着，或者伸到画布（宽 `width`）外面就写左边，
 * 两边都不行就不写（停在点上时才出来）。前面的先放，所以节点多的点的名字留得住。
 */
export function placeTags(tags: readonly Tag[], width: number): Map<string, 'right' | 'left' | 'hidden'> {
  const taken: Span[] = []
  const clash = (span: Span, own: string) =>
    span.left < 0 ||
    span.right > width ||
    taken.some(
      (other) => span.left < other.right && other.left < span.right && Math.abs(span.y - other.y) < TAG_HEIGHT,
    ) ||
    tags.some(
      (tag) =>
        tag.id !== own &&
        tag.x > span.left - 8 &&
        tag.x < span.right + 8 &&
        Math.abs(span.y - tag.y) < TAG_HEIGHT / 2 + 6,
    )
  const result = new Map<string, 'right' | 'left' | 'hidden'>()
  for (const tag of tags) {
    const right = { left: tag.x + TAG_OFFSET, right: tag.x + TAG_OFFSET + tag.width, y: tag.y }
    const left = { left: tag.x - TAG_OFFSET - tag.width, right: tag.x - TAG_OFFSET, y: tag.y }
    const side = !clash(right, tag.id) ? 'right' : !clash(left, tag.id) ? 'left' : 'hidden'
    result.set(tag.id, side)
    if (side !== 'hidden') taken.push(side === 'right' ? right : left)
  }
  return result
}

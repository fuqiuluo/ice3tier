import { type MatrixNode, type NodeId } from '@/api/types'
import { t } from '@/i18n'
import { countryName } from '@/lib/region'

import { type Bundle, bundlesBetween, mergeHops, summariesInside } from './bundles'
import { countryCenter } from './countries'
import {
  bendAround,
  type Box,
  byName,
  NODE_BOX,
  pointId,
  spreadHops,
  STRETCH_NONE,
  type TopologyShape,
  type TopoPoint,
} from './graph'
import { type Summary } from './pairs'

/**
 * 实时图按国家或地区合并：一个地区一张卡片，两张卡片之间的节点对合成一条线。纯函数。
 *
 * 几乎全连通的网络里线的数量跟节点数的平方走，十几个节点就看不清了；同一个地方的节点到别处的走法又大多一样。
 * 卡片放在哪里只跟有哪些地区有关：选中节点、路变了都不挪。选中的节点在哪张卡片里，写在那张卡片上。
 */

/** 一个国家或地区的节点。`code` 是 `null` 的是不知道在哪里的那些。 */
export interface Region {
  id: string
  code: string | null
  nodes: MatrixNode[]
}

export const regionId = (code: string | null): string => `r:${code ?? '?'}`

/** 按国家或地区分，从西到东排；不知道在哪里的排最后。 */
export function regionsOf(
  nodes: readonly MatrixNode[],
  countryOf: (id: NodeId) => string | null | undefined,
): Region[] {
  const byCode = new Map<string | null, MatrixNode[]>()
  for (const node of nodes) {
    const code = countryOf(node.id) ?? null
    byCode.set(code, [...(byCode.get(code) ?? []), node])
  }
  const lon = (code: string | null) => (code === null ? 1000 : (countryCenter(code)?.lon ?? 999))
  return [...byCode]
    .map(([code, members]) => ({ id: regionId(code), code, nodes: members.sort(byName) }))
    .sort((a, b) => lon(a.code) - lon(b.code) || (a.code ?? '').localeCompare(b.code ?? ''))
}

/** 地区的名字，按当前的语言；不知道在哪里的那一组另有说法。 */
export function regionName(code: string | null, locale: string): string {
  return code === null ? t.topology.regionUnknown : countryName(code, locale)
}

/** 只有一个地区、或者每个地区只有一个节点时，合并没有用。 */
export const canGroup = (regions: readonly Region[]): boolean =>
  regions.length > 1 && regions.some((region) => region.nodes.length > 1)

/** 图上的一张地区卡片。 */
export interface RegionBox extends Box {
  region: Region
  online: number
  /** 里面的节点对；里面没有时是 `null`。 */
  inside: Summary | null
  /** 选中的 A、B 里在这张卡片里的。 */
  picked: { mark: 'a' | 'b'; node: MatrixNode }[]
}

export type BentBundle = Bundle & { bend: number }

export interface GroupedShape extends TopologyShape {
  regions: RegionBox[]
  bundles: BentBundle[]
}

export const REGION_BOX = { width: 208, height: 64 } as const
/** 并排的两张卡片之间留这么宽：线上最长的字放得下（测试里按三种语言量过）。 */
export const REGION_GAP = 176

function apart(a: Box, b: Box): boolean {
  return (
    Math.abs(a.x - b.x) >= (a.width + b.width) / 2 + REGION_GAP ||
    Math.abs(a.y - b.y) >= (a.height + b.height) / 2 + REGION_GAP / 2
  )
}

/**
 * 地区排成一圈，顺时针从西到东；半径一点点加大，直到哪两个都不挤。宽的画布从左边开始排，两个地区就是左右并排；
 * 窄的（手机，不拉宽）从上面开始，两个地区就是上下。
 */
function arrange(regions: readonly Region[], stretch: number): Box[] {
  const start = stretch === STRETCH_NONE ? -Math.PI / 2 : Math.PI
  const at = (radius: number): Box[] =>
    regions.map((region, index) => {
      const angle = start + (2 * Math.PI * index) / regions.length
      return {
        id: region.id,
        x: Math.round(radius * stretch * Math.cos(angle)),
        y: Math.round(radius * Math.sin(angle)),
        ...(region.nodes.length === 1 ? NODE_BOX : REGION_BOX),
      }
    })
  if (regions.length === 1) return at(0)
  let radius = 110
  let boxes = at(radius)
  // 每次加一成，几十次就大得放得下任何框了；上限只是防止写错时转个不停。
  for (let step = 0; step < 80; step += 1) {
    if (boxes.every((a, index) => boxes.slice(index + 1).every((b) => apart(a, b)))) break
    radius *= 1.1
    boxes = at(radius)
  }
  return boxes
}

/** 按地区合并 `shape`。只有一个节点的地区就是那张节点卡片。 */
export function groupByRegion(shape: TopologyShape, regions: readonly Region[]): GroupedShape {
  const original = new Map(shape.points.map((point) => [point.id, point]))
  const boxes = arrange(regions, shape.stretch)
  const vertices = new Map<string, string>()
  const points: TopoPoint[] = []
  const cards: Omit<RegionBox, 'inside'>[] = []
  regions.forEach((region, index) => {
    const box = boxes[index]
    if (box === undefined) return
    const members = region.nodes.flatMap((node) => original.get(pointId(node.id)) ?? [])
    const [only] = members
    if (members.length === 1 && only !== undefined) {
      vertices.set(only.id, only.id)
      points.push({ ...only, x: box.x, y: box.y })
      return
    }
    for (const member of members) vertices.set(member.id, region.id)
    cards.push({
      ...box,
      region,
      online: region.nodes.filter((node) => node.online).length,
      picked: members.flatMap(({ picked, node }) => (picked === null ? [] : [{ mark: picked, node }])),
    })
  })

  const vertexOf = (node: NodeId) => vertices.get(pointId(node)) ?? null
  const inside = summariesInside(shape.pairs.values(), vertexOf)
  const obstacles: Box[] = [...points, ...cards]
  return {
    ...shape,
    points,
    links: [],
    unreachable: [],
    highlight: spreadHops(
      mergeHops(shape.highlight, (id) => vertices.get(id) ?? null),
      obstacles,
    ),
    involved: new Set([...shape.involved].flatMap((id) => vertices.get(id) ?? [])),
    regions: cards.map((card) => ({ ...card, inside: inside.get(card.id) ?? null })),
    bundles: bundlesBetween(shape.drawn, vertexOf).map((bundle) => ({
      ...bundle,
      bend: bendAround(obstacles, bundle.source, bundle.target),
    })),
  }
}

/** 不合并：每个节点一个点。 */
export function ungrouped(shape: TopologyShape): GroupedShape {
  return { ...shape, regions: [], bundles: [] }
}

/** 图上平时画着多少条线（离线节点留下的不算）：决定写不写字、直连的线要不要调淡。 */
export function lineCount(shape: Pick<GroupedShape, 'links' | 'bundles'>): number {
  return shape.links.filter((link) => !link.leftover).length + shape.bundles.length
}

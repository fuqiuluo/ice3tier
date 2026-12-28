import { describe, expect, it } from 'vitest'

import { type MatrixNode, type NodeId, type RouteMatrix } from '@/api/types'
import { LOCALES, messagesIn } from '@/i18n'
import { direct, makeEntry, noRoute, viaRelays } from '@/test/fixtures'

import { type Box, buildTopology, pointId, STRETCH_NONE, STRETCH_X } from './graph'
import { labelWidth, textWidth } from './labels'
import { type Pair } from './pair'
import { canGroup, groupByRegion, lineCount, REGION_BOX, REGION_GAP, regionId, regionsOf, ungrouped } from './regions'

const node = (id: number, name: string, online = true): MatrixNode => ({
  id,
  name,
  virtual_ip: `10.66.0.${id}`,
  online,
})

const both = (a: number, b: number, rtt: number) => [
  makeEntry(a, b, direct(), { rtt_ms: rtt }),
  makeEntry(b, a, direct(), { rtt_ms: rtt }),
]

/**
 * 美国三个（la1、la2 在线，la3 离线），中国两个，香港一个，一个不知道在哪里的。
 * la1 ⇄ sh1 直连 100 ms，la1 ⇄ sh2 直连 140 ms，la2 ⇄ sh1 经 hk 200 ms，la2 和 sh2 不通；
 * sh1 和 sh2 也不通；la3 离线，它和 sh1 的路过期了。
 */
const MATRIX: RouteMatrix = {
  nodes: [
    node(1, 'la1'),
    node(2, 'la2'),
    node(3, 'la3', false),
    node(4, 'sh1'),
    node(5, 'sh2'),
    node(6, 'hk'),
    node(7, 'mystery'),
  ],
  entries: [
    ...both(1, 2, 2),
    ...both(1, 4, 100),
    ...both(1, 5, 140),
    makeEntry(2, 4, viaRelays(6), { rtt_ms: 200 }),
    makeEntry(4, 2, viaRelays(6), { rtt_ms: 200 }),
    makeEntry(2, 5, noRoute, { rtt_ms: null }),
    makeEntry(5, 2, noRoute, { rtt_ms: null }),
    makeEntry(4, 5, noRoute, { rtt_ms: null }),
    makeEntry(3, 4, direct(), { rtt_ms: 90, stale: true, age_secs: 900 }),
    ...both(2, 6, 150),
    ...both(4, 6, 30),
  ],
}
const COUNTRIES: Record<NodeId, string> = { 1: 'US', 2: 'US', 3: 'US', 4: 'CN', 5: 'CN', 6: 'HK' }
const countryOf = (id: NodeId) => COUNTRIES[id]
const [US, CN] = [regionId('US'), regionId('CN')]
const regions = regionsOf(MATRIX.nodes, countryOf)

const grouped = (picked: Pair | null = null, matrix = MATRIX, stretch = STRETCH_X) =>
  groupByRegion(buildTopology(matrix, new Set([6]), picked, stretch), regions)
const placeOf = (boxes: readonly Box[]) => boxes.map(({ id, x, y }) => [id, x, y])

describe('regionsOf：节点按国家或地区分', () => {
  it('从西到东排，不知道在哪里的排最后；里面按名字排', () => {
    expect(regions.map((region) => region.code)).toEqual(['US', 'CN', 'HK', null])
    expect(regions[0]?.nodes.map((member) => member.name)).toEqual(['la1', 'la2', 'la3'])
  })

  it('都在一个地区、或者一个地区一个节点时没什么可合并的', () => {
    expect(canGroup(regions)).toBe(true)
    expect(canGroup(regionsOf(MATRIX.nodes, () => 'CN'))).toBe(false)
    expect(canGroup(regionsOf(MATRIX.nodes.slice(3, 6), (id) => `${id}`))).toBe(false)
  })
})

describe('groupByRegion：实时图按地区合并', () => {
  it('一个地区一张卡片，写得出里面不可达的有几对；一个节点的地区就是那张节点卡片', () => {
    const shape = grouped()
    expect(shape.regions.map((card) => [card.id, card.region.nodes.length, card.online])).toEqual([
      [US, 3, 2],
      [CN, 2, 2],
    ])
    expect(shape.regions[0]?.inside).toMatchObject({ direct: 1, unreachable: 0, rtt: 2 })
    expect(shape.regions[1]?.inside).toMatchObject({ unreachable: 1, rtt: null })
    expect(shape.points.map((point) => point.node.name)).toEqual(['hk', 'mystery'])
  })

  it('两张卡片之间的节点对合成一条线；离线节点留下的不算', () => {
    const shape = grouped()
    const across = shape.bundles.find((bundle) => bundle.source === CN && bundle.target === US)
    expect(across?.summary).toEqual({ direct: 2, relayed: 1, unreachable: 1, stale: 0, rtt: 140 })
    expect(shape.bundles.map((bundle) => [bundle.source, bundle.target])).toContainEqual([pointId(6), CN])
    expect([shape.links, shape.unreachable]).toEqual([[], []])
    const flat = ungrouped(buildTopology(MATRIX, new Set([6]), null))
    expect(lineCount(shape)).toBeLessThan(lineCount(flat))
    // 离线节点留下的那条平时不画。
    expect(lineCount(flat)).toBe(flat.links.length - 1)
  })

  it('卡片放在哪里只跟有哪些节点有关：路全变了、有节点离线、选中了谁都不挪', () => {
    const before = placeOf([...grouped().regions, ...grouped().points])
    const offline = {
      nodes: MATRIX.nodes.map((member) => ({ ...member, online: member.id === 6 })),
      entries: [],
    }
    for (const shape of [grouped(null, offline), grouped({ a: 2, b: null }), grouped({ a: 2, b: 4 })]) {
      expect(placeOf([...shape.regions, ...shape.points])).toEqual(before)
    }
  })

  it('选中一个节点：写在它那张卡片上，只画它的线', () => {
    const shape = grouped({ a: 2, b: null })
    expect(shape.regions[0]?.picked).toMatchObject([{ mark: 'a', node: { name: 'la2' } }])
    expect(shape.bundles.map((bundle) => [bundle.source, bundle.target, bundle.pairs.length])).toEqual([
      [pointId(6), US, 1],
      [CN, US, 2],
    ])
    // 卡片里面的数不跟着变：那是整个地区的。
    expect(shape.regions.map((card) => card.inside)).toEqual(grouped().regions.map((card) => card.inside))
  })

  it('选中一对：只画它走的路，在同一张卡片里的一段不画', () => {
    const shape = grouped({ a: 2, b: 4 })
    expect(shape.bundles).toEqual([])
    expect(shape.highlight.filter((hop) => hop.direction === 'forward').map((hop) => [hop.source, hop.target])).toEqual(
      [
        [US, pointId(6)],
        [pointId(6), CN],
      ],
    )
    expect([...shape.involved].sort()).toEqual([pointId(6), CN, US].sort())
    const inside = grouped({ a: 1, b: 2 })
    expect(inside.highlight).toEqual([])
    expect(inside.regions[0]?.picked.map(({ mark }) => mark)).toEqual(['a', 'b'])
  })

  it('卡片互相不压着，几个地区、宽的窄的画布都是', () => {
    for (const count of [2, 3, 5, 9, 16]) {
      for (const stretch of [STRETCH_X, STRETCH_NONE]) {
        const nodes = Array.from({ length: count * 2 }, (_, index) => node(index + 1, `n${index + 1}`))
        const split = regionsOf(nodes, (id) => `C${id % count}`)
        const { regions: cards } = groupByRegion(buildTopology({ nodes, entries: [] }, new Set(), null, stretch), split)
        cards.forEach((a, index) => {
          for (const b of cards.slice(index + 1)) {
            const clear =
              Math.abs(a.x - b.x) >= (a.width + b.width) / 2 || Math.abs(a.y - b.y) >= (a.height + b.height) / 2
            expect(clear, `${count} 个地区：${a.id} 和 ${b.id}`).toBe(true)
          }
        })
      }
    }
  })

  it('两个地区：宽的画布上左右并排，手机上一上一下', () => {
    const two = regions.slice(0, 2)
    const at = (stretch: number) =>
      groupByRegion(buildTopology(MATRIX, new Set(), null, stretch), two).regions.map((card) => [card.x, card.y])
    const [wide, narrow] = [at(STRETCH_X), at(STRETCH_NONE)]
    expect(wide[0]?.[1]).toBeCloseTo(wide[1]?.[1] ?? NaN)
    expect(narrow[0]?.[0]).toBeCloseTo(narrow[1]?.[0] ?? NaN)
  })
})

describe('字放得下，三种语言都是', () => {
  it.each(LOCALES.map(({ code }) => code))('%s', (code) => {
    const { topology, routes } = messagesIn(code)
    // 并排的两张卡片之间，线上最长的字。
    const line = [routes.rtt({ ms: 1234 }), topology.bundleUnreachable({ n: 99 })]
    expect(labelWidth(line)).toBeLessThanOrEqual(REGION_GAP)
    // 卡片第二行：左边的旗子 36、间隔 10、两头各 12，再加边框。
    const room = REGION_BOX.width - 36 - 10 - 24 - 2
    for (const text of [topology.regionInside({ ms: 1234 }), topology.bundleUnreachable({ n: 99 })]) {
      expect(textWidth(text), text).toBeLessThanOrEqual(room)
    }
  })
})

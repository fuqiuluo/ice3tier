import { describe, expect, it } from 'vitest'

import { type MatrixNode, type RouteMatrix } from '@/api/types'
import { direct, makeEntry, noRoute, viaRelays } from '@/test/fixtures'

import { countryCenter } from './countries'
import {
  clusterPlaces,
  dashesOf,
  dragged,
  facing,
  gapAngle,
  globeLinks,
  homeView,
  MAX_SCALE,
  minScale,
  type Place,
  placeTags,
  project,
  radiusOf,
  refit,
  splitScale,
  type View,
} from './globe'
import { buildTopology } from './graph'
import { type Pair } from './pair'

const SIZE = { width: 1000, height: 600 }
const LA = { lat: 34.05, lon: -118.24 }
const SHANGHAI = { lat: 31.23, lon: 121.47 }
const HANGZHOU = { lat: 30.27, lon: 120.15 }
const FRANKFURT = { lat: 50.11, lon: 8.68 }

const node = (id: number, name: string): MatrixNode => ({ id, name, virtual_ip: `10.66.0.${id}`, online: true })
const place = (id: number, at: { lat: number; lon: number }): Place => ({
  ...at,
  node: node(id, `n${id}`),
  city: null,
  country: 'ZZ',
})
const looking = (at: { lat: number; lon: number }, scale = 1): View => ({ ...facing(at), scale })

describe('project：球面上的点画在哪里', () => {
  it('正对着的画在正中；东边的在右，北边的在上；背面的看不见', () => {
    const view = looking(FRANKFURT)
    const middle = project(FRANKFURT, view, SIZE)
    expect(middle.x).toBeCloseTo(500)
    expect(middle.y).toBeCloseTo(300)
    expect(middle.visible).toBe(true)
    expect(project({ lat: 50.11, lon: 20 }, view, SIZE).x).toBeGreaterThan(500)
    expect(project({ lat: 60, lon: 8.68 }, view, SIZE).y).toBeLessThan(300)
    expect(project({ lat: -50.11, lon: -171.32 }, view, SIZE).visible).toBe(false)
  })

  it('球的半径是画布高度的 0.4 倍乘放大的倍数（和 cobe 一样）', () => {
    const edge = project({ lat: 0, lon: 90 }, looking({ lat: 0, lon: 0 }, 1.5), SIZE)
    expect(edge.x - 500).toBeCloseTo(0.4 * 600 * 1.5)
  })
})

describe('dragged：拖动', () => {
  it('正中的地方跟着手走，不翻过两极', () => {
    const view = looking(SHANGHAI, 2)
    const at = project(SHANGHAI, dragged(view, 12, -8, SIZE), SIZE)
    expect(at.x).toBeCloseTo(500 + 12 * Math.cos((SHANGHAI.lat * Math.PI) / 180), 0)
    expect(at.y).toBeCloseTo(300 - 8, 0)
    expect(dragged(view, 0, 100_000, SIZE).theta).toBeLessThan(Math.PI / 2)
    expect(dragged(view, 0, -100_000, SIZE).theta).toBeGreaterThan(-Math.PI / 2)
  })
})

describe('homeView：刚打开时看哪里', () => {
  it('节点都在画布里；整个球不超出画布，手机那样窄的也是', () => {
    for (const size of [SIZE, { width: 358, height: 452 }]) {
      expect(radiusOf(minScale(size), size) * 2).toBeLessThan(Math.min(size.width, size.height))
      for (const places of [[SHANGHAI, LA], [SHANGHAI, HANGZHOU], [FRANKFURT]]) {
        const view = homeView(places, size)
        expect(view.scale).toBeGreaterThanOrEqual(minScale(size))
        expect(view.scale).toBeLessThan(MAX_SCALE)
        for (const at of places) {
          const spot = project(at, view, size)
          expect(spot.visible && spot.x > 0 && spot.x < size.width && spot.y > 0 && spot.y < size.height).toBe(true)
        }
      }
    }
  })

  it('挨得近的放大看；没有节点、正好分在球的两头时也有个去处', () => {
    expect(homeView([SHANGHAI, HANGZHOU], SIZE).scale).toBeGreaterThan(homeView([SHANGHAI, LA], SIZE).scale)
    for (const places of [
      [],
      [
        { lat: 0, lon: 0 },
        { lat: 0, lon: 180 },
      ],
    ]) {
      const view = homeView(places, SIZE)
      expect([view.phi, view.theta, view.scale].every(Number.isFinite)).toBe(true)
    }
  })
})

describe('clusterPlaces：挨得近的合成一个点', () => {
  const places = [place(3, SHANGHAI), place(2, HANGZHOU), place(1, LA), place(4, LA)]

  it('缩小时沪杭合成一个，放大了分开；同一个坐标的怎么放大都在一起', () => {
    const far = clusterPlaces(places, 0.1)
    expect(far.map((cluster) => cluster.places.map((member) => member.node.id)).sort()).toEqual([
      [1, 4],
      [2, 3],
    ])
    // 编号跟着地方，不跟着节点：里面换了节点还是同一个点。
    const others = clusterPlaces([place(9, SHANGHAI), place(8, HANGZHOU), place(7, LA)], 0.1)
    expect(others.map((cluster) => cluster.id).sort()).toEqual(far.map((cluster) => cluster.id).sort())
    expect(clusterPlaces(places, 0.001).map((cluster) => cluster.places.length)).toEqual([2, 1, 1])
  })

  it('跨过 180 度经线的也合得到一起', () => {
    const [only, ...rest] = clusterPlaces([place(1, { lat: 0, lon: 179.5 }), place(2, { lat: 0, lon: -179.5 })], 0.1)
    expect(rest).toEqual([])
    expect(Math.abs(only?.lon ?? 0)).toBeCloseTo(180)
  })
})

describe('splitScale：放大到多大才分得开', () => {
  it('沪杭放大几倍就分开，港澳、同一个坐标的放到最大也分不开', () => {
    const start = minScale(SIZE)
    const scale = splitScale([place(1, SHANGHAI), place(2, HANGZHOU)], start, SIZE)
    expect(scale).toBeGreaterThan(start)
    expect(clusterPlaces([place(1, SHANGHAI), place(2, HANGZHOU)], gapAngle(scale ?? 0, SIZE))).toHaveLength(2)
    const close = [place(1, { lat: 22.32, lon: 114.17 }), place(2, { lat: 22.19, lon: 113.54 })]
    expect(splitScale(close, start, SIZE)).toBeNull()
    expect(splitScale([place(1, LA), place(2, LA)], start, SIZE)).toBeNull()
  })
})

describe('refit：画布的大小变了', () => {
  it('球和短边的比例不变，来回一趟还是原来那么大；放大的倍数有上下限', () => {
    const phone = { width: 358, height: 640 }
    const wide = { width: 844, height: 384 }
    const share = (scale: number, size: typeof SIZE) => radiusOf(scale, size) / Math.min(size.width, size.height)
    const scale = 2 * minScale(wide)
    expect(share(refit(scale, wide, phone), phone)).toBeCloseTo(share(scale, wide))
    expect(refit(refit(scale, wide, phone), phone, wide)).toBeCloseTo(scale)
    expect(refit(minScale(phone), phone, wide)).toBeCloseTo(minScale(wide))
  })
})

describe('globeLinks：点和点之间的弧线', () => {
  const matrix: RouteMatrix = {
    nodes: [node(1, 'n1'), node(2, 'n2'), node(3, 'n3'), node(4, 'n4'), node(5, 'lost')],
    entries: [
      makeEntry(1, 2, direct(), { rtt_ms: 140 }),
      makeEntry(1, 3, viaRelays(4), { rtt_ms: 160 }),
      makeEntry(2, 3, direct(), { rtt_ms: 3 }),
      makeEntry(4, 2, noRoute, { rtt_ms: null }),
      makeEntry(2, 4, noRoute, { rtt_ms: null }),
      makeEntry(1, 5, direct(), { rtt_ms: 1 }),
    ],
  }
  const clusters = clusterPlaces([place(1, LA), place(2, HANGZHOU), place(3, SHANGHAI), place(4, FRANKFURT)], 0.1)
  const ids = new Map(clusters.flatMap((cluster) => cluster.places.map((member) => [member.node.id, cluster.id])))

  it('两个点之间的几对合成一条；同一个点里的不画，延迟记在里面；不知道在哪里的节点不管', () => {
    const { arcs, bundles, inside } = globeLinks(buildTopology(matrix, new Set([4]), null), clusters)
    expect(arcs).toHaveLength(2)
    const [east, west] = [ids.get(2), ids.get(1)]
    const across = arcs.find((arc) => [arc.source, arc.target].sort().join() === [east, west].sort().join())
    expect(across?.kind).toBe('direct')
    expect(bundles.find((bundle) => bundle.id === across?.id)?.summary).toMatchObject({
      direct: 1,
      relayed: 1,
      rtt: 150,
    })
    expect(arcs.find((arc) => arc !== across)?.kind).toBe('none')
    expect(inside.get(east ?? '')).toMatchObject({ direct: 1, unreachable: 0, rtt: 3 })
  })

  it('选中一个节点时只画它的弧线；各个点之间的数不跟着变', () => {
    const all = globeLinks(buildTopology(matrix, new Set([4]), null), clusters)
    const { arcs, bundles } = globeLinks(buildTopology(matrix, new Set([4]), { a: 4, b: null }), clusters)
    expect(arcs.map((arc) => arc.kind)).toEqual(['none'])
    expect(bundles).toEqual(all.bundles)
  })

  it('选中一对时只画它走的路，一段一条', () => {
    const { arcs } = globeLinks(buildTopology(matrix, new Set([4]), { a: 1, b: 3 }), clusters)
    const ends = arcs.map((arc) => [arc.source, arc.target].sort().join())
    expect(ends.sort()).toEqual([[ids.get(1), ids.get(4)].sort().join(), [ids.get(3), ids.get(4)].sort().join()].sort())
    expect(new Set(arcs.map((arc) => arc.kind))).toEqual(new Set(['relay']))
    const blocked = globeLinks(buildTopology(matrix, new Set([4]), { a: 2, b: 4 }), clusters)
    expect(blocked.arcs.map((arc) => arc.kind)).toEqual(['none'])
  })

  it('两个方向走同一段、走法不一样：实线在前、断开的在后（后画的盖在上面），和谁是 A 无关', () => {
    // n1 和中继 n4 在一个地方：n1 → n2 经 n4，n2 → n1 直连，画出来是同一条弧线。
    const same = clusterPlaces([place(1, LA), place(2, SHANGHAI), place(4, LA)], 0.1)
    const twoWays: RouteMatrix = {
      nodes: [node(1, 'n1'), node(2, 'n2'), node(4, 'n4')],
      entries: [makeEntry(1, 2, viaRelays(4), { rtt_ms: 160 }), makeEntry(2, 1, direct(), { rtt_ms: 140 })],
    }
    for (const selection of [
      { a: 1, b: 2 },
      { a: 2, b: 1 },
    ]) {
      const { arcs } = globeLinks(buildTopology(twoWays, new Set([4]), selection), same)
      expect(arcs.map((arc) => arc.kind)).toEqual(['direct', 'relay'])
    }
  })

  it('选中离线的节点：弧线画的是离线之前的，点开它写的也是这几对', () => {
    const offline: RouteMatrix = {
      nodes: [node(1, 'n1'), { ...node(2, 'n2'), online: false }],
      entries: [makeEntry(1, 2, direct(), { rtt_ms: 9, stale: true })],
    }
    const apart = clusterPlaces([place(1, LA), place(2, SHANGHAI)], 0.1)
    const links = (picked: Pair | null) => globeLinks(buildTopology(offline, new Set(), picked), apart)
    expect(links(null)).toMatchObject({ arcs: [], bundles: [] })
    expect(links({ a: 2, b: null })).toMatchObject({ arcs: [{ kind: 'stale' }], bundles: [{ summary: { stale: 1 } }] })
  })
})

describe('dashesOf：颜色之外线型也不一样', () => {
  it('直连是整条，别的断开；每一段都在线上，互不相连', () => {
    expect(dashesOf('direct')).toEqual([[0, 1]])
    for (const kind of ['relay', 'stale', 'none'] as const) {
      const dashes = dashesOf(kind)
      expect(dashes.length).toBeGreaterThan(8)
      dashes.forEach(([from, to], index) => {
        expect(from).toBeLessThan(to)
        expect(to).toBeLessThan(dashes[index + 1]?.[0] ?? 1)
      })
    }
    expect(dashesOf('none').length).toBeGreaterThan(dashesOf('relay').length)
  })
})

describe('placeTags：名字写在点的哪一边', () => {
  const tag = (id: string, x: number, y: number, width = 100) => ({ id, x, y, width })

  it('先放右边；压着别的、伸到画布外面就放左边；都不行就不写', () => {
    expect(Object.fromEntries(placeTags([tag('a', 200, 100), tag('b', 600, 100)], 1000))).toEqual({
      a: 'right',
      b: 'right',
    })
    // b 就在 a 的右边：a 写左边，b 写右边。
    expect(Object.fromEntries(placeTags([tag('a', 200, 100), tag('b', 230, 100)], 1000))).toEqual({
      a: 'left',
      b: 'right',
    })
    expect(placeTags([tag('a', 950, 100)], 1000).get('a')).toBe('left')
    expect(placeTags([tag('a', 60, 100)], 120).get('a')).toBe('hidden')
  })
})

describe('countryCenter：国家的中心', () => {
  it('常见的都有，坐标在那个国家附近；没有的代码是 null', () => {
    for (const code of ['CN', 'US', 'HK', 'JP', 'SG', 'DE', 'GB', 'TW', 'MO', 'KR'])
      expect(countryCenter(code), code).not.toBeNull()
    const us = countryCenter('US')
    expect(us?.lat).toBeGreaterThan(30)
    expect(us?.lon).toBeLessThan(-80)
    expect(countryCenter('ZZ')).toBeNull()
  })
})

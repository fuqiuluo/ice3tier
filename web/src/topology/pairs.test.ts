import { describe, expect, it } from 'vitest'

import { type MatrixEntry, type RouteMatrix } from '@/api/types'
import { direct, makeEntry, noRoute, viaRelays } from '@/test/fixtures'

import { type PairState, pairKey, pairStates, summarize } from './pairs'

const OLD = { stale: true, age_secs: 300 }

/** 节点 1 和 2，另有中继 9。`online` 是 2 在不在线，1 总在线。 */
function pairOf(entries: MatrixEntry[], online = true): PairState | undefined {
  const matrix: RouteMatrix = {
    nodes: [1, 2, 9].map((id) => ({ id, name: `n${id}`, virtual_ip: `10.66.0.${id}`, online: id !== 2 || online })),
    entries,
  }
  return pairStates(matrix).get(pairKey(1, 2))
}

/** 一格的几种样子。名字里带"旧"的是过期的；经中继的延迟比直连的低，过期的比现在的低，取错了看得出来。 */
const CELLS = {
  直连: (from: number, to: number) => makeEntry(from, to, direct(), { rtt_ms: 50 }),
  中继: (from: number, to: number) => makeEntry(from, to, viaRelays(9), { rtt_ms: 20 }),
  没有路: (from: number, to: number) => makeEntry(from, to, noRoute, { rtt_ms: null }),
  旧直连: (from: number, to: number) => makeEntry(from, to, direct(), { rtt_ms: 5, ...OLD }),
  旧中继: (from: number, to: number) => makeEntry(from, to, viaRelays(9), { rtt_ms: 3, ...OLD }),
  旧没有路: (from: number, to: number) => makeEntry(from, to, noRoute, { rtt_ms: null, ...OLD }),
}
type Cell = keyof typeof CELLS | null

/** 状态、过没过期、延迟；没有这一对是 `null`。 */
type Expected = [PairState['status'], 'now' | 'old', number | null] | null

/** 每两种样子的组合各一行：两端都在线时是什么，2 离线时是什么。方向反过来结果一样，所以只写一半。 */
const TABLE: [Cell, Cell, Expected, Expected][] = [
  // 只有一格
  ['直连', null, ['direct', 'now', 50], ['direct', 'now', 50]],
  ['中继', null, ['relay', 'now', 20], ['relay', 'now', 20]],
  ['没有路', null, ['none', 'now', null], null],
  ['旧直连', null, ['direct', 'old', 5], ['direct', 'old', 5]],
  ['旧中继', null, ['relay', 'old', 3], ['relay', 'old', 3]],
  ['旧没有路', null, ['none', 'old', null], null],
  // 两格都是现在的
  ['直连', '直连', ['direct', 'now', 50], ['direct', 'now', 50]],
  ['直连', '中继', ['direct', 'now', 50], ['direct', 'now', 50]],
  ['直连', '没有路', ['direct', 'now', 50], ['direct', 'now', 50]],
  ['中继', '中继', ['relay', 'now', 20], ['relay', 'now', 20]],
  ['中继', '没有路', ['relay', 'now', 20], ['relay', 'now', 20]],
  ['没有路', '没有路', ['none', 'now', null], null],
  // 一格过期：不看过期的，延迟更低、走法更好也不看
  ['直连', '旧直连', ['direct', 'now', 50], ['direct', 'now', 50]],
  ['直连', '旧中继', ['direct', 'now', 50], ['direct', 'now', 50]],
  ['直连', '旧没有路', ['direct', 'now', 50], ['direct', 'now', 50]],
  ['中继', '旧直连', ['relay', 'now', 20], ['relay', 'now', 20]],
  ['中继', '旧中继', ['relay', 'now', 20], ['relay', 'now', 20]],
  ['中继', '旧没有路', ['relay', 'now', 20], ['relay', 'now', 20]],
  // 两端都在线时，现在的"没有路"顶掉过期的路；一端离线时它不算数，留着过期的
  ['没有路', '旧直连', ['none', 'now', null], ['direct', 'old', 5]],
  ['没有路', '旧中继', ['none', 'now', null], ['relay', 'old', 3]],
  ['没有路', '旧没有路', ['none', 'now', null], null],
  // 两格都过期
  ['旧直连', '旧直连', ['direct', 'old', 5], ['direct', 'old', 5]],
  ['旧直连', '旧中继', ['direct', 'old', 5], ['direct', 'old', 5]],
  ['旧直连', '旧没有路', ['direct', 'old', 5], ['direct', 'old', 5]],
  ['旧中继', '旧中继', ['relay', 'old', 3], ['relay', 'old', 3]],
  ['旧中继', '旧没有路', ['relay', 'old', 3], ['relay', 'old', 3]],
  ['旧没有路', '旧没有路', ['none', 'old', null], null],
]

describe('pairStates：一对节点现在是什么状态', () => {
  it('表里每种组合都有一行', () => {
    const kinds = Object.keys(CELLS).length
    expect(TABLE).toHaveLength(kinds + (kinds * (kinds + 1)) / 2)
    expect(new Set(TABLE.map(([one, two]) => [one, two].sort().join())).size).toBe(TABLE.length)
  })

  it.each(TABLE)('%s ＋ %s', (one, two, bothOnline, oneOffline) => {
    const make = (cell: Cell, from: number, to: number) => (cell === null ? [] : [CELLS[cell](from, to)])
    for (const [online, expected] of [
      [true, bothOnline],
      [false, oneOffline],
    ] as const) {
      for (const entries of [
        [...make(one, 1, 2), ...make(two, 2, 1)],
        [...make(two, 1, 2), ...make(one, 2, 1)],
      ]) {
        const pair = pairOf(entries, online)
        const seen: Expected = pair === undefined ? null : [pair.status, pair.stale ? 'old' : 'now', pair.rtt]
        expect(seen, online ? '两端都在线' : '一端离线').toEqual(expected)
        expect(pair?.leftover ?? false).toBe(!online && expected?.[1] === 'old')
      }
    }
  })

  it('两个方向经不同的中继：经谁和延迟出自同一格；没有报延迟的让给报了的', () => {
    const slow = makeEntry(1, 2, viaRelays(9), { rtt_ms: 180 })
    const fast = makeEntry(2, 1, viaRelays(8), { rtt_ms: 60 })
    expect(pairOf([slow, fast])).toMatchObject({ best: fast, rtt: 60 })
    expect(pairOf([{ ...fast, rtt_ms: null }, slow])).toMatchObject({ best: slow, rtt: 180 })
    expect(pairOf([CELLS.没有路(1, 2)])).toMatchObject({ best: null, rtt: null })
  })

  it('两格的原样都留着，哪怕只有一格说了算；键和 a、b 不分方向', () => {
    const [there, back] = [CELLS.旧直连(1, 2), CELLS.中继(2, 1)]
    const pair = pairOf([back, there])
    expect(pair).toMatchObject({ key: '1-2', a: 1, b: 2, forward: there, reverse: back, counted: [back] })
    expect(pairKey(2, 1)).toBe(pairKey(1, 2))
  })
})

describe('summarize：几对节点放在一起', () => {
  const make = (status: PairState['status'], rtt: number | null, extra: Partial<PairState> = {}): PairState => ({
    key: 'k',
    a: 1,
    b: 2,
    forward: null,
    reverse: null,
    counted: [],
    status,
    stale: false,
    leftover: false,
    best: null,
    rtt,
    ...extra,
  })

  it('每一对只算进一类，延迟是现在有路的各对的中位数；离线节点留下的不算', () => {
    const pairs = [
      make('direct', 10),
      make('direct', 30),
      make('relay', 200),
      make('none', null),
      make('direct', 1, { stale: true }),
      make('none', null, { stale: true }),
      make('direct', 1, { stale: true, leftover: true }),
    ]
    expect(summarize(pairs)).toEqual({ direct: 2, relayed: 1, unreachable: 1, stale: 2, rtt: 30 })
    expect(summarize(pairs.slice(0, 2))?.rtt).toBe(20)
  })

  it('没有数、没有节点对时', () => {
    expect(summarize([make('none', null)])).toMatchObject({ unreachable: 1, rtt: null })
    expect(summarize([make('direct', 1, { stale: true, leftover: true })])).toBeNull()
    expect(summarize([])).toBeNull()
  })
})

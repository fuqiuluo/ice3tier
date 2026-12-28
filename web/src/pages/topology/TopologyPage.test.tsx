import { act, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { type RouteMatrix } from '@/api/types'
import { t } from '@/i18n'
import { countryName } from '@/lib/region'
import { direct, makeEntry, makeNode, makeOverview, noRoute, viaRelays } from '@/test/fixtures'
import { fakeApi, NETWORK, renderWithApp, type Routes } from '@/test/harness'

import { TopologyPage } from './TopologyPage'

const g = t.topology
const r = t.routes
/** 矩阵一格的说法：几样事实按语言接起来。 */
const facts = (...parts: string[]) => parts.join(r.factSeparator)

const RELAY = { udp: ['203.0.113.7:20330'], tcp: [], region: 'hk', bandwidth_mbps: null }

const MATRIX: RouteMatrix = {
  nodes: [
    { id: 1, name: 'hk', virtual_ip: '10.66.0.1', online: true },
    { id: 2, name: 'laptop', virtual_ip: '10.66.0.2', online: true },
    { id: 3, name: 'nas', virtual_ip: '10.66.0.3', online: false },
  ],
  entries: [
    makeEntry(2, 3, viaRelays(1), { rtt_ms: 40 }),
    makeEntry(3, 2, direct('192.168.1.2:20330'), { rtt_ms: 5, stale: true, age_secs: 600 }),
    makeEntry(1, 2, noRoute, { rtt_ms: null }),
  ],
}

afterEach(() => vi.restoreAllMocks())

function setup(extra: Routes = {}) {
  return fakeApi({
    'GET /networks/1/routes': MATRIX,
    'GET /networks/1/nodes': [
      makeNode(1, 'hk', { relay: RELAY }),
      makeNode(2, 'laptop'),
      makeNode(3, 'nas', { online: false }),
    ],
    'GET /networks/1/tokens': [],
    'GET /networks/1/access/graph': { groups: [], rules: [], unconnected: [], unacknowledged: [] },
    'GET /update': makeOverview(),
    ...extra,
  })
}

describe('拓扑的路由矩阵', () => {
  it('行是发送方，列是接收方；格子里是延迟和用字写的走法，过期的标出来，没有数据的是一个点', async () => {
    setup()
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=matrix' })
    const matrix = await screen.findByTestId('route-matrix')
    const relayed = within(matrix).getByTestId('cell-2-3')
    // 上面一行延迟，下面一行用字写怎么走。
    expect(relayed).toHaveTextContent('40ms')
    expect(relayed).toHaveTextContent(r.via({ hops: 'hk' }))
    expect(relayed).toHaveAccessibleName(
      g.cellLabel({
        from: 'laptop',
        to: 'nas',
        what: facts(r.via({ hops: 'hk' }), r.rtt({ ms: 40 }), r.age({ age: t.time.secondsAgo({ n: 4 }) })),
      }),
    )
    expect(within(matrix).getByTestId('cell-3-2')).toHaveAccessibleName(
      g.cellLabel({
        from: 'nas',
        to: 'laptop',
        what: facts(
          r.direct,
          r.addr({ addr: '192.168.1.2:20330' }),
          r.rtt({ ms: 5 }),
          r.age({ age: t.time.minutesAgo({ n: 10 }) }),
          r.stale,
        ),
      }),
    )
    expect(within(matrix).getByTestId('cell-1-2')).toHaveTextContent(t.routes.symbolNone)
    // hk → nas 没有数据：不是按钮，读屏念"没有连接"。
    expect(within(matrix).queryByTestId('cell-1-3')).not.toBeInTheDocument()
    expect(within(matrix).getByText(g.cellLabel({ from: 'hk', to: 'nas', what: r.classEmpty }))).toBeInTheDocument()
  })

  it('点一格选中这一对：两个方向用文字再说一遍，入口去路径诊断', async () => {
    const user = userEvent.setup()
    setup()
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=matrix' })
    await user.click(await screen.findByTestId('cell-2-3'))
    expect(screen.getByTestId('pair-forward')).toHaveTextContent(g.forward({ a: 'laptop', b: 'nas' }))
    const panel = screen.getByTestId('pair-panel')
    expect(within(panel).getByTestId('pair-forward')).toHaveTextContent(r.via({ hops: 'hk' }))
    expect(within(panel).getByTestId('pair-forward')).toHaveTextContent(['laptop', 'hk', 'nas'].join(r.hopSeparator))
    expect(within(panel).getByTestId('pair-reverse')).toHaveTextContent(
      g.legStale({ age: t.time.minutesAgo({ n: 10 }) }),
    )
    expect(within(panel).getByRole('link', { name: g.toPath })).toHaveAttribute('href', '/n/1/diagnosis?a=2&b=3')
    expect(screen.getByTestId('cell-2-3')).toHaveAttribute('aria-pressed', 'true')
    expect(screen.getByTestId('cell-3-2')).toHaveAttribute('aria-pressed', 'true')

    await user.click(screen.getByRole('button', { name: g.clearPair }))
    expect(screen.queryByTestId('pair-panel')).not.toBeInTheDocument()
  })

  it('地址里带着一对，矩阵里没有这个方向的数据时照实说', async () => {
    setup()
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=matrix&a=1&b=3' })
    const panel = await screen.findByTestId('pair-panel')
    expect(within(panel).getByTestId('pair-forward')).toHaveTextContent(g.legNoData)
  })

  it('还没有节点上报路由：说一句，节点照样画出来', async () => {
    setup({ 'GET /networks/1/routes': { ...MATRIX, entries: [] } })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    expect(await screen.findByText(g.noRoutesTitle)).toBeVisible()
    expect(screen.getByTestId('topology-graph')).toBeInTheDocument()
  })

  it('节点不足两个：引导去添加节点', async () => {
    setup({ 'GET /networks/1/routes': { nodes: [MATRIX.nodes[0]], entries: [] } })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    expect(await screen.findByText(g.emptyTitle)).toBeVisible()
    expect(screen.getByRole('button', { name: g.addNode })).toBeVisible()
  })
})

describe('按地区合并', () => {
  /** 六个节点：n1 到 n3 在美国，n4 到 n6 在中国，n6 离线。n1 和 n2 不通，n1 到 n4 经 n3，别的都是直连。 */
  const names = Array.from({ length: 6 }, (_, index) => ({ id: index + 1, name: `n${index + 1}` }))
  const routeOf = (a: number, b: number) => {
    const key = [a, b].sort().join()
    if (key === '1,2') return makeEntry(a, b, noRoute, { rtt_ms: null })
    return makeEntry(a, b, key === '1,4' ? viaRelays(3) : direct(), { rtt_ms: key === '1,4' ? 170 : 10 })
  }
  const NETWORK_OF_SIX: Routes = {
    'GET /networks/1/routes': {
      nodes: names.map(({ id, name }) => ({ id, name, virtual_ip: `10.66.0.${id}`, online: id !== 6 })),
      entries: names.flatMap((a) => names.filter((b) => b.id !== a.id && a.id !== 6).map((b) => routeOf(a.id, b.id))),
    },
    'GET /networks/1/nodes': names.map(({ id, name }) => makeNode(id, name, { country: id <= 3 ? 'US' : 'CN' })),
  }
  const country = (code: string) => countryName(code, 'zh-CN')
  const us = () => screen.findByLabelText(g.regionLabel({ name: country('US'), total: 3, online: 3, unreachable: 1 }))
  const cn = () => screen.findByLabelText(g.regionLabel({ name: country('CN'), total: 3, online: 2, unreachable: 0 }))
  const card = (id: number) => screen.queryByLabelText(g.nodeLabelOnline({ name: `n${id}` }))
  // jsdom 的鼠标事件没有 `view`，画图库的拖动会读它：只发一个点击。
  const click = (card: HTMLElement, code: string) => fireEvent.click(within(card).getByText(country(code)))
  const row = (name: string) =>
    within(screen.getByTestId('region-nodes')).getByRole('button', { name: new RegExp(name) })

  it('默认一个地区一张卡片，里面有不可达的写在卡片上；关掉之后每个节点一张，下次打开还是关的', async () => {
    const user = userEvent.setup()
    setup(NETWORK_OF_SIX)
    const { unmount } = renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    expect(await us()).toHaveTextContent(g.bundleUnreachable({ n: 1 }))
    expect(await cn()).toHaveTextContent(g.regionInside({ ms: 10 }))
    expect(card(1)).toBeNull()

    await user.click(screen.getByTestId('topology-regions'))
    expect(card(1)).toBeInTheDocument()
    expect(screen.queryByText(country('US'))).toBeNull()
    unmount()

    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    await waitFor(() => expect(card(1)).toBeInTheDocument())
    expect(screen.getByTestId('topology-regions')).not.toBeChecked()
  })

  it('节点列表比路由矩阵晚到时先不画，不先画一张网再合并；取不到时照样画，只是不合并', async () => {
    setup(NETWORK_OF_SIX)
    const reply = globalThis.fetch.bind(globalThis)
    let arrive: () => void = () => undefined
    const late = new Promise<void>((resolve) => (arrive = resolve))
    vi.stubGlobal('fetch', async (input: string, init?: RequestInit) => {
      if (input.endsWith('/networks/1/nodes')) await late
      return reply(input, init)
    })
    const { unmount } = renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    const graph = await screen.findByTestId('topology-graph')
    expect(graph.querySelector('.react-flow__node')).toBeNull()
    arrive()
    expect(await us()).toBeInTheDocument()
    unmount()

    setup({ ...NETWORK_OF_SIX, 'GET /networks/1/nodes': () => new Response('{}', { status: 500 }) })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    await waitFor(() => expect(card(1)).toBeInTheDocument())
  })

  it('点一张卡片：图不变，旁边列出里面的节点和不可达的是哪一对；再点一下、点关闭都收起', async () => {
    const user = userEvent.setup()
    // 新的浏览器里滚动的方法返回 Promise。
    vi.spyOn(Element.prototype, 'scrollIntoView').mockReturnValue(Promise.resolve() as never)
    setup(NETWORK_OF_SIX)
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    click(await us(), 'US')
    const panel = screen.getByRole('complementary', { name: country('US') })
    expect(within(panel).getAllByRole('listitem')).toHaveLength(4)
    expect(within(panel).getByTestId('region-unreachable')).toHaveTextContent(g.bundleTitle({ a: 'n1', b: 'n2' }))
    expect(card(1)).toBeNull()
    expect(await cn()).toBeInTheDocument()

    // 同一下点击画图的库会报两次，300 毫秒里的算一次。
    await new Promise((resolve) => setTimeout(resolve, 320))
    click(await us(), 'US')
    expect(screen.queryByTestId('region-panel')).toBeNull()
    click(await cn(), 'CN')
    expect(screen.queryByTestId('region-unreachable')).toBeNull()
    await user.click(screen.getByRole('button', { name: g.regionClose }))
    expect(screen.queryByTestId('region-panel')).toBeNull()

    // 点不可达的那一对就去看它。
    click(await us(), 'US')
    await user.click(within(screen.getByTestId('region-unreachable')).getByRole('button'))
    expect(screen.getByTestId('pair-forward')).toHaveTextContent(g.forward({ a: 'n1', b: 'n2' }))
    expect(screen.queryByTestId('region-panel')).toBeNull()
  })

  it('在旁边选一个节点：写在它的卡片上，每一行写那个节点到它怎么走；再选一个就是一对', async () => {
    const user = userEvent.setup()
    setup(NETWORK_OF_SIX)
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    click(await us(), 'US')
    expect(row('n2')).toHaveTextContent('10.66.0.2')
    await user.click(row('n1'))
    expect(row('n1')).toHaveAttribute('aria-pressed', 'true')
    expect(await us()).toHaveTextContent('n1')
    expect(row('n2')).toHaveTextContent(r.none)
    expect(row('n3')).toHaveTextContent(`${r.direct} ${r.rtt({ ms: 10 })}`)

    click(await cn(), 'CN')
    expect(row('n4')).toHaveTextContent(`${r.via({ hops: 'n3' })} ${r.rtt({ ms: 170 })}`)
    await user.click(row('n4'))
    expect(screen.getByTestId('pair-forward')).toHaveTextContent(g.forward({ a: 'n1', b: 'n4' }))
    expect(screen.queryByTestId('region-panel')).toBeNull()
  })

  it('选着一对时点一个地区：旁边列这个地区，关掉又是那一对；换一对也收起', async () => {
    const user = userEvent.setup()
    setup(NETWORK_OF_SIX)
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?a=1&b=4' })
    expect(await screen.findByTestId('pair-panel')).toBeInTheDocument()
    click(await us(), 'US')
    expect(screen.getByTestId('region-panel')).toBeInTheDocument()
    expect(screen.queryByTestId('pair-panel')).toBeNull()
    expect(row('n1')).toHaveAttribute('aria-pressed', 'true')
    await user.click(screen.getByRole('button', { name: g.regionClose }))
    expect(screen.getByTestId('pair-forward')).toHaveTextContent(g.forward({ a: 'n1', b: 'n4' }))

    // 列着的地区只属于实时图：换到矩阵看到的是那一对。
    click(await cn(), 'CN')
    expect(screen.queryByTestId('pair-panel')).toBeNull()
    await user.click(screen.getByRole('radio', { name: g.viewMatrix }))
    expect(screen.getByTestId('pair-panel')).toBeInTheDocument()
  })

  it('地址里的节点已经不在了：当作没有选它，另一个照旧', async () => {
    const user = userEvent.setup()
    setup(NETWORK_OF_SIX)
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?a=1&b=77' })
    click(await us(), 'US')
    expect(row('n3')).toHaveTextContent(`${r.direct} ${r.rtt({ ms: 10 })}`)
    // 再点一个就是一对，不是重新开始选。
    await user.click(row('n3'))
    expect(screen.getByTestId('pair-forward')).toHaveTextContent(g.forward({ a: 'n1', b: 'n3' }))
  })

  it('两个方向经不同的中继：写的是同一个方向的中继和延迟', async () => {
    const user = userEvent.setup()
    const network = NETWORK_OF_SIX['GET /networks/1/routes'] as RouteMatrix
    const entries = network.entries.filter((entry) => ![entry.from, entry.to].every((id) => id === 1 || id === 4))
    const both = [makeEntry(1, 4, viaRelays(3), { rtt_ms: 170 }), makeEntry(4, 1, viaRelays(5), { rtt_ms: 60 })]
    setup({ ...NETWORK_OF_SIX, 'GET /networks/1/routes': { ...network, entries: [...entries, ...both] } })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    click(await us(), 'US')
    await user.click(row('n1'))
    click(await cn(), 'CN')
    expect(row('n4')).toHaveTextContent(`${r.via({ hops: 'n5' })} ${r.rtt({ ms: 60 })}`)
  })

  it('停在一张卡片上的时候它没有了（浏览器不报移开）：别的不再淡着', async () => {
    const api = setup(NETWORK_OF_SIX)
    const { client } = renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    fireEvent.mouseEnter(await us())
    const nodes = names.map(({ id, name }) => makeNode(id, name, { country: id <= 3 ? 'JP' : 'CN' }))
    api.use({ 'GET /networks/1/nodes': nodes })
    await act(() => client.invalidateQueries())
    const jp = g.regionLabel({ name: country('JP'), total: 3, online: 3, unreachable: 1 })
    expect(await screen.findByLabelText(jp)).toBeInTheDocument()
    expect(screen.getByTestId('topology-graph').querySelector('.opacity-35')).toBeNull()
  })

  it('合并时图例不提离线节点留下的线要悬停才看得见：那时悬停也没有', async () => {
    const network = NETWORK_OF_SIX['GET /networks/1/routes'] as RouteMatrix
    const stale = network.entries.map((entry) => ({ ...entry, stale: true, age_secs: 600 }))
    setup({ ...NETWORK_OF_SIX, 'GET /networks/1/routes': { ...network, entries: stale } })
    const user = userEvent.setup()
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    const legend = await screen.findByRole('list', { name: r.legendLabel })
    expect(legend).toHaveTextContent(g.legendStale)
    expect(legend).not.toHaveTextContent(g.legendLeftover)
    await user.click(screen.getByTestId('topology-regions'))
    expect(legend).toHaveTextContent(g.legendLeftover)
  })

  it('都在一个地区时没有这个开关', async () => {
    setup()
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    expect(await screen.findByTestId('topology-latency')).toBeInTheDocument()
    expect(screen.queryByTestId('topology-regions')).toBeNull()
  })
})

describe('地球视图', () => {
  it('浏览器没有 WebGL 时说清楚，别的视图照常；写明位置是怎么来的', async () => {
    const user = userEvent.setup()
    setup()
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    await user.click(await screen.findByRole('radio', { name: g.viewGlobe }))
    expect(await screen.findByText(g.globe.noWebGl)).toBeVisible()
    // 没有装城市级地址库：说清楚只到国家，带去装的地方。
    expect(screen.getByText(g.globe.source)).toBeVisible()
    expect(screen.getByRole('link', { name: g.globe.install })).toHaveAttribute('href', '/settings/about')
    await user.click(screen.getByRole('radio', { name: g.viewGraph }))
    expect(await screen.findByTestId('topology-graph')).toBeInTheDocument()
  })

  it('节点列表取不到：说取不到、能重试，不是空着一块', async () => {
    const user = userEvent.setup()
    const api = setup({ 'GET /networks/1/nodes': () => new Response('{}', { status: 500 }) })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=globe' })
    expect(await screen.findByText(t.nodes.loadFailed)).toBeVisible()
    api.use({ 'GET /networks/1/nodes': [makeNode(1, 'hk')] })
    await user.click(screen.getByRole('button', { name: t.common.retry }))
    expect(await screen.findByText(g.globe.noWebGl)).toBeVisible()
  })

  it('有节点查到了城市：说明里不再提安装', async () => {
    const location = { lat: 35.68, lon: 139.69, city: 'Tokyo' }
    setup({ 'GET /networks/1/nodes': [makeNode(1, 'hk', { country: 'JP', location }), makeNode(2, 'laptop')] })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=globe' })
    expect(await screen.findByText(g.globe.sourceCity)).toBeVisible()
    expect(screen.queryByRole('link', { name: g.globe.install })).toBeNull()
  })
})

describe('骨干：relay 之间的延迟', () => {
  const BACKBONE = {
    relays: [
      {
        relay: { id: 1, name: 'hk', virtual_ip: '10.66.0.1' },
        online: true,
        state: 'overloaded',
        load_percent: 97,
        age_ms: 1800,
        reported_by: 2,
        links: [{ to: 4, rtt_ms: 150, jitter_ms: 2, loss_permille: 5 }],
      },
      {
        relay: { id: 4, name: 'la', virtual_ip: '10.66.0.4' },
        online: false,
        state: null,
        load_percent: null,
        age_ms: null,
        reported_by: null,
        links: [],
      },
    ],
    answered: [{ id: 2, name: 'laptop', virtual_ip: '10.66.0.2' }],
  }

  it('路由矩阵旁边一个标签页：行是测的 relay，带状态和负载；格子里是延迟', async () => {
    const user = userEvent.setup()
    const api = setup({ 'GET /networks/1/backbone': BACKBONE })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology' })
    await user.click(await screen.findByRole('radio', { name: g.viewBackbone }))
    const row = await screen.findByTestId('backbone-row-1')
    expect(row).toHaveTextContent(g.backbone.state.overloaded)
    expect(row).toHaveTextContent(g.backbone.load({ percent: 97 }))
    expect(row).toHaveTextContent(g.backbone.reportedBy({ name: 'laptop' }))
    expect(screen.getByTestId('backbone-cell-1-4')).toHaveAccessibleName(
      g.cellLabel({ from: 'hk', to: 'la', what: g.backbone.cell({ rtt: 150, jitter: 2, loss: '0.5%' }) }),
    )
    expect(screen.getByTestId('backbone-row-4')).toHaveTextContent(g.backbone.noRow)
    expect(screen.getByText(g.backbone.answered({ names: 'laptop' }))).toBeVisible()
    // 选节点对的那一栏和骨干无关，不出现。
    expect(screen.queryByRole('combobox', { name: g.pickA })).not.toBeInTheDocument()

    // 每次都要现问：不轮询，有"重新查询"。
    expect(api.callsTo('GET /networks/1/backbone')).toHaveLength(1)
    await user.click(screen.getByRole('button', { name: g.backbone.query }))
    expect(api.callsTo('GET /networks/1/backbone')).toHaveLength(2)
  })

  it('只有一个 relay：没有矩阵，只写它自己的状态', async () => {
    const first = BACKBONE.relays[0]
    setup({ 'GET /networks/1/backbone': { ...BACKBONE, relays: first === undefined ? [] : [first] } })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=backbone' })
    expect(await screen.findByText(g.backbone.oneRelay)).toBeVisible()
    expect(screen.getByTestId('backbone-row-1')).toHaveTextContent(g.backbone.load({ percent: 97 }))
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
  })

  it('没有 relay：照实说', async () => {
    setup({ 'GET /networks/1/backbone': { relays: [], answered: [] } })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=backbone' })
    expect(await screen.findByText(g.backbone.noRelaysTitle)).toBeVisible()
  })

  it('格子里写出到 relay 退回了 TCP；直连的方式在悬停文字里', async () => {
    setup({
      'GET /networks/1/routes': {
        ...MATRIX,
        entries: [
          makeEntry(2, 3, viaRelays(1), { rtt_ms: 40, relay_leg: 'tcp' }),
          makeEntry(3, 2, direct('192.168.1.2:20330'), { rtt_ms: 5, direct: 'lan' }),
        ],
      },
    })
    renderWithApp(<TopologyPage />, { network: NETWORK, route: '/n/1/topology?view=matrix' })
    const relayed = await screen.findByTestId('cell-2-3')
    expect(relayed).toHaveTextContent('TCP')
    expect(
      (relayed.getAttribute('aria-label') ?? '').includes(
        r.withDetail({ route: r.via({ hops: 'hk' }), detail: r.legTransport.tcp }),
      ),
    ).toBe(true)
    const lan = screen.getByTestId('cell-3-2').getAttribute('aria-label') ?? ''
    expect(lan.includes(r.withDetail({ route: r.direct, detail: r.directKind.lan }))).toBe(true)
  })
})

import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'

import { type BackboneView, type RouteMatrix } from '@/api/types'
import { t } from '@/i18n'
import { makeNode } from '@/test/fixtures'
import { fakeApi, NETWORK, renderWithApp } from '@/test/harness'

import { RelayBandwidthValue, RelayLinksCard, RelayPairsCard, RelayStateValue } from './RelayCards'

const d = t.nodes.detail
const b = t.topology.backbone

const node = (id: number, name: string) => ({ id, name, virtual_ip: `10.66.0.${id}`, online: true })
const via = (relays: number[]) => ({ via: 'relay' as const, relays })
const cell = (from: number, to: number, route: RouteMatrix['entries'][number]['route'], rtt: number) => ({
  from,
  to,
  route,
  rtt_ms: rtt,
  age_secs: 3,
  stale: false,
  direct: null,
  relay_leg: null,
})

const MATRIX: RouteMatrix = {
  nodes: [node(1, 'hk'), node(2, 'laptop'), node(3, 'nas'), node(4, 'pc'), node(9, 'tokyo')],
  entries: [
    cell(2, 3, via([1]), 40),
    cell(3, 2, via([1]), 42),
    cell(4, 3, via([9, 1]), 120),
    cell(2, 4, { via: 'direct', addr: '198.51.100.4:20330' }, 9),
    cell(4, 2, via([9]), 80),
    // 一端就是 hk 自己：不算它在替别人转。
    cell(2, 1, via([1]), 30),
  ],
}

const BACKBONE: BackboneView = {
  answered: [{ id: 2, name: 'laptop', virtual_ip: '10.66.0.2' }],
  relays: [
    {
      relay: { id: 1, name: 'hk', virtual_ip: '10.66.0.1' },
      online: true,
      state: 'overloaded',
      load_percent: 97,
      age_ms: 900,
      reported_by: 2,
      links: [
        { to: 9, rtt_ms: 52, jitter_ms: 3, loss_permille: 0 },
        { to: 7, rtt_ms: null, jitter_ms: 0, loss_permille: 0 },
      ],
    },
    {
      relay: { id: 9, name: 'tokyo', virtual_ip: '10.66.0.9' },
      online: true,
      state: 'serving',
      load_percent: 0,
      age_ms: 900,
      reported_by: 2,
      links: [],
    },
    {
      relay: { id: 7, name: 'atl', virtual_ip: '10.66.0.7' },
      online: false,
      state: null,
      load_percent: null,
      age_ms: null,
      reported_by: null,
      links: [],
    },
  ],
}

describe('中继页的卡片', () => {
  it('经它中转的节点对：两个方向都经它的合成一行，路径里写出经过的每个中继，按延迟排', async () => {
    fakeApi({ 'GET /networks/1/routes': MATRIX })
    renderWithApp(<RelayPairsCard network={NETWORK} relay={1} relayName="hk" />)
    const list = await screen.findByRole('list', { name: d.relayPairsTitle({ name: 'hk' }) })
    const rows = within(list).getAllByRole('listitem')
    // laptop ⇄ nas（40 ms），pc → nas（经 tokyo、hk，120 ms）。不经 hk 的、一端是 hk 的都不在里面。
    expect(rows).toHaveLength(2)
    // 名字前面是读屏用的"在线"。
    const on = t.common.online
    expect(rows[0]).toHaveTextContent(`${on}laptop⇄${on}nas`)
    expect(rows[0]).toHaveTextContent(t.common.ms({ n: 40 }))
    expect(rows[0]).not.toHaveTextContent(d.relayVia({ path: '' }))
    expect(rows[1]).toHaveTextContent(`${on}pc→${on}nas`)
    expect(rows[1]).toHaveTextContent(d.relayVia({ path: 'tokyo → hk' }))
  })

  it('和拓扑一个口径：一个方向过期时延迟写没过期的，不标过期；两个方向都过期才标', async () => {
    const old = { stale: true, age_secs: 600 }
    const entries = [
      { ...cell(2, 3, via([1]), 40), ...old },
      cell(3, 2, via([1]), 90),
      { ...cell(4, 3, via([1]), 60), ...old },
      // 重连之前经 hk，现在直连：不再是 hk 在替它们转。
      { ...cell(2, 4, via([1]), 10), ...old },
      cell(4, 2, { via: 'direct', addr: '198.51.100.4:20330' }, 9),
    ]
    fakeApi({ 'GET /networks/1/routes': { ...MATRIX, entries } })
    renderWithApp(<RelayPairsCard network={NETWORK} relay={1} relayName="hk" />)
    const list = await screen.findByRole('list', { name: d.relayPairsTitle({ name: 'hk' }) })
    const rows = within(list).getAllByRole('listitem')
    expect(rows).toHaveLength(2)
    expect(rows[0]).toHaveTextContent('pc')
    expect(rows[0]).toHaveTextContent(t.routes.stale)
    expect(rows[1]).toHaveTextContent('⇄')
    expect(rows[1]).toHaveTextContent(t.common.ms({ n: 90 }))
    expect(rows[1]).not.toHaveTextContent(t.routes.stale)
  })

  it('两个方向经的中继不一样：路和延迟出自同一个方向，谁在前面不跟着延迟换', async () => {
    const there = cell(2, 3, via([1]), 180)
    const back = cell(3, 2, via([1, 9]), 60)
    fakeApi({ 'GET /networks/1/routes': { ...MATRIX, entries: [there, back] } })
    renderWithApp(<RelayPairsCard network={NETWORK} relay={1} relayName="hk" />)
    const row = within(await screen.findByRole('list', { name: d.relayPairsTitle({ name: 'hk' }) })).getByRole(
      'listitem',
    )
    expect(row).toHaveTextContent(t.common.ms({ n: 60 }))
    // nas → laptop 是先经 hk 再经 tokyo；从 laptop 数起就倒过来。
    expect(row).toHaveTextContent(d.relayVia({ path: 'tokyo → hk' }))
    expect(row).toHaveTextContent(`${t.common.online}laptop⇄${t.common.online}nas`)
  })

  it('到其他中继：延迟、抖动、丢包，连不上的写出来', async () => {
    fakeApi({ 'GET /networks/1/backbone': BACKBONE, 'GET /networks/1/nodes': [makeNode(1, 'hk')] })
    renderWithApp(<RelayLinksCard network={NETWORK} relay={1} />)
    const list = await screen.findByRole('list', { name: d.relayLinksTitle })
    const rows = within(list).getAllByRole('listitem')
    expect(rows[0]).toHaveTextContent('tokyo')
    expect(rows[0]).toHaveTextContent(t.common.ms({ n: 52 }))
    expect(rows[0]).toHaveTextContent(d.relayLinkStats({ jitter: t.common.ms({ n: 3 }), loss: '0%' }))
    expect(rows[1]).toHaveTextContent('atl')
    expect(rows[1]).toHaveTextContent(d.relayLinkDown)
  })

  it('状态和负载取自骨干里它那一行', async () => {
    fakeApi({ 'GET /networks/1/backbone': BACKBONE })
    renderWithApp(<RelayStateValue network={NETWORK} relay={1} />)
    expect(await screen.findByText(b.state.overloaded)).toBeVisible()
    expect(screen.getByText(b.load({ percent: 97 }))).toBeVisible()
  })

  it('带宽点着改：回车保存，只交带宽和现在的地址；写错了不交', async () => {
    const user = userEvent.setup()
    const relay = { addresses: [{ address: '198.51.100.45:20330', source: 'observed' as const }], bandwidth_mbps: null }
    const node = {
      ...makeNode(1, 'atl', { relay }),
      endpoints: [],
      observed_endpoint: null,
      mapping_varies: false,
      flows: 0,
      tx_bytes: 0,
      rx_bytes: 0,
    }
    const api = fakeApi({ 'PUT /networks/1/nodes/1/relay': { ...node, reachability: [] } })
    renderWithApp(<RelayBandwidthValue network={NETWORK} node={node} relay={relay} />)
    await user.click(screen.getByRole('button', { name: d.relayBandwidthEdit }))
    const input = screen.getByRole('textbox', { name: d.relayFormBandwidth })
    await user.type(input, '0{Enter}')
    expect(screen.getByText(t.validate.positiveInt)).toBeVisible()
    await user.clear(input)
    await user.type(input, '200{Enter}')
    await waitFor(() => expect(api.callsTo('PUT /networks/1/nodes/1/relay')).toHaveLength(1))
    expect(api.callsTo('PUT /networks/1/nodes/1/relay')[0]?.body).toEqual({
      bandwidth_mbps: 200,
      udp: ['198.51.100.45:20330'],
      tcp: ['198.51.100.45:20330'],
    })
  })
})

import { useQuery } from '@tanstack/react-query'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'

import { q } from '@/api/queries'
import { type ExitHold, type Network } from '@/api/types'
import { t } from '@/i18n'
import { nowSeconds } from '@/lib/time'
import { apiFailure, fakeApi, NETWORK, renderWithApp } from '@/test/harness'

import { ExitHoldBanner } from './exit-hold'

const h = t.exits.hold
const CONFIRM = 'POST /networks/1/exits/confirm'

const held = (extra: Partial<ExitHold> = {}): Network => ({
  ...NETWORK,
  exit_hold: { at: nowSeconds() - 3 * 60, node: 7, node_name: 'laptop', ...extra },
})

/** 和外壳一样：网络从列表里来，出口和节点的查询也开着，看得出确认之后它们有没有重取。 */
function Shell() {
  const networks = useQuery(q.networks())
  useQuery(q.exits(NETWORK.id))
  useQuery(q.nodes(NETWORK.id))
  const current = networks.data?.[0]
  return current === undefined ? null : <ExitHoldBanner network={current} />
}

/** 一个停发着的网络；确认之后网络列表里就没有停发了。 */
function setup(confirm?: () => Response) {
  let network = held()
  return fakeApi({
    'GET /networks': () => [network],
    'GET /networks/1/exits': [],
    'GET /networks/1/nodes': [],
    'GET /status': {},
    'GET /update': {},
    'GET /log': [],
    [CONFIRM]:
      confirm ??
      (() => {
        network = { ...NETWORK, exit_hold: null }
        return network
      }),
  })
}

describe('公司出口授权停发着的提醒', () => {
  it('没有停发时什么也不画：字段是 null，或者 controller 旧得没有这个字段', () => {
    fakeApi()
    for (const network of [{ ...NETWORK, exit_hold: null }, NETWORK]) {
      const { unmount } = renderWithApp(<ExitHoldBanner network={network} />)
      expect(screen.queryByRole('note')).not.toBeInTheDocument()
      expect(screen.queryByRole('button', { name: h.resume })).not.toBeInTheDocument()
      unmount()
    }
  })

  it('写出最先报来的节点的名字和什么时候发现的', () => {
    fakeApi()
    renderWithApp(<ExitHoldBanner network={held()} />)
    const banner = screen.getByRole('note')
    expect(banner).toHaveTextContent(h.title)
    expect(banner).toHaveTextContent(h.body({ name: 'laptop' }))
    expect(banner).toHaveTextContent(h.detected({ age: t.time.minutesAgo({ n: 3 }) }))
    expect(within(banner).getByRole('button', { name: h.resume })).toBeEnabled()
  })

  it('那个节点后来被删掉了：没有名字，写它的编号', () => {
    fakeApi()
    for (const node_name of [null, undefined]) {
      const { unmount } = renderWithApp(<ExitHoldBanner network={held({ node_name })} />)
      expect(screen.getByRole('note')).toHaveTextContent(h.body({ name: '#7' }))
      unmount()
    }
  })

  it('点了先问一句，确认之后才发请求；网络、出口、节点跟着重取，提醒自己消失', async () => {
    const user = userEvent.setup()
    const api = setup()
    renderWithApp(<Shell />)
    await user.click(await screen.findByRole('button', { name: h.resume }))
    const question = await screen.findByRole('alertdialog', { name: h.resumeTitle({ name: 'home' }) })
    expect(question).toHaveTextContent(h.resumeBody)
    expect(api.callsTo(CONFIRM)).toHaveLength(0)
    expect(api.callsTo('GET /networks/1/exits')).toHaveLength(1)
    expect(api.callsTo('GET /networks/1/nodes')).toHaveLength(1)

    await user.click(within(question).getByRole('button', { name: h.resumeConfirm }))
    await waitFor(() => expect(api.callsTo(CONFIRM)).toHaveLength(1))
    await waitFor(() => expect(screen.queryByRole('note')).not.toBeInTheDocument())
    expect(api.callsTo('GET /networks')).toHaveLength(2)
    expect(api.callsTo('GET /networks/1/exits')).toHaveLength(2)
    expect(api.callsTo('GET /networks/1/nodes')).toHaveLength(2)
    expect(await screen.findByRole('status')).toHaveTextContent(h.resumed)
  })

  it('在确认框里取消：不发请求，提醒还在', async () => {
    const user = userEvent.setup()
    const api = setup()
    renderWithApp(<Shell />)
    await user.click(await screen.findByRole('button', { name: h.resume }))
    const question = await screen.findByRole('alertdialog')
    await user.click(within(question).getByRole('button', { name: t.common.cancel }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(api.callsTo(CONFIRM)).toHaveLength(0)
    expect(screen.getByRole('note')).toHaveTextContent(h.title)
  })

  it('controller 拒绝时弹出原因，提醒还在，可以再试', async () => {
    const user = userEvent.setup()
    const api = setup(() => apiFailure(500, 'internal', '数据库忙'))
    renderWithApp(<Shell />)
    await user.click(await screen.findByRole('button', { name: h.resume }))
    const question = await screen.findByRole('alertdialog')
    await user.click(within(question).getByRole('button', { name: h.resumeConfirm }))
    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent(t.errors.codes.internal)
    expect(alert).toHaveTextContent('数据库忙')
    expect(api.callsTo(CONFIRM)).toHaveLength(1)
    expect(screen.getByRole('note')).toHaveTextContent(h.title)
    expect(screen.getByRole('button', { name: h.resume })).toBeEnabled()
  })
})

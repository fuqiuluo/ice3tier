import { act, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { type COBEOptions } from 'cobe'
import { useState } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { type NodeId, type RouteMatrix } from '@/api/types'
import { t } from '@/i18n'
import { countryName } from '@/lib/region'
import { direct, makeEntry, noRoute, viaRelays } from '@/test/fixtures'
import { renderWithApp } from '@/test/harness'
import { buildTopology } from '@/topology/graph'
import { type Pair } from '@/topology/pair'

import { GlobeView } from './GlobeView'
import { type NodeLook } from './TopologyGraph'

const g = t.topology
const w = t.topology.globe

/** 画球的库：记下建了几个、拆了几个，和最近一次给它的东西。 */
const cobe = vi.hoisted((): Record<'created' | 'destroyed', number> & { last: Partial<COBEOptions> } => ({
  created: 0,
  destroyed: 0,
  last: {},
}))
vi.mock('cobe', () => ({
  default: (_canvas: HTMLCanvasElement, options: COBEOptions) => {
    cobe.created += 1
    cobe.last = { ...options }
    return {
      update: (more: Partial<COBEOptions>) => Object.assign(cobe.last, more),
      destroy: () => {
        cobe.destroyed += 1
      },
    }
  },
}))

const SIZE = { width: 1000, height: 600 }
/** 告诉页面画布变成这么大了。 */
let resize: (size: { width: number; height: number }) => void = () => undefined

beforeEach(() => {
  Object.assign(cobe, { created: 0, destroyed: 0, last: {} })
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
    getExtension: () => null,
  } as unknown as RenderingContext)
  // jsdom 不做布局：说画布是这么大。
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(private readonly report: ResizeObserverCallback) {}
      observe() {
        resize = (size) => this.report([{ contentRect: size } as ResizeObserverEntry], this)
        resize(SIZE)
      }
      unobserve() {
        // 大小不变，用不上。
      }
      disconnect() {
        // 同上。
      }
    },
  )
  // 系统里关了动画：转过去、放大都是一下到位。
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches: query.includes('reduced-motion'),
    media: query,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
  }))
  // 浏览器里帧的时间和 performance.now() 是同一个钟。jsdom 的帧时间从窗口建好才算起，机器忙时能差一秒多，动画迟迟不走。
  const nextFrame = requestAnimationFrame
  vi.stubGlobal('requestAnimationFrame', (paint: FrameRequestCallback) => nextFrame(() => paint(performance.now())))
})
afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

/** la1、la2 在美国；ams 在荷兰，bru 在比利时，整个球都看得见时这两个挨在一起；somewhere 不知道在哪里。 */
const MATRIX: RouteMatrix = {
  nodes: ['la1', 'la2', 'ams', 'bru', 'somewhere'].map((name, index) => ({
    id: index + 1,
    name,
    virtual_ip: `10.66.0.${index + 1}`,
    online: name !== 'bru',
  })),
  entries: [
    makeEntry(1, 2, noRoute, { rtt_ms: null }),
    makeEntry(1, 3, direct(), { rtt_ms: 140 }),
    makeEntry(2, 3, viaRelays(1), { rtt_ms: 160 }),
    makeEntry(3, 2, viaRelays(1), { rtt_ms: 160 }),
  ],
}
const look = (country: string | null): NodeLook => ({ country, platform: 'linux-x86_64' })
const LOOKS = new Map<NodeId, NodeLook>([
  [1, look('US')],
  [2, look('US')],
  [3, look('NL')],
  [4, look('BE')],
  [5, look(null)],
])

function show(looks = LOOKS, picked: Pair | null = null) {
  const onPick = vi.fn<(id: NodeId) => void>()
  const result = renderWithApp(
    <GlobeView shape={buildTopology(MATRIX, new Set(), picked)} looks={looks} onPick={onPick} />,
  )
  return { onPick, ...result }
}

const country = (code: string) => countryName(code, 'zh-CN')
/** 荷兰和比利时合成的那个点：各一个节点，按名字排。 */
const LOW_COUNTRIES = () => {
  const name = [country('NL'), country('BE')].sort((a, b) => a.localeCompare(b)).join(' · ')
  return w.clusterLabel({ name, total: 2, online: 1 })
}
const us = () => screen.findByRole('button', { name: w.clusterLabel({ name: country('US'), total: 2, online: 2 }) })
const arcs = () => cobe.last.arcs ?? []

describe('地球视图', () => {
  it('同一个国家的合成一个点，离得近的也是；不知道在哪里的在下面列出来', async () => {
    show()
    expect(await us()).toBeInTheDocument()
    expect(screen.getByLabelText(LOW_COUNTRIES())).toBeInTheDocument()
    expect(screen.getByText(w.lost({ names: 'somewhere' }))).toBeInTheDocument()
    // 两个点之间的几对合成一条弧线。
    await waitFor(() => expect(new Set(arcs().map((arc) => [...arc.from, ...arc.to].join())).size).toBe(1))
  })

  it('点开一个点：里面的节点点一下就选中；里面的和到别处的各写几对、延迟和不可达；Esc 收起', async () => {
    const user = userEvent.setup()
    const { onPick } = show()
    await user.click(await us())
    const card = screen.getByTestId('globe-card')
    expect(card).toHaveTextContent(w.inside)
    expect(card).toHaveTextContent(g.bundleUnreachable({ n: 1 }))
    expect(card).toHaveTextContent(g.bundleKinds({ direct: 1, relayed: 1 }))
    expect(card).toHaveTextContent(t.routes.rtt({ ms: 150 }))
    await user.click(await within(card).findByRole('button', { name: /la2/ }))
    expect(onPick).toHaveBeenCalledWith(2)
    // 都在一个国家，放大了也分不开，不给这个按钮。
    expect(within(card).queryByText(w.zoomHere)).toBeNull()
    await user.keyboard('{Escape}')
    expect(screen.queryByTestId('globe-card')).toBeNull()
  })

  it('几个国家合成的点可以从卡片上放大，一下就分开；放到最大也分不开的不给', async () => {
    const user = userEvent.setup()
    const { unmount } = show()
    await user.click(await screen.findByLabelText(LOW_COUNTRIES()))
    await user.click(within(screen.getByTestId('globe-card')).getByText(w.zoomHere))
    expect(await screen.findByLabelText(w.clusterLabel({ name: 'ams', total: 1, online: 1 }))).toBeInTheDocument()
    unmount()

    // 香港和澳门挨得太近。
    show(new Map([...LOOKS, [3, look('HK')], [4, look('MO')]]))
    const name = [country('HK'), country('MO')].sort((a, b) => a.localeCompare(b)).join(' · ')
    await user.click(await screen.findByLabelText(w.clusterLabel({ name, total: 2, online: 1 })))
    expect(within(screen.getByTestId('globe-card')).queryByText(w.zoomHere)).toBeNull()
  })

  it('点开着的地方有节点搬走了：卡片还是那个地方的，不跟着节点走', async () => {
    const user = userEvent.setup()
    const moved = new Map([...LOOKS, [1, look('NL')] as const])
    function Moving() {
      const [looks, setLooks] = useState<ReadonlyMap<NodeId, NodeLook>>(LOOKS)
      return (
        <div onDoubleClick={() => setLooks(moved)}>
          <GlobeView shape={buildTopology(MATRIX, new Set(), null)} looks={looks} onPick={() => undefined} />
        </div>
      )
    }
    renderWithApp(<Moving />)
    await user.click(await us())
    expect(await within(screen.getByTestId('globe-card')).findByRole('button', { name: /la1/ })).toBeInTheDocument()
    fireEvent.doubleClick(screen.getByRole('group', { name: w.label }))
    expect(within(screen.getByTestId('globe-card')).queryByRole('button', { name: /la1/ })).toBeNull()
    expect(within(screen.getByTestId('globe-card')).getByRole('button', { name: /la2/ })).toBeInTheDocument()
  })

  it('放大到一半又按一下、又转一下：接着要去的地方算，前一下不丢；半路按住就停在那里，点按那时的大小合并', async () => {
    const user = userEvent.setup()
    vi.stubGlobal('matchMedia', undefined)
    show()
    await us()
    const before = cobe.last.scale ?? 0
    const zoomIn = screen.getByRole('button', { name: w.zoomIn })
    await user.click(zoomIn)
    await user.click(zoomIn)
    const globe = screen.getByRole('group', { name: w.label })
    fireEvent.keyDown(globe, { key: 'ArrowLeft' })
    await waitFor(() => expect(cobe.last.scale).toBeCloseTo(before * 2.25))

    // 一下放到最大，走到一半按住：没有放到能分开的大小，荷兰和比利时还是一个点。
    await user.click(screen.getByRole('button', { name: w.reset }))
    await waitFor(() => expect(cobe.last.scale).toBeCloseTo(before))
    globe.setPointerCapture = () => undefined
    for (let step = 0; step < 8; step += 1) fireEvent.click(zoomIn)
    expect(screen.queryByLabelText(LOW_COUNTRIES())).toBeNull()
    fireEvent.pointerDown(globe, { pointerId: 1, button: 0, buttons: 1, clientX: 100, clientY: 100 })
    expect(screen.getByLabelText(LOW_COUNTRIES())).toBeInTheDocument()
  })

  it('画布变小时球跟着缩小；浏览器的快捷键不拦；没有按着就不算在拖', async () => {
    const user = userEvent.setup()
    show()
    await us()
    const globe = screen.getByRole('group', { name: w.label })
    for (const extra of [{ ctrlKey: true }, { metaKey: true }, { altKey: true }]) {
      for (const key of ['+', '-', '0', 'ArrowLeft']) {
        expect(fireEvent.keyDown(globe, { key, ...extra }), `${key} ${Object.keys(extra).join()}`).toBe(true)
      }
    }
    expect(fireEvent.keyDown(globe, { key: 'ArrowLeft' })).toBe(false)

    const frame = () => new Promise((resolve) => requestAnimationFrame(resolve))
    await frame()
    globe.setPointerCapture = () => undefined
    const phi = cobe.last.phi
    fireEvent.pointerDown(globe, { pointerId: 1, button: 0, buttons: 1, clientX: 100, clientY: 100 })
    fireEvent.pointerMove(globe, { pointerId: 1, buttons: 0, clientX: 300, clientY: 100 })
    fireEvent.pointerMove(globe, { pointerId: 1, buttons: 1, clientX: 400, clientY: 100 })
    await frame()
    expect(cobe.last.phi).toBe(phi)

    await user.click(screen.getByRole('button', { name: w.reset }))
    const before = cobe.last.scale ?? 0
    act(() => resize({ width: 300, height: 600 }))
    await waitFor(() => expect(cobe.last.scale).toBeCloseTo(before / 2))
    act(() => resize(SIZE))
    await waitFor(() => expect(cobe.last.scale).toBeCloseTo(before))
  })

  it('有城市级的位置时画在城市里、写城市的名字：一个国家里的几个城市分得开，没有位置的还在国家的中心', async () => {
    const user = userEvent.setup()
    const inUs = (lat: number, lon: number, city: string | null) => ({ ...look('US'), location: { lat, lon, city } })
    show(
      new Map([
        ...LOOKS,
        [1, inUs(34, -118, 'Los Angeles')],
        [2, inUs(40.7, -74, 'New York')],
        [5, { country: null, platform: 'linux-x86_64', location: { lat: 33, lon: -117, city: null } }],
      ]),
    )
    // 洛杉矶和没有城市名、也不知道国家的那一个挨着，合成一个点。
    const label = w.clusterLabel({
      name: ['Los Angeles', g.regionUnknown].sort((a, b) => a.localeCompare(b)).join(' · '),
      total: 2,
      online: 2,
    })
    await user.click(await screen.findByLabelText(label))
    expect(within(screen.getByTestId('globe-card')).getByText(w.zoomHere)).toBeInTheDocument()
    expect(screen.getByLabelText(w.clusterLabel({ name: 'la2', total: 1, online: 1 }))).toBeInTheDocument()
    expect(screen.getByLabelText(LOW_COUNTRIES())).toBeInTheDocument()
  })

  it('选中一对时只画它走的路；停在一个点上时，不连着它的弧线淡下去', async () => {
    show(new Map([...LOOKS, [5, look('SG')]]), { a: 2, b: 3 })
    // 经中继的画成虚线：一条弧线是好几截，两头都是那两个点。
    await waitFor(() => expect(arcs().length).toBeGreaterThan(1))
    expect(new Set(arcs().map((arc) => [...arc.from, ...arc.to].join())).size).toBe(1)
    const lit = arcs()[0]?.color
    fireEvent.mouseEnter(await us())
    expect(arcs()[0]?.color).toEqual(lit)
    fireEvent.mouseLeave(await us())
    fireEvent.mouseEnter(screen.getByLabelText(w.clusterLabel({ name: 'somewhere', total: 1, online: 1 })))
    expect(arcs()[0]?.color).not.toEqual(lit)
  })

  it('按钮和键盘缩放、转动；放大之后荷兰和比利时分开', async () => {
    const user = userEvent.setup()
    show()
    await us()
    const globe = screen.getByRole('group', { name: w.label })
    const before = cobe.last.phi ?? 0
    act(() => globe.focus())
    await user.keyboard('{ArrowLeft}')
    await waitFor(() => expect(cobe.last.phi).toBeGreaterThan(before))

    for (let step = 0; step < 6; step += 1) await user.click(screen.getByRole('button', { name: w.zoomIn }))
    // 正中是大西洋，放大之后它在画布外面、藏着：按标签找，不按角色找。
    expect(await screen.findByLabelText(w.clusterLabel({ name: 'ams', total: 1, online: 1 }))).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: w.reset }))
    expect(await screen.findByLabelText(LOW_COUNTRIES())).toBeInTheDocument()
  })

  it('停着的点缩小之后并进了别的点（浏览器不报移开）：弧线恢复原样，放大回来也不再暗', async () => {
    const user = userEvent.setup()
    // 合成的点用比利时的编号：荷兰的那个元素没有了。
    show(new Map([...LOOKS, [3, look('BE')], [4, look('NL')]]))
    await us()
    const zoom = async (name: string) => {
      for (let step = 0; step < 6; step += 1) await user.click(screen.getByRole('button', { name }))
    }
    const colors = () => new Set(arcs().map((arc) => String(arc.color)))
    await zoom(w.zoomIn)
    const bru = w.clusterLabel({ name: 'bru', total: 1, online: 0 })
    const before = colors()
    // bru 离线、没有线：停在它上面，别的弧线全淡下去。
    fireEvent.mouseEnter(await screen.findByLabelText(bru))
    expect(colors()).not.toEqual(before)
    await zoom(w.zoomOut)
    expect(screen.queryByLabelText(bru)).toBeNull()
    expect(colors()).toEqual(before)
    await zoom(w.zoomIn)
    expect(await screen.findByLabelText(bru)).toBeInTheDocument()
    expect(colors()).toEqual(before)
  })

  it('离开这个视图时把球拆掉，浏览器同时能有的 WebGL 不多', async () => {
    const { unmount } = show()
    await us()
    expect(cobe.created).toBe(1)
    unmount()
    expect(cobe.destroyed).toBe(1)
  })
})

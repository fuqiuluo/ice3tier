import { useQuery } from '@tanstack/react-query'
import { Plus, Waypoints } from 'lucide-react'
import { lazy, Suspense, useMemo, useState } from 'react'
import { Link, useSearchParams } from 'react-router'

import { q } from '@/api/queries'
import { type NodeId } from '@/api/types'
import { Notice } from '@/components/notice'
import { Canvas, Page, PageHeader } from '@/components/page'
import { PairPicker } from '@/components/pair-picker'
import { EmptyState, ErrorState, SkeletonBlock } from '@/components/states'
import { Button } from '@/components/ui/button'
import { Segmented } from '@/components/ui/segmented'
import { t } from '@/i18n'
import { REPORT_INTERVAL_SECS } from '@/lib/product'
import { isChoice, readStored, writeStored } from '@/lib/storage'
import { useElementSize } from '@/lib/useElementSize'
import { useDocumentTitle } from '@/lib/useDocumentTitle'
import { cn } from '@/lib/utils'
import { useNetwork } from '@/pages/networks/context'
import { AddNodeDialog } from '@/pages/nodes/AddNodeDialog'
import { useLineColors } from '@/topology/colors'
import { LineSample } from '@/topology/line-edge'
import { buildTopology, STRETCH_NONE, STRETCH_X } from '@/topology/graph'
import { nextPick, type Pair, readPair, writePair } from '@/topology/pair'
import { canGroup, regionsOf } from '@/topology/regions'

import { BackboneView } from './BackboneView'
import { MatrixView } from './MatrixView'
import { PairPanel } from './PairPanel'
import { RegionPanel } from './RegionPanel'
import { LANE_DASH, TopologyGraph } from './TopologyGraph'

const g = t.topology

/** 画地球的库只有这个视图用，点到它才取。 */
const GlobeView = lazy(() => import('./GlobeView').then((module) => ({ default: module.GlobeView })))

type View = 'graph' | 'globe' | 'matrix' | 'backbone'

const VIEWS: readonly View[] = ['graph', 'globe', 'matrix', 'backbone']

/** 地球视图的图例，和位置是怎么来的。只到国家时给出装城市级地址库的入口。 */
function GlobeLegend({ cityLevel }: { cityLevel: boolean }) {
  const colors = useLineColors()
  const line = (color: string, dash?: string) => <LineSample color={color} dash={dash} width={2} />
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-1.5 text-xs text-muted-foreground">
      <ul className="flex flex-wrap items-center gap-x-5 gap-y-1.5" aria-label={t.routes.legendLabel}>
        <li className="flex items-center gap-1.5">
          {line(colors.direct)}
          {g.legendDirect}
        </li>
        <li className="flex items-center gap-1.5">
          {line(colors.relay, '5 3')}
          {g.legendRelay}
        </li>
        <li className="flex items-center gap-1.5">
          {line(colors.stale, '2 3')}
          {g.legendStale}
        </li>
        <li className="flex items-center gap-1.5">
          {line(colors.none, '2 3')}
          {g.legendNone}
        </li>
      </ul>
      <p>
        {cityLevel ? (
          g.globe.sourceCity
        ) : (
          <>
            {g.globe.source}{' '}
            <Link to="/settings/about" className="text-primary underline-offset-4 hover:underline">
              {g.globe.install}
            </Link>
          </>
        )}
      </p>
    </div>
  )
}

function GraphLegend({ leftover }: { leftover: boolean }) {
  const colors = useLineColors()
  const line = (color: string, dash?: string, width?: number) => <LineSample color={color} dash={dash} width={width} />
  return (
    <ul
      className="flex flex-wrap items-center gap-x-5 gap-y-1.5 text-xs text-muted-foreground"
      aria-label={t.routes.legendLabel}
    >
      <li className="flex items-center gap-1.5">
        {line(colors.direct)}
        {g.legendDirect}
      </li>
      <li className="flex items-center gap-1.5">
        {line(colors.relay)}
        {g.legendRelay}
      </li>
      <li className="flex items-center gap-1.5">
        {line(colors.lane, LANE_DASH)}
        {g.legendLane}
      </li>
      <li className="flex items-center gap-1.5">
        {line(colors.stale, '5 4')}
        {leftover ? g.legendLeftover : g.legendStale}
      </li>
      <li className="flex items-center gap-1.5">
        {line(colors.none, '2 4')}
        {g.legendNone}
      </li>
      <li className="flex items-center gap-1.5">
        {line(colors.neutral, undefined, 2.6)}
        {g.legendForward}
      </li>
      <li className="flex items-center gap-1.5">
        {line(colors.neutral, '7 5', 2.6)}
        {g.legendReverse}
      </li>
      <li className="flex items-center gap-1.5">
        <span className="h-3 w-5 rounded-sm border border-dashed border-border-strong bg-card" aria-hidden />
        {g.legendOffline}
      </li>
    </ul>
  )
}

/** 实时图那一块不到这么宽时，节点排成圆而不是横向拉宽的椭圆。 */
const NARROW_GRAPH = 640

/**
 * 拓扑：整个网络。节点、relay 和它们之间现在走的路。三种看法共用同一份路由矩阵：
 * 实时图（看得快）、地球（看在哪里）和路由矩阵（精确）。选中的一对节点写在地址里，几种看法之间、和路径诊断之间来回切换时跟着走。
 * 另一个视图"骨干"是别的数据：relay 之间测的延迟，每次现问节点。
 */
export function TopologyPage() {
  useDocumentTitle(g.title)
  const network = useNetwork()
  const [params, setParams] = useSearchParams()
  const [adding, setAdding] = useState(false)
  /** 实时图旁边列着的那个地区。点开时盖过选中的那一对，选齐了新的一对就收起来。 */
  const [openRegion, setOpenRegion] = useState<string | null>(null)
  const view: View = VIEWS.find((candidate) => candidate === params.get('view')) ?? 'graph'
  const asked = readPair(params)

  const matrix = useQuery(q.matrix(network.id))
  const nodes = useQuery(q.nodes(network.id))
  const relays = useMemo(
    () => new Set((nodes.data ?? []).filter((node) => node.relay !== null).map((node) => node.id)),
    [nodes.data],
  )
  const looks = useMemo(
    () =>
      new Map(
        (nodes.data ?? []).map((node) => [
          node.id,
          { country: node.country ?? null, platform: node.platform, location: node.location ?? null },
        ]),
      ),
    [nodes.data],
  )
  // 图那一块窄的时候（手机）排成圆，不横向拉宽：整个网络缩进画布时，卡片能大一些。还没量到宽度时按宽的排。
  // 量的是图和右边那一栏合起来的宽度：选中一对、多出右边那一栏时，排法不跟着变。
  const [graphRef, graphArea] = useElementSize()
  const stretch = graphArea.width > 0 && graphArea.width < NARROW_GRAPH ? STRETCH_NONE : STRETCH_X
  const shape = useMemo(
    () => (matrix.data === undefined ? null : buildTopology(matrix.data, relays, { a: asked.a, b: asked.b }, stretch)),
    [matrix.data, relays, asked.a, asked.b, stretch],
  )
  // 地址里的节点可能已经不在了：路由矩阵到了之后，这一页上都按真正选中的来。
  const pair = shape?.picked ?? asked
  const regions = useMemo(
    () => regionsOf(matrix.data?.nodes ?? [], (id) => looks.get(id)?.country),
    [matrix.data, looks],
  )
  // 实时图按地区合并：有得合并、又没有拨过开关时合并。
  const [grouping, setGrouping] = useState(() => readStored<boolean | null>('topology.regions', null, isChoice))
  const grouped = canGroup(regions) ? (grouping ?? true) : null
  const region = grouped === true ? regions.find((candidate) => candidate.id === openRegion) : undefined

  const setPair = (next: Pair) => {
    // 选齐了一对：旁边那一栏写这一对，地区的收起来。
    if (next.a !== null && next.b !== null) setOpenRegion(null)
    setParams(writePair(params, next), { replace: true })
  }
  const setGrouped = (on: boolean) => {
    setGrouping(on)
    writeStored('topology.regions', on)
    setOpenRegion(null)
  }
  const setView = (next: View) => {
    const updated = new URLSearchParams(params)
    if (next === 'graph') updated.delete('view')
    else updated.set('view', next)
    setParams(updated, { replace: true })
  }

  const names = new Map((matrix.data?.nodes ?? []).map((node) => [node.id, node.name]))
  const name = (id: NodeId) => names.get(id) ?? t.common.nodeMissing({ id })
  const focus = shape?.focus
  const nodeA = focus?.kind === 'pair' ? matrix.data?.nodes.find((node) => node.id === focus.a) : undefined
  const nodeB = focus?.kind === 'pair' ? matrix.data?.nodes.find((node) => node.id === focus.b) : undefined

  const tooFew = matrix.data !== undefined && matrix.data.nodes.length < 2
  const noRoutes = matrix.data?.entries.length === 0

  const panel =
    shape !== null && region !== undefined && view === 'graph' ? (
      <RegionPanel
        region={region}
        pairs={shape.pairs}
        picked={pair}
        relays={relays}
        name={name}
        onPick={(id) => setPair(nextPick(pair, id))}
        onPair={(a, b) => setPair({ a, b })}
        onClose={() => setOpenRegion(null)}
      />
    ) : shape !== null && nodeA !== undefined && nodeB !== undefined ? (
      <PairPanel network={network.id} a={nodeA} b={nodeB} forward={shape.forward} reverse={shape.reverse} name={name} />
    ) : null

  return (
    <Page fill>
      <PageHeader
        title={g.title}
        description={g.subtitle}
        actions={
          <Segmented<View>
            aria-label={g.viewLabel}
            value={view}
            onChange={setView}
            options={[
              { value: 'graph', label: g.viewGraph },
              { value: 'globe', label: g.viewGlobe },
              { value: 'matrix', label: g.viewMatrix },
              { value: 'backbone', label: g.viewBackbone },
            ]}
          />
        }
      />

      {view === 'backbone' ? (
        // 骨干是另一份数据（relay 之间测的），和选中的那一对节点无关，也不看路由矩阵。
        <BackboneView network={network} name={name} looks={looks} />
      ) : (
        <>
          {/* 选两个节点（也可以在图上、矩阵里点），右边一句多久更新一次。 */}
          <div className="mb-6 flex flex-wrap items-end justify-between gap-x-6 gap-y-2">
            <PairPicker
              nodes={nodes.data ?? []}
              pair={pair}
              onChange={setPair}
              labels={{ a: g.pickA, b: g.pickB, swap: g.swap }}
              clearLabel={g.clearPair}
            />
            <p className="flex h-9 items-center text-xs text-muted-foreground">
              {panel === null ? `${g.pickHint} · ` : null}
              {t.common.updatedEvery({ secs: REPORT_INTERVAL_SECS })}
            </p>
          </div>

          {matrix.isError && matrix.data === undefined ? (
            <ErrorState title={g.loadFailed} error={matrix.error} onRetry={() => void matrix.refetch()} />
          ) : shape === null || matrix.data === undefined ? (
            <SkeletonBlock lines={8} />
          ) : tooFew ? (
            <EmptyState
              icon={Waypoints}
              title={g.emptyTitle}
              action={
                <Button variant="primary" onClick={() => setAdding(true)}>
                  <Plus aria-hidden />
                  {g.addNode}
                </Button>
              }
            />
          ) : (
            <div className="flex flex-1 flex-col gap-4">
              {noRoutes ? <Notice title={g.noRoutesTitle}>{g.noRoutesBody}</Notice> : null}
              {view === 'graph' || view === 'globe' ? (
                <div
                  ref={graphRef}
                  className={cn(
                    'grid flex-1 grid-cols-1 gap-10',
                    panel !== null && '@4xl:grid-cols-[minmax(0,1fr)_16rem]',
                  )}
                >
                  <div className="flex flex-col gap-3">
                    {view === 'globe' ? (
                      <>
                        <Canvas data-testid="topology-globe">
                          {/* 位置在节点列表里：没取到之前不画，免得先看着别处再跳过来；取不到就没有可画的。 */}
                          {nodes.isError && nodes.data === undefined ? (
                            <ErrorState
                              title={t.nodes.loadFailed}
                              error={nodes.error}
                              onRetry={() => void nodes.refetch()}
                            />
                          ) : nodes.data === undefined ? null : (
                            <Suspense fallback={null}>
                              <GlobeView shape={shape} looks={looks} onPick={(id) => setPair(nextPick(pair, id))} />
                            </Suspense>
                          )}
                        </Canvas>
                        <GlobeLegend cityLevel={[...looks.values()].some((look) => look.location !== null)} />
                      </>
                    ) : (
                      <>
                        <Canvas data-testid="topology-graph">
                          {/* 按地区合并要用节点列表里的国家：还没取到之前不画，免得先画一张网再合并。取不到时照样画，只是不合并。 */}
                          {nodes.isPending ? null : (
                            <TopologyGraph
                              shape={shape}
                              looks={looks}
                              rtt={{ forward: shape.forward?.rtt_ms ?? null, reverse: shape.reverse?.rtt_ms ?? null }}
                              onPick={(id) => setPair(nextPick(pair, id))}
                              regions={regions}
                              openRegion={region?.id ?? null}
                              onRegion={setOpenRegion}
                              grouped={grouped}
                              onGrouped={setGrouped}
                            />
                          )}
                        </Canvas>
                        {/* 合并时不画离线节点留下的，选中它才画：说明里也不提悬停。 */}
                        <GraphLegend leftover={grouped !== true && shape.links.some((link) => link.leftover)} />
                      </>
                    )}
                  </div>
                  {panel}
                </div>
              ) : (
                // 格子里用字写怎么走，不要图例；矩阵横竖铺满剩下的地方。
                <div
                  className={cn(
                    'grid flex-1 grid-cols-1 gap-10',
                    panel !== null && '@4xl:grid-cols-[minmax(0,1fr)_16rem]',
                  )}
                >
                  <div className="flex min-w-0 flex-col">
                    <MatrixView matrix={matrix.data} pair={pair} looks={looks} onPick={(a, b) => setPair({ a, b })} />
                  </div>
                  {panel}
                </div>
              )}
            </div>
          )}
        </>
      )}
      <AddNodeDialog network={network} open={adding} onClose={() => setAdding(false)} />
    </Page>
  )
}

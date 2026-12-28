import { useQuery } from '@tanstack/react-query'
import { Pencil, RotateCw } from 'lucide-react'
import { type ReactNode, useState } from 'react'
import { Link } from 'react-router'

import { api } from '@/api/endpoints'
import { q, useAction } from '@/api/queries'
import {
  type MatrixEntry,
  type Network,
  type Node,
  type NodeDetail,
  type NodeId,
  type RelayInput,
  type RelaySettings,
  type RelayState,
  type RouteMatrix,
} from '@/api/types'
import { Flag } from '@/components/flag'
import { NodeLink } from '@/components/node'
import { SkeletonBlock } from '@/components/states'
import { StatusText, type Tone } from '@/components/status'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { BoxCard, BoxCardHeader } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { t } from '@/i18n'
import { nodeName } from '@/lib/nodes'
import { relayAddresses } from '@/lib/relay'
import { cn } from '@/lib/utils'
import { parseOptionalPositiveInt } from '@/lib/validate'
import { networkPath } from '@/pages/networks/context'
import { fastest, pairStates, touches } from '@/topology/pairs'
import { formatPermille } from '@/topology/route'

/*
 * 中继页上，中继卡片旁边的几张卡片。都是一样的列表行：左边是节点，右边是数（延迟），
 * 补充的信息写在第二行的小字里。不用横跨整张卡片的表格：卡片放在半宽的栏里时，几列会挤，
 * 放在整宽时，几列又隔得太远。
 */

const d = t.nodes.detail
const b = t.topology.backbone

interface RowProps {
  left: ReactNode
  right?: ReactNode
  /** 第二行的小字。 */
  sub?: ReactNode
}

function Row({ left, right, sub }: RowProps) {
  return (
    <li className="flex min-h-12 flex-col justify-center gap-0.5 px-5 py-2.5">
      <div className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm">{left}</div>
        {right !== undefined ? <div className="flex shrink-0 items-center gap-2">{right}</div> : null}
      </div>
      {sub !== undefined && sub !== null ? <div className="text-xs text-muted-foreground">{sub}</div> : null}
    </li>
  )
}

function Empty({ children }: { children: ReactNode }) {
  return <p className="px-5 py-6 text-center text-[13px] text-muted-foreground">{children}</p>
}

function Pending() {
  return (
    <div className="px-5 py-4">
      <SkeletonBlock lines={2} />
    </div>
  )
}

/** 去拓扑页某个视图的一个安静的链接。 */
function TopologyLink({
  network,
  view,
  children,
}: {
  network: Network
  view: 'matrix' | 'backbone'
  children: string
}) {
  return (
    <Link
      to={`${networkPath(network.id, 'topology')}?view=${view}`}
      className="rounded-sm text-[13px] text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
    >
      {children}
    </Link>
  )
}

/** 右边的延迟：深色的数；没有时是灰色的说明。 */
function Rtt({ ms, none }: { ms: number | null; none?: string }) {
  if (ms === null) return <span className="text-[13px] text-muted-foreground">{none ?? '—'}</span>
  return <span className="text-sm tabular">{t.common.ms({ n: ms })}</span>
}

const STATE_TONE: Record<RelayState, Tone> = { serving: 'ok', overloaded: 'warn', draining: 'warn', unknown: 'idle' }

/**
 * 中继自己报的状态和负载（骨干矩阵里它那一行）。中继卡片顶上那排数据里用。
 * 骨干要现问节点，最多等 3 秒：没问到时写"无数据"。
 */
export function RelayStateValue({ network, relay }: { network: Network; relay: NodeId }) {
  const backbone = useQuery(q.backbone(network.id))
  if (backbone.isPending) return <span className="text-muted-foreground">{b.querying}</span>
  const row = backbone.data?.relays.find((entry) => entry.relay.id === relay)
  if (row?.state === null || row?.state === undefined) return <span className="text-muted-foreground">{b.noRow}</span>
  return (
    <span className="inline-flex flex-wrap items-center gap-x-2">
      <StatusText tone={STATE_TONE[row.state]} className="gap-1.5">
        {b.state[row.state]}
      </StatusText>
      {row.load_percent !== null && row.load_percent > 0 ? (
        <span className="text-[13px] font-normal text-muted-foreground tabular">
          {b.load({ percent: row.load_percent })}
        </span>
      ) : null}
    </span>
  )
}

interface ConnectedRow {
  node: Node
  /** 到这个中继的延迟；没连着（只是指定了它）时是 `null`。 */
  rtt: number | null
  /** 这个中继是它延迟最低的那个：别的节点经中继找它时走这一个。 */
  preferred: boolean
  pinned: boolean
}

function connectedRows(relay: NodeId, nodes: readonly Node[]): ConnectedRow[] {
  return nodes
    .filter((node) => node.attached.some((entry) => entry.relay === relay) || node.pinned_relays.includes(relay))
    .map((node) => {
      const sorted = [...node.attached].sort((x, y) => x.rtt_ms - y.rtt_ms)
      return {
        node,
        rtt: sorted.find((entry) => entry.relay === relay)?.rtt_ms ?? null,
        preferred: sorted[0]?.relay === relay,
        pinned: node.pinned_relays.includes(relay),
        others: sorted
          .filter((entry) => entry.relay !== relay)
          .map((entry) => ({ id: entry.relay, rtt: entry.rtt_ms })),
      }
    })
    .sort((x, y) => (x.rtt ?? Infinity) - (y.rtt ?? Infinity))
}

/**
 * 连着这个中继的节点：在线、名字、国旗、虚拟 IP；右边是这个中继对它是首选还是备用、是不是它指定的、延迟。
 * 每行一样高。按延迟排；指定了它、但现在没连着的排在最后。
 */
export function ConnectedNodesCard({
  network,
  relay,
  nodes,
}: {
  network: Network
  relay: NodeId
  nodes: readonly Node[]
}) {
  const rows = connectedRows(relay, nodes)
  return (
    <BoxCard>
      <BoxCardHeader
        title={d.relayConnectedTitle}
        tip={
          <>
            <p>{d.relayAttachedTip}</p>
            <p className="mt-1">{d.relayRankTip}</p>
          </>
        }
      />
      {rows.length === 0 ? (
        <Empty>{d.relayConnectedNone}</Empty>
      ) : (
        <ul className="divide-y" aria-label={d.relayConnectedTitle}>
          {rows.map((row) => (
            <Row
              key={row.node.id}
              left={
                <>
                  <NodeLink network={network.id} node={row.node} online={row.node.online} />
                  <Flag code={row.node.country} />
                  <span className="text-[13px] text-muted-foreground tabular">{row.node.virtual_ip}</span>
                </>
              }
              right={
                <>
                  {row.rtt === null ? null : row.preferred ? (
                    <Badge tone="relay">{d.relayRankFirst}</Badge>
                  ) : (
                    <Badge>{d.relayRankBackup}</Badge>
                  )}
                  {row.pinned ? <Badge tone="outline">{d.relayPinnedTag}</Badge> : null}
                  <Rtt ms={row.rtt} none={d.relayNotConnected} />
                </>
              }
            />
          ))}
        </ul>
      )}
    </BoxCard>
  )
}

interface PairRow {
  key: string
  from: NodeId
  to: NodeId
  /** 两个方向都经它。 */
  both: boolean
  relays: NodeId[]
  rtt: number | null
  stale: boolean
}

/**
 * 经这个中继的节点对，按那一对现在的状态（`topology/pairs.ts`，和拓扑一个口径）。一端就是这个中继自己的不算：
 * 那是别人连到它，不是它在替别人转。
 */
function pairRows(matrix: RouteMatrix, relay: NodeId): PairRow[] {
  const passes = (entry: MatrixEntry | null) =>
    entry !== null && entry.route.via === 'relay' && entry.route.relays.includes(relay)
  const rows = [...pairStates(matrix).values()].flatMap((pair): PairRow[] => {
    const entry = fastest(pair.counted.filter(passes))
    if (entry?.route.via !== 'relay' || touches(pair, relay)) return []
    // 两个方向都经它时按编号排，不跟着哪个方向更快换来换去；经过的中继从左边那个节点数起。
    const both = passes(pair.forward) && passes(pair.reverse)
    const flipped = both && entry.from !== pair.a
    return [
      {
        key: pair.key,
        from: flipped ? entry.to : entry.from,
        to: flipped ? entry.from : entry.to,
        both,
        relays: flipped ? [...entry.route.relays].reverse() : entry.route.relays,
        rtt: entry.rtt_ms,
        stale: pair.stale,
      },
    ]
  })
  return rows.sort((x, y) => (x.rtt ?? Infinity) - (y.rtt ?? Infinity))
}

const MARK = '\u0000'

/** 一句话里的节点名字换成一个灰底的小块，和周围的字区分开（"经 atl 中转的节点对"）。 */
function NamedText({ text, name }: { text: (name: string) => string; name: string }) {
  const [before = '', after = ''] = text(MARK).split(MARK)
  return (
    <>
      {before.trimEnd()}
      <span className="mx-1 inline-flex items-center rounded-md bg-muted px-1.5 py-px text-[13px] font-medium">
        {name}
      </span>
      {after.trimStart()}
    </>
  )
}

/**
 * 经这个中继中转的节点对：哪两个节点、延迟；经过不止这一个中继时，第二行写出经过的中继。
 * 回答"这个中继在帮谁转"；"已连接的节点"只说明谁连着它。数据来自各节点上报的路由表，和路由矩阵一样。
 * 每行的两个名字和箭头上下对齐：列表是一个网格，每行是它的子网格。
 */
export function RelayPairsCard({ network, relay, relayName }: { network: Network; relay: NodeId; relayName: string }) {
  const matrix = useQuery(q.matrix(network.id))
  const names = matrix.data?.nodes ?? []
  const rows = matrix.data === undefined ? [] : pairRows(matrix.data, relay)
  const name = (id: NodeId) => names.find((node) => node.id === id)?.name ?? `#${id}`
  const online = (id: NodeId) => names.find((node) => node.id === id)?.online

  return (
    <BoxCard data-testid="relay-pairs">
      <BoxCardHeader
        title={
          <span>
            <NamedText text={(name) => d.relayPairsTitle({ name })} name={relayName} />
          </span>
        }
        tip={d.relayPairsTip}
        action={
          <TopologyLink network={network} view="matrix">
            {d.relayPairsMatrix}
          </TopologyLink>
        }
      />
      {matrix.isPending ? (
        <Pending />
      ) : rows.length === 0 ? (
        <Empty>{d.relayPairsNone({ name: relayName })}</Empty>
      ) : (
        <ul
          className="grid grid-cols-[max-content_auto_max-content_minmax(0,1fr)_auto] gap-x-2.5 divide-y"
          aria-label={d.relayPairsTitle({ name: relayName })}
        >
          {rows.map((row) => (
            <li
              key={row.key}
              className="col-span-full grid min-h-12 grid-cols-subgrid content-center items-center gap-y-0.5 px-5 py-2.5 text-sm"
            >
              <NodeLink network={network.id} node={{ id: row.from, name: name(row.from) }} online={online(row.from)} />
              <span className="text-center text-faint" aria-label={row.both ? d.relayBoth : d.relayOneWay}>
                {row.both ? '⇄' : '→'}
              </span>
              <NodeLink network={network.id} node={{ id: row.to, name: name(row.to) }} online={online(row.to)} />
              <span>{row.stale ? <Badge tone="outline">{t.routes.stale}</Badge> : null}</span>
              <span className="justify-self-end">
                <Rtt ms={row.rtt} />
              </span>
              {row.relays.length > 1 ? (
                <span className="col-span-full text-xs text-muted-foreground">
                  {d.relayVia({ path: row.relays.map(name).join(' → ') })}
                </span>
              ) : null}
            </li>
          ))}
        </ul>
      )}
    </BoxCard>
  )
}

/**
 * 它到网络里其他中继的链路（骨干矩阵里它那一行）：右边是延迟，第二行是抖动和丢包。多级中转按这些选路。
 * 骨干要现问节点，不轮询：标题右边有"重新查询"。
 */
export function RelayLinksCard({ network, relay }: { network: Network; relay: NodeId }) {
  const backbone = useQuery(q.backbone(network.id))
  const nodes = useQuery(q.nodes(network.id))
  const row = backbone.data?.relays.find((entry) => entry.relay.id === relay)
  const others = (backbone.data?.relays ?? []).filter((entry) => entry.relay.id !== relay)

  let body: ReactNode
  if (backbone.isPending) body = <Pending />
  else if (backbone.isError) body = <Empty>{b.loadFailed}</Empty>
  else if (others.length === 0) body = <Empty>{b.oneRelay}</Empty>
  else if (row === undefined || row.links.length === 0) body = <Empty>{b.noRowHint}</Empty>
  else {
    body = (
      <ul className="divide-y" aria-label={d.relayLinksTitle}>
        {[...row.links]
          .sort((x, y) => (x.rtt_ms ?? Infinity) - (y.rtt_ms ?? Infinity))
          .map((link) => {
            const other = others.find((entry) => entry.relay.id === link.to)
            const country = nodes.data?.find((candidate) => candidate.id === link.to)?.country
            return (
              <Row
                key={link.to}
                left={
                  <>
                    <NodeLink
                      network={network.id}
                      node={{ id: link.to, name: other?.relay.name ?? nodeName(nodes.data ?? [], link.to) }}
                      online={other?.online}
                    />
                    <Flag code={country} />
                  </>
                }
                right={
                  link.rtt_ms === null ? (
                    <span className="text-[13px] text-warn">{d.relayLinkDown}</span>
                  ) : (
                    <Rtt ms={link.rtt_ms} />
                  )
                }
                sub={
                  link.rtt_ms === null ? null : (
                    <span className={cn(link.loss_permille >= 10 && 'text-warn')}>
                      {d.relayLinkStats({
                        jitter: t.common.ms({ n: link.jitter_ms }),
                        loss: formatPermille(link.loss_permille),
                      })}
                    </span>
                  )
                }
              />
            )
          })}
      </ul>
    )
  }

  return (
    <BoxCard data-testid="relay-links">
      <BoxCardHeader
        title={d.relayLinksTitle}
        tip={d.relayLinksTip}
        action={
          <>
            <TopologyLink network={network} view="backbone">
              {d.relayLinksBackbone}
            </TopologyLink>
            <Button
              variant="ghost"
              size="icon-sm"
              className="text-muted-foreground"
              disabled={backbone.isFetching}
              onClick={() => void backbone.refetch()}
              aria-label={backbone.isFetching ? b.querying : b.query}
            >
              <RotateCw className={cn(backbone.isFetching && 'animate-spin')} aria-hidden />
            </Button>
          </>
        }
      />
      {body}
    </BoxCard>
  )
}

/**
 * 中继卡片上"带宽"那一格：平时是值和一支铅笔，点了变成输入框（单位 Mbit/s，留空是不限），
 * 回车或离开时保存，Esc 放弃。没有对话框。
 */
export function RelayBandwidthValue({
  network,
  node,
  relay,
}: {
  network: Network
  node: NodeDetail
  relay: RelaySettings
}) {
  const [editing, setEditing] = useState(false)
  const [text, setText] = useState('')
  const [error, setError] = useState<string | null>(null)
  const save = useAction(network.id, {
    mutationFn: (input: RelayInput) => api.enableRelay(network.id, node.id, input),
    success: d.relayBandwidthSaved,
  })
  const current = relay.bandwidth_mbps

  const start = () => {
    setText(current?.toString() ?? '')
    setError(null)
    setEditing(true)
  }
  const commit = () => {
    const parsed = parseOptionalPositiveInt(text)
    if (parsed.error !== null) {
      setError(parsed.error)
      return
    }
    if (parsed.value === current) {
      setEditing(false)
      return
    }
    // 比 0.1.10 旧的 controller 是整个替换、要地址：把现在的地址原样带上；新的只看带宽。
    const addresses = relayAddresses(relay).map((entry) => entry.address)
    save.mutate(
      { bandwidth_mbps: parsed.value, udp: addresses, tcp: addresses },
      { onSuccess: () => setEditing(false) },
    )
  }

  if (!editing) {
    return (
      <button
        type="button"
        onClick={start}
        aria-label={d.relayBandwidthEdit}
        className="group -mx-1 inline-flex items-center gap-1.5 rounded-sm px-1 hover:text-primary"
      >
        {current === null ? t.common.unlimited : `${current} ${t.common.mbps}`}
        <Pencil className="size-3.5 text-faint group-hover:text-primary" aria-hidden />
      </button>
    )
  }
  return (
    <span className="block">
      <span className="flex items-center gap-2">
        <Input
          autoFocus
          inputMode="numeric"
          aria-label={d.relayFormBandwidth}
          aria-invalid={error !== null ? true : undefined}
          placeholder={t.common.unlimited}
          className="h-8 w-24 font-normal tabular"
          disabled={save.isPending}
          value={text}
          onChange={(event) => {
            setText(event.target.value)
            setError(null)
          }}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              commit()
            } else if (event.key === 'Escape') {
              setEditing(false)
            }
          }}
        />
        <span className="text-[13px] font-normal text-muted-foreground">{t.common.mbps}</span>
      </span>
      {error !== null ? <span className="mt-1 block text-xs font-normal text-danger">{error}</span> : null}
    </span>
  )
}

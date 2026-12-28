import { MarkerType, type Node, type NodeProps, Panel, type XYPosition } from '@xyflow/react'
import { Globe2, Timer } from 'lucide-react'
import { type ReactNode, useMemo, useRef, useState } from 'react'

import { type MatrixEntry, type NodeId, type NodeLocation } from '@/api/types'
import { Flag } from '@/components/flag'
import { OsIcon } from '@/components/os-icon'
import { Switch } from '@/components/ui/switch'
import { t, useLocale } from '@/i18n'
import { isChoice, readStored, writeStored } from '@/lib/storage'
import { cn } from '@/lib/utils'
import { GraphCanvas } from '@/pages/access/flow'
import { type LineColors, useLineColors } from '@/topology/colors'
import { curveOf, type Rect } from '@/access/geometry'
import {
  isBusy,
  LABEL_HEIGHT,
  type LabelItem,
  type LabelMode,
  labelMode,
  labelWidth,
  placeLabels,
} from '@/topology/labels'
import { HiddenHandles, type LabelPart, LineEdgeView, type LineFlowEdge } from '@/topology/line-edge'
import { entryText } from '@/topology/route'
import {
  type HighlightHop,
  layoutSignature,
  pointId,
  type TopoLink,
  type TopologyShape,
  type TopoPoint,
} from '@/topology/graph'
import { type Bundle, bundleKind, bundleWidth } from '@/topology/bundles'
import {
  groupByRegion,
  type GroupedShape,
  lineCount,
  type Region,
  type RegionBox,
  regionName,
  ungrouped,
} from '@/topology/regions'

const g = t.topology

/** 节点列表里才有的东西：在哪个国家（画旗子、按地区合并、画在地球上）、什么系统（没有国家时画系统的图标）。 */
export interface NodeLook {
  country: string | null
  platform: string
  /** 城市级的位置，只有地球用；不知道时没有。 */
  location?: NodeLocation | null
}

type TopoFlowNode = Node<{ point: TopoPoint; dimmed: boolean; look: NodeLook | null; order: number }, 'topo'>

/**
 * 一张节点卡片：左边一块圆角的方块放国旗（不知道国家时是系统的图标，再不知道是名字的头一个字），
 * 右下角是在线的点（在线时一圈一圈往外散）；右边是名字、relay 的标签和虚拟 IP。
 * 选中的 A、B 外面一圈蓝，右上角挂一个圆的 A、B。离线的虚线框、淡下去。
 */
function TopoNodeView({ data }: NodeProps<TopoFlowNode>) {
  const { point, dimmed, look, order } = data
  const { node } = point
  const flag = look?.country ?? null
  return (
    <div
      style={{ width: point.width, height: point.height, animationDelay: `${order * 45}ms` }}
      className={cn('motion-safe:animate-topo-in', dimmed && 'opacity-35 saturate-50', 'transition-opacity')}
    >
      <div
        className={cn(
          'relative flex size-full cursor-pointer items-center gap-2.5 rounded-xl border bg-card px-2.5 shadow-card transition-[box-shadow,transform,border-color] duration-200 hover:-translate-y-0.5 hover:border-border-strong hover:shadow-pop in-[.dragging]:cursor-grabbing in-[.dragging]:shadow-pop',
          !node.online && 'border-dashed bg-card/70 shadow-none',
          point.picked !== null && 'border-primary ring-2 ring-primary/25 hover:border-primary',
        )}
      >
        <HiddenHandles />
        <span
          className={cn(
            'relative grid size-9 shrink-0 place-items-center rounded-lg',
            point.relay ? 'bg-relay-soft text-relay' : 'bg-muted text-muted-foreground',
            !node.online && 'grayscale',
          )}
        >
          {flag !== null ? (
            <Flag code={flag} className="size-5" />
          ) : look !== null ? (
            <OsIcon
              platform={look.platform}
              className="size-4"
              fallback={<span className="text-[13px] font-semibold uppercase">{node.name.slice(0, 1)}</span>}
            />
          ) : (
            <span className="text-[13px] font-semibold uppercase">{node.name.slice(0, 1)}</span>
          )}
          {/* 在线的点：后面一层一圈一圈往外散，前面的点带一圈卡片底色和方块隔开。 */}
          <span aria-hidden className="absolute -right-0.5 -bottom-0.5 size-2.5">
            {node.online ? <span className="absolute inset-0 rounded-full motion-safe:animate-topo-breathe" /> : null}
            <span
              className={cn('absolute inset-0 rounded-full ring-2 ring-card', node.online ? 'bg-ok' : 'bg-idle-dot')}
            />
          </span>
        </span>
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="flex min-w-0 items-center gap-1.5">
            <span className={cn('truncate text-[13px] font-semibold', !node.online && 'text-muted-foreground')}>
              {node.name}
            </span>
            {point.relay ? (
              <span className="shrink-0 rounded-full bg-relay-soft px-1.5 text-[10px] leading-4 font-medium text-relay">
                {g.relayBadge}
              </span>
            ) : null}
          </span>
          <span className="truncate font-mono text-[11px] text-muted-foreground">{node.virtual_ip}</span>
        </span>
        <Marks marks={point.picked === null ? [] : [point.picked]} />
      </div>
    </div>
  )
}

/** 卡片右上角的 A、B。 */
function Marks({ marks }: { marks: readonly ('a' | 'b')[] }) {
  if (marks.length === 0) return null
  return (
    <span className="absolute -top-2 -right-2 flex -space-x-1">
      {marks.map((mark) => (
        <span
          key={mark}
          className="grid size-5 place-items-center rounded-full bg-primary text-[11px] font-semibold text-primary-foreground shadow-card ring-2 ring-card"
        >
          {mark.toUpperCase()}
        </span>
      ))}
    </span>
  )
}

type RegionFlowNode = Node<{ card: RegionBox; dimmed: boolean; open: boolean; order: number }, 'region'>
type GraphNode = TopoFlowNode | RegionFlowNode

/**
 * 一个地区的卡片：旗子、名字、几个节点几个在线。第二行只写一样：选中的节点在里面时是它的名字，里面有不可达的时写红字，
 * 平时是里面互相的延迟。后面叠着一层边，看得出不是一个节点。点一下在旁边列出里面的节点（`RegionPanel`）。
 */
function RegionNodeView({ data }: NodeProps<RegionFlowNode>) {
  const { card, dimmed, open, order } = data
  const { code, nodes } = card.region
  const locale = useLocale()
  const unreachable = card.inside?.unreachable ?? 0
  const rtt = card.inside?.rtt ?? null
  return (
    <div
      style={{ width: card.width, height: card.height, animationDelay: `${order * 45}ms` }}
      className={cn('relative motion-safe:animate-topo-in', dimmed && 'opacity-35 saturate-50', 'transition-opacity')}
    >
      <span aria-hidden className="absolute inset-x-2 -bottom-1.5 h-6 rounded-b-xl border bg-card/70" />
      <div
        className={cn(
          'relative flex size-full cursor-pointer items-center gap-2.5 rounded-xl border bg-card px-3 shadow-card transition-[box-shadow,transform,border-color] duration-200 hover:-translate-y-0.5 hover:border-border-strong hover:shadow-pop',
          open && 'border-border-strong bg-muted',
          card.picked.length > 0 && 'border-primary ring-2 ring-primary/25 hover:border-primary',
        )}
      >
        <HiddenHandles />
        <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-muted">
          {code === null ? (
            <Globe2 className="size-4 text-muted-foreground" aria-hidden />
          ) : (
            <Flag code={code} className="size-5" />
          )}
        </span>
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="flex min-w-0 items-center gap-2">
            <span className="min-w-0 flex-1 truncate text-[13px] font-semibold">{regionName(code, locale)}</span>
            <span className="flex shrink-0 items-center gap-1 text-[11px] text-muted-foreground tabular">
              <span
                aria-hidden
                className={cn('size-1.5 rounded-full', card.online > 0 ? 'bg-ok-dot' : 'bg-idle-dot')}
              />
              {card.online}/{nodes.length}
            </span>
          </span>
          <span className="truncate text-[11px] text-muted-foreground tabular">
            {card.picked.length > 0 ? (
              card.picked.map(({ node }) => node.name).join(' · ')
            ) : unreachable > 0 ? (
              <span className="font-medium text-danger">{g.bundleUnreachable({ n: unreachable })}</span>
            ) : rtt === null ? null : (
              g.regionInside({ ms: rtt })
            )}
          </span>
        </span>
        <Marks marks={card.picked.map(({ mark }) => mark)} />
      </div>
    </div>
  )
}

const nodeTypes = { topo: TopoNodeView, region: RegionNodeView }
const edgeTypes = { line: LineEdgeView }

/** ice3proxy 的线是长虚线：颜色之外线型也不一样。 */
export const LANE_DASH = '9 4'
/** 线上跑的小光点也一样：线太多时不跑，满屏乱闪。 */
const FLOW_UP_TO = 60

function linkColor(link: TopoLink, colors: LineColors): string {
  if (link.stale) return colors.stale
  return colors[link.kind]
}

type Name = (id: string) => string

const relayNames = (link: TopoLink, name: Name) =>
  link.relays.map((id) => name(pointId(id))).join(t.routes.hopSeparator)
const rttText = (rtt: number | null) => (rtt === null ? null : t.routes.rtt({ ms: rtt }))

function linkDescription(link: TopoLink, name: Name): string {
  if (link.stale) return g.linkStale
  const rtt = rttText(link.rtt) ?? t.routes.rttUnknown
  if (link.kind === 'direct') return g.linkDirect({ rtt })
  if (link.kind === 'relay')
    return link.session
      ? t.common.comma({ first: g.session, second: rtt })
      : g.linkRelay({ relays: relayNames(link, name), rtt })
  return g.linkLane
}

/** 线上的字：直连"UDP 1 ms"，经中继"经 h2 TCP 300 ms"（到第一个中继走 TCP 时黄字），ice3proxy"ice3proxy TCP 2 条在用"。 */
function linkParts(link: TopoLink, name: Name): LabelPart[] {
  const rtt = rttText(link.rtt)
  const parts: LabelPart[] = []
  if (link.kind === 'direct') {
    parts.push({ text: g.udp, tone: 'ok' })
  } else if (link.kind === 'relay') {
    parts.push({ text: link.session ? g.session : t.routes.via({ hops: relayNames(link, name) }), tone: 'relay' })
    if (link.transport === 'tcp') parts.push({ text: g.tcp, tone: 'warn' })
    else if (link.transport === 'udp') parts.push({ text: g.udp })
  } else {
    const inUse = link.lanes?.in_use ?? 0
    const idle = link.lanes?.idle ?? 0
    parts.push({ text: t.routes.protocol.lane, tone: 'lane' }, { text: g.tcp })
    parts.push({ text: inUse > 0 ? g.laneInUse({ n: inUse }) : idle > 0 ? g.laneIdle({ n: idle }) : g.laneStandby })
    return parts
  }
  if (rtt !== null) parts.push({ text: rtt })
  return parts
}

/** 线多时的短写法：只写延迟，颜色跟线走；ice3proxy 没有延迟，有连接在用时写几条在用。没什么可写的时候不写。 */
function briefParts(link: TopoLink): LabelPart[] | undefined {
  if (link.kind === 'lane') {
    const inUse = link.lanes?.in_use ?? 0
    return inUse > 0 ? [{ text: g.laneInUse({ n: inUse }), tone: 'lane' }] : undefined
  }
  const rtt = rttText(link.rtt)
  if (rtt === null) return undefined
  return [{ text: rtt, tone: link.stale ? undefined : link.kind === 'direct' ? 'ok' : 'relay' }]
}

/** 合并的线上的字：延迟的中位数，有不可达的时写几对，全都过期时写过期。各是几对、怎么走的在悬停的说明里。 */
function bundleParts({ summary }: Bundle): LabelPart[] {
  if (bundleKind(summary) === 'stale') return [{ text: t.routes.stale }]
  const parts: LabelPart[] = []
  const rtt = rttText(summary.rtt)
  if (rtt !== null) parts.push({ text: rtt, tone: bundleKind(summary) === 'relay' ? 'relay' : 'ok' })
  if (summary.unreachable > 0) parts.push({ text: g.bundleUnreachable({ n: summary.unreachable }), tone: 'danger' })
  return parts
}

/** 一条合并的线各是几对、怎么走的，一样一句。 */
function bundleFacts({ summary }: Bundle): string[] {
  const { direct, relayed, unreachable, stale } = summary
  const rtt = rttText(summary.rtt)
  return [
    ...(direct + relayed > 0 ? [g.bundleKinds({ direct, relayed })] : []),
    ...(rtt === null ? [] : [g.bundleMedian({ rtt })]),
    ...(unreachable > 0 ? [g.bundleUnreachable({ n: unreachable })] : []),
    ...(stale > 0 ? [g.bundleStale({ n: stale })] : []),
  ]
}

type RectOf = (id: string) => Rect | null

/** 线上的字自动排开：按卡片的位置算每条线的样子，字沿线挪到不压别的字、不压卡片的地方。 */
function placeOnLines(edges: LineFlowEdge[], rect: RectOf, cards: readonly Rect[]): LineFlowEdge[] {
  const items: LabelItem[] = []
  for (const edge of edges) {
    const data = edge.data
    const text = data?.parts?.map((part) => part.text) ?? (data?.label === null ? null : [data?.label ?? ''])
    const from = rect(edge.source)
    const to = rect(edge.target)
    if (data === undefined || edge.hidden === true || text === null || from === null || to === null) continue
    items.push({
      id: edge.id,
      curve: curveOf(from, to, data.index, data.siblings, data.bend ?? 0),
      width: labelWidth(text),
      height: LABEL_HEIGHT,
    })
  }
  const placement = placeLabels(items, cards)
  return edges.map((edge) =>
    edge.data === undefined || !placement.has(edge.id)
      ? edge
      : { ...edge, data: { ...edge.data, labelAt: placement.get(edge.id) } },
  )
}

/** 没拖过卡片时用同一个空的，免得每次画都是一份新的、跟着它算的东西全部重算。 */
const NO_MOVES: Record<string, XYPosition> = {}

/** 几个方向各一行，节点报的原样。 */
function Directions({ entries, name }: { entries: readonly MatrixEntry[]; name: (id: NodeId) => string }) {
  return entries.map((entry) => (
    <p key={`${entry.from}>${entry.to}`}>
      {g.forward({ a: name(entry.from), b: name(entry.to) })}：{entryText(entry, name)}
    </p>
  ))
}

/** 悬停在线上的字时：哪一对、怎么连的，两个方向各一行（节点报的原样），经中继时每一段的延迟，协议。 */
function LinkTip({ link, name }: { link: TopoLink; name: Name }) {
  const a = name(link.source)
  const b = name(link.target)
  const byId = (id: NodeId) => name(pointId(id))
  const legText = (leg: TopoLink['legs'][number]) => {
    const rtt = rttText(leg.rtt) ?? t.routes.rttUnknown
    return leg.stale ? t.common.comma({ first: rtt, second: t.routes.stale }) : rtt
  }
  const title =
    link.kind === 'direct'
      ? g.tipDirect({ a, b })
      : link.kind === 'relay'
        ? link.session
          ? g.tipSession({ a, b })
          : g.tipRelay({ a, b, relays: relayNames(link, name) })
        : g.tipLane({ a, b })
  // 中继会话：relay 是哪一端，另一端在它上面有会话。
  const relay = link.relays[0]
  const sessionHint =
    link.session && relay !== undefined
      ? g.tipSessionHint({ peer: name(pointId(relay)) === a ? b : a, relay: byId(relay) })
      : null
  return (
    <div className="space-y-1">
      <p className="font-medium">{title}</p>
      {sessionHint !== null ? <p>{sessionHint}</p> : null}
      {link.kind === 'lane' ? (
        <>
          <p>{g.tipLaneCounts({ inUse: link.lanes?.in_use ?? 0, idle: link.lanes?.idle ?? 0 })}</p>
          <p>{link.lanes?.control === true ? g.tipLaneControlUp : g.tipLaneControlDown}</p>
        </>
      ) : (
        <>
          <Directions entries={link.entries} name={byId} />
          {link.legs.length > 0 ? (
            <p>
              {g.tipLegs({
                legs: link.legs
                  .map((leg) => g.tipLeg({ from: byId(leg.from), to: byId(leg.to), rtt: legText(leg) }))
                  .join(' · '),
              })}
            </p>
          ) : null}
          <p>
            {link.kind === 'direct'
              ? g.tipProtocolDirect
              : link.transport === 'tcp' || link.transport === 'udp'
                ? g.tipProtocolRelay({ transport: link.transport === 'tcp' ? g.tcp : g.udp })
                : g.tipProtocolRelayUnknown}
          </p>
        </>
      )}
    </div>
  )
}

/** 悬停在合并的线的字上时：哪两头，一共几对，各是怎么走的；只有一对时直接写两个方向，不可达的写出是哪几对。 */
const NAMED_UNREACHABLE = 3

function BundleTip({ bundle, name, nodeName }: { bundle: Bundle; name: Name; nodeName: (id: NodeId) => string }) {
  const [only] = bundle.pairs
  const blocked = bundle.pairs.filter((pair) => pair.status === 'none' && !pair.stale)
  return (
    <div className="space-y-1">
      <p className="font-medium">{g.bundleTitle({ a: name(bundle.source), b: name(bundle.target) })}</p>
      {bundle.pairs.length === 1 && only !== undefined ? (
        <Directions entries={[only.forward, only.reverse].filter((entry) => entry !== null)} name={nodeName} />
      ) : (
        <>
          {bundleFacts(bundle).map((fact) => (
            <p key={fact}>{fact}</p>
          ))}
          {blocked.slice(0, NAMED_UNREACHABLE).map((pair) => (
            <p key={pair.key} className="text-danger">
              {g.bundleTitle({ a: nodeName(pair.a), b: nodeName(pair.b) })}
            </p>
          ))}
          {blocked.length > NAMED_UNREACHABLE ? <p>…</p> : null}
        </>
      )}
    </div>
  )
}

interface Hover {
  kind: 'node' | 'link'
  id: string
}

/** 悬停时亮着的点和线。 */
interface Spot {
  nodes: Set<string>
  links: Set<string>
}

/**
 * 停在节点上：连着它的线、经它中转的线，和这些线两头、经过的节点。停在线上：这条线、两头和经过的节点。
 * 不可达的线（`none:`）只亮它自己和两头。
 */
function spotlight(shape: GroupedShape, hover: Hover): Spot {
  const nodes = new Set<string>()
  const links = new Set<string>()
  const light = (id: string, source: string, target: string, relays: readonly NodeId[]) => {
    links.add(id)
    nodes.add(source)
    nodes.add(target)
    for (const relay of relays) nodes.add(pointId(relay))
  }
  for (const link of shape.links) {
    const touches =
      hover.kind === 'node'
        ? link.source === hover.id ||
          link.target === hover.id ||
          link.relays.some((relay) => pointId(relay) === hover.id)
        : link.id === hover.id
    if (touches) light(link.id, link.source, link.target, link.relays)
  }
  for (const pair of [...shape.unreachable, ...shape.bundles]) {
    const touches = hover.kind === 'node' ? pair.source === hover.id || pair.target === hover.id : pair.id === hover.id
    if (touches) light(pair.id, pair.source, pair.target, [])
  }
  if (hover.kind === 'node') nodes.add(hover.id)
  return { nodes, links }
}

interface TopologyGraphProps {
  shape: TopologyShape
  /** 选中的那一对两个方向全程的延迟，写在各自第一段上。 */
  rtt: { forward: number | null; reverse: number | null }
  /** 节点列表里的国家和系统，按节点编号；还没取到时是空的。 */
  looks: ReadonlyMap<NodeId, NodeLook>
  onPick: (node: NodeId) => void
  /** 全部节点按地区分好的，和旁边列着的那个地区；点一张地区卡片时报是哪个。 */
  regions: readonly Region[]
  openRegion: string | null
  onRegion: (region: string | null) => void
  /** 按不按地区合并；没有什么可合并的时是 `null`，不给那个开关。 */
  grouped: boolean | null
  onGrouped: (on: boolean) => void
}

/** 右下角的一个开关，和左上角缩放的按钮一个样子：28 像素高、一圈细边；开着时图标和字是主色。 */
function CanvasSwitch({
  icon,
  text,
  label,
  checked,
  onChange,
  testId,
}: {
  icon: ReactNode
  text: string
  label: string
  checked: boolean
  onChange: (on: boolean) => void
  testId: string
}) {
  return (
    <label
      className={cn(
        'flex h-7 cursor-pointer items-center gap-1.5 rounded-md bg-card pr-1.5 pl-2 text-xs font-medium shadow-[0_0_0_1px_var(--border)] transition-colors select-none hover:bg-muted [&>svg]:size-3.5 [&>svg]:transition-colors',
        checked ? 'text-foreground [&>svg]:text-primary' : 'text-muted-foreground',
      )}
    >
      {icon}
      <span aria-hidden>{text}</span>
      <Switch
        size="sm"
        checked={checked}
        onCheckedChange={onChange}
        aria-label={label}
        className="ml-0.5"
        data-testid={testId}
      />
    </label>
  )
}

/**
 * 拓扑的实时图。有几个地区时默认按国家或地区合并，一个地区一张卡片（右下角能关），点一下在旁边列出里面的节点。
 * 卡片放在哪里只跟有哪些节点有关：路变了、选中了节点都不挪。
 *
 * 不合并、线多时直连的线调淡，让经中继和不可达的显出来；离线节点留下的过期线停在它上面才画。
 * 颜色之外总有线型：直连实线，经 relay 紫色实线，过期的灰色虚线，不可达红色点线。
 *
 * 选中一个节点时只画它的线。选中一对时只画它走的路，A → B 是粗实线，B → A 是粗虚线，都带箭头。
 * 有连接的线上两个方向各跑一个小光点；选中一对时只沿方向跑。卡片可以拖开，换了节点的集合才回到原位。
 */
export function TopologyGraph({
  shape: whole,
  rtt,
  looks,
  onPick,
  regions,
  openRegion,
  onRegion,
  grouped,
  onGrouped,
}: TopologyGraphProps) {
  // 点和线上的文字（读屏的说明、线上的延迟）算好存着，换语言时要重新算。
  const locale = useLocale()
  const colors = useLineColors()
  const shape = useMemo(
    () => (grouped === true ? groupByRegion(whole, regions) : ungrouped(whole)),
    [grouped, whole, regions],
  )
  const lines = lineCount(shape)
  const busy = isBusy(lines)
  const signature = layoutSignature([...shape.points, ...shape.regions])
  // 选中了一对：只画它的路，不管悬停。
  const focused = shape.focus?.kind === 'pair'
  const dimmed = (id: string, spot: Spot | null) =>
    (shape.focus !== null && !shape.involved.has(id)) || (spot !== null && !spot.nodes.has(id))
  const name = (id: string) => {
    const card = shape.regions.find((candidate) => candidate.id === id)
    if (card !== undefined) return regionName(card.region.code, locale)
    return whole.points.find((point) => point.id === id)?.node.name ?? id
  }
  const nodeName = (id: NodeId) => name(pointId(id))
  // 拖开的卡片停在哪里：只对这一套节点有效，节点的集合变了（重新排了）就作废。
  // `settled` 是松手时的位置：线上的字按它排，拖的时候字跟着线走、不重新排，免得乱跳。
  const [moved, setMoved] = useState<{
    signature: string
    at: Record<string, XYPosition>
    settled: Record<string, XYPosition>
  }>({ signature, at: {}, settled: {} })
  const dragged = moved.signature === signature ? moved.at : NO_MOVES
  const settled = moved.signature === signature ? moved.settled : NO_MOVES

  // 鼠标停在一个节点或者一条线上：它和跟它有关的亮着，别的淡下去。选中了一对时不管悬停（那一对已经亮着了）。
  // 数据更新之后它可能不在了（节点删了、换了地区，路变了）：元素不见了浏览器不报"移开"，不清掉的话别的一直暗着。
  const [hover, setHover] = useState<Hover | null>(null)
  const targets =
    hover?.kind === 'node' ? [shape.points, shape.regions] : [shape.links, shape.unreachable, shape.bundles]
  if (hover !== null && !targets.some((items) => items.some(({ id }) => id === hover.id))) setHover(null)
  const spot = useMemo(() => (focused || hover === null ? null : spotlight(shape, hover)), [shape, focused, hover])

  const nodes = useMemo<GraphNode[]>(
    () => [
      ...shape.regions.map((card, order): RegionFlowNode => ({
        id: card.id,
        type: 'region',
        position: dragged[card.id] ?? { x: card.x - card.width / 2, y: card.y - card.height / 2 },
        data: { card, dimmed: dimmed(card.id, spot), open: card.id === openRegion, order },
        measured: { width: card.width, height: card.height },
        ariaLabel: regionLabel(card, locale),
        draggable: true,
        connectable: false,
      })),
      ...shape.points.map((point, order): TopoFlowNode => ({
        id: point.id,
        type: 'topo',
        position: dragged[point.id] ?? { x: point.x - point.width / 2, y: point.y - point.height / 2 },
        data: {
          point,
          dimmed: dimmed(point.id, spot),
          look: looks.get(point.node.id) ?? null,
          order,
        },
        // 卡片的大小是定的，直接告诉画图库：不然每拖一下都换了一份节点，它先把没量过的卡片藏起来、量完再显示，一闪一闪的。
        measured: { width: point.width, height: point.height },
        ariaLabel: nodeLabel(point.node.name, point.relay, point.node.online),
        draggable: true,
        connectable: false,
      })),
    ],
    // dimmed 只读 shape 和 spot。
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [shape, locale, looks, dragged, spot, openRegion],
  )

  // 线上的字按松手时卡片的位置排（拖的时候字跟着线走、不重新排）。
  const cards = useMemo(() => {
    const solid = [...shape.points, ...shape.regions]
    const at = new Map(solid.map((box) => [box.id, box]))
    const rect: RectOf = (id) => {
      const point = at.get(id)
      if (point === undefined) return null
      const position = settled[id] ?? { x: point.x - point.width / 2, y: point.y - point.height / 2 }
      return { ...position, width: point.width, height: point.height }
    }
    return { rect, all: solid.map((box) => rect(box.id)).filter((card): card is Rect => card !== null) }
  }, [shape, settled])
  // 右下角的开关：线上写不写字，记在浏览器里；没有拨过时线不多才写，选中了一对时只有那一对的路上有字，总是写。
  // 不写的时候，悬停时亮着的线照样写全。
  const [wanted, setLatency] = useState(() => readStored<boolean | null>('topology.latency', null, isChoice))
  const latency = wanted ?? (focused || !busy)
  const toggleLatency = (on: boolean) => {
    setLatency(on)
    writeStored('topology.latency', on)
  }
  // 选中一对时只有那一对的路上写字（全程的延迟）。
  const labels: LabelMode = focused ? 'none' : labelMode(lines, wanted)

  const laid = useMemo<LineFlowEdge[]>(() => {
    const flows = lines <= FLOW_UP_TO
    // 光点跑一趟多久按排好时的线长算，拖动卡片时不跟着变：一变，正在跑的点就跳到别处、忽明忽暗。
    const at = new Map([...shape.points, ...shape.regions].map((box) => [box.id, box]))
    const lengthOf = (source: string, target: string) => {
      const a = at.get(source)
      const b = at.get(target)
      return a === undefined || b === undefined ? 0 : Math.hypot(b.x - a.x, b.y - a.y)
    }
    const base: LineFlowEdge[] = shape.links.map((link) => {
      const color = linkColor(link, colors)
      // 只有一个方向走它时线带箭头、光点只往那边跑；两个方向都走时两头各跑一个。
      const oneWay = link.forward !== link.reverse
      const [source, target] = oneWay && link.reverse ? [link.target, link.source] : [link.source, link.target]
      const quiet = link.kind === 'lane' && (link.lanes?.in_use ?? 0) === 0
      return {
        id: link.id,
        type: 'line',
        source,
        target,
        // 离线节点留下的过期线平时不画，停在它的一端上时才出来。
        hidden: link.leftover,
        data: {
          index: link.index,
          siblings: link.siblings,
          label: null,
          parts: labels === 'full' ? linkParts(link, name) : labels === 'brief' ? briefParts(link) : undefined,
          // 没有字的时候不显示；悬停时补上字，说明也跟着有了。
          tip: <LinkTip link={link} name={name} />,
          strong: false,
          bend: link.bend,
          onHover: (on: boolean) => setHover(on ? { kind: 'link', id: link.id } : null),
          flow: flows && !link.stale && !quiet ? (oneWay ? 'forward' : 'both') : undefined,
          length: lengthOf(link.source, link.target),
        },
        markerEnd: oneWay ? { type: MarkerType.ArrowClosed, color, width: 12, height: 12 } : undefined,
        style: {
          stroke: color,
          strokeWidth: 1.6,
          strokeDasharray: link.stale ? '5 4' : link.kind === 'lane' ? LANE_DASH : undefined,
          // 线多时都调淡，直连的更淡：那是常态，要看的是经中继的。
          opacity: !busy ? 0.9 : link.kind === 'direct' ? 0.3 : 0.55,
        },
        focusable: false,
        ariaLabel: g.linkLabel({ a: name(source), b: name(target), what: linkDescription(link, name) }),
      }
    })
    const bundles: LineFlowEdge[] = shape.bundles.map((bundle) => {
      const kind = bundleKind(bundle.summary)
      return {
        id: bundle.id,
        type: 'line',
        source: bundle.source,
        target: bundle.target,
        data: {
          index: 0,
          siblings: 1,
          label: null,
          parts: labels === 'none' ? undefined : bundleParts(bundle),
          tip: <BundleTip bundle={bundle} name={name} nodeName={nodeName} />,
          strong: false,
          bend: bundle.bend,
          onHover: (on: boolean) => setHover(on ? { kind: 'link', id: bundle.id } : null),
          flow: flows && (kind === 'direct' || kind === 'relay') ? 'both' : undefined,
          length: lengthOf(bundle.source, bundle.target),
        },
        style: {
          stroke: colors[kind],
          strokeWidth: bundleWidth(bundle.pairs.length),
          strokeDasharray: kind === 'stale' ? '5 4' : kind === 'none' ? '2 4' : undefined,
          opacity: 0.9,
        },
        focusable: false,
        ariaLabel: g.linkLabel({
          a: name(bundle.source),
          b: name(bundle.target),
          what: bundleFacts(bundle).join(t.routes.factSeparator),
        }),
      }
    })
    const none: LineFlowEdge[] = shape.unreachable.map((pair) => ({
      id: pair.id,
      type: 'line',
      source: pair.source,
      target: pair.target,
      data: { index: 0, siblings: 1, label: null, strong: false, bend: pair.bend },
      style: {
        stroke: pair.stale ? colors.stale : colors.none,
        strokeWidth: 1.4,
        strokeDasharray: '2 4',
        opacity: 0.85,
      },
      focusable: false,
      ariaLabel: g.linkLabel({ a: name(pair.source), b: name(pair.target), what: g.linkUnreachable }),
    }))
    const highlight: LineFlowEdge[] = shape.highlight.map((hop: HighlightHop) => {
      const color = hop.stale ? colors.stale : hop.kind === 'direct' ? colors.direct : colors.relay
      const total = hop.direction === 'forward' ? rtt.forward : rtt.reverse
      const label =
        latency && hop.step === 0
          ? `${hop.direction === 'forward' ? g.legendForward : g.legendReverse}${total === null ? '' : ` ${t.routes.rtt({ ms: total })}`}`
          : null
      return {
        id: hop.id,
        type: 'line',
        source: hop.source,
        target: hop.target,
        data: {
          index: hop.index,
          siblings: hop.siblings,
          label,
          strong: true,
          bend: hop.bend,
          flow: hop.stale ? undefined : 'forward',
          length: lengthOf(hop.source, hop.target),
        },
        markerEnd: { type: MarkerType.ArrowClosed, color, width: 16, height: 16 },
        // 不另给 zIndex：排在数组后面就画在上面；给了反而会盖住线上的字。
        style: { stroke: color, strokeWidth: 2.6, strokeDasharray: hop.direction === 'reverse' ? '7 5' : undefined },
        focusable: false,
      }
    })
    return placeOnLines([...bundles, ...base, ...none, ...highlight], cards.rect, cards.all)
    // name 只读 shape 和 whole；语言变了线上的说明要换。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shape, focused, busy, labels, latency, rtt.forward, rtt.reverse, locale, colors, cards])

  // 悬停时：亮着的线粗一点、字和光点照常（光点快一些），别的线淡下去、不写字、不跑光点；亮着的画在最上面。
  // 平时没写全时（线多只写延迟，或者关了延迟），亮着的线写全。停在节点上时亮着的几条重新排开（别的线不写字了，地方够）；
  // 停在线上（或者它的字上）时那个字不挪，只是变长：挪开了鼠标就不在它上面了，会来回闪。
  const edges = useMemo<LineFlowEdge[]>(() => {
    if (spot === null) return laid
    const lit = (edge: LineFlowEdge) => spot.links.has(edge.id)
    const links = new Map(shape.links.map((link) => [link.id, link]))
    const bundles = new Map(shape.bundles.map((bundle) => [bundle.id, bundle]))
    const shown = [...laid.filter((edge) => !lit(edge)), ...laid.filter(lit)].map((edge): LineFlowEdge => {
      const on = lit(edge)
      const width = Number(edge.style?.strokeWidth ?? 1.6)
      const link = links.get(edge.id)
      const bundle = bundles.get(edge.id)
      return {
        ...edge,
        hidden: on ? false : edge.hidden,
        style: { ...edge.style, opacity: on ? 1 : 0.08, strokeWidth: on ? width + 1 : width },
        data:
          edge.data === undefined
            ? undefined
            : on
              ? {
                  ...edge.data,
                  strong: true,
                  parts:
                    labels === 'full'
                      ? edge.data.parts
                      : link !== undefined
                        ? linkParts(link, name)
                        : bundle !== undefined
                          ? bundleParts(bundle)
                          : edge.data.parts,
                }
              : { ...edge.data, label: null, parts: undefined, tip: undefined, flow: undefined },
      }
    })
    return labels !== 'full' && hover?.kind === 'node' ? placeOnLines(shown, cards.rect, cards.all) : shown
    // name 只读 shape.points；语言变了 laid 也会变。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [laid, spot, hover, labels, cards])

  // 用鼠标点一下，画图的库既报"点了"又报"选中了"：同一下只算一次，不然第二个点会被算成重新开始选。
  const last = useRef({ id: '', at: 0 })
  const pick = (id: string) => {
    const now = performance.now()
    if (last.current.id === id && now - last.current.at < 300) return
    last.current = { id, at: now }
    if (shape.regions.some((card) => card.id === id)) {
      onRegion(id === openRegion ? null : id)
      return
    }
    const point = shape.points.find((candidate) => candidate.id === id)
    if (point !== undefined) onPick(point.node.id)
  }

  return (
    <GraphCanvas<GraphNode, LineFlowEdge>
      key={signature}
      label={g.canvas}
      nodes={nodes}
      edges={edges}
      nodeTypes={nodeTypes}
      edgeTypes={edgeTypes}
      nodesDraggable
      selectNodesOnDrag={false}
      elementsSelectable
      // 右下角是显示延迟的开关，画图库的署名挪到左下角（这张图左下角是空的）。
      attributionPosition="bottom-left"
      onNodeClick={(_event, node) => pick(node.id)}
      onNodeMouseEnter={(_event, node) => setHover({ kind: 'node', id: node.id })}
      onNodeMouseLeave={() => setHover(null)}
      onEdgeMouseEnter={(_event, edge) => setHover({ kind: 'link', id: edge.id })}
      onEdgeMouseLeave={() => setHover(null)}
      onNodesChange={(changes) => {
        for (const change of changes) {
          // 用键盘选中（聚焦后按回车）和点击是一回事。
          if (change.type === 'select' && change.selected) pick(change.id)
          if (change.type === 'position') {
            const { id, position, dragging } = change
            setMoved((previous) => {
              const mine = previous.signature === signature ? previous : { signature, at: {}, settled: {} }
              const at = position === undefined ? mine.at : { ...mine.at, [id]: position }
              return { signature, at, settled: dragging === false ? at : mine.settled }
            })
          }
        }
      }}
    >
      <Panel position="bottom-right" className="flex flex-wrap justify-end gap-2">
        {grouped !== null ? (
          <CanvasSwitch
            icon={<Globe2 aria-hidden />}
            text={g.showRegions}
            label={g.showRegionsLabel}
            checked={grouped}
            onChange={onGrouped}
            testId="topology-regions"
          />
        ) : null}
        <CanvasSwitch
          icon={<Timer aria-hidden />}
          text={g.showLatency}
          label={g.showLatencyLabel}
          checked={latency}
          onChange={toggleLatency}
          testId="topology-latency"
        />
      </Panel>
    </GraphCanvas>
  )
}

/** 节点卡片读出来的名字：中继还是普通节点、在不在线。 */
function nodeLabel(name: string, relay: boolean, online: boolean): string {
  const g = t.topology
  if (relay) return online ? g.relayLabelOnline({ name }) : g.relayLabelOffline({ name })
  return online ? g.nodeLabelOnline({ name }) : g.nodeLabelOffline({ name })
}

function regionLabel(card: RegionBox, locale: string): string {
  return t.topology.regionLabel({
    name: regionName(card.region.code, locale),
    total: card.region.nodes.length,
    online: card.online,
    unreachable: card.inside?.unreachable ?? 0,
  })
}

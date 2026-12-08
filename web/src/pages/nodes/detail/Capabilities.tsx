import { useQuery } from '@tanstack/react-query'
import { ArrowLeftRight, ArrowRight, DoorOpen, RadioTower } from 'lucide-react'
import { type ReactNode, useEffect, useState } from 'react'
import { Link } from 'react-router'

import { api } from '@/api/endpoints'
import { q, useAction } from '@/api/queries'
import { type Network, type Node, type NodeDetail, type Reachability, type RelaySettings } from '@/api/types'
import { useConfirm } from '@/components/confirm'
import { DeclareHowTo } from '@/components/declare'
import { Flag } from '@/components/flag'
import { InfoTip } from '@/components/info-tip'
import { Notice } from '@/components/notice'
import { SkeletonBlock } from '@/components/states'
import { StatusText } from '@/components/status'
import { Button } from '@/components/ui/button'
import { BoxCard } from '@/components/ui/card'
import { Switch } from '@/components/ui/switch'
import { t, useLocale } from '@/i18n'
import { countryName } from '@/lib/region'
import { attachedCount, canBeForwardTarget, forwardTargetBySwitch, nodeName } from '@/lib/nodes'
import { relayAddresses } from '@/lib/relay'
import { type Capability } from '@/lib/product'
import { cn } from '@/lib/utils'
import { forwardLabel, forwardStatusView } from '@/pages/forwards/status'
import { networkPath } from '@/pages/networks/context'

import { useSaveExit } from './exitActions'
import { exitFormFrom } from './exitFormState'
import { ConnectedNodesCard, RelayBandwidthValue, RelayLinksCard, RelayPairsCard, RelayStateValue } from './RelayCards'
import { ExitEnabledLayout } from './ExitCards'
import { RelayDialog } from './RelayDialog'

const d = t.nodes.detail

interface CapabilityCardProps {
  icon: ReactNode
  title: string
  /** 标题旁边悬停看的补充说明。 */
  tip?: string
  description: string
  /** 右端的开关，或者只读的状态。 */
  control: ReactNode
  /** 开关左边的按钮（修改）。 */
  action?: ReactNode
  /** 声明刚到：轻微地亮一下，让刚从终端回来的人看到界面已经准备好了。 */
  flash?: boolean
  children?: ReactNode
  testId: string
}

/**
 * 一种能力一张卡片：顶上是图标、名字、一句话解释和开关；下面一根线，是现在的设置（"名字：值"一行一项）、
 * 修改的表单，或者怎么声明。三张卡片的结构相同。
 */
function CapabilityCard({
  icon,
  title,
  tip,
  description,
  control,
  action,
  flash = false,
  children,
  testId,
}: CapabilityCardProps) {
  return (
    <BoxCard data-testid={testId} className={cn('@container overflow-hidden', flash && 'animate-flash')}>
      <header className="flex items-center justify-between gap-4 px-5 py-4">
        <div className="flex min-w-0 items-center gap-3.5">
          <span
            aria-hidden
            className="flex size-10 shrink-0 items-center justify-center rounded-lg border bg-muted/60 text-foreground/80 [&_svg]:size-5"
          >
            {icon}
          </span>
          <div className="min-w-0">
            <h2 className="flex items-center gap-1.5 text-[15px] leading-6 font-semibold">
              {title}
              {tip !== undefined ? <InfoTip>{tip}</InfoTip> : null}
            </h2>
            <p className="text-[13px] text-muted-foreground">{description}</p>
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-3">
          {action}
          {control}
        </div>
      </header>
      {children !== undefined && children !== null && children !== false ? (
        <div className="border-t">{children}</div>
      ) : null}
    </BoxCard>
  )
}

/** 卡片里一段说明文字（还没声明、已声明未启用）。 */
function CardNote({ children }: { children: ReactNode }) {
  return <div className="px-5 py-4 text-[13px]">{children}</div>
}

/** 声明刚到时卡片里的一句话。 */
function Arrived() {
  return (
    <p role="status" className="px-5 pt-3 text-[13px] font-medium text-ok">
      {t.declare.arrived}
    </p>
  )
}

interface NotDeclaredProps {
  capability: Capability
  node: Node
  open: boolean
  onToggle: () => void
}

/** "节点还没有声明"：原因写在灰掉的开关旁边，"怎么声明"点开是照着做的说明。 */
function NotDeclared({ capability, node, open, onToggle }: NotDeclaredProps) {
  return (
    <>
      <p data-testid={`not-declared-${capability}`}>
        {t.declare.notDeclared({ node: node.name })}{' '}
        <Button variant="link" size="sm" onClick={onToggle} aria-expanded={open}>
          {open ? t.declare.hide : t.declare.howTo}
        </Button>
      </p>
      {open ? <DeclareHowTo capability={capability} nodeName={node.name} waiting className="mt-3" /> : null}
    </>
  )
}

/**
 * "怎么声明"开着的时候页面在等节点上报。声明一到，说明自己收起，这一行亮一下。
 * 返回值里的 `flash` 在亮过之后自己复位。
 */
function useDeclareWatch(declared: boolean, onWaiting: (waiting: boolean) => void) {
  const [open, setOpen] = useState(false)
  const [flash, setFlash] = useState(false)

  // 从取到的数据推出来的状态，在渲染时直接改：声明到了就收起说明。
  if (open && declared) {
    setOpen(false)
    setFlash(true)
  }

  useEffect(() => {
    onWaiting(open)
    return () => onWaiting(false)
  }, [open, onWaiting])

  useEffect(() => {
    if (!flash) return undefined
    const timer = window.setTimeout(() => setFlash(false), 1500)
    return () => window.clearTimeout(timer)
  }, [flash])

  return { open, flash, toggle: () => setOpen((value) => !value) }
}

interface CapabilityTabProps {
  network: Network
  node: NodeDetail
  /** 正在等节点上报声明：页面据此把轮询调得勤一些。 */
  onWaiting: (waiting: boolean) => void
}

/**
 * 启用 relay 之后 controller 从自己这边试连的结果。这是一条建议，不是错误：relay 已经启用了，
 * controller 和节点不在同一个网络位置上，它连不上不等于节点连不上。
 */
function ReachabilityNotice({ results, onDismiss }: { results: Reachability[]; onDismiss: () => void }) {
  const failed = results.some((result) => !result.reachable)
  return (
    <Notice
      tone={failed ? 'warn' : 'info'}
      title={d.reachTitle}
      className="mx-5 my-4"
      action={
        <Button size="sm" variant="ghost" onClick={onDismiss}>
          {d.reachDismiss}
        </Button>
      }
    >
      <ul className="space-y-0.5" data-testid="relay-reachability">
        {results.map((result) => (
          <li key={`${result.protocol}-${result.addr}`} className={result.reachable ? 'text-ok' : 'text-warn'}>
            {result.reachable
              ? d.reachOk({
                  protocol: result.protocol.toUpperCase(),
                  addr: result.addr,
                  rtt: result.rtt_ms === null ? '—' : t.common.ms({ n: result.rtt_ms }),
                })
              : d.reachFail({ protocol: result.protocol.toUpperCase(), addr: result.addr, error: result.error ?? '—' })}
          </li>
        ))}
      </ul>
      {failed ? <p className="mt-1.5">{d.reachSomeFail}</p> : null}
    </Notice>
  )
}

/** 一项设置：上面一行灰色的小字是名字，下面是值。几项排成一行，宽的时候四列。 */
function Stat({
  label,
  tip,
  wide = false,
  children,
}: {
  label: string
  tip?: string
  wide?: boolean
  children: ReactNode
}) {
  return (
    <div className={cn('min-w-0', wide && 'col-span-2')}>
      <dt className="flex items-center gap-1 text-[13px] text-muted-foreground">
        {label}
        {tip !== undefined ? <InfoTip>{tip}</InfoTip> : null}
      </dt>
      <dd className="mt-1.5 text-sm font-medium">{children}</dd>
    </div>
  )
}

function StatGrid({ children }: { children: ReactNode }) {
  // 按卡片自己的宽度排：卡片在半宽的栏里时两列，宽的时候四列。
  return <dl className="grid grid-cols-2 gap-x-8 gap-y-5 px-5 py-5 @2xl:grid-cols-4">{children}</dl>
}

/** 公网 IP 查到的国家或地区：国旗和名字。查不到时是一道横线。 */
function CountryValue({ code }: { code: string | null }) {
  const locale = useLocale()
  if (code === null) return <>—</>
  return (
    <span className="inline-flex items-center gap-2">
      <Flag code={code} />
      {countryName(code, locale)}
    </span>
  )
}

/** 中继的地址：controller 找出来的，只读，按节点去试的顺序，一行一个。 */
function RelayAddresses({ relay }: { relay: RelaySettings }) {
  const addresses = relayAddresses(relay)
  if (addresses.length === 0) return <span className="font-normal text-muted-foreground">{d.relayNoAddressYet}</span>
  return (
    <ul className="space-y-1">
      {addresses.map((entry) => (
        <li key={entry.address} className="tabular">
          {entry.address}
        </li>
      ))}
    </ul>
  )
}

export function RelayTab({ network, node, onWaiting }: CapabilityTabProps) {
  const confirm = useConfirm()
  const nodes = useQuery(q.nodes(network.id))
  const watch = useDeclareWatch(node.declared.relay, onWaiting)
  const [enabling, setEnabling] = useState(false)
  const [reachability, setReachability] = useState<Reachability[] | null>(null)
  const enabled = node.relay !== null
  const attached = attachedCount(nodes.data ?? [], node.id)
  const disable = useAction(network.id, {
    mutationFn: () => api.disableRelay(network.id, node.id),
    success: d.relayDisabledToast({ name: node.name }),
  })

  const openForm = () => {
    setReachability(null)
    setEnabling(true)
  }

  const turnOff = async () => {
    const relays = (nodes.data ?? []).filter((other) => other.relay !== null)
    const pinnedBy = (nodes.data ?? []).filter((other) => other.pinned_relays.includes(node.id)).length
    const only = relays.length === 1
    // 唯一的中继关掉之后，打不通直连的节点对就互不可达了：这是危险级别。
    const confirmed = await confirm({
      tone: only ? 'danger' : 'normal',
      title: d.relayOffTitle({ name: node.name }),
      body: (
        <>
          <p>{only ? d.relayOffOnly({ name: node.name }) : d.relayOffGeneric}</p>
          {attached > 0 ? <p>{d.relayOffAttached({ n: attached })}</p> : null}
          {pinnedBy > 0 ? <p>{d.relayOffPinned({ n: pinnedBy })}</p> : null}
        </>
      ),
      confirmLabel: d.relayOffConfirm,
    })
    if (confirmed) {
      setReachability(null)
      disable.mutate()
    }
  }

  const onSwitch = (checked: boolean) => {
    if (checked) openForm()
    else if (enabled) void turnOff()
  }

  const relay = node.relay
  let body: ReactNode
  if (relay !== null) {
    body = (
      <>
        <StatGrid>
          <Stat label={d.statAddress}>
            <RelayAddresses relay={relay} />
          </Stat>
          <Stat label={d.region}>
            <CountryValue code={node.country ?? null} />
          </Stat>
          <Stat label={d.rowBandwidth}>
            <RelayBandwidthValue network={network} node={node} relay={relay} />
          </Stat>
          <Stat label={d.statState}>
            <RelayStateValue network={network} relay={node.id} />
          </Stat>
        </StatGrid>
        {/* 自动找出来的地址连不上时（机房或路由器做了端口映射），在中继那台机器上声明一个。 */}
        <p className="border-t px-5 py-3 text-xs text-muted-foreground">
          {d.relayDeclareBefore({ name: node.name })}
          <code className="mx-1 rounded bg-muted px-1.5 py-0.5 font-mono text-foreground">
            i3t set relay-address &lt;{d.relayDeclareArg}&gt;
          </code>
          {d.relayDeclareAfter}
        </p>
      </>
    )
  } else if (!node.declared.relay) {
    body = (
      <CardNote>
        <NotDeclared capability="relay" node={node} open={watch.open} onToggle={watch.toggle} />
      </CardNote>
    )
  } else {
    body = (
      <CardNote>
        <p className="text-muted-foreground">{node.online ? d.declaredReady : d.offlineNote}</p>
      </CardNote>
    )
  }

  const card = (
    <CapabilityCard
      testId="capability-relay"
      icon={<RadioTower />}
      title={d.relayTitle}
      tip={d.withdrawnNote}
      description={d.relayDesc}
      flash={watch.flash}
      control={
        <Switch
          aria-label={d.relaySwitch({ name: node.name })}
          checked={enabled || enabling}
          disabled={!(enabled || node.declared.relay) || disable.isPending}
          onCheckedChange={onSwitch}
        />
      }
    >
      {watch.flash ? <Arrived /> : null}
      {/* 保存之后马上就有：不等页面重新取到节点。 */}
      {reachability !== null ? (
        <ReachabilityNotice results={reachability} onDismiss={() => setReachability(null)} />
      ) : null}
      {body}
      {enabling ? (
        <RelayDialog
          network={network}
          node={node}
          onClose={() => setEnabling(false)}
          onSaved={(saved) => setReachability(saved.reachability.length > 0 ? saved.reachability : null)}
        />
      ) : null}
    </CapabilityCard>
  )
  // 没启用时只有这一张卡片，不铺满；启用之后宽屏分两栏：左边中继和连着它的节点，右边它在帮谁转、它到其他中继。
  if (!enabled) return <div className="max-w-5xl">{card}</div>
  return (
    <div className="grid items-start gap-5 @6xl:grid-cols-2">
      <div className="space-y-5">
        {card}
        <ConnectedNodesCard network={network} relay={node.id} nodes={nodes.data ?? []} />
      </div>
      <div className="space-y-5">
        <RelayPairsCard network={network} relay={node.id} relayName={node.name} />
        <RelayLinksCard network={network} relay={node.id} />
      </div>
    </div>
  )
}

export function ExitTab({ network, node, onWaiting }: CapabilityTabProps) {
  const confirm = useConfirm()
  const watch = useDeclareWatch(node.declared.exit, onWaiting)
  const enabled = node.exit !== null
  // 打开开关就按默认值启用（端口不限、不含局域网）；之后在下面一项一项改，没有对话框。
  const enable = useSaveExit(network, node)
  const disable = useAction(network.id, {
    mutationFn: () => api.disableExit(network.id, node.id),
    success: d.exitDisabledToast({ name: node.name }),
  })

  const turnOff = async () => {
    const confirmed = await confirm({
      title: d.exitOffTitle({ name: node.name }),
      body: d.exitOffBody,
      confirmLabel: d.exitOffConfirm,
    })
    if (confirmed) disable.mutate()
  }

  const onSwitch = (checked: boolean) => {
    if (checked) void enable.submit(exitFormFrom(null))
    else if (enabled) void turnOff()
  }

  const card = (content: ReactNode) => (
    <CapabilityCard
      testId="capability-exit"
      icon={<DoorOpen />}
      title={d.exitTitle}
      tip={d.withdrawnNote}
      description={d.exitDesc}
      flash={watch.flash}
      control={
        <Switch
          aria-label={d.exitSwitch({ name: node.name })}
          checked={enabled || enable.pending}
          disabled={!(enabled || node.declared.exit) || disable.isPending || enable.pending}
          onCheckedChange={onSwitch}
        />
      }
    >
      {watch.flash ? <Arrived /> : null}
      {content}
    </CapabilityCard>
  )

  const exit = node.exit
  if (exit === null) {
    // 和中继页一样：没启用时只有这一张卡片。
    return (
      <div className="max-w-5xl">
        {card(
          <CardNote>
            {node.declared.exit ? (
              <p className="text-muted-foreground">{node.online ? d.declaredReady : d.offlineNote}</p>
            ) : (
              <NotDeclared capability="exit" node={node} open={watch.open} onToggle={watch.toggle} />
            )}
          </CardNote>,
        )}
      </div>
    )
  }
  return <ExitEnabledLayout network={network} node={node} exit={exit} renderCard={(settings) => card(settings)} />
}

/**
 * 端口转发的目标没有开关：声明过的节点可以被选作转发的目标。卡片顶上是声明的情况，下面是指向它的端口转发。
 */
export function ForwardTab({ network, node, onWaiting }: CapabilityTabProps) {
  const confirm = useConfirm()
  const watch = useDeclareWatch(node.declared.forward ?? false, onWaiting)
  const nodes = useQuery(q.nodes(network.id))
  const forwards = useQuery(q.forwards(network.id))
  const all = nodes.data ?? []
  const mine = (forwards.data ?? []).filter((forward) => forward.target_node === node.id)
  const manage = networkPath(network.id, 'forwards')
  // 0.1.11 起是管理员的开关；更早的 controller 看节点自己的声明（没声明时写怎么声明）。
  const bySwitch = forwardTargetBySwitch(node)
  const on = canBeForwardTarget(node)
  const toggle = useAction(network.id, {
    mutationFn: (next: boolean) => api.updateNode(network.id, node.id, { forward_target: next }),
    success: (_saved: unknown, next: boolean) =>
      next ? d.forwardOnToast({ name: node.name }) : d.forwardOffToast({ name: node.name }),
  })

  const onSwitch = async (next: boolean) => {
    // 关掉时，指向它的转发都停下（配置留着，打开就恢复）：有这样的转发时问一句。
    if (!next && mine.length > 0) {
      const confirmed = await confirm({
        title: d.forwardOffTitle({ name: node.name }),
        body: d.forwardOffBody({ n: mine.length }),
        confirmLabel: d.forwardOffConfirm,
      })
      if (!confirmed) return
    }
    toggle.mutate(next)
  }

  const list =
    mine.length > 0 ? (
      <ul className="divide-y border-t">
        {mine.map((forward) => {
          const view = forwardStatusView(forward, all)
          return (
            <li key={forward.id} className="flex min-h-11 flex-wrap items-center gap-x-4 gap-y-1 px-5 py-2.5 text-sm">
              <span className="min-w-0 font-medium">{forwardLabel(forward)}</span>
              <span className="flex min-w-0 flex-wrap items-center gap-1.5 text-[13px] text-muted-foreground">
                <span>{nodeName(all, forward.listen_node)}</span>
                <span className="tabular">{forward.bind}</span>
                <ArrowRight className="size-3.5" aria-label={t.forwards.dialog.arrow} />
                <span className="tabular">{forward.target_addr}</span>
              </span>
              <StatusText tone={view.tone} className="ml-auto text-[13px]">
                {view.label}
              </StatusText>
            </li>
          )
        })}
      </ul>
    ) : null

  let body: ReactNode
  if (!bySwitch && !on) {
    body = (
      <CardNote>
        <NotDeclared capability="forward" node={node} open={watch.open} onToggle={watch.toggle} />
      </CardNote>
    )
  } else if (forwards.isPending) {
    body = (
      <CardNote>
        <SkeletonBlock lines={2} />
      </CardNote>
    )
  } else if (!on && mine.length === 0) {
    body = null
  } else {
    body = (
      <>
        <div className="flex min-h-11 items-center justify-between gap-4 px-5 py-2 text-[13px] text-muted-foreground">
          <span>{on ? d.forwardCount({ n: mine.length }) : d.forwardPaused({ n: mine.length })}</span>
          <Link to={manage} className="rounded-sm text-primary underline-offset-4 hover:underline">
            {d.relatedManage}
          </Link>
        </div>
        {list}
      </>
    )
  }

  return (
    <CapabilityCard
      testId="capability-forward"
      icon={<ArrowLeftRight />}
      title={d.forwardTitle}
      description={d.forwardDesc}
      flash={watch.flash}
      control={
        bySwitch ? (
          <Switch
            aria-label={d.forwardSwitch({ name: node.name })}
            checked={on}
            disabled={toggle.isPending}
            onCheckedChange={(next) => void onSwitch(next)}
          />
        ) : (
          <StatusText tone={on ? 'ok' : 'idle'} className="text-[13px]">
            {on ? d.forwardDeclared : d.forwardNotDeclared}
          </StatusText>
        )
      }
    >
      {watch.flash ? <Arrived /> : null}
      {body}
    </CapabilityCard>
  )
}

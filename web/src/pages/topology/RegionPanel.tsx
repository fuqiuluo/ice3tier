import { X } from 'lucide-react'
import { useEffect, useRef } from 'react'

import { type NodeId } from '@/api/types'
import { Flag } from '@/components/flag'
import { OnlineDot } from '@/components/status'
import { t, useLocale } from '@/i18n'
import { cn } from '@/lib/utils'
import { type Pair } from '@/topology/pair'
import { pairKey, type PairState, summarize } from '@/topology/pairs'
import { type Region, regionName } from '@/topology/regions'
import { routeText } from '@/topology/route'

const g = t.topology

const TONE = { direct: 'text-ok', relay: 'text-relay', none: 'text-danger' } as const

/** 一对节点现在怎么走，一句话："直连 6 ms""经 hk 8 ms""不可达"；过期的只写过期。 */
function PairText({ pair, name }: { pair: PairState | undefined; name: (id: NodeId) => string }) {
  if (pair === undefined) return <span className="text-faint">{t.routes.classEmpty}</span>
  if (pair.stale) return <span className="text-muted-foreground">{t.routes.stale}</span>
  return (
    <span className={TONE[pair.status]}>
      {routeText(pair.best?.route ?? { via: 'none' }, name)}
      {pair.rtt === null ? null : <span className="tabular"> {t.routes.rtt({ ms: pair.rtt })}</span>}
    </span>
  )
}

interface RegionPanelProps {
  region: Region
  /** 全部节点对。 */
  pairs: ReadonlyMap<string, PairState>
  picked: Pair
  relays: ReadonlySet<NodeId>
  name: (id: NodeId) => string
  onPick: (node: NodeId) => void
  onPair: (a: NodeId, b: NodeId) => void
  onClose: () => void
}

/**
 * 图上点了一张地区卡片：旁边列出它里面的节点，和跟它们有关的不可达的节点对（点一下就看那一对）。
 * 点节点选成 A、B，和在图上点一样；选了一个之后，每一行写那个节点到它怎么走，合并起来的图上看不到的都在这里。
 */
export function RegionPanel({ region, pairs, picked, relays, name, onPick, onPair, onClose }: RegionPanelProps) {
  const locale = useLocale()
  const title = regionName(region.code, locale)
  // 窄的窗口里这一栏在图的下面，点了卡片要看得见。
  const panel = useRef<HTMLElement>(null)
  useEffect(() => {
    // 花括号不能省：新的浏览器里它返回一个 Promise，不能当成这个 effect 的返回值。
    panel.current?.scrollIntoView({ block: 'nearest' })
  }, [region.id])

  const members = new Set(region.nodes.map((node) => node.id))
  const touching = [...pairs.values()].filter((pair) => members.has(pair.a) || members.has(pair.b))
  const inside = summarize(touching.filter((pair) => members.has(pair.a) && members.has(pair.b)))
  const blocked = touching.filter((pair) => pair.status === 'none' && !pair.stale)
  const online = region.nodes.filter((node) => node.online).length
  const one = picked.a === null ? picked.b : picked.b === null ? picked.a : null

  return (
    <aside ref={panel} className="space-y-4" aria-label={title} data-testid="region-panel">
      <div className="space-y-1">
        <div className="flex items-center gap-2">
          {region.code === null ? null : <Flag code={region.code} />}
          <h3 className="min-w-0 flex-1 truncate text-sm font-semibold">{title}</h3>
          <button
            type="button"
            aria-label={g.regionClose}
            onClick={onClose}
            className="grid size-6 cursor-pointer place-items-center rounded-md text-muted-foreground hover:bg-muted"
          >
            <X className="size-3.5" aria-hidden />
          </button>
        </div>
        <p className="text-[13px] text-muted-foreground tabular">
          {g.regionOnline({ online, total: region.nodes.length })}
          {inside?.rtt == null ? null : ` · ${g.regionInside({ ms: inside.rtt })}`}
        </p>
      </div>

      {blocked.length > 0 ? (
        <section className="space-y-1">
          <h4 className="text-xs font-medium text-danger">{g.bundleUnreachable({ n: blocked.length })}</h4>
          <ul className="max-h-40 overflow-y-auto" data-testid="region-unreachable">
            {blocked.map((pair) => (
              <li key={pair.key}>
                <button
                  type="button"
                  onClick={() => onPair(pair.a, pair.b)}
                  className="-mx-2 w-[calc(100%+1rem)] cursor-pointer rounded-md px-2 py-1 text-left text-[13px] break-words hover:bg-muted"
                >
                  {g.bundleTitle({ a: name(pair.a), b: name(pair.b) })}
                </button>
              </li>
            ))}
          </ul>
        </section>
      ) : null}

      <ul className="-mx-2 max-h-[26rem] overflow-y-auto" data-testid="region-nodes">
        {region.nodes.map((node) => {
          const mark = picked.a === node.id ? 'A' : picked.b === node.id ? 'B' : null
          return (
            <li key={node.id}>
              <button
                type="button"
                aria-pressed={mark !== null}
                onClick={() => onPick(node.id)}
                className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-muted"
              >
                <OnlineDot online={node.online} />
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-1.5">
                    <span className={cn('truncate text-[13px] font-medium', !node.online && 'text-muted-foreground')}>
                      {node.name}
                    </span>
                    {relays.has(node.id) ? (
                      <span className="shrink-0 rounded-full bg-relay-soft px-1.5 text-[10px] leading-4 font-medium text-relay">
                        {g.relayBadge}
                      </span>
                    ) : null}
                  </span>
                  <span className="block truncate text-[11px]">
                    {one === null || mark !== null ? (
                      <span className="font-mono text-muted-foreground">{node.virtual_ip}</span>
                    ) : (
                      <PairText pair={pairs.get(pairKey(one, node.id))} name={name} />
                    )}
                  </span>
                </span>
                {mark === null ? null : (
                  <span className="grid size-5 shrink-0 place-items-center rounded-full bg-primary text-[11px] font-semibold text-primary-foreground">
                    {mark}
                  </span>
                )}
              </button>
            </li>
          )
        })}
      </ul>
    </aside>
  )
}

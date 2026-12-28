import createGlobe, { type Globe } from 'cobe'
import { Maximize, Minus, Plus, X } from 'lucide-react'
import {
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react'

import { type NodeId } from '@/api/types'
import { Flag } from '@/components/flag'
import { EmptyState } from '@/components/states'
import { OnlineDot } from '@/components/status'
import { t, useLocale } from '@/i18n'
import { formatList } from '@/lib/format'
import { countryName } from '@/lib/region'
import { useResolvedTheme } from '@/lib/theme'
import { REDUCED_MOTION, useMediaQuery } from '@/lib/useMediaQuery'
import { cn } from '@/lib/utils'
import { useElementSize } from '@/lib/useElementSize'
import { type LineColors, useLineColors } from '@/topology/colors'
import { countryCenter } from '@/topology/countries'
import {
  type Arc,
  clampScale,
  type Cluster,
  clusterPlaces,
  dashesOf,
  dragged,
  facing,
  gapAngle,
  globeLinks,
  homeView,
  type Place,
  placeTags,
  project,
  refit,
  type Size,
  splitScale,
  tagWidth,
  type View,
} from '@/topology/globe'
import { type TopologyShape } from '@/topology/graph'
import { type Bundle } from '@/topology/bundles'
import { type Summary } from '@/topology/pairs'

import { type NodeLook } from './TopologyGraph'

const g = t.topology
const w = t.topology.globe

type Rgb = [number, number, number]

const rgb = (hex: string): Rgb => [1, 3, 5].map((at) => Number.parseInt(hex.slice(at, at + 2), 16) / 255) as Rgb
const mix = (a: Rgb, b: Rgb, part: number): Rgb =>
  [0, 1, 2].map((i) => (a[i] ?? 0) * (1 - part) + (b[i] ?? 0) * part) as Rgb

/** 球的样子，亮暗各一套。 */
const LOOKS = {
  light: {
    dark: 0,
    diffuse: 0.9,
    // 亮的时候陆地是往下减的：再大就全黑，盖过连线。
    mapBrightness: 0.55,
    baseColor: [0.93, 0.95, 1] as Rgb,
    glowColor: [0.9, 0.93, 1] as Rgb,
  },
  dark: {
    dark: 1,
    diffuse: 1.2,
    mapBrightness: 7,
    baseColor: [0.24, 0.36, 0.72] as Rgb,
    glowColor: [0.1, 0.17, 0.4] as Rgb,
  },
}

/** 没有点到的弧线往哪个颜色淡。 */
const FADE: Record<'light' | 'dark', Rgb> = { light: [0.88, 0.9, 0.95], dark: [0.12, 0.15, 0.26] }

let webGl: boolean | null = null

/** 浏览器能不能画 WebGL。只试一次：试的时候要真的建一个，浏览器同时能有的不多。 */
function hasWebGl(): boolean {
  if (webGl !== null) return webGl
  try {
    const canvas = document.createElement('canvas')
    const context = canvas.getContext('webgl2') ?? canvas.getContext('webgl')
    context?.getExtension('WEBGL_lose_context')?.loseContext()
    webGl = context !== null
  } catch {
    webGl = false
  }
  return webGl
}

const ZOOM_STEP = 1.5

/** 一个点叫什么：一个节点时是它的名字；几个时是所在的国家或地区，最多写两个。 */
function clusterName(cluster: Cluster, locale: string): string {
  const [only] = cluster.places
  if (cluster.places.length === 1 && only !== undefined) return only.node.name
  const counts = new Map<string, number>()
  for (const place of cluster.places) {
    const name = place.city ?? (place.country === null ? g.regionUnknown : countryName(place.country, locale))
    counts.set(name, (counts.get(name) ?? 0) + 1)
  }
  const names = [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([name]) => name)
  return names.length > 2 ? w.placesMore({ places: names.slice(0, 2).join(' · ') }) : names.join(' · ')
}

function arcColor(kind: Arc['kind'], colors: LineColors): Rgb {
  return rgb(colors[kind])
}

interface GlobeViewProps {
  /** 没有合并过的图。 */
  shape: TopologyShape
  looks: ReadonlyMap<NodeId, NodeLook>
  onPick: (node: NodeId) => void
}

/**
 * 地球视图：节点画在大致的位置（只知道国家或地区时画在它的中心），离得近的合成一个点，点和点之间的线合成一条弧线。
 *
 * 拖动转动，按钮、双指、按着 Ctrl 滚轮缩放（光滚轮滚的是页面，和实时图一样），焦点在球上时方向键也能转。
 * 停在一个点上只亮它的线；点开是里面的节点和到别处的线，点节点选 A、B。选中一个节点时只画它的线，选中一对时只画它走的路。
 *
 * 画面只在有变化时画一帧，不自己转：开着这一页不占 CPU。
 */
export function GlobeView(props: GlobeViewProps) {
  const [measure, size] = useElementSize()
  if (!hasWebGl()) return <EmptyState title={w.noWebGl} description={w.noWebGlHint} />
  return (
    <div ref={measure} className="absolute inset-0">
      {size.width > 0 && size.height > 0 ? <GlobeCanvas {...props} size={size} /> : null}
    </div>
  )
}

/** 量好了大小的地球：一开始看哪里、放大多少要按画布的大小算。 */
function GlobeCanvas({ shape, looks, onPick, size }: GlobeViewProps & { size: Size }) {
  const locale = useLocale()
  const theme = useResolvedTheme()
  const colors = useLineColors()
  const still = useMediaQuery(REDUCED_MOTION)

  const { places, lost } = useMemo(() => {
    const places: Place[] = []
    const lost: string[] = []
    for (const { node } of shape.points) {
      const { country = null, location = null } = looks.get(node.id) ?? {}
      const at = location ?? (country === null ? null : countryCenter(country))
      if (at === null) lost.push(node.name)
      else places.push({ node, lat: at.lat, lon: at.lon, city: location?.city ?? null, country })
    }
    return { places, lost }
  }, [shape, looks])

  // 转到哪里不放进状态：拖动时一帧一帧直接改画布和点的位置，不重新渲染。放大多少要放：合并的范围跟着它变。
  // `view` 是现在画着的样子，`aim` 是正在转过去的样子；停下来时两个一样，`scale` 总是 `aim` 的。
  const [home] = useState(() => homeView(places, size))
  const [scale, setScale] = useState(home.scale)
  const view = useRef<View>(home)
  const aim = useRef<View>(home)

  const clusters = useMemo(() => clusterPlaces(places, gapAngle(scale, size)), [places, scale, size])
  const links = useMemo(() => globeLinks(shape, clusters), [shape, clusters])

  const [hover, setHover] = useState<string | null>(null)
  const [opened, setOpened] = useState<string | null>(null)
  // 缩放之后点会合并、分开：停着的、点开的那个点没有了就不再记着。元素不见了浏览器不报"移开"，不清掉的话别的点一直暗着。
  const gone = (id: string | null) => id !== null && !clusters.some((cluster) => cluster.id === id)
  if (gone(hover)) setHover(null)
  if (gone(opened)) setOpened(null)
  const card = clusters.find((cluster) => cluster.id === opened) ?? null
  const active = hover ?? card?.id ?? null
  const split = card === null ? null : splitScale(card.places, scale, size)

  const globe = useRef<Globe | null>(null)
  const host = useRef<HTMLDivElement>(null)
  const markers = useRef(new Map<string, HTMLElement>())
  const cardRef = useRef<HTMLDivElement>(null)
  const frame = useRef(0)
  // 画一帧要用的东西：画的时候取最新的，免得每次渲染都换一个画的函数。
  const scene = useRef({ clusters, size, names: new Map<string, number>(), card })

  const paint = useCallback(() => {
    frame.current = 0
    const now = view.current
    const { clusters, size, names, card } = scene.current
    globe.current?.update({ phi: now.phi, theta: now.theta, scale: now.scale, width: size.width, height: size.height })
    const spots = clusters.map((cluster) => ({ id: cluster.id, ...project(cluster, now, size) }))
    const inside = spots.filter(
      (spot) => spot.visible && spot.x > 0 && spot.x < size.width && spot.y > 0 && spot.y < size.height,
    )
    const sides = placeTags(
      inside.map((spot) => ({ ...spot, width: names.get(spot.id) ?? 0 })),
      size.width,
    )
    for (const spot of spots) {
      const element = markers.current.get(spot.id)
      if (element === undefined) continue
      element.style.transform = `translate(${spot.x}px, ${spot.y}px)`
      element.style.visibility = sides.has(spot.id) ? 'visible' : 'hidden'
      element.dataset.side = sides.get(spot.id) ?? 'hidden'
      if (spot.id === card?.id && cardRef.current !== null) placeCard(cardRef.current, spot, size)
    }
  }, [])
  const schedule = useCallback(() => {
    if (frame.current === 0) frame.current = requestAnimationFrame(paint)
  }, [paint])

  const moving = useRef(0)
  /** 就停在 `next` 这个样子；正在转的不再转了。 */
  const settle = useCallback(
    (next: View) => {
      cancelAnimationFrame(moving.current)
      view.current = next
      aim.current = next
      setScale(next.scale)
      schedule()
    },
    [schedule],
  )
  /** 换到另一个样子；系统里没有关动画时慢慢转过去。正在转的时候又来一下，接着原来要去的地方算，不丢掉前一下。 */
  const go = useCallback(
    (to: Partial<View>) => {
      cancelAnimationFrame(moving.current)
      const from = view.current
      const target = { ...aim.current, ...to }
      // 转近的那一边。
      const turn = Math.PI * 2
      const phi = from.phi + ((((target.phi - from.phi) % turn) + turn * 1.5) % turn) - Math.PI
      if (still) {
        settle({ ...target, phi })
        return
      }
      aim.current = { ...target, phi }
      setScale(target.scale)
      const started = performance.now()
      const step = (now: number) => {
        const part = Math.min(1, Math.max(0, now - started) / 360)
        const eased = 1 - (1 - part) ** 3
        view.current = {
          phi: from.phi + (phi - from.phi) * eased,
          theta: from.theta + (target.theta - from.theta) * eased,
          scale: from.scale * (target.scale / from.scale) ** eased,
        }
        schedule()
        if (part < 1) moving.current = requestAnimationFrame(step)
      }
      moving.current = requestAnimationFrame(step)
    },
    [schedule, settle, still],
  )
  const zoom = useCallback((by: number) => go({ scale: clampScale(aim.current.scale * by, size) }), [go, size])
  /** 跟着手缩放，不慢慢来。 */
  const pinch = useCallback(
    (by: number, size: Size) => settle({ ...view.current, scale: clampScale(view.current.scale * by, size) }),
    [settle],
  )
  const reset = () => go(homeView(places, size))

  // 画布自己建、自己拆：cobe 会在画布外面另套一层，交给 React 的话它就找不到原来的位置了。
  useEffect(() => {
    const parent = host.current
    if (parent === null) return undefined
    const canvas = document.createElement('canvas')
    canvas.style.cssText = 'display:block;width:100%;height:100%'
    parent.append(canvas)
    const look = LOOKS[theme]
    const created = createGlobe(canvas, {
      ...look,
      width: scene.current.size.width,
      height: scene.current.size.height,
      devicePixelRatio: Math.min(2, window.devicePixelRatio || 1),
      phi: view.current.phi,
      theta: view.current.theta,
      scale: view.current.scale,
      mapSamples: 24_000,
      markerColor: look.baseColor,
      markerElevation: 0,
      arcWidth: 0.45,
      arcHeight: 0.28,
      markers: [],
      arcs: [],
    })
    globe.current = created
    return () => {
      globe.current = null
      created.destroy()
      parent.replaceChildren()
    }
  }, [theme])

  const names = useMemo(
    () =>
      new Map(
        clusters.map((cluster) => [
          cluster.id,
          {
            text: clusterName(cluster, locale),
            badge: cluster.places.length > 1 ? String(cluster.places.length) : null,
          },
        ]),
      ),
    [clusters, locale],
  )

  useEffect(() => {
    scene.current = {
      clusters,
      size,
      names: new Map([...names].map(([id, name]) => [id, tagWidth(name.text, name.badge)])),
      card,
    }
    schedule()
  }, [clusters, size, names, card, schedule])

  // 弧线：停在一个点上（或者点开了它）时只亮它的，别的淡下去，淡的先画、亮的盖在上面；淡的和亮的里面各自照原来的先后。
  useEffect(() => {
    const at = new Map(clusters.map((cluster) => [cluster.id, cluster]))
    const lit = (arc: Arc) => active === null || arc.source === active || arc.target === active
    const arcs = [...links.arcs.filter((arc) => !lit(arc)), ...links.arcs.filter(lit)].flatMap((arc) => {
      const [from, to] = [at.get(arc.source), at.get(arc.target)]
      if (from === undefined || to === undefined) return []
      const color = lit(arc) ? arcColor(arc.kind, colors) : mix(arcColor(arc.kind, colors), FADE[theme], 0.82)
      return dashesOf(arc.kind).map((progress) => ({
        from: [from.lat, from.lon] as [number, number],
        to: [to.lat, to.lon] as [number, number],
        color,
        progress,
      }))
    })
    globe.current?.update({ arcs })
    // theme 变了是换了一个球，弧线要重新给它。
  }, [links, clusters, active, colors, theme])

  useEffect(
    () => () => {
      cancelAnimationFrame(frame.current)
      cancelAnimationFrame(moving.current)
      frame.current = 0
    },
    [],
  )

  // 画布的大小变了（转了屏幕、多出右边那一栏）：球跟着画布缩放，转到哪里不变。
  const fitted = useRef(size)
  useEffect(() => {
    const before = fitted.current
    fitted.current = size
    if (before.width === size.width && before.height === size.height) return
    settle({ ...aim.current, scale: refit(aim.current.scale, before, size) })
  }, [size, settle])

  // 拖动和双指缩放。
  const fingers = useRef(new Map<number, { x: number; y: number }>())
  const travelled = useRef(0)
  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.target instanceof Element && event.target.closest('button, [data-globe-card]') !== null) return
    if (event.button !== 0) return
    settle(view.current)
    event.currentTarget.setPointerCapture(event.pointerId)
    fingers.current.set(event.pointerId, { x: event.clientX, y: event.clientY })
    travelled.current = 0
  }
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    // 松手的事件没有收到（在别的窗口里松的、弹出了菜单）：没有按着就不算在拖。
    if (event.buttons === 0) fingers.current.delete(event.pointerId)
    const last = fingers.current.get(event.pointerId)
    if (last === undefined) return
    const next = { x: event.clientX, y: event.clientY }
    const others = [...fingers.current].filter(([id]) => id !== event.pointerId).map(([, at]) => at)
    const [other] = others
    travelled.current += Math.hypot(next.x - last.x, next.y - last.y)
    if (other === undefined) {
      settle(dragged(view.current, next.x - last.x, next.y - last.y, size))
    } else {
      const before = Math.hypot(last.x - other.x, last.y - other.y)
      const after = Math.hypot(next.x - other.x, next.y - other.y)
      if (before > 0) pinch(after / before, size)
    }
    fingers.current.set(event.pointerId, next)
  }
  const onPointerUp = (event: PointerEvent<HTMLDivElement>) => {
    // 没有拖、只是点了一下空的地方：收起点开的那张卡片。
    if (fingers.current.delete(event.pointerId) && travelled.current < 4) setOpened(null)
  }

  // React 的滚轮事件拦不住页面缩放（它是被动的），自己挂。只管按着 Ctrl 的：触控板的双指捏合也是这样报的。
  useEffect(() => {
    const element = host.current?.parentElement
    if (element === null || element === undefined) return undefined
    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey && !event.metaKey) return
      event.preventDefault()
      pinch(Math.exp(-event.deltaY / 200), scene.current.size)
    }
    element.addEventListener('wheel', onWheel, { passive: false })
    return () => element.removeEventListener('wheel', onWheel)
  }, [pinch])

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape') setOpened(null)
    // 带着 Ctrl、Cmd、Alt 的是浏览器的快捷键（缩放页面、后退）。
    if (event.target !== event.currentTarget || event.ctrlKey || event.metaKey || event.altKey) return
    const step = 60
    const moves: Partial<Record<string, [number, number]>> = {
      ArrowLeft: [step, 0],
      ArrowRight: [-step, 0],
      ArrowUp: [0, step],
      ArrowDown: [0, -step],
    }
    const move = moves[event.key]
    if (move !== undefined) go(dragged(aim.current, move[0], move[1], size))
    else if (event.key === '+' || event.key === '=') zoom(ZOOM_STEP)
    else if (event.key === '-') zoom(1 / ZOOM_STEP)
    else if (event.key === '0') reset()
    else return
    event.preventDefault()
  }

  return (
    <div
      role="group"
      aria-label={w.label}
      tabIndex={0}
      onKeyDown={onKeyDown}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      className="absolute inset-0 cursor-grab touch-pan-y overflow-hidden rounded-lg select-none active:cursor-grabbing"
    >
      <div ref={host} className="absolute inset-0" aria-hidden />
      {clusters.map((cluster) => {
        const name = names.get(cluster.id)
        const online = cluster.places.filter((place) => place.node.online).length
        const picked = cluster.places.some((place) =>
          shape.points.some((p) => p.node.id === place.node.id && p.picked !== null),
        )
        return (
          <button
            key={cluster.id}
            ref={(element) => {
              if (element === null) markers.current.delete(cluster.id)
              else markers.current.set(cluster.id, element)
            }}
            type="button"
            style={{ visibility: 'hidden' }}
            aria-expanded={card?.id === cluster.id}
            aria-label={w.clusterLabel({ name: name?.text ?? '', total: cluster.places.length, online })}
            onMouseEnter={() => setHover(cluster.id)}
            onMouseLeave={() => setHover(null)}
            // 只管用键盘移过来的：点过的按钮一直有焦点，从别的窗口切回来时又会报一次。
            onFocus={(event) => {
              if (event.currentTarget.matches(':focus-visible')) setHover(cluster.id)
            }}
            onBlur={() => setHover(null)}
            onClick={() => setOpened(card?.id === cluster.id ? null : cluster.id)}
            className={cn(
              'group absolute -top-3 -left-3 size-6 cursor-pointer rounded-full transition-opacity hover:z-10 focus-visible:z-10',
              active !== null && active !== cluster.id && 'opacity-60',
            )}
          >
            <span
              className={cn(
                'absolute inset-1.5 rounded-full ring-2 ring-card',
                online > 0 ? 'bg-ok-dot' : 'bg-idle-dot',
                picked && 'outline-2 outline-offset-2 outline-primary',
              )}
            />
            {/* 名字在点的右边或者左边；两边都压着别的时不写，停在点上才出来。 */}
            <span
              className={cn(
                'absolute top-1/2 flex -translate-y-1/2 items-center gap-1.5 rounded-full border bg-card/90 py-0.5 text-[11px] leading-4 font-medium whitespace-nowrap',
                'group-data-[side=left]:right-6 group-data-[side=right]:left-6 group-data-[side=hidden]:left-6 group-data-[side=hidden]:invisible group-data-[side=hidden]:group-hover:visible group-data-[side=hidden]:group-focus-visible:visible',
                name?.badge == null ? 'px-2' : 'pr-0.5 pl-2',
                online === 0 && 'text-muted-foreground',
              )}
            >
              {name?.text}
              {name?.badge == null ? null : (
                <span
                  className={cn(
                    'grid h-4 min-w-4 place-items-center rounded-full px-1 text-[10px] font-semibold tabular',
                    online > 0 ? 'bg-ok-soft text-ok' : 'bg-muted text-muted-foreground',
                  )}
                >
                  {name.badge}
                </span>
              )}
            </span>
          </button>
        )
      })}
      {card !== null ? (
        <ClusterCard
          ref={cardRef}
          cluster={card}
          title={names.get(card.id)?.text ?? ''}
          inside={links.inside.get(card.id) ?? null}
          routes={routesOf(card, links.bundles, (id) => names.get(id)?.text ?? '')}
          picked={new Map(shape.points.map((point) => [point.node.id, point.picked]))}
          onPick={onPick}
          onClose={() => setOpened(null)}
          onLook={split === null ? null : () => go({ ...facing(card), scale: split })}
        />
      ) : null}
      <div className="absolute top-3.5 left-3.5 flex flex-col overflow-hidden rounded-md bg-card shadow-[0_0_0_1px_var(--border)]">
        <GlobeButton label={w.zoomIn} onClick={() => zoom(ZOOM_STEP)}>
          <Plus aria-hidden />
        </GlobeButton>
        <GlobeButton label={w.zoomOut} onClick={() => zoom(1 / ZOOM_STEP)}>
          <Minus aria-hidden />
        </GlobeButton>
        <GlobeButton label={w.reset} onClick={reset}>
          <Maximize aria-hidden />
        </GlobeButton>
      </div>
      {lost.length > 0 ? (
        <p className="absolute right-3.5 bottom-3 left-3.5 text-right text-xs text-muted-foreground">
          {w.lost({ names: formatList(lost) })}
        </p>
      ) : null}
    </div>
  )
}

function GlobeButton({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className="grid size-7 cursor-pointer place-items-center border-b last:border-b-0 hover:bg-muted [&>svg]:size-3.5"
    >
      {children}
    </button>
  )
}

/** 卡片放在点的旁边，不出画布。 */
function placeCard(element: HTMLElement, spot: { x: number; y: number; visible: boolean }, size: Size) {
  const [width, height] = [element.offsetWidth, element.offsetHeight]
  const right = spot.x + 20
  const x = right + width <= size.width - 8 ? right : Math.max(8, spot.x - 20 - width)
  const y = Math.max(8, Math.min(size.height - height - 8, spot.y - 24))
  element.style.transform = `translate(${x}px, ${y}px)`
  element.style.visibility = spot.visible ? 'visible' : 'hidden'
}

/** 从一个点到别的点的线，多的在前。 */
function routesOf(cluster: Cluster, bundles: readonly Bundle[], nameOf: (id: string) => string) {
  return bundles
    .filter((bundle) => bundle.source === cluster.id || bundle.target === cluster.id)
    .map((bundle) => ({ bundle, to: nameOf(bundle.source === cluster.id ? bundle.target : bundle.source) }))
    .sort((a, b) => b.bundle.pairs.length - a.bundle.pairs.length || a.to.localeCompare(b.to))
}

/** 这个点里面、或者到另一个点的节点对：左边是哪里、右边是延迟，下面一行写各是几对。名字占得下整行，几对的那一行可以折。 */
function SummaryRow({ title, summary }: { title: string; summary: Summary }) {
  const { direct, relayed, unreachable } = summary
  return (
    <div>
      <div className="flex items-baseline gap-3">
        <dt className="min-w-0 flex-1 truncate">{title}</dt>
        <dd className="shrink-0 tabular">{summary.rtt === null ? null : t.routes.rtt({ ms: summary.rtt })}</dd>
      </div>
      <dd className="text-[11px] text-muted-foreground tabular">
        {direct + relayed > 0 ? g.bundleKinds({ direct, relayed }) : null}
        {unreachable > 0 ? (
          <span className="text-danger">
            {direct + relayed > 0 ? ' · ' : null}
            {g.bundleUnreachable({ n: unreachable })}
          </span>
        ) : null}
        {direct + relayed + unreachable === 0 ? t.routes.stale : null}
      </dd>
    </div>
  )
}

/** 点开一个点：里面的节点（点一下选成 A 或 B），和里面、到别处的节点对各是什么样。 */
function ClusterCard({
  ref,
  cluster,
  title,
  inside,
  routes,
  picked,
  onPick,
  onClose,
  onLook,
}: {
  ref: React.Ref<HTMLDivElement>
  cluster: Cluster
  title: string
  inside: Summary | null
  routes: { bundle: Bundle; to: string }[]
  picked: ReadonlyMap<NodeId, 'a' | 'b' | null>
  onPick: (node: NodeId) => void
  onClose: () => void
  /** 放大到里面的节点分得开；放到最大也分不开时没有。 */
  onLook: (() => void) | null
}) {
  return (
    <div
      ref={ref}
      data-globe-card
      data-testid="globe-card"
      style={{ visibility: 'hidden' }}
      className="absolute top-0 left-0 z-20 flex max-h-[min(26rem,calc(100%-1rem))] w-64 cursor-default flex-col rounded-xl bg-popover text-popover-foreground shadow-pop select-text"
    >
      <div className="flex items-center gap-2 border-b py-2 pr-2 pl-3.5">
        <span className="min-w-0 flex-1 truncate text-[13px] font-semibold">{title}</span>
        <button
          type="button"
          aria-label={w.close}
          onClick={onClose}
          className="grid size-6 cursor-pointer place-items-center rounded-md text-muted-foreground hover:bg-muted"
        >
          <X className="size-3.5" aria-hidden />
        </button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
        <ul>
          {cluster.places.map((place) => {
            const mark = picked.get(place.node.id) ?? null
            return (
              <li key={place.node.id}>
                <button
                  type="button"
                  onClick={() => onPick(place.node.id)}
                  className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-muted"
                >
                  <OnlineDot online={place.node.online} />
                  <Flag code={place.country} />
                  <span className="min-w-0 flex-1 truncate text-[13px] font-medium">{place.node.name}</span>
                  {mark === null ? (
                    <span className="font-mono text-[11px] text-muted-foreground">{place.node.virtual_ip}</span>
                  ) : (
                    <span className="grid size-5 place-items-center rounded-full bg-primary text-[11px] font-semibold text-primary-foreground">
                      {mark.toUpperCase()}
                    </span>
                  )}
                </button>
              </li>
            )
          })}
        </ul>
        {inside !== null || routes.length > 0 ? (
          <dl className="mt-1.5 space-y-1.5 border-t px-2 pt-2 pb-1 text-xs">
            {inside !== null ? <SummaryRow title={w.inside} summary={inside} /> : null}
            {routes.map(({ bundle, to }) => (
              <SummaryRow key={bundle.id} title={to} summary={bundle.summary} />
            ))}
          </dl>
        ) : null}
      </div>
      {onLook !== null ? (
        <button
          type="button"
          onClick={onLook}
          className="cursor-pointer rounded-b-xl border-t px-3.5 py-2 text-left text-xs font-medium text-primary hover:bg-muted"
        >
          {w.zoomHere}
        </button>
      ) : null}
    </div>
  )
}

import { useSyncExternalStore } from 'react'

import { readStored, writeStored } from '@/lib/storage'

import { catalog, FALLBACK, type Locale } from './catalog'
import { type Messages } from './messages'

export { lookup } from './catalog'
export type { Locale, Messages }

/**
 * 界面上的文字都在 `src/i18n/locales/` 下面，一种语言一个 Fluent 文件（`<BCP 47 标记>.ftl`），组件里不直接写界面文字。
 * 以 `zh-CN.ftl` 为准，`t` 的类型由它生成（`messages.ts`，改了键或变量之后运行 `pnpm i18n`）。
 *
 * 加一种语言：照着 `zh-CN.ftl` 写一个文件放进去，重新构建。语言菜单里的名字是文件里的 `language-name`。
 */
const FILES = import.meta.glob<string>('./locales/*.ftl', { query: '?raw', import: 'default', eager: true })

/** 记在浏览器里的选择（`localStorage` 的 `i3t.locale`）。 */
const STORAGE_KEY = 'locale'

const CATALOG = catalog(FILES, {
  warn: import.meta.env.DEV ? (locale, errors) => console.warn(`${locale}：`, ...errors) : undefined,
})

/** 每种语言：代码和它用自己的文字写的名字。 */
export const LOCALES = CATALOG.locales

const isLocale = (value: unknown): value is Locale => LOCALES.some((locale) => locale.code === value)

/** 一种语言的全部文字，新建的一份，换语言时不跟着变。测试里要对照某种语言的文字时用。 */
export function messagesIn(code: Locale): Messages {
  return CATALOG.messages(code)
}

/**
 * 按浏览器的语言偏好（`navigator.languages`，先想要的在前）挑一种有的语言：先找完全一样的，
 * 再只比主语言（`zh-TW`、`zh-HK` 也用简体中文，`en-GB` 用英文）。都没有时用英文。
 */
export function matchLocale(preferred: readonly string[]): Locale {
  for (const wanted of preferred) {
    const lower = wanted.toLowerCase()
    const exact = LOCALES.find((locale) => locale.code.toLowerCase() === lower)
    if (exact !== undefined) return exact.code
    const language = lower.split('-')[0]
    const sameLanguage = LOCALES.find((locale) => locale.code.toLowerCase().split('-')[0] === language)
    if (sameLanguage !== undefined) return sameLanguage.code
  }
  return FALLBACK
}

/** 第一次打开时用哪种语言：记住的选择优先，其次是浏览器的偏好。 */
export function initialLocale(): Locale {
  const stored = readStored<Locale | null>(STORAGE_KEY, null, isLocale)
  if (stored !== null) return stored
  return matchLocale(typeof navigator === 'undefined' ? [] : navigator.languages)
}

type Tree = Record<string, unknown>

const isTree = (value: unknown): value is Tree => typeof value === 'object' && value !== null && !Array.isArray(value)

/**
 * 把一种语言的文字逐项写进 `target`，不换掉里面的对象。模块里常有 `const d = t.nodes.detail` 这样的简写，
 * 它们拿着的是 `t` 里面的对象；就地改写，这些简写换了语言之后读到的也是新的文字。
 */
function copyInto(target: Tree, source: Tree): void {
  for (const key of Object.keys(target)) {
    if (!(key in source)) Reflect.deleteProperty(target, key)
  }
  for (const [key, value] of Object.entries(source)) {
    const existing = target[key]
    if (isTree(value)) {
      if (isTree(existing)) copyInto(existing, value)
      else {
        const fresh: Tree = {}
        copyInto(fresh, value)
        target[key] = fresh
      }
    } else {
      target[key] = value
    }
  }
}

let current: Locale = initialLocale()

/**
 * 现在这种语言的全部文字。换语言时就地改写（见 {@link copyInto}），所以在渲染时读它总是对的；
 * 不要在模块加载时就把里面的一句话取出来存着，那样换了语言也不会变（`live.test.ts` 检查这一点）。
 */
export const t: Messages = (() => {
  const live: Tree = {}
  copyInto(live, CATALOG.messages(current) as unknown as Tree)
  return live as unknown as Messages
})()

const listeners = new Set<() => void>()

function applyDocument(): void {
  if (typeof document !== 'undefined') document.documentElement.lang = current
}
applyDocument()

/** 现在的语言。 */
export function getLocale(): Locale {
  return current
}

/**
 * 换一种语言：就地改写 {@link t}、改 `<html lang>`，然后通知订阅的组件重新渲染，不刷新页面。
 * `remember` 为假时不记进浏览器（测试里固定语言用）。
 */
export function setLocale(code: Locale, { remember = true }: { remember?: boolean } = {}): void {
  if (remember) writeStored(STORAGE_KEY, code)
  if (code === current) return
  current = code
  copyInto(t as unknown as Tree, CATALOG.messages(code) as unknown as Tree)
  applyDocument()
  for (const listener of listeners) listener()
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

/**
 * 订阅语言。应用的根组件用它：换语言时根组件重新渲染，路由下面的每个页面跟着重新渲染，
 * 状态（填了一半的表单、展开的行）都留着。自己缓存了文字的地方（`useMemo`、画图的库的节点）
 * 把它放进依赖里。
 */
export function useLocale(): Locale {
  return useSyncExternalStore(subscribe, getLocale)
}

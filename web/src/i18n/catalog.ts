import {
  FluentBundle,
  type FluentFunction,
  FluentNumber,
  FluentResource,
  type FluentVariable,
  type Message,
} from '@fluent/bundle'

import { type Arg, type Messages, PARAMETERIZED } from './messages'

/**
 * 由 `.ftl` 文件建出各语言的文字（{@link catalog}）。不碰浏览器、不用 Vite 的东西：页面（`index.ts`）和
 * Playwright 的测试（`e2e/i18n.ts`）都用它，各自把文件读进来。
 */

/** 以它为准的语言：别的语言的键和它一样，语言菜单里排第一。 */
export const REFERENCE = 'zh-CN'

/** 浏览器想要的语言一个也没有时用英文；某种语言万一缺了一条，也用英文的。 */
export const FALLBACK = 'en'

/** 语言的代码，同时也是 `<html lang>` 和 `Intl` 用的 BCP 47 标记。 */
export type Locale = string

/**
 * 一个数照原样写（和模板字符串里的 `${n}` 一样，不分千位），同时仍是 Fluent 的数，能按单复数选。
 * 要按语言写的（分千位）在消息里写 `NUMBER($n)`。
 */
class PlainNumber extends FluentNumber {
  override toString(): string {
    return String(this.value)
  }
}

/** 消息里能用的函数，各语言都有。 */
const FUNCTIONS: Record<string, FluentFunction> = {
  /**
   * 跟在冒号后面的短语不大写开头（英文："Proxy lan: port in use"）。第二个字母也是大写的缩写
   * （"UDP …"、"IPv6 only"）保持原样。
   */
  LOWER_FIRST: ([value]) => {
    if (typeof value !== 'string') return value ?? ''
    const second = value.charAt(1)
    return second !== second.toLowerCase() ? value : value.charAt(0).toLowerCase() + value.slice(1)
  },
}

export interface Catalog {
  /** 每种语言：代码和它用自己的文字写的名字（文件里的 `language-name`）。以它为准的语言在最前，别的按代码排。 */
  locales: readonly { code: Locale; name: string }[]
  /** 一种语言的全部文字：新建一份。没有这种语言时是英文的。 */
  messages: (code: Locale) => Messages
}

export interface CatalogOptions {
  /** 用到变量、要做成函数的消息。默认是 `messages.ts` 里由 `zh-CN.ftl` 生成的那一份。 */
  parameterized?: ReadonlySet<string>
  /** 消息写错了（用了没给的变量）时报给谁。Fluent 照样写出来，把错的那一处写成 `{$变量}`。 */
  warn?: (locale: Locale, errors: Error[]) => void
}

type Tree = Record<string, unknown>

/** 由一组文件（文件名 → 内容，文件名是 `<BCP 47 标记>.ftl`，前面可以有目录）建出全部语言。 */
export function catalog(
  files: Record<string, string>,
  { parameterized = PARAMETERIZED, warn }: CatalogOptions = {},
): Catalog {
  const bundles = new Map<Locale, FluentBundle>()
  let reference: FluentResource | undefined
  for (const [file, source] of Object.entries(files)) {
    const code = /([^/]+)\.ftl$/.exec(file)?.[1]
    if (code === undefined) continue
    const resource = new FluentResource(source)
    if (code === REFERENCE) reference = resource
    // 双向隔离符（U+2068、U+2069）不要：文字里会多出看不见的字符，复制出去、比对文字都出问题。
    const bundle = new FluentBundle(code, { functions: FUNCTIONS, useIsolating: false })
    bundle.addResource(resource)
    bundles.set(code, bundle)
  }
  const fallback = bundles.get(FALLBACK) ?? bundles.get(REFERENCE)
  if (reference === undefined || fallback === undefined) throw new Error(`没有 ${REFERENCE}.ftl`)
  // 以它为准的语言里的每条消息（term 的键以 `-` 开头，不是给代码用的）。
  const ids = reference.body.map((entry) => entry.id).filter((id) => !id.startsWith('-'))

  const say = (
    bundle: FluentBundle,
    pattern: NonNullable<Message['value']>,
    variables?: Record<string, FluentVariable>,
  ): string => {
    const errors: Error[] = []
    const said = bundle.formatPattern(pattern, variables, errors)
    if (errors.length > 0) warn?.(bundle.locales.join(), errors)
    return said
  }

  const format = (bundle: FluentBundle, id: string, args?: Record<string, Arg>): string => {
    const own = bundle.getMessage(id)
    const [owner, message] = own?.value != null ? [bundle, own] : [fallback, fallback.getMessage(id)]
    if (message?.value == null) return id
    const variables: Record<string, FluentVariable> = {}
    for (const [name, value] of Object.entries(args ?? {}))
      variables[name] = typeof value === 'number' ? new PlainNumber(value) : value
    return say(owner, message.value, variables)
  }

  const messages = (code: Locale): Messages => {
    const bundle = bundles.get(code) ?? fallback
    const tree: Tree = {}
    for (const id of ids) {
      const path = id.split('-')
      const leaf = path.pop() ?? id
      let node = tree
      for (const key of path) node = (node[key] ??= {}) as Tree
      node[leaf] = parameterized.has(id) ? (args: Record<string, Arg>) => format(bundle, id, args) : format(bundle, id)
    }
    return tree as unknown as Messages
  }

  const name = (code: Locale) => {
    const bundle = bundles.get(code)
    const message = bundle?.getMessage('language-name')
    return bundle !== undefined && message?.value != null ? say(bundle, message.value) : code
  }
  const codes = [...bundles.keys()].sort((a, b) => (a === REFERENCE ? -1 : b === REFERENCE ? 1 : a.localeCompare(b)))
  return { locales: codes.map((code) => ({ code, name: name(code) })), messages }
}

/**
 * 按数据里的键（`linux-x86_64`、`nodes:enroll`、`node.relay.enable`）查一张文字表：Fluent 的键里不能有的
 * `-`、`:`、`.` 写成了 `_`。查不到（比界面新的 controller 报来的键）时是 `undefined`，由调用的地方兜底。
 */
export function lookup(table: object, key: string): string | undefined {
  const value: unknown = (table as Record<string, unknown>)[key.replace(/[-:.]/g, '_')]
  return typeof value === 'string' ? value : undefined
}

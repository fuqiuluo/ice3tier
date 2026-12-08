import { parse, type VariableReference, Visitor } from '@fluent/syntax'

/**
 * 读 `.ftl` 文件：每条消息的键和它用到的变量；`messages.ts` 由 `zh-CN.ftl` 生成（{@link generate}）。
 * 只在开发和测试时用，不进页面的代码。
 */

/** 一个文件里写错的地方（解析不了的条目）。 */
export function errorsOf(source: string): string[] {
  return parse(source, { withSpans: true })
    .body.filter((entry) => entry.type === 'Junk')
    .map((junk) => `${junk.annotations.map((a) => a.message).join('；')}：${junk.content.trim().slice(0, 80)}`)
}

/** 一个文件里的每条消息，按出现的顺序，和它用到的变量（排好序）。 */
export function messagesOf(source: string): Map<string, string[]> {
  const messages = new Map<string, string[]>()
  for (const entry of parse(source, { withSpans: false }).body) {
    if (entry.type !== 'Message') continue
    const id = entry.id.name
    if (messages.has(id)) throw new Error(`${id} 写了两遍`)
    const used = new Variables()
    used.visit(entry)
    messages.set(id, [...used.found].sort())
  }
  return messages
}

/** 消息里用到的变量：值、属性、选择表达式的每一支、函数和 term 的参数里的都算。 */
class Variables extends Visitor {
  found = new Set<string>()

  override visitVariableReference(node: VariableReference): void {
    this.found.add(node.id.name)
  }
}

const IDENTIFIER = /^[A-Za-z_$][\w$]*$/

interface Node {
  [key: string]: Node | string[]
}

/** 由 `zh-CN.ftl` 写出 `messages.ts`：`t` 的类型（键按 `-` 分成路径），和哪些消息用到变量。 */
export function generate(source: string): string {
  const messages = messagesOf(source)
  const root: Node = {}
  for (const [id, used] of messages) {
    const path = id.split('-')
    let node = root
    for (const [index, key] of path.entries()) {
      const last = index === path.length - 1
      const existing = node[key]
      if (last) {
        if (existing !== undefined) throw new Error(`${id} 和别的键冲突：它也是别的键的前一段`)
        node[key] = used
      } else {
        if (Array.isArray(existing))
          throw new Error(`${id} 和别的键冲突：${path.slice(0, index + 1).join('-')} 是一条消息`)
        node = existing ?? (node[key] = {})
      }
    }
  }
  const field = (key: string) => (IDENTIFIER.test(key) ? key : `'${key}'`)
  const write = (node: Node, indent: string): string[] =>
    Object.entries(node).flatMap(([key, value]) => {
      if (!Array.isArray(value)) return [`${indent}${field(key)}: {`, ...write(value, `${indent}  `), `${indent}}`]
      if (value.length === 0) return [`${indent}${field(key)}: string`]
      return [`${indent}${field(key)}: (args: { ${value.map((name) => `${field(name)}: Arg`).join('; ')} }) => string`]
    })
  const parameterized = [...messages].filter(([, used]) => used.length > 0).map(([id]) => `  '${id}',`)
  return [
    '// 由 `pnpm i18n` 从 locales/zh-CN.ftl 生成，不要手改。`locales.test.ts` 检查它和 zh-CN.ftl 对得上。',
    '',
    '/** 消息里一个变量的值：字符串原样写进去，数照 `${n}` 那样写（不分千位），也能按单复数选。 */',
    'export type Arg = string | number',
    '',
    '/** 全部界面文字的形状：`zh-CN.ftl` 的键按 `-` 分成路径。用到变量的消息是函数，变量按名字给。 */',
    'export interface Messages {',
    ...write(root, '  '),
    '}',
    '',
    '/** 用到变量的消息：运行时把它们做成函数。 */',
    'export const PARAMETERIZED: ReadonlySet<string> = new Set([',
    ...parameterized,
    '])',
    '',
  ].join('\n')
}

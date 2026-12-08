import { describe, expect, it } from 'vitest'

import { errorsOf, generate, messagesOf } from './generate'
import { catalog } from './catalog'

/**
 * 翻译文件本身：原来由编译器查的（少一个键、多一个键、参数对不上），改由这里查。代码里用到的键都在不在由
 * `messages.ts` 的类型管，它由 `zh-CN.ftl` 生成；这里也查它是不是最新的。
 */
const FILES = import.meta.glob<string>('./locales/*.ftl', { query: '?raw', import: 'default', eager: true })
const codeOf = (file: string) => /([^/]+)\.ftl$/.exec(file)?.[1] ?? file
const SOURCES = new Map(Object.entries(FILES).map(([file, source]) => [codeOf(file), source]))
const ZH_CN = SOURCES.get('zh-CN') ?? ''

describe('翻译文件', () => {
  it('至少有简体中文和英文', () => {
    expect([...SOURCES.keys()]).toEqual(expect.arrayContaining(['zh-CN', 'en']))
  })

  for (const [code, source] of SOURCES) {
    it(`${code}：每一条都解析得了，没有重复的键`, () => {
      expect(errorsOf(source)).toEqual([])
      expect(() => messagesOf(source)).not.toThrow()
    })

    it(`${code}：键和简体中文的一样，变量不比简体中文那条多`, () => {
      const reference = messagesOf(ZH_CN)
      const mine = messagesOf(source)
      expect([...mine.keys()].filter((id) => !reference.has(id))).toEqual([])
      expect([...reference.keys()].filter((id) => !mine.has(id))).toEqual([])
      const extra = [...mine].flatMap(([id, used]) =>
        used.filter((name) => !(reference.get(id) ?? []).includes(name)).map((name) => `${id}: $${name}`),
      )
      expect(extra).toEqual([])
    })
  }

  it('messages.ts 是由 zh-CN.ftl 生成的最新的那份（不是的话运行 pnpm i18n）', async () => {
    await expect(generate(ZH_CN)).toMatchFileSnapshot('./messages.ts')
  })
})

describe('写出来的文字', () => {
  const small = catalog(
    {
      './locales/zh-CN.ftl': 'language-name = 简体中文\na = 甲\nb = 乙 { $n }\nc-d = 丙 { $port }\n',
      './locales/en.ftl':
        'language-name = English\na = A\nb = { $n ->\n    [one] one B\n   *[other] { $n } Bs\n}\nc-d = C { $port }\n',
      './locales/ja.ftl': 'language-name = 日本語\na = あ\n',
    },
    { parameterized: new Set(['b', 'c-d']) },
  )

  it('某种语言缺了一条时用英文的', () => {
    const ja = small.messages('ja') as unknown as { a: string; b: (args: { n: number }) => string }
    expect(ja.a).toBe('あ')
    expect(ja.b({ n: 1 })).toBe('one B')
  })

  it('数照原样写，不分千位，也能按单复数选', () => {
    const en = small.messages('en') as unknown as {
      b: (args: { n: number }) => string
      c: { d: (args: { port: number }) => string }
    }
    expect(en.c.d({ port: 20330 })).toBe('C 20330')
    expect(en.b({ n: 1 })).toBe('one B')
    expect(en.b({ n: 1234.5 })).toBe('1234.5 Bs')
  })

  it('变量两边没有双向隔离符', () => {
    const zh = small.messages('zh-CN') as unknown as { b: (args: { n: string }) => string }
    expect(zh.b({ n: 'x' })).toBe('乙 x')
  })

  it('语言菜单：以简体中文为准排第一，名字用各自的文字写', () => {
    expect(small.locales).toEqual([
      { code: 'zh-CN', name: '简体中文' },
      { code: 'en', name: 'English' },
      { code: 'ja', name: '日本語' },
    ])
  })
})

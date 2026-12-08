import { describe, expect, it } from 'vitest'

import { formatBytes, formatList, formatNumber } from '@/lib/format'
import { formatDuration, formatFullTime, formatRelative, formatUtcDay } from '@/lib/time'

import { messagesOf } from './generate'
import { getLocale, initialLocale, LOCALES, matchLocale, messagesIn, setLocale, t } from './index'

const ZH_CN = import.meta.glob<string>('./locales/zh-CN.ftl', { query: '?raw', import: 'default', eager: true })
const MESSAGES = messagesOf(Object.values(ZH_CN)[0] ?? '')

/**
 * 一种语言的每一句话：键、写出来的话。用到变量的消息每个变量都给 2：数是 2，写进句子里是"2"。
 * 只是为了看每条消息都写得出一句话。
 */
function sentences(code: string): [string, string][] {
  const messages = messagesIn(code) as unknown as Record<string, unknown>
  return [...MESSAGES].map(([id, used]) => {
    const value = id.split('-').reduce<unknown>((node, key) => (node as Record<string, unknown>)[key], messages)
    const said =
      typeof value === 'function'
        ? (value as (args: Record<string, number>) => string)(Object.fromEntries(used.map((name) => [name, 2])))
        : value
    return [id, String(said)]
  })
}

const HAN = /\p{Script=Han}/u

describe('每种语言的文字', () => {
  for (const locale of LOCALES) {
    it(`${locale.code}：没有空的，每条都写得出一句话，没有漏给的变量`, () => {
      const bad = sentences(locale.code).filter(([, said]) => said.trim() === '' || said.includes('{$'))
      expect(bad).toEqual([])
    })
  }

  it('英文里没有中文', () => {
    const chinese = sentences('en').filter(([, said]) => HAN.test(said))
    expect(chinese).toEqual([])
  })

  it('日文里没有中文的逗号，也没有只有简体中文才用的字（多半是漏翻）', () => {
    const SIMPLIFIED =
      /[，这们个设删节络组码时发无为从应页认证务网选显运输开关连换处测试题错误请达过还么样产备执线签让该项对级览启动态终]/
    expect(sentences('ja').filter(([, said]) => SIMPLIFIED.test(said))).toEqual([])
  })

  it('英文：冒号后面的状态短语不大写开头，缩写不动', () => {
    const en = messagesIn('en')
    expect(en.overview.proxyBroken({ name: 'lan', state: en.proxies.status.port_in_use })).toBe(
      'Proxy lan: port in use',
    )
    expect(en.overview.forwardBlocked({ name: 'web', state: en.forwards.status.targetOffline })).toMatch(
      /^Port forward web: target /,
    )
    expect(en.overview.proxyBroken({ name: 'lan', state: 'UDP blocked' })).toBe('Proxy lan: UDP blocked')
  })

  it('每种语言用它自己的文字写名字，简体中文在最前', () => {
    expect(LOCALES.map((locale) => locale.name)).toEqual(['简体中文', 'English', '日本語'])
  })
})

describe('第一次打开时的语言', () => {
  it('按浏览器的偏好挑第一种有的语言', () => {
    expect(matchLocale(['zh-CN', 'en'])).toBe('zh-CN')
    expect(matchLocale(['en-US', 'zh-CN'])).toBe('en')
    expect(matchLocale(['fr-FR', 'zh-TW'])).toBe('zh-CN')
    expect(matchLocale(['EN-gb'])).toBe('en')
    expect(matchLocale(['ja-JP', 'en'])).toBe('ja')
    expect(matchLocale(['fr-FR', 'ja'])).toBe('ja')
  })

  it('一种也没有时用英文', () => {
    expect(matchLocale(['de-DE', 'ko'])).toBe('en')
    expect(matchLocale([])).toBe('en')
  })

  it('记住的选择优先于浏览器的偏好', () => {
    // jsdom 的浏览器偏好是 en-US。
    expect(initialLocale()).toBe('en')
    window.localStorage.setItem('i3t.locale', JSON.stringify('zh-CN'))
    expect(initialLocale()).toBe('zh-CN')
    window.localStorage.setItem('i3t.locale', JSON.stringify('xx'))
    expect(initialLocale()).toBe('en')
  })
})

describe('换语言', () => {
  it('就地改写目录：分区的简写跟着变', () => {
    const [en, zhCN] = [messagesIn('en'), messagesIn('zh-CN')]
    const detail = t.nodes.detail
    const signIn = t.signIn
    setLocale('en')
    expect(t.nodes.detail).toBe(detail)
    expect(signIn.submit).toBe(en.signIn.submit)
    expect(detail.tabRoutes).toBe(en.nodes.detail.tabRoutes)
    setLocale('zh-CN')
    expect(signIn.submit).toBe(zhCN.signIn.submit)
  })

  it('改 <html lang>，并记住选择', () => {
    setLocale('en')
    expect(getLocale()).toBe('en')
    expect(document.documentElement.lang).toBe('en')
    expect(window.localStorage.getItem('i3t.locale')).toBe('"en"')
    setLocale('zh-CN')
    expect(document.documentElement.lang).toBe('zh-CN')
    expect(window.localStorage.getItem('i3t.locale')).toBe('"zh-CN"')
  })

  it('remember 为假时不记', () => {
    setLocale('en', { remember: false })
    expect(window.localStorage.getItem('i3t.locale')).toBeNull()
  })
})

describe('数、字节、时间按语言写', () => {
  const NOW = Date.UTC(2026, 10, 16, 8, 0, 0) / 1000

  it('数和字节数', () => {
    setLocale('en', { remember: false })
    expect(formatNumber(1234.5, 1)).toBe('1,234.5')
    expect(formatBytes(1536)).toBe('1.5 KB')
    expect(formatBytes(5 * 1024 ** 3)).toBe('5.0 GB')
    setLocale('zh-CN', { remember: false })
    expect(formatBytes(1536)).toBe('1.5 KB')
  })

  it('相对时间和时长', () => {
    setLocale('en', { remember: false })
    expect(formatRelative(NOW - 180, NOW)).toBe('3 min ago')
    expect(formatRelative(NOW - 3600, NOW)).toBe('1 hour ago')
    expect(formatRelative(NOW - 3 * 86400, NOW)).toBe('3 days ago')
    expect(formatDuration(7200)).toBe('2 hours')
    setLocale('zh-CN', { remember: false })
    expect(formatRelative(NOW - 180, NOW)).toBe('3 分钟前')
    expect(formatDuration(7200)).toBe('2 小时')
  })

  it('日期', () => {
    setLocale('en', { remember: false })
    expect(formatUtcDay(Date.UTC(2026, 11, 1) / 1000)).toBe('Dec 1')
    // 时刻按机器的时区写，只看日期的写法。
    expect(formatFullTime(NOW)).toMatch(/^11\/1\d\/2026, /)
    setLocale('zh-CN', { remember: false })
    expect(formatUtcDay(Date.UTC(2026, 11, 1) / 1000)).toBe('12月1日')
    expect(formatFullTime(NOW)).toMatch(/^2026\/11\/1\d /)
  })

  it('并列的名字', () => {
    setLocale('en', { remember: false })
    expect(formatList(['a', 'b', 'c'])).toBe('a, b, c')
    setLocale('zh-CN', { remember: false })
    expect(formatList(['a', 'b', 'c'])).toBe('a、b、c')
  })
})

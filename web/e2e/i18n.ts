import { readdirSync, readFileSync } from 'node:fs'

import { catalog } from '../src/i18n/catalog'

/**
 * 界面上的文字，测试里按它找按钮、标题，不在测试里抄。页面用 Vite 把 `src/i18n/locales/` 下的文件收进来，
 * 这里在 Node 里直接读同一批文件。
 */
const DIR = new URL('../src/i18n/locales/', import.meta.url)
const FILES = Object.fromEntries(
  readdirSync(DIR)
    .filter((file) => file.endsWith('.ftl'))
    .map((file) => [file, readFileSync(new URL(file, DIR), 'utf8')]),
)
const CATALOG = catalog(FILES)

export const zhCN = CATALOG.messages('zh-CN')
export const en = CATALOG.messages('en')

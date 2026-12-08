import { lookup, t } from '@/i18n'

/** 平台的名字：认识的写成"Linux x86_64""macOS（Apple 芯片）"，不认识的原样。 */
export function platformLabel(platform: string): string {
  if (platform === '') return '—'
  return lookup(t.addNode.platform, platform) ?? platform
}

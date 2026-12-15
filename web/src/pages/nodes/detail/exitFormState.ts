import { type ExitInput, type ExitSettings, type GroupId, type IpFamily, type ServiceClass } from '@/api/types'
import { t } from '@/i18n'
import { cidrContains, formatCidr, parseCidr, parseIpv4 } from '@/lib/cidr'
import { type ByteUnit, bytesToField } from '@/lib/format'
import {
  parseOptionalBytes,
  parseOptionalPositiveInt,
  parsePortList,
  parseResetDay,
  splitList,
  validateSocketAddr,
} from '@/lib/validate'

/** 出口设置的表单。节点详情页和出口页的"启用出口"对话框用的是同一个。 */
export interface ExitFormState {
  internetGroups: GroupId[]
  internetInterface: string
  internetSubnets: string
  internetDomains: string
  optimistic: boolean | null
  internetDns: string
  limitPorts: boolean
  ports: string
  lan: boolean
  upstream: string
  quota: string
  quotaUnit: ByteUnit
  /** 原来的配额（字节）。输入框里的数是换算过的，没改动时原样提交它，免得四舍五入改掉了配额。 */
  quotaOriginal: number | null
  resetDay: string
  family: IpFamily
  connects: string
  serviceClass: ServiceClass | null
}

export function exitFormFrom(settings: ExitSettings | null): ExitFormState {
  const quota = bytesToField(settings?.quota_bytes ?? null)
  return {
    // 第一次启用时端口不限；要限制再选"仅限"，自己填。
    internetGroups: settings?.internet_groups ?? [],
    internetInterface: settings?.internet_interface ?? '',
    internetSubnets: settings?.internet_subnets?.join(', ') ?? '',
    internetDomains: settings?.internet_domains?.join(', ') ?? '',
    optimistic: settings?.optimistic ?? null,
    internetDns: settings?.internet_dns ?? '',
    limitPorts: settings !== null && settings.ports !== null,
    ports: settings?.ports?.join(', ') ?? '',
    lan: settings?.lan ?? false,
    upstream: settings?.upstream_socks5 ?? '',
    quota: quota.value,
    quotaUnit: quota.unit,
    quotaOriginal: settings?.quota_bytes ?? null,
    resetDay: String(settings?.quota_reset_day ?? 1),
    family: settings?.family ?? 'any',
    connects: settings?.connects_per_minute?.toString() ?? '',
    serviceClass: settings?.class ?? null,
  }
}

export interface ExitFormProblems {
  internetSubnets: string | null
  internetDomains: string | null
  internetDns: string | null
  ports: string | null
  upstream: string | null
  quota: string | null
  resetDay: string | null
  connects: string | null
}

const privateRanges = ['10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16'].map(parseCidr)

function validSubnet(value: string): boolean {
  const subnet = parseCidr(value)
  return (
    subnet !== null &&
    formatCidr(subnet) === value &&
    privateRanges.some((range) => range && cidrContains(range, subnet))
  )
}

function validSuffix(value: string): boolean {
  const name = value.toLowerCase().replace(/\.$/, '')
  return (
    name.length <= 253 &&
    /[a-z]/.test(name) &&
    !/(^|\.)i3t$/.test(name) &&
    name.split('.').every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))
  )
}

export function exitFormProblems(state: ExitFormState): ExitFormProblems {
  return {
    internetSubnets: splitList(state.internetSubnets).every(validSubnet) ? null : t.nodes.detail.exitSubnetsInvalid,
    internetDomains: splitList(state.internetDomains).every(validSuffix) ? null : t.nodes.detail.exitDomainsInvalid,
    internetDns: state.internetDns.trim() !== '' && parseIpv4(state.internetDns) === null ? t.validate.ipFormat : null,
    ports: state.limitPorts ? parsePortList(state.ports).error : null,
    upstream: state.upstream.trim() === '' ? null : validateSocketAddr(state.upstream),
    quota: parseOptionalBytes(state.quota, state.quotaUnit).error,
    // 没有配额时账期无所谓，不拦着保存。
    resetDay: state.quota.trim() === '' ? null : parseResetDay(state.resetDay).error,
    connects: parseOptionalPositiveInt(state.connects).error,
  }
}

export function exitFormValid(state: ExitFormState): boolean {
  return Object.values(exitFormProblems(state)).every((problem) => problem === null)
}

/** 配额：输入框没动过时是原来的字节数，动过时按输入换算。 */
function quotaBytes(state: ExitFormState): number | null {
  const original = bytesToField(state.quotaOriginal)
  if (state.quota.trim() === original.value && state.quotaUnit === original.unit) return state.quotaOriginal
  return parseOptionalBytes(state.quota, state.quotaUnit).value
}

/** `PUT …/exit` 是整个替换：每一项都写上，不写的会回到默认值。 */
export function exitFormToInput(state: ExitFormState): ExitInput {
  const quota = quotaBytes(state)
  const subnets = splitList(state.internetSubnets)
  const domains = splitList(state.internetDomains)
  return {
    ...(state.optimistic === null ? {} : { optimistic: state.optimistic }),
    ...(state.internetInterface ? { internet_interface: state.internetInterface } : {}),
    ...(subnets.length ? { internet_subnets: subnets } : {}),
    ...(domains.length ? { internet_domains: domains } : {}),
    ...(state.internetDns.trim() ? { internet_dns: state.internetDns.trim() } : {}),
    ...(state.internetGroups.length ? { internet_groups: state.internetGroups } : {}),
    ports: state.limitPorts ? parsePortList(state.ports).ports : null,
    lan: state.lan,
    upstream_socks5: state.upstream.trim() === '' ? null : state.upstream.trim(),
    quota_bytes: quota,
    quota_reset_day: quota === null ? 1 : parseResetDay(state.resetDay).value,
    family: state.family,
    connects_per_minute: parseOptionalPositiveInt(state.connects).value,
    class: state.serviceClass,
  }
}

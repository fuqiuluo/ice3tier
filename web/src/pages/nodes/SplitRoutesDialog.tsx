import { useMutation, useQuery } from '@tanstack/react-query'
import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react'
import { useState } from 'react'

import { ApiError } from '@/api/client'
import { api } from '@/api/endpoints'
import { formFailure } from '@/api/formErrors'
import { q, useAction } from '@/api/queries'
import {
  type NetworkId,
  type Node,
  type SplitPreviewInput,
  type SplitRoute,
  type SplitRoutes,
  type SplitVersion,
} from '@/api/types'
import { useConfirm } from '@/components/confirm'
import { FormDialog } from '@/components/form-dialog'
import { NodeSelect } from '@/components/node'
import { Notice } from '@/components/notice'
import { ErrorState, SkeletonBlock } from '@/components/states'
import { Button } from '@/components/ui/button'
import { Field, FormError } from '@/components/ui/field'
import { Input, NativeSelect } from '@/components/ui/input'
import { t } from '@/i18n'

const s = t.exits.split
const MAX_RULES = 256

interface Scope {
  network: NetworkId
  nodes: readonly Node[]
}

function sameVersion(a: SplitVersion, b: SplitVersion | undefined) {
  return a.revision === b?.revision && a.etag === b.etag
}

// 节点列表会轮询。只比较来源和命中网关的选路信息，忽略上报时间、延迟等变化。
function nodeState(nodes: readonly Node[], id: Node['id'] | null) {
  const node = nodes.find((item) => item.id === id)
  if (!node) return null
  return JSON.stringify([
    node.key,
    node.name,
    node.online,
    node.netmap_version,
    node.groups.map((group) => group.id),
    node.exit !== null,
    node.exit?.internet_groups,
    node.exit?.internet_interface,
    node.declared.internet_gateway,
    node.declared.internet_managed,
  ])
}

interface PreviewProps extends Scope {
  table: SplitVersion
  refresh: () => Promise<unknown>
}

function Preview({ network, nodes, table, refresh }: PreviewProps) {
  const [node, setNode] = useState(nodes[0]?.id ?? null)
  const [via, setVia] = useState<SplitPreviewInput['via']>('vnet')
  const [target, setTarget] = useState('')
  const [application, setApplication] = useState('')
  const preview = useMutation({
    mutationFn: async (input: SplitPreviewInput) => {
      const result = await api.previewSplitRoutes(network, input)
      if (!sameVersion(result, table)) {
        await refresh()
        return null
      }
      // 使用发起查询时的节点列表。等待响应期间也可能刷新节点。
      return { result, source: nodeState(nodes, input.node), gateway: nodeState(nodes, result.gateway) }
    },
  })
  // 表或节点变化时让这次查询失效。网关重新上线后也不能恢复之前的命中结果。
  const answer = preview.data
  const [stale, setStale] = useState<{ answer: typeof answer; reason: string }>()
  if (preview.isSuccess && answer !== stale?.answer) {
    if (!answer || !sameVersion(answer.result, table)) {
      setStale({ answer, reason: s.previewChanged })
    } else if (answer.source !== nodeState(nodes, node) || answer.gateway !== nodeState(nodes, answer.result.gateway)) {
      setStale({ answer, reason: s.nodesChanged })
    }
  }
  const warning = stale && answer === stale.answer ? stale.reason : null
  const result = warning ? null : answer?.result
  const failure = formFailure(preview.error, {})
  const ready = node !== null && nodes.some((n) => n.id === node) && target.trim() !== ''
  const check = () => {
    if (ready && !preview.isPending) {
      preview.mutate({ node, via, target: target.trim(), application: application.trim() || undefined })
    }
  }

  return (
    <section className="space-y-3 border-t pt-4">
      <h3 className="text-sm font-semibold">{s.preview}</h3>
      <div
        className="grid grid-cols-2 items-end gap-2 md:grid-cols-[minmax(0,1.4fr)_auto_minmax(0,1fr)_minmax(0,1fr)_auto]"
        onChange={preview.reset}
        onKeyDown={(event) => {
          // 预览框里的回车只查询，不提交整张规则表。
          if (event.key === 'Enter' && !event.defaultPrevented && event.target instanceof HTMLInputElement) {
            event.preventDefault()
            check()
          }
        }}
      >
        <Field label={s.source} className="min-w-0">
          {(props) => (
            <NodeSelect
              {...props}
              nodes={nodes}
              value={node}
              onChange={(id) => {
                setNode(id)
                preview.reset()
              }}
            />
          )}
        </Field>
        <Field label={s.via}>
          {(props) => (
            <NativeSelect {...props} value={via} onChange={(e) => setVia(e.target.value as SplitPreviewInput['via'])}>
              <option value="vnet">{s.vnet}</option>
              <option value="proxy">{s.proxy}</option>
            </NativeSelect>
          )}
        </Field>
        <Field label={s.target}>
          {(props) => <Input {...props} value={target} onChange={(e) => setTarget(e.target.value)} />}
        </Field>
        <Field label={s.application} optional={t.common.optional}>
          {(props) => <Input {...props} value={application} onChange={(e) => setApplication(e.target.value)} />}
        </Field>
        <Button onClick={check} disabled={!ready} pending={preview.isPending}>
          {s.check}
        </Button>
      </div>
      {warning ? <Notice tone="warn">{warning}</Notice> : null}
      {result ? (
        <p role="status" className="rounded-md bg-muted px-3 py-2 text-sm">
          {[
            result.rule !== null ? s.rule({ n: result.rule }) : null,
            s[result.result],
            result.gateway !== null ? (nodes.find((n) => n.id === result.gateway)?.name ?? `#${result.gateway}`) : null,
            result.reason !== null ? s.reason[result.reason] : null,
          ]
            .filter(Boolean)
            .join(' · ')}
        </p>
      ) : null}
      <FormError message={failure?.message} detail={failure?.detail} />
    </section>
  )
}

interface EditorProps {
  rules: SplitRoute[]
  nodes: readonly Node[]
  change: (rules: SplitRoute[]) => void
}

function Editor({ rules, nodes, change }: EditorProps) {
  const gateways = nodes.filter((node) => node.exit !== null)
  const add = () => {
    const next = [...rules]
    if (next.length === 0) next.push({ match: { type: 'default' }, action: { type: 'block' } })
    next.splice(next.length - 1, 0, { match: { type: 'cidr', value: '' }, action: { type: 'block' } })
    change(next)
  }
  const move = (index: number, offset: number) => {
    const next = [...rules]
    next.splice(index + offset, 0, ...next.splice(index, 1))
    change(next)
  }
  return (
    <div className="space-y-3">
      <p className="text-[13px] text-muted-foreground">{rules.length === 0 ? s.empty : s.order}</p>
      {rules.map(({ match, action }, i) => {
        const replace = (rule: SplitRoute) => change(rules.map((old, index) => (index === i ? rule : old)))
        const gateway = action.type === 'gateway' ? action.node : null
        return (
          <div
            key={i}
            role="group"
            aria-label={s.rule({ n: i + 1 })}
            className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-2 md:grid-cols-[auto_8rem_minmax(0,1fr)_minmax(0,1fr)_6rem]"
          >
            <span className="w-7 text-right text-xs text-muted-foreground tabular">{i + 1}.</span>
            {match.type === 'default' ? (
              <span className="col-span-2 text-sm">{s.otherwise}</span>
            ) : (
              <>
                <NativeSelect
                  className="col-span-2 md:col-span-1"
                  aria-label={s.match}
                  value={match.type}
                  onChange={(e) => replace({ match: { type: e.target.value as typeof match.type, value: '' }, action })}
                >
                  <option value="cidr">{s.cidr}</option>
                  <option value="domain">{s.domain}</option>
                  <option value="application">{s.application}</option>
                </NativeSelect>
                <Input
                  className="col-span-2 col-start-2 md:col-span-1 md:col-start-3"
                  aria-label={s[match.type]}
                  value={match.value}
                  placeholder={
                    { cidr: '10.20.0.0/16', domain: '*.corp.example', application: 'com.example.app' }[match.type]
                  }
                  onChange={(e) => replace({ match: { ...match, value: e.target.value }, action })}
                />
              </>
            )}
            <NativeSelect
              aria-label={s.action}
              className="col-start-2 md:col-start-4"
              value={gateway ?? action.type}
              onChange={(e) => {
                const value = e.target.value
                replace({
                  match,
                  action:
                    value === 'direct' || value === 'block'
                      ? { type: value }
                      : { type: 'gateway', node: Number(value) },
                })
              }}
            >
              <option value="block">{s.block}</option>
              <option value="direct">{s.direct}</option>
              <optgroup label={s.gateways}>
                {gateway !== null && !gateways.some((n) => n.id === gateway) ? (
                  <option disabled value={gateway}>
                    #{gateway} · {s.reason.unavailable}
                  </option>
                ) : null}
                {gateways.map((n) => (
                  <option key={n.id} value={n.id}>
                    {n.name}
                    {n.online ? '' : ` · ${t.common.offline}`}
                  </option>
                ))}
              </optgroup>
            </NativeSelect>
            {match.type !== 'default' ? (
              <div className="flex">
                <Button size="icon" variant="ghost" aria-label={s.up} disabled={i === 0} onClick={() => move(i, -1)}>
                  <ArrowUp />
                </Button>
                <Button
                  size="icon"
                  variant="ghost"
                  aria-label={s.down}
                  disabled={i >= rules.length - 2}
                  onClick={() => move(i, 1)}
                >
                  <ArrowDown />
                </Button>
                <Button
                  size="icon"
                  variant="ghost"
                  aria-label={t.common.delete}
                  onClick={() => change(rules.filter((_, index) => index !== i))}
                >
                  <Trash2 />
                </Button>
              </div>
            ) : null}
          </div>
        )
      })}
      <div className="flex justify-between gap-2">
        <Button size="sm" onClick={add} disabled={rules.length >= MAX_RULES}>
          <Plus aria-hidden />
          {s.add}
        </Button>
        {rules.length > 0 ? (
          <Button size="sm" variant="ghost" onClick={() => change([])}>
            {s.clear}
          </Button>
        ) : null}
      </div>
    </div>
  )
}

export function SplitRoutesDialog({ network, nodes, onClose }: Scope & { onClose: () => void }) {
  const confirm = useConfirm()
  const saved = useQuery(q.splitRoutes(network))
  const [draft, setDraft] = useState<SplitRoutes | null>(null)
  const save = useAction(network, {
    mutationFn: (table: SplitRoutes) => api.setSplitRoutes(network, table),
    toastError: false,
    success: t.common.saved,
  })
  const table = draft ?? saved.data
  const loadFailed = saved.isError && draft === null
  const version = draft
    ? s.baseRevision({ n: draft.revision })
    : saved.isSuccess
      ? s.revision({ n: saved.data.revision })
      : undefined
  const rejected = save.error instanceof ApiError && save.error.is('conflict') && save.error.field === 'revision'
  // useAction 在保存完成前会重取规则，自己的这次更新不算冲突。
  const conflict = draft !== null && !save.isPending && (rejected || !sameVersion(draft, saved.data))
  const failure = formFailure(conflict ? saved.error : save.error, {})
  const reload = async () => {
    const discard = await confirm({
      title: t.common.discardTitle,
      confirmLabel: s.discardAndReload,
      tone: 'danger',
    })
    if (discard && (await saved.refetch()).isSuccess) {
      save.reset()
      setDraft(null)
    }
  }
  return (
    <FormDialog
      open
      size="lg"
      title={s.title}
      onClose={onClose}
      dirty={draft !== null}
      pending={save.isPending}
      footerNote={version}
      submitLabel={t.common.save}
      canSubmit={
        !conflict && draft?.rules.every(({ match }) => match.type === 'default' || match.value.trim() !== '') === true
      }
      error={failure?.message}
      errorDetail={failure?.detail}
      onSubmit={() => {
        if (draft) save.mutate(draft, { onSuccess: () => setDraft(null) })
      }}
    >
      <Notice tone="warn">{s.notice}</Notice>
      {saved.isPending ? <SkeletonBlock /> : null}
      {loadFailed ? <ErrorState title={s.loadFailed} error={saved.error} onRetry={() => void saved.refetch()} /> : null}
      {/* 刷新失败时隐藏旧表，重试成功后仍能用刚才的预览输入。 */}
      {table ? (
        <div hidden={loadFailed} className="space-y-5">
          <fieldset disabled={save.isPending || (conflict && saved.isFetching)}>
            <Editor
              rules={table.rules}
              nodes={nodes}
              change={(next) => {
                if (!conflict) save.reset()
                const reverted = !conflict && JSON.stringify(next) === JSON.stringify(saved.data?.rules)
                setDraft(reverted ? null : { ...table, rules: next })
              }}
            />
          </fieldset>
          {conflict ? (
            <Notice
              tone="danger"
              action={
                <Button size="sm" onClick={() => void reload()} pending={saved.isFetching}>
                  {s.reload}
                </Button>
              }
            >
              {s.conflict}
            </Notice>
          ) : draft ? (
            <p className="text-[13px] text-muted-foreground">{s.beforePreview}</p>
          ) : (
            <Preview network={network} nodes={nodes} table={table} refresh={saved.refetch} />
          )}
        </div>
      ) : null}
    </FormDialog>
  )
}

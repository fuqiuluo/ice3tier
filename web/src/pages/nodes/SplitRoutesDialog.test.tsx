import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'

import { keys } from '@/api/queries'
import { type SplitRoutes } from '@/api/types'
import { t } from '@/i18n'
import { makeExitSettings, makeNode } from '@/test/fixtures'
import { apiFailure, fakeApi, NETWORK, renderWithApp } from '@/test/harness'

import { NodesPage } from './NodesPage'

const s = t.exits.split
const path = '/networks/1/split-routes'
const rule = (n: number) => within(screen.getByRole('group', { name: s.rule({ n }) }))
const button = (name: string) => screen.getByRole('button', { name })
const save = () => button(t.common.save)
const original: SplitRoutes = {
  revision: 7,
  etag: 'table-7',
  rules: [{ match: { type: 'default' }, action: { type: 'direct' } }],
}
const updated: SplitRoutes = {
  revision: 8,
  etag: 'table-8',
  rules: [
    { match: { type: 'domain', value: 'intranet.example' }, action: { type: 'direct' } },
    { match: { type: 'default' }, action: { type: 'block' } },
  ],
}

async function open(initial: SplitRoutes) {
  let saved = initial
  const api = fakeApi({
    'GET /networks/1/nodes': [
      makeNode(1, 'client'),
      makeNode(2, 'office', { exit: makeExitSettings(), online: false }),
    ],
    'GET /networks/1/groups': [],
    [`GET ${path}`]: () => saved,
    [`PUT ${path}`]: ({ body }) => {
      saved = { ...(body as SplitRoutes), revision: saved.revision + 1, etag: `table-${saved.revision + 1}` }
      return saved
    },
  })
  const user = userEvent.setup()
  const { client } = renderWithApp(<NodesPage />, { network: NETWORK, route: '/n/1/nodes?role=exit' })
  await waitFor(() => expect(button(s.title)).toBeEnabled())
  await user.click(button(s.title))
  await screen.findByText(s.preview)
  const replace = (table: SplitRoutes) => {
    saved = table
  }
  return {
    api,
    user,
    replace,
    refreshNodes: () => client.refetchQueries({ queryKey: keys.nodes(1) }),
    refresh: () => client.refetchQueries({ queryKey: keys.splitRoutes(1) }),
  }
}

describe('分流路由', () => {
  it('新增、移动、删除只编辑本地草稿，保存时按顺序替换整表，默认规则固定在末尾', async () => {
    const { api, user } = await open({ revision: 0, etag: 'table-0', rules: [] })
    expect(screen.getByText(s.notice)).toBeVisible()
    await user.click(button(s.add))
    expect(save()).toBeDisabled()
    expect(screen.queryByText(s.preview)).toBeNull()
    await user.type(rule(1).getByLabelText(s.cidr), '10.20.0.0/16')
    await user.selectOptions(rule(1).getByLabelText(s.action), '2')
    await user.selectOptions(rule(2).getByLabelText(s.action), 'direct')
    await user.click(button(s.add))
    await user.selectOptions(rule(2).getByLabelText(s.match), 'domain')
    await user.type(rule(2).getByLabelText(s.domain), '*.corp.example')
    expect(rule(2).getByLabelText(s.down)).toBeDisabled()
    expect(rule(3).queryByLabelText(s.up)).toBeNull()
    await user.click(rule(2).getByLabelText(s.up))
    await user.click(button(s.add))
    await user.click(rule(3).getByLabelText(t.common.delete))
    expect(api.callsTo(`PUT ${path}`)).toHaveLength(0)
    await user.click(save())
    await screen.findByText(s.preview)
    expect(api.callsTo(`PUT ${path}`)[0]?.body).toEqual({
      revision: 0,
      etag: 'table-0',
      rules: [
        { match: { type: 'domain', value: '*.corp.example' }, action: { type: 'block' } },
        { match: { type: 'cidr', value: '10.20.0.0/16' }, action: { type: 'gateway', node: 2 } },
        { match: { type: 'default' }, action: { type: 'direct' } },
      ],
    })
    await user.click(button(s.clear))
    expect(screen.getByText(s.empty)).toBeVisible()
    await user.click(save())
    await screen.findByText(s.preview)
    expect(api.callsTo(`PUT ${path}`)[1]?.body).toEqual({ revision: 1, etag: 'table-1', rules: [] })
  })

  it('预览显示命中的行、原网关和阻断原因，修改输入后清掉旧结果', async () => {
    const { api, user } = await open({
      revision: 3,
      etag: 'table-3',
      rules: [{ match: { type: 'default' }, action: { type: 'gateway', node: 2 } }],
    })
    const preview = `POST ${path}/preview`
    api.use({ [preview]: { revision: 3, etag: 'table-3', rule: 1, result: 'block', gateway: 2, reason: 'offline' } })
    await user.selectOptions(screen.getByLabelText(s.via), 'proxy')
    await user.type(screen.getByLabelText(s.target), 'example.com')
    await user.type(screen.getByRole('textbox', { name: new RegExp(s.application) }), 'org.app{Enter}')
    expect(await screen.findByText(`${s.rule({ n: 1 })} · ${s.block} · office · ${s.reason.offline}`)).toBeVisible()
    expect(api.callsTo(preview)[0]?.body).toEqual({
      node: 1,
      via: 'proxy',
      target: 'example.com',
      application: 'org.app',
    })
    expect(api.callsTo(`PUT ${path}`)).toHaveLength(0)
    await user.clear(screen.getByLabelText(s.target))
    expect(screen.queryByText(new RegExp(s.reason.offline))).toBeNull()
  })

  it('已删除的网关不会悄悄改为其他动作，保存被拒绝后保留草稿', async () => {
    const { api, user } = await open({
      revision: 1,
      etag: 'table-1',
      rules: [{ match: { type: 'default' }, action: { type: 'gateway', node: 9 } }],
    })
    expect(rule(1).getByLabelText(s.action)).toHaveValue('9')
    api.use({ [`PUT ${path}`]: apiFailure(400, 'invalid_request', 'unknown gateway') })
    await user.click(button(s.add))
    await user.selectOptions(rule(1).getByLabelText(s.match), 'application')
    await user.type(rule(1).getByLabelText(s.application), 'org.app')
    await user.click(save())
    expect(await screen.findByText('unknown gateway')).toBeVisible()
    expect(rule(1).getByLabelText(s.application)).toHaveValue('org.app')
    expect(rule(2).getByLabelText(s.action)).toHaveValue('9')
  })

  it('后台重取发现版本变化时保留原草稿，确认放弃后才能按新版本继续编辑', async () => {
    const { api, user, replace, refresh } = await open(original)
    await user.selectOptions(rule(1).getByLabelText(s.action), '2')
    replace(updated)
    await refresh()
    expect(await screen.findByText(s.conflict)).toBeVisible()
    expect(screen.getByText(s.baseRevision({ n: 7 }))).toBeVisible()
    expect(rule(1).getByLabelText(s.action)).toHaveValue('2')
    expect(save()).toBeDisabled()
    await user.click(button(s.reload))
    await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: t.common.cancel }))
    expect(rule(1).getByLabelText(s.action)).toHaveValue('2')
    expect(api.callsTo(`PUT ${path}`)).toHaveLength(0)
    await user.click(button(s.reload))
    await user.click(button(s.discardAndReload))
    expect(await screen.findByText(s.revision({ n: 8 }))).toBeVisible()
    expect(rule(1).getByLabelText(s.domain)).toHaveValue('intranet.example')
    await user.selectOptions(rule(2).getByLabelText(s.action), '2')
    await user.click(save())
    expect(await screen.findByText(s.revision({ n: 9 }))).toBeVisible()
    expect(api.callsTo(`PUT ${path}`)[0]?.body).toEqual({
      revision: 8,
      etag: 'table-8',
      rules: [updated.rules[0], { match: { type: 'default' }, action: { type: 'gateway', node: 2 } }],
    })
  })

  it('保存时服务端报告版本冲突，后续编辑和加载失败都不会清掉草稿或解除冲突', async () => {
    const { api, user } = await open(original)
    api.use({
      [`PUT ${path}`]: new Response(
        JSON.stringify({ error: { code: 'conflict', field: 'revision', what: 'network', message: 'stale' } }),
        { status: 409 },
      ),
    })
    await user.selectOptions(rule(1).getByLabelText(s.action), 'block')
    await user.click(save())
    expect(await screen.findByText(s.conflict)).toBeVisible()
    expect(api.callsTo(`PUT ${path}`)[0]?.body).toEqual({
      revision: 7,
      etag: 'table-7',
      rules: [{ match: { type: 'default' }, action: { type: 'block' } }],
    })
    await user.selectOptions(rule(1).getByLabelText(s.action), '2')
    expect(save()).toBeDisabled()
    api.use({ [`GET ${path}`]: apiFailure(500, 'internal', 'reload failed') })
    await user.click(button(s.reload))
    await user.click(button(s.discardAndReload))
    expect(await screen.findByText('reload failed')).toBeVisible()
    expect(rule(1).getByLabelText(s.action)).toHaveValue('2')
    expect(save()).toBeDisabled()
    api.use({ [`GET ${path}`]: updated })
    await user.click(button(s.reload))
    await user.click(button(s.discardAndReload))
    expect(await screen.findByText(s.revision({ n: 8 }))).toBeVisible()
    expect(screen.queryByText(s.conflict)).toBeNull()
    expect(api.callsTo(`PUT ${path}`)).toHaveLength(1)
  })

  it('备份恢复后同一版本号对应另一张表时，保留旧草稿并拒绝覆盖，重载后提交新的 etag', async () => {
    const { api, user, replace, refresh } = await open(original)
    await user.selectOptions(rule(1).getByLabelText(s.action), '2')
    replace({ ...updated, revision: original.revision, etag: 'restored' })
    await refresh()
    expect(await screen.findByText(s.conflict)).toBeVisible()
    expect(rule(1).getByLabelText(s.action)).toHaveValue('2')
    expect(save()).toBeDisabled()
    expect(api.callsTo(`PUT ${path}`)).toHaveLength(0)
    await user.click(button(s.reload))
    await user.click(button(s.discardAndReload))
    await screen.findByText(s.preview)
    await user.click(button(s.clear))
    await user.click(save())
    await screen.findByText(s.preview)
    expect(api.callsTo(`PUT ${path}`)[0]?.body).toEqual({ revision: original.revision, etag: 'restored', rules: [] })
  })

  it('同一版本号下 etag 变化时，不在旧表上显示新预览，也不在新表上保留旧预览', async () => {
    const { api, user, replace, refresh } = await open(original)
    replace({ ...updated, revision: original.revision, etag: 'restored' })
    api.use({
      [`POST ${path}/preview`]: {
        revision: original.revision,
        etag: 'restored',
        rule: 2,
        result: 'block',
        gateway: null,
        reason: null,
      },
    })
    await user.type(screen.getByLabelText(s.target), 'example.com{Enter}')
    const result = `${s.rule({ n: 2 })} · ${s.block}`
    expect(await screen.findByText(s.previewChanged)).toBeVisible()
    expect(screen.queryByText(result)).toBeNull()
    expect(rule(1).getByLabelText(s.domain)).toHaveValue('intranet.example')
    await user.click(button(s.check))
    expect(await screen.findByText(result)).toBeVisible()
    replace(original)
    await refresh()
    expect(await screen.findByText(s.previewChanged)).toBeVisible()
    expect(screen.queryByText(result)).toBeNull()
    expect(screen.getByLabelText(s.target)).toHaveValue('example.com')
  })

  it('预览命中新版本的行时重取规则，保留查询条件，只有重新查询后才显示行号', async () => {
    const { api, user, replace, refresh } = await open(original)
    const preview = `POST ${path}/preview`
    replace(updated)
    api.use({ [preview]: { revision: 8, etag: 'table-8', rule: 2, result: 'block', gateway: null, reason: null } })
    await user.selectOptions(screen.getByLabelText(s.via), 'proxy')
    await user.type(screen.getByLabelText(s.target), 'example.com{Enter}')
    const result = `${s.rule({ n: 2 })} · ${s.block}`
    expect(await screen.findByText(s.previewChanged)).toBeVisible()
    expect(screen.queryByText(result)).toBeNull()
    expect(screen.getByText(s.revision({ n: 8 }))).toBeVisible()
    expect(rule(1).getByLabelText(s.domain)).toHaveValue('intranet.example')
    expect(screen.getByLabelText(s.target)).toHaveValue('example.com')
    expect(screen.getByLabelText(s.via)).toHaveValue('proxy')
    await user.click(button(s.check))
    expect(await screen.findByText(result)).toBeVisible()
    replace({ ...updated, revision: 9 })
    await refresh()
    expect(await screen.findByText(s.previewChanged)).toBeVisible()
    expect(screen.queryByText(result)).toBeNull()
    expect(screen.getByLabelText(s.target)).toHaveValue('example.com')
  })

  it('预览发现版本变化但加载失败时隐藏旧表，重试成功后保留输入', async () => {
    const { api, user } = await open(original)
    api.use({
      [`POST ${path}/preview`]: { revision: 8, etag: 'table-8', rule: 2, result: 'block', gateway: null, reason: null },
      [`GET ${path}`]: apiFailure(500, 'internal', 'reload failed'),
    })
    await user.type(screen.getByLabelText(s.target), 'example.com{Enter}')
    expect(await screen.findByText(s.loadFailed)).toBeVisible()
    expect(screen.queryByRole('group', { name: s.rule({ n: 1 }) })).toBeNull()
    api.use({ [`GET ${path}`]: updated })
    await user.click(button(t.common.retry))
    expect(await screen.findByText(s.revision({ n: 8 }))).toBeVisible()
    expect(screen.getByLabelText(s.target)).toHaveValue('example.com')
    expect(screen.getByText(s.previewChanged)).toBeVisible()
  })

  it('节点刷新发现出口停用后，保留查询条件并隐藏旧的经网关结果', async () => {
    const { api, user, refreshNodes } = await open({
      revision: 7,
      etag: 'table-7',
      rules: [{ match: { type: 'default' }, action: { type: 'gateway', node: 2 } }],
    })
    const source = makeNode(1, 'client')
    api.use({
      'GET /networks/1/nodes': [source, makeNode(2, 'office', { exit: makeExitSettings(), online: true })],
      [`POST ${path}/preview`]: { revision: 7, etag: 'table-7', rule: 1, result: 'gateway', gateway: 2, reason: null },
    })
    await refreshNodes()
    await waitFor(() => expect(rule(1).getByRole('option', { name: 'office' })).toBeEnabled())
    await user.selectOptions(screen.getByLabelText(s.via), 'proxy')
    await user.type(screen.getByLabelText(s.target), 'example.com{Enter}')
    const result = `${s.rule({ n: 1 })} · ${s.gateway} · office`
    expect(await screen.findByText(result)).toBeVisible()

    // 出口停用会更新节点列表，分流规则本身仍是第 7 版。
    api.use({ 'GET /networks/1/nodes': [source, makeNode(2, 'office', { exit: null, online: true })] })
    await refreshNodes()
    const disabled = `#2 · ${s.reason.unavailable}`
    await waitFor(() => expect(rule(1).getByRole('option', { name: disabled })).toBeDisabled())
    expect(screen.getByLabelText(s.target)).toHaveValue('example.com')
    expect(screen.getByLabelText(s.via)).toHaveValue('proxy')
    expect(screen.queryByText(result)).toBeNull()
    expect(screen.getByText(s.nodesChanged)).toBeVisible()
    api.use({ 'GET /networks/1/nodes': [source, makeNode(2, 'office', { exit: makeExitSettings(), online: true })] })
    await refreshNodes()
    await waitFor(() => expect(rule(1).getByRole('option', { name: 'office' })).toBeEnabled())
    expect(screen.queryByText(result)).toBeNull()
    expect(screen.getByText(s.nodesChanged)).toBeVisible()
  })

  it('节点刷新发现来源已删除后，禁用查询并隐藏旧结果', async () => {
    const { api, user, refreshNodes } = await open(original)
    api.use({
      [`POST ${path}/preview`]: {
        revision: 7,
        etag: 'table-7',
        rule: 1,
        result: 'direct',
        gateway: null,
        reason: null,
      },
    })
    await user.type(screen.getByLabelText(s.target), 'example.com{Enter}')
    const result = `${s.rule({ n: 1 })} · ${s.direct}`
    expect(await screen.findByText(result)).toBeVisible()

    api.use({ 'GET /networks/1/nodes': [makeNode(2, 'office', { exit: makeExitSettings(), online: false })] })
    await refreshNodes()
    await waitFor(() => expect(button(s.check)).toBeDisabled())
    expect(screen.getByLabelText(s.target)).toHaveValue('example.com')
    expect(screen.queryByText(result)).toBeNull()
    expect(screen.getByText(s.nodesChanged)).toBeVisible()
  })

  it('查询期间网关上线时忽略离线时发出的响应，重新查询后普通上报不清除结果', async () => {
    const { api, user, refreshNodes } = await open({
      ...original,
      rules: [{ match: { type: 'default' }, action: { type: 'gateway', node: 2 } }],
    })
    const preview = `POST ${path}/preview`
    const { readable, writable } = new TransformStream<Uint8Array, Uint8Array>()
    api.use({ [preview]: new Response(readable) })
    await user.selectOptions(screen.getByLabelText(s.via), 'proxy')
    await user.type(screen.getByLabelText(s.target), 'example.com{Enter}')
    await waitFor(() => expect(api.callsTo(preview)).toHaveLength(1))
    const gateway = makeNode(2, 'office', { exit: makeExitSettings(), online: true })
    api.use({ 'GET /networks/1/nodes': [makeNode(1, 'client'), gateway] })
    await refreshNodes()
    await waitFor(() => expect(rule(1).getByRole('option', { name: 'office' })).toBeEnabled())
    const response = { revision: 7, etag: 'table-7', rule: 1, gateway: 2 }
    const writer = writable.getWriter()
    await writer.write(new TextEncoder().encode(JSON.stringify({ ...response, result: 'block', reason: 'offline' })))
    await writer.close()
    expect(await screen.findByText(s.nodesChanged)).toBeVisible()
    expect(screen.queryByText(`${s.rule({ n: 1 })} · ${s.block} · office · ${s.reason.offline}`)).toBeNull()
    expect(screen.getByLabelText(s.target)).toHaveValue('example.com')
    api.use({ [preview]: { ...response, result: 'gateway', reason: null } })
    await user.click(button(s.check))
    const result = `${s.rule({ n: 1 })} · ${s.gateway} · office`
    expect(await screen.findByText(result)).toBeVisible()
    api.use({
      'GET /networks/1/nodes': [makeNode(1, 'client'), { ...gateway, last_seen_at: 1234 }, makeNode(3, 'other')],
    })
    await refreshNodes()
    expect(screen.getByText(result)).toBeVisible()
  })
})

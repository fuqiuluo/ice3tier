import { useQuery } from '@tanstack/react-query'
import { CircleCheck } from 'lucide-react'
import { useState } from 'react'
import { Link } from 'react-router'

import { fieldError, formError, formErrorDetail, formFailure } from '@/api/formErrors'
import { api } from '@/api/endpoints'
import { q, useAction } from '@/api/queries'
import {
  type Forward,
  type ForwardInput,
  type ForwardProtocol,
  type Network,
  type NodeId,
  type ServiceClass,
} from '@/api/types'
import { DeclareHowTo } from '@/components/declare'
import { FormDialog } from '@/components/form-dialog'
import { NodeSelect } from '@/components/node'
import { Notice } from '@/components/notice'
import { ruleLabel } from '@/lib/rules'
import { Button } from '@/components/ui/button'
import { Field } from '@/components/ui/field'
import { Input, Textarea } from '@/components/ui/input'
import { Segmented } from '@/components/ui/segmented'
import { ClassSelect } from '@/components/usage'
import { t } from '@/i18n'
import { formatSocketAddr, isLoopbackHost, parseIpv4, parseSocketAddr } from '@/lib/cidr'
import { WAITING_INTERVAL } from '@/lib/polling'
import { formatList } from '@/lib/format'
import { classLabel } from '@/lib/serviceClass'
import { normalizeCidrList, splitList, validateCidrList, validatePort, validateTitle } from '@/lib/validate'
import { canBeForwardTarget, forwardTargetBySwitch, nodeName } from '@/lib/nodes'
import { networkPath } from '@/pages/networks/context'

const d = t.forwards.dialog

/** 谁能用这个端口：监听在回环地址、监听在虚拟 IP、监听在局域网地址或 0.0.0.0。 */
type ListenScope = 'self' | 'mesh' | 'open'

interface ForwardDialogProps {
  network: Network
  /** 要编辑的转发；新建时是 `null`。 */
  forward: Forward | null
  open: boolean
  onClose: () => void
}

/**
 * 新建和编辑转发，从上往下填：监听（哪台节点、哪个端口、谁能用），目标（哪台节点、哪个端口、本机还是局域网里的别的机器），
 * 再是协议、QoS 和名字。两台节点不同时当场说策略允不允许。
 */
export function ForwardDialog({ network, forward, open, onClose }: ForwardDialogProps) {
  const bindParsed = forward === null ? null : parseSocketAddr(forward.bind)
  const targetParsed = forward === null ? null : parseSocketAddr(forward.target_addr)

  const [listenNode, setListenNode] = useState<NodeId | null>(forward?.listen_node ?? null)
  const [targetNode, setTargetNode] = useState<NodeId | null>(forward?.target_node ?? null)
  // 目标节点还没声明时页面在等它上报，取得勤一些。
  const [awaiting, setAwaiting] = useState(false)
  const nodes = useQuery({ ...q.nodes(network.id), refetchInterval: awaiting ? WAITING_INTERVAL : undefined })
  const all = nodes.data ?? []
  const listen = all.find((node) => node.id === listenNode)
  const target = all.find((node) => node.id === targetNode)

  const initialScope = (): ListenScope => {
    if (bindParsed === null) return 'self'
    if (isLoopbackHost(bindParsed.host)) return 'self'
    const owner = all.find((node) => node.id === forward?.listen_node)
    return owner?.virtual_ip === bindParsed.host ? 'mesh' : 'open'
  }
  const [scope, setScope] = useState<ListenScope>(initialScope)
  const [openAddress, setOpenAddress] = useState(
    bindParsed !== null && initialScope() === 'open' ? bindParsed.host : '0.0.0.0',
  )
  const [allowFrom, setAllowFrom] = useState(forward?.allow_from.join('\n') ?? '')
  // 端口写 0 的转发由监听节点挑端口；编辑时输入框留空，表示还是让它挑。
  const [port, setPort] = useState(bindParsed === null || bindParsed.port === 0 ? '' : String(bindParsed.port))
  const [protocol, setProtocol] = useState<ForwardProtocol>(forward?.protocol ?? 'tcp')
  const [targetKind, setTargetKind] = useState<'self' | 'lan'>(
    targetParsed !== null && !isLoopbackHost(targetParsed.host) ? 'lan' : 'self',
  )
  const [targetIp, setTargetIp] = useState(
    targetParsed !== null && !isLoopbackHost(targetParsed.host) ? targetParsed.host : '',
  )
  const [targetPort, setTargetPort] = useState(targetParsed?.port.toString() ?? '')
  const [name, setName] = useState(forward?.name ?? '')
  const [serviceClass, setServiceClass] = useState<ServiceClass | null>(forward?.class ?? null)
  const [touched, setTouched] = useState(false)
  const [dirty, setDirty] = useState(false)

  const targetDeclared = target === undefined || canBeForwardTarget(target)
  // 0.1.11 起目标是管理员的开关：没打开时这里就能打开，不用去节点上声明。
  const turnOn = useAction(network.id, {
    mutationFn: (id: NodeId) => api.updateNode(network.id, id, { forward_target: true }),
    success: (_saved: unknown, id: NodeId) => t.nodes.detail.forwardOnToast({ name: nodeName(all, id) }),
  })
  if (awaiting !== !targetDeclared) setAwaiting(!targetDeclared)

  const check = useQuery({
    ...q.check(network.id, listenNode ?? 0, targetNode ?? 0),
    enabled: listenNode !== null && targetNode !== null && listenNode !== targetNode,
  })

  const bindHost = scope === 'self' ? '127.0.0.1' : scope === 'mesh' ? (listen?.virtual_ip ?? '') : openAddress.trim()
  const bind = formatSocketAddr(bindHost, Number(port) || 0)
  const targetHost = targetKind === 'self' ? '127.0.0.1' : targetIp.trim()
  const targetAddr = formatSocketAddr(targetHost, Number(targetPort) || 0)

  const problems = {
    listenNode: listenNode === null ? t.validate.pickNode : null,
    targetNode: targetNode === null ? t.validate.pickNode : null,
    openAddress:
      scope === 'open' && parseIpv4(bindHost) === null && !bindHost.includes(':') ? t.validate.ipFormat : null,
    allowFrom: scope === 'open' ? validateCidrList(splitList(allowFrom)) : null,
    // 留空让节点自己挑；监听在虚拟 IP 上的不行（controller 不收）。
    port: port.trim() === '' ? (scope === 'mesh' ? d.portMeshRequired : null) : validatePort(port),
    targetIp:
      targetKind === 'lan'
        ? parseIpv4(targetHost) === null
          ? t.validate.ipFormat
          : targetHost === '0.0.0.0'
            ? t.validate.socketAddrUnspecified
            : null
        : null,
    targetPort: validatePort(targetPort),
    name: validateTitle(name, false),
  }
  const valid = Object.values(problems).every((problem) => problem === null)
  const shown = (problem: string | null) => (touched ? problem : null)

  const save = useAction(network.id, {
    mutationFn: (input: ForwardInput) =>
      forward === null ? api.createForward(network.id, input) : api.replaceForward(network.id, forward.id, input),
    success: (saved) => {
      const listenName = all.find((node) => node.id === saved.listen_node)?.name ?? ''
      if (forward !== null) return d.saved
      if (!saved.enabled) return d.createdDisabled
      // 端口是节点挑的：这时还不知道是哪个，列表里那一行等它报上来再写出地址。
      return parseSocketAddr(saved.bind)?.port === 0
        ? d.createdPicked({ listen: listenName })
        : d.created({ listen: listenName, bind: saved.bind })
    },
    toastError: false,
  })
  const failure = formFailure(save.error, {
    conflict: 'port',
    not_declared: 'targetNode',
    forward_target_off: 'targetNode',
  } as const)

  const change =
    <T,>(setter: (value: T) => void) =>
    (value: T) => {
      setter(value)
      setDirty(true)
      save.reset()
    }

  const submit = () => {
    setTouched(true)
    if (!valid || listenNode === null || targetNode === null) return
    save.mutate(
      {
        name: name.trim(),
        protocol,
        listen_node: listenNode,
        bind,
        target_node: targetNode,
        target_addr: targetAddr,
        allow_from: scope === 'open' ? normalizeCidrList(splitList(allowFrom)) : [],
        // 开关在列表的那一行里：新建时打开（目标还没打开时停用），编辑时保持原样。
        enabled: (forward?.enabled ?? true) && targetDeclared,
        class: serviceClass,
      },
      { onSuccess: onClose },
    )
  }

  /** 监听一侧的说明：谁能用这个端口。开给局域网或公网时下面有提醒和监听地址，不再重复。 */
  const scopeHint =
    scope === 'self'
      ? d.whoSelfDesc
      : scope === 'mesh'
        ? listen === undefined
          ? d.whoMeshDescNoNode
          : d.whoMeshDesc({ ip: listen.virtual_ip })
        : undefined

  return (
    <FormDialog
      open={open}
      onClose={onClose}
      title={
        forward === null ? d.createTitle : d.editTitle({ name: forward.name === '' ? forward.bind : forward.name })
      }
      dirty={dirty}
      requireDirty={forward !== null}
      submitLabel={forward === null ? d.submitCreate : d.submitEdit}
      pending={save.isPending}
      error={formError(failure)}
      errorDetail={formErrorDetail(failure)}
      onSubmit={submit}
    >
      <fieldset className="space-y-4">
        <legend className="mb-3 text-sm font-semibold">{d.listenSide}</legend>
        <div className="grid grid-cols-[minmax(0,1fr)_8rem] gap-4">
          <Field label={d.node} error={shown(problems.listenNode)}>
            {(props) => <NodeSelect {...props} nodes={all} value={listenNode} onChange={change(setListenNode)} />}
          </Field>
          <Field label={d.port} error={shown(problems.port) ?? fieldError(failure, 'port')}>
            {(props) => (
              <Input
                {...props}
                name="listen-port"
                inputMode="numeric"
                className="font-mono"
                placeholder={scope === 'mesh' ? '8080' : d.portPlaceholder}
                value={port}
                onChange={(event) => change(setPort)(event.target.value)}
              />
            )}
          </Field>
        </div>
        <Field label={d.who} hint={scopeHint}>
          {() => (
            <Segmented
              aria-label={d.who}
              value={scope}
              onChange={change(setScope)}
              options={[
                { value: 'self', label: d.whoSelf },
                { value: 'mesh', label: d.whoMesh },
                { value: 'open', label: d.whoOpen },
              ]}
            />
          )}
        </Field>
        {scope === 'open' ? (
          <>
            <Notice tone="warn">{d.openWarning}</Notice>
            <div className="grid grid-cols-2 gap-4">
              <Field label={d.address} hint={d.addressHint} error={shown(problems.openAddress)}>
                {(props) => (
                  <Input
                    {...props}
                    className="font-mono"
                    value={openAddress}
                    onChange={(event) => change(setOpenAddress)(event.target.value)}
                  />
                )}
              </Field>
              <Field
                label={d.allowFrom}
                hint={d.allowFromHint}
                optional={t.common.optional}
                error={shown(problems.allowFrom)}
              >
                {(props) => (
                  <Textarea
                    {...props}
                    rows={1}
                    className="min-h-9 font-mono"
                    placeholder="192.168.1.0/24"
                    value={allowFrom}
                    onChange={(event) => change(setAllowFrom)(event.target.value)}
                  />
                )}
              </Field>
            </div>
          </>
        ) : null}
      </fieldset>

      {/* 分隔线画在外面一层：画在 fieldset 上的话，标题会压在线上。 */}
      <div className="border-t pt-5">
        <fieldset className="space-y-4">
          <legend className="mb-3 text-sm font-semibold">{d.targetSide}</legend>
          <div className="grid grid-cols-[minmax(0,1fr)_8rem] gap-4">
            <Field label={d.node} error={shown(problems.targetNode) ?? fieldError(failure, 'targetNode')}>
              {(props) => (
                <NodeSelect
                  {...props}
                  // 没有打开的节点也列出来，不然用户会以为它丢了；选中之后说明怎么打开。
                  nodes={all}
                  value={targetNode}
                  onChange={change(setTargetNode)}
                />
              )}
            </Field>
            <Field label={d.targetPort} error={shown(problems.targetPort)}>
              {(props) => (
                <Input
                  {...props}
                  name="target-port"
                  inputMode="numeric"
                  className="font-mono"
                  placeholder="80"
                  value={targetPort}
                  onChange={(event) => change(setTargetPort)(event.target.value)}
                />
              )}
            </Field>
          </div>
          {target !== undefined && !canBeForwardTarget(target) ? (
            forwardTargetBySwitch(target) ? (
              <Notice
                tone="warn"
                action={
                  <Button size="sm" pending={turnOn.isPending} onClick={() => turnOn.mutate(target.id)}>
                    {d.targetTurnOn}
                  </Button>
                }
              >
                {d.targetOff({ name: target.name })}
              </Notice>
            ) : (
              <div>
                <Notice tone="warn">{d.targetHowTo({ name: target.name })}</Notice>
                <DeclareHowTo capability="forward" nodeName={target.name} waiting className="mt-2" />
              </div>
            )
          ) : null}
          <Field label={d.targetAddress} error={shown(problems.targetIp)}>
            {() => (
              <div className="space-y-2">
                <Segmented
                  aria-label={d.targetAddress}
                  value={targetKind}
                  onChange={change(setTargetKind)}
                  options={[
                    { value: 'self', label: d.targetSelf },
                    { value: 'lan', label: d.targetLan },
                  ]}
                />
                {targetKind === 'lan' ? (
                  <Input
                    aria-label={d.targetIp}
                    name="target-ip"
                    className="font-mono"
                    placeholder="192.168.1.10"
                    value={targetIp}
                    onChange={(event) => change(setTargetIp)(event.target.value)}
                  />
                ) : null}
              </div>
            )}
          </Field>
        </fieldset>
      </div>

      {/* 即时检查：转发不绕过访问规则。不拦着保存，因为规则以后还会变。同一台节点上的不用查。 */}
      <div aria-live="polite" className="empty:hidden">
        {listen !== undefined && target !== undefined && listen.id !== target.id && check.data !== undefined ? (
          check.data.allowed ? (
            <p className="flex items-center gap-1.5 text-[13px] text-ok" data-testid="forward-check">
              <CircleCheck className="size-4 shrink-0" aria-hidden />
              {d.checkAllowed({
                listen: listen.name,
                target: target.name,
                rules: formatList(check.data.rules.map(ruleLabel)),
              })}
            </p>
          ) : (
            <Notice
              tone="warn"
              action={
                <Link
                  to={networkPath(network.id, 'access')}
                  className="rounded-sm text-[13px] font-medium text-primary underline-offset-4 hover:underline"
                >
                  {t.common.viewPolicies}
                </Link>
              }
            >
              <span data-testid="forward-check">{d.checkDenied({ listen: listen.name, target: target.name })}</span>
            </Notice>
          )
        ) : null}
      </div>

      <div className="grid grid-cols-[auto_minmax(0,1fr)] gap-4 border-t pt-5">
        <Field label={d.protocol}>
          {() => (
            <Segmented
              aria-label={d.protocol}
              value={protocol}
              onChange={change(setProtocol)}
              options={[
                { value: 'tcp', label: d.tcp },
                { value: 'udp', label: d.udp },
              ]}
            />
          )}
        </Field>
        <Field label={d.classLabel}>
          {(props) => (
            <ClassSelect
              {...props}
              value={serviceClass}
              inheritLabel={t.serviceClass.inheritNetwork({ value: classLabel(network.class ?? 'auto') })}
              onChange={change(setServiceClass)}
            />
          )}
        </Field>
      </div>
      <Field label={d.name} optional={t.common.optional} error={shown(problems.name)}>
        {(props) => (
          <Input
            {...props}
            name="name"
            placeholder="web"
            value={name}
            onChange={(event) => change(setName)(event.target.value)}
          />
        )}
      </Field>
    </FormDialog>
  )
}

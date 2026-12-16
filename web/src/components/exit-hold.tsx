import { api } from '@/api/endpoints'
import { useAction } from '@/api/queries'
import { type Network } from '@/api/types'
import { useConfirm } from '@/components/confirm'
import { Notice } from '@/components/notice'
import { Button } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { formatFullTime, formatRelative } from '@/lib/time'
import { useNow } from '@/lib/useNow'

const h = t.exits.hold

/**
 * 公司出口授权停发着的提醒。controller 发现数据库比节点确认过的旧（多半是恢复了旧备份），这个网络的出口授权就一条都不发，
 * 直到管理员核对了出口的配置、在这里确认。没有停发时什么也不画。
 *
 * 确认之后这个网络下的查询全部作废（`useAction`）：授权重新下发，出口、节点的样子都跟着变；网络列表取回来时停发没有了，提醒自己消失。
 */
export function ExitHoldBanner({ network, className }: { network: Network; className?: string }) {
  const confirm = useConfirm()
  const now = useNow()
  const resume = useAction(network.id, {
    mutationFn: () => api.confirmExits(network.id),
    success: h.resumed,
  })
  const hold = network.exit_hold
  if (hold == null) return null

  const onResume = async () => {
    const ok = await confirm({
      title: h.resumeTitle({ name: network.name }),
      body: h.resumeBody,
      confirmLabel: h.resumeConfirm,
    })
    if (ok) resume.mutate()
  }

  return (
    <Notice
      tone="warn"
      title={h.title}
      className={className}
      action={
        <Button size="sm" pending={resume.isPending} onClick={() => void onResume()}>
          {h.resume}
        </Button>
      }
    >
      {/* 最先报来的节点后来被删掉了就没有名字，写它的编号。 */}
      <p>{h.body({ name: hold.node_name ?? `#${hold.node}` })}</p>
      <p className="mt-1">
        <Tooltip content={formatFullTime(hold.at)}>
          <time tabIndex={0} dateTime={new Date(hold.at * 1000).toISOString()} className="rounded-sm whitespace-nowrap">
            {h.detected({ age: formatRelative(hold.at, now) })}
          </time>
        </Tooltip>
      </p>
    </Notice>
  )
}

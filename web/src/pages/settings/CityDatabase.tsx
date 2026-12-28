import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Download, RefreshCw, Trash2 } from 'lucide-react'
import { useEffect, useRef } from 'react'

import { api } from '@/api/endpoints'
import { keys, q, useAction } from '@/api/queries'
import { useConfirm } from '@/components/confirm'
import { InfoRow } from '@/components/page'
import { Button } from '@/components/ui/button'
import { t } from '@/i18n'
import { formatBytes } from '@/lib/format'
import { formatUtcDate } from '@/lib/time'

const c = t.settings.about.city

/**
 * 可选的城市级地址库：装没装、下载的进度、上次为什么没下成，和下载、更新、删除。更新和删除只管下载来的那一份，
 * 手工放进数据目录的 controller 不动，所以只有它时没有删除。
 * 比界面旧的 controller 没有这个接口，整行不出现。
 */
export function CityDatabase() {
  const client = useQueryClient()
  const confirm = useConfirm()
  const geo = useQuery({ ...q.geo(), retry: false })
  const download = useAction(null, { mutationFn: api.downloadGeo })
  const remove = useAction('all', { mutationFn: api.removeGeo, success: c.removed })
  const status = geo.data
  const running = status?.download ?? null

  // 下完的那一刻，节点有了城市级的位置：各个网络的节点列表重新取。
  const was = useRef(false)
  useEffect(() => {
    if (was.current && running === null) void client.invalidateQueries({ queryKey: keys.everyNetwork })
    was.current = running !== null
  }, [running, client])

  if (status === undefined) return null
  const { database, downloaded, failure } = status

  const onRemove = async () => {
    const ok = await confirm({ title: c.removeTitle, body: c.removeBody, confirmLabel: c.removeConfirm })
    if (ok) remove.mutate()
  }
  const progress =
    running === null
      ? null
      : running.total === null
        ? c.downloading({ received: formatBytes(running.received) })
        : c.downloadingOf({ received: formatBytes(running.received), total: formatBytes(running.total) })

  return (
    <InfoRow label={c.label}>
      <span data-testid="geo-status">
        {database === null
          ? c.none
          : (database.manual ? c.installedManual : c.installed)({
              kind: database.kind,
              date: formatUtcDate(database.built_at),
              size: formatBytes(database.size),
            })}
      </span>
      {database?.manual === true && downloaded !== null ? (
        <span className="block">{c.unused({ date: formatUtcDate(downloaded.built_at) })}</span>
      ) : null}
      <span className="mt-0.5 block text-[13px] text-muted-foreground">{c.hint}</span>
      {failure !== null && running === null ? (
        <span role="alert" className="mt-1 block text-[13px] text-danger">
          {c.failure[failure.code]}
          <span className="block font-mono text-xs break-all text-muted-foreground">{failure.detail}</span>
        </span>
      ) : null}
      <span className="mt-2 flex flex-wrap items-center gap-2">
        {running !== null ? (
          <span className="text-[13px] text-muted-foreground tabular" aria-live="polite" data-testid="geo-progress">
            {progress}
          </span>
        ) : (
          <>
            <Button size="sm" pending={download.isPending} onClick={() => download.mutate()}>
              {downloaded === null ? <Download aria-hidden /> : <RefreshCw aria-hidden />}
              {downloaded === null ? c.download : c.update}
            </Button>
            {downloaded !== null ? (
              <Button size="sm" pending={remove.isPending} onClick={() => void onRemove()}>
                <Trash2 aria-hidden />
                {c.remove}
              </Button>
            ) : null}
          </>
        )}
      </span>
    </InfoRow>
  )
}

import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'

import { type GeoStatus } from '@/api/types'
import { t } from '@/i18n'
import { formatBytes } from '@/lib/format'
import { formatUtcDate } from '@/lib/time'
import { fakeApi, renderWithApp } from '@/test/harness'

import { CityDatabase } from './CityDatabase'

const c = t.settings.about.city

const NOTHING: GeoStatus = { database: null, downloaded: null, download: null, failure: null }
const DOWNLOADED = { kind: 'DBIP-City-Lite', built_at: 1_796_000_000, size: 130_000_000, manual: false }
const BY_HAND = { kind: 'GeoLite2-City', built_at: 1_797_000_000, size: 60_000_000, manual: true }
const INSTALLED: GeoStatus = { ...NOTHING, database: DOWNLOADED, downloaded: DOWNLOADED }

describe('设置里的城市级地址库', () => {
  it('没有装：点一下开始下载，看得到进度，下完写出装的是哪一版', async () => {
    const user = userEvent.setup()
    let now = NOTHING
    const running: GeoStatus = { ...NOTHING, download: { received: 12_000_000, total: 60_000_000 } }
    const api = fakeApi({ 'GET /geo': () => now, 'POST /geo/download': () => (now = running) })
    renderWithApp(<CityDatabase />)
    expect(await screen.findByTestId('geo-status')).toHaveTextContent(c.none)
    await user.click(screen.getByRole('button', { name: c.download }))
    expect(await screen.findByTestId('geo-progress')).toHaveTextContent(
      c.downloadingOf({ received: formatBytes(12_000_000), total: formatBytes(60_000_000) }),
    )
    expect(api.callsTo('POST /geo/download')).toHaveLength(1)
    now = INSTALLED
    // 下载的时候每秒问一次。
    await waitFor(() => expect(screen.getByTestId('geo-status')).toHaveTextContent('DBIP-City-Lite'), { timeout: 3000 })
    expect(screen.getByRole('button', { name: c.update })).toBeEnabled()
  })

  it('没下成：写出哪一步和原因，能再来一次', async () => {
    fakeApi({ 'GET /geo': { ...NOTHING, failure: { code: 'fetch', detail: 'https://…: timed out' } } })
    renderWithApp(<CityDatabase />)
    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent(c.failure.fetch)
    expect(alert).toHaveTextContent('timed out')
    expect(screen.getByRole('button', { name: c.download })).toBeEnabled()
  })

  it('删除要确认', async () => {
    const user = userEvent.setup()
    const api = fakeApi({ 'GET /geo': INSTALLED, 'DELETE /geo': undefined })
    renderWithApp(<CityDatabase />)
    await user.click(await screen.findByRole('button', { name: c.remove }))
    const question = await screen.findByRole('alertdialog', { name: c.removeTitle })
    expect(api.callsTo('DELETE /geo')).toHaveLength(0)
    await user.click(within(question).getByRole('button', { name: c.removeConfirm }))
    await waitFor(() => expect(api.callsTo('DELETE /geo')).toHaveLength(1))
  })

  it('只有手工放的：写明是手工放的，能下载，没有删除', async () => {
    fakeApi({ 'GET /geo': { ...NOTHING, database: BY_HAND } })
    renderWithApp(<CityDatabase />)
    expect(await screen.findByTestId('geo-status')).toHaveTextContent(
      c.installedManual({
        kind: 'GeoLite2-City',
        date: formatUtcDate(BY_HAND.built_at),
        size: formatBytes(BY_HAND.size),
      }),
    )
    expect(screen.getByRole('button', { name: c.download })).toBeEnabled()
    expect(screen.queryByRole('button', { name: c.remove })).toBeNull()
  })

  it('手工放的比下载来的新：写明下载来的没有在用，更新和删除管的是它', async () => {
    fakeApi({ 'GET /geo': { ...NOTHING, database: BY_HAND, downloaded: DOWNLOADED } })
    renderWithApp(<CityDatabase />)
    expect(await screen.findByText(c.unused({ date: formatUtcDate(DOWNLOADED.built_at) }))).toBeVisible()
    expect(screen.getByTestId('geo-status')).toHaveTextContent('GeoLite2-City')
    expect(screen.getByRole('button', { name: c.update })).toBeEnabled()
    expect(screen.getByRole('button', { name: c.remove })).toBeEnabled()
  })

  it('更早的 controller 没有这个接口：整行不出现', async () => {
    const api = fakeApi({})
    renderWithApp(<CityDatabase />)
    await waitFor(() => expect(api.callsTo('GET /geo')).toHaveLength(1))
    expect(screen.queryByText(c.label)).toBeNull()
  })
})

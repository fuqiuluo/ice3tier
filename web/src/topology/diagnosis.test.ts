import { describe, expect, it } from 'vitest'

import {
  type DirectResult,
  type DirectSide,
  type HostReport,
  type NodeDetail,
  type PathResult,
  type PathView,
  type TestView,
} from '@/api/types'
import { t } from '@/i18n'
import { direct, makeNode, viaRelays } from '@/test/fixtures'

import { type Check, checks, verdict } from './checks'
import { type DiagnosisInput, fastest, measuredPaths, routeName, steps, widest } from './diagnosis'
import { reportJson, reportText } from './report'

const d = t.diagnosis

function detail(id: number, name: string, extra: Partial<NodeDetail> = {}): NodeDetail {
  return {
    ...makeNode(id, name),
    endpoints: [],
    observed_endpoint: null,
    mapping_varies: false,
    flows: 0,
    tx_bytes: 0,
    rx_bytes: 0,
    reported_secs_ago: 3,
    ...extra,
  }
}

const A = detail(1, 'a')
const B = detail(2, 'b')
const NODES = [A, B, detail(3, 'r')]

const ref = (node: NodeDetail) => ({ id: node.id, name: node.name, virtual_ip: node.virtual_ip })

const PATH: PathView = {
  forward: {
    from: ref(A),
    to: ref(B),
    source: 'query',
    route: direct('203.0.113.2:1'),
    rtt_ms: 10,
    age_secs: 0,
    since: null,
  },
  reverse: {
    from: ref(B),
    to: ref(A),
    source: 'query',
    route: direct('203.0.113.1:1'),
    rtt_ms: 10,
    age_secs: 0,
    since: null,
  },
}

const latency = (avgMs: number, loss = 0) => ({
  probes: 100,
  answered: 100,
  min_us: (avgMs - 1) * 1000,
  avg_us: avgMs * 1000,
  p95_us: (avgMs + 2) * 1000,
  jitter_us: 500,
  loss_permille: loss,
  loss_up_permille: null,
  loss_down_permille: null,
  same_path: 100,
  interval_ms: 20,
  duration_ms: 2000,
})

const DIRECT: DirectResult = {
  state: 'done',
  ok: true,
  kind: 'lan',
  elapsed_ms: null,
  already: true,
  problem: null,
  sides: [],
}

const DIRECT_PATH: PathResult = {
  state: 'done',
  route: direct('203.0.113.2:1'),
  picked_by: ['direct'],
  problem: null,
  latency: latency(10),
  cost_us: 12_000,
  hops: [],
  relay_leg: null,
  throughput: null,
}

const RELAY_PATH: PathResult = {
  state: 'done',
  route: viaRelays(3),
  picked_by: ['direct_first'],
  problem: null,
  latency: latency(30),
  cost_us: 33_000,
  hops: [],
  relay_leg: 'udp',
  throughput: null,
}

const TEST: TestView = {
  id: 7,
  network: 1,
  a: ref(A),
  b: ref(B),
  state: 'done',
  request: { items: ['direct', 'direct_quality', 'relay_quality', 'route'], throughput: false, via: [] },
  started_at: 1_794_000_000,
  finished_at: 1_794_000_012,
  matrix: null,
  error: null,
  direct: DIRECT,
  direct_quality: DIRECT_PATH,
  relay_quality: [RELAY_PATH],
  route: null,
  notes: [],
}

const input = (extra: Partial<DiagnosisInput> = {}): DiagnosisInput => ({
  a: A,
  b: B,
  path: PATH,
  test: TEST,
  nodes: NODES,
  ...extra,
})

function host(node: number, extra: Partial<HostReport> = {}): HostReport {
  return {
    node,
    state: 'done',
    problem: null,
    system: { os: 'Linux', kernel: null, arch: 'x86_64', cpu_model: null, cores: 2, uptime_secs: null },
    cpu: { system_percent: 5, process_percent: 1 },
    cpu_peak: { system_percent: 20, process_percent: 30 },
    load_x100: [10, 10, 10],
    memory: { total_bytes: 1000, available_bytes: 500, process_rss_bytes: 10 },
    process: null,
    connections: null,
    to_peer: null,
    ...extra,
  }
}

describe('逐项检查', () => {
  const status = (list: Check[], key: Check['key']) => list.find((item) => item.key === key)?.status
  const value = (list: Check[], key: Check['key']) => list.find((item) => item.key === key)?.value

  it('都好：每一项都有结果，总评正常；没要主机数据的三项写为什么', () => {
    const list = checks(input())
    expect(status(list, 'connectivity')).toBe('pass')
    expect(value(list, 'connectivity')).toContain(t.path.forward({ a: 'a', b: 'b' }))
    expect(status(list, 'direct')).toBe('pass')
    expect(status(list, 'latency')).toBe('pass')
    expect(value(list, 'latency')).toBe(
      d.value.latency({ avg: t.common.ms({ n: 10 }), path: t.tests.qualityDirect, p95: t.common.ms({ n: 12 }) }),
    )
    expect(status(list, 'loss')).toBe('pass')
    expect(status(list, 'throughput')).toBe('skip')
    expect(value(list, 'throughput')).toBe(d.note.noThroughput)
    expect(status(list, 'cpu')).toBe('skip')
    expect(value(list, 'cpu')).toBe(d.hostNotReported)
    expect(verdict(list, TEST)).toEqual({ tone: 'ok', title: d.verdict.ok })
  })

  it('还没诊断：现在就知道的照常有结果，要量的写"还没有诊断"，总评是还没有诊断', () => {
    const list = checks(input({ test: undefined }))
    expect(status(list, 'connectivity')).toBe('pass')
    expect(status(list, 'direct')).toBe('skip')
    expect(value(list, 'latency')).toBe(d.note.notTested)
    expect(verdict(list, undefined).tone).toBe('none')
  })

  it('不在线、不是对端：连通性异常，总评异常', () => {
    const offline = checks(input({ a: { ...A, online: false } }))
    expect(status(offline, 'connectivity')).toBe('fail')
    expect(value(offline, 'connectivity')).toBe(d.value.offline({ name: 'a' }))
    const notPeers = checks(
      input({ path: { ...PATH, forward: { ...PATH.forward, source: 'not_peers', route: null } } }),
    )
    expect(value(notPeers, 'connectivity')).toBe(d.value.notPeers)
    expect(verdict(notPeers, TEST)).toEqual({ tone: 'fail', title: d.verdict.fail({ n: 1 }) })
  })

  it('能直连但现在经中继：路由选择要注意；到中继走 TCP：传输要注意', () => {
    const list = checks(
      input({
        path: { ...PATH, reverse: { ...PATH.reverse, route: viaRelays(3), relay_leg: 'tcp', reason: '中继更近' } },
      }),
    )
    expect(status(list, 'routing')).toBe('warn')
    expect(value(list, 'routing')).toBe(
      d.value.directUnused({ direction: t.path.forward({ a: 'b', b: 'a' }), route: t.routes.via({ hops: 'r' }) }),
    )
    expect(list.find((item) => item.key === 'routing')?.note).toBe('中继更近')
    expect(status(list, 'transport')).toBe('warn')
    expect(value(list, 'transport')).toBe(d.value.tcp({ direction: t.path.forward({ a: 'b', b: 'a' }) }))
    expect(verdict(list, TEST)).toEqual({ tone: 'warn', title: d.verdict.warn({ n: 2 }) })
  })

  it('不能直连：直连要注意，写原因；UDP 不通、对称型 NAT：NAT 与 UDP 要注意', () => {
    const test: TestView = {
      ...TEST,
      direct: {
        ...DIRECT,
        ok: false,
        kind: null,
        problem: { code: 'mapping_varies', node: 2, message: '' },
        sides: [
          {
            node: 2,
            ok: false,
            already: false,
            kind: null,
            elapsed_ms: null,
            failure: null,
            udp: false,
            mapping_varies: true,
            candidates: 1,
          },
        ],
      },
    }
    const list = checks(input({ test }))
    expect(status(list, 'direct')).toBe('warn')
    expect(list.find((item) => item.key === 'direct')?.note).toBe(
      t.tests.problemOf({ node: 'b', text: t.tests.problems.mapping_varies }),
    )
    expect(status(list, 'nat')).toBe('warn')
    expect(value(list, 'nat')).toBe([d.value.udpBlocked({ name: 'b' }), d.value.symmetric({ name: 'b' })].join(' · '))
  })

  const side = (
    node: number,
    diverted: DirectSide['diverted'],
    extra: Partial<Omit<DirectSide, 'node' | 'diverted'>> = {},
  ): DirectSide => ({
    node,
    ok: true,
    already: false,
    kind: 'reachable',
    elapsed_ms: 40,
    failure: null,
    udp: true,
    mapping_varies: false,
    diverted,
    candidates: 1,
    ...extra,
  })
  const failedSide = (node: number, diverted: DirectSide['diverted'], extra: Partial<DirectSide> = {}) =>
    side(node, diverted, { ok: false, kind: null, elapsed_ms: null, failure: 'timeout', ...extra })
  const nat = (list: Check[]) => list.find((item) => item.key === 'nat')

  it('各处看到的公网地址不一样（可能有流量经梯子或 VPN 出去）：NAT 与 UDP 要注意，先说它，建议在梯子里加直连规则', () => {
    const sides = [failedSide(2, 'addresses', { mapping_varies: true, failure: 'mapping_varies' })]
    const test: TestView = { ...TEST, direct: { ...DIRECT, ok: false, kind: null, sides } }
    const list = checks(input({ test }))
    expect(status(list, 'nat')).toBe('warn')
    expect(value(list, 'nat')).toBe([d.value.diverted({ name: 'b' }), d.value.symmetric({ name: 'b' })].join(' · '))
    expect(nat(list)?.advice).toBe(d.advice.diverted({ name: 'b' }))
    // 没有测过直连时，看节点上报的。
    const reported = checks(input({ test: undefined, b: { ...B, diverted: 'addresses' } }))
    expect(value(reported, 'nat')).toBe(d.value.diverted({ name: 'b' }))
    expect(reportText(input({ test }), 1_794_000_100)).toContain(t.tests.divertedAddresses)
  })

  it('只是默认路由在梯子或 VPN 上：直连通着就只是说明，不影响总评；直连真的没打通才算可能的原因', () => {
    // 在梯子里给 i3t 加了直连规则之后就是这样：包照样先进梯子的网卡，直连照样通。
    const fine: TestView = { ...TEST, direct: { ...DIRECT, sides: [side(2, 'default_route')] } }
    const list = checks(input({ test: fine }))
    expect(status(list, 'nat')).toBe('pass')
    expect(nat(list)?.note).toBe(d.note.defaultRoute({ name: 'b' }))
    expect(verdict(list, fine)).toEqual(verdict(checks(input()), TEST))
    expect(reportText(input({ test: fine }), 1_794_000_100)).toContain(t.tests.divertedDefaultRoute)
    // 没有测过直连，节点报的也只是这一条：一样只是说明。
    const reported = checks(input({ test: undefined, b: { ...B, diverted: 'default_route' } }))
    expect(status(reported, 'nat')).toBe('pass')

    const failedDirect = {
      ...DIRECT,
      ok: false,
      kind: null,
      problem: { code: 'timeout', node: 2, message: '' },
      sides: [failedSide(1, 'no'), failedSide(2, 'default_route')],
    }
    const failing = checks(input({ test: { ...TEST, direct: failedDirect } }))
    expect(status(failing, 'nat')).toBe('warn')
    expect(value(failing, 'nat')).toBe(d.value.defaultRoute({ name: 'b' }))
    expect(nat(failing)?.advice).toBe(d.advice.diverted({ name: 'b' }))
    // 只有发起的一端报了（另一端缺报，controller 照样算这一项做完了）：不知道另一端打没打，只是说明。
    const oneSide = { ...failedDirect, sides: [failedSide(2, 'default_route')] }
    const unanswered = checks(input({ test: { ...TEST, direct: oneSide } }))
    expect(status(unanswered, 'nat')).toBe('pass')
    expect(nat(unanswered)?.note).toBe(d.note.defaultRoute({ name: 'b' }))
  })

  it('直连没有真的试完、配置挡住了、或者没有对端的地址：默认路由在梯子上照样只是说明', () => {
    const reported = { b: { ...B, diverted: 'default_route' as const } }
    const directs: DirectResult[] = [
      // 测试还在进行、跳过了（只经中继）、没有上报：ok 都是 false，但没有试过。
      { ...DIRECT, state: 'pending', ok: false, kind: null, already: false, sides: [] },
      {
        ...DIRECT,
        state: 'skipped',
        ok: false,
        kind: null,
        already: false,
        problem: { code: 'relay_only', node: 2, message: '' },
        sides: [],
      },
      {
        ...DIRECT,
        state: 'failed',
        ok: false,
        kind: null,
        already: false,
        problem: { code: 'no_report', node: 2, message: '' },
        sides: [],
      },
      // 试完了，但两个节点都只主动连接：不是梯子的事。
      {
        ...DIRECT,
        ok: false,
        kind: null,
        already: false,
        problem: { code: 'dial_out_only', node: 1, message: '' },
        sides: [failedSide(2, 'default_route', { failure: 'dial_out_only' })],
      },
      // 试完了，但 a 手上没有 b 的地址（b 还没上报）：只有 b 一端在打，没打通不是梯子的事。
      {
        ...DIRECT,
        ok: false,
        kind: null,
        already: false,
        problem: { code: 'no_candidates', node: 1, message: '' },
        sides: [failedSide(1, 'no', { failure: 'no_candidates', candidates: 0 }), failedSide(2, 'default_route')],
      },
    ]
    for (const result of directs) {
      const list = checks(input({ ...reported, test: { ...TEST, direct: result } }))
      const label = `${result.state} ${result.problem?.code ?? ''}`
      expect(status(list, 'nat'), label).toBe('pass')
      expect(nat(list)?.note, label).toBe(d.note.defaultRoute({ name: 'b' }))
    }
  })

  it('汇总的原因是另一端的问题时，也看这一端：没有对端的地址时默认路由在梯子上照样只是说明', () => {
    // a 手上没有 b 的地址；b 在对称型 NAT 后面，默认路由在梯子上。controller 汇总时先挑映射随对端变化。
    const sides = [
      failedSide(1, 'no', { failure: 'no_candidates', candidates: 0 }),
      failedSide(2, 'default_route', { mapping_varies: true, failure: 'mapping_varies' }),
    ]
    const test: TestView = {
      ...TEST,
      direct: { ...DIRECT, ok: false, kind: null, problem: { code: 'mapping_varies', node: 2, message: '' }, sides },
    }
    const list = checks(input({ test }))
    expect(status(list, 'nat')).toBe('warn')
    expect(value(list, 'nat')).toBe(d.value.symmetric({ name: 'b' }))
    expect(nat(list)?.note).toBe(d.note.defaultRoute({ name: 'b' }))
    expect(nat(list)?.advice).toBe(d.advice.nat({ name: 'b' }))
  })

  it('一端自己报的原因盖住了它手上没有对端的地址时，看它手上有几个：默认路由在梯子上照样只是说明', () => {
    // a 在对称型 NAT 后面，手上也没有 b 的地址：a 报的是映射随对端变化，可它没有打洞。b 的默认路由在梯子上。
    const sides = [
      failedSide(1, 'no', { mapping_varies: true, failure: 'mapping_varies', candidates: 0 }),
      failedSide(2, 'default_route'),
    ]
    const direct = {
      ...DIRECT,
      ok: false,
      kind: null,
      problem: { code: 'mapping_varies', node: 1, message: '' },
      sides,
    }
    const list = checks(input({ test: { ...TEST, direct } }))
    expect(status(list, 'nat')).toBe('warn')
    expect(value(list, 'nat')).toBe(d.value.symmetric({ name: 'a' }))
    expect(nat(list)?.note).toBe(d.note.defaultRoute({ name: 'b' }))
    // 旧版本的节点不报手上有几个（`null`）：照旧按它报的原因算。
    const old = sides.map((side) => ({ ...side, candidates: null }))
    const reported = checks(input({ test: { ...TEST, direct: { ...direct, sides: old } } }))
    expect(value(reported, 'nat')).toBe(
      [d.value.symmetric({ name: 'a' }), d.value.defaultRoute({ name: 'b' })].join(' · '),
    )
  })

  it('有别的问题时，默认路由在梯子上的说明不丢；建议先给更确定的问题，不管它在哪一端', () => {
    // a 只是默认路由在梯子上（已经加了直连规则），b 在对称型 NAT 后面。
    const sides = [side(1, 'default_route'), failedSide(2, 'no', { mapping_varies: true, failure: 'mapping_varies' })]
    const test: TestView = {
      ...TEST,
      direct: { ...DIRECT, ok: false, kind: null, problem: { code: 'mapping_varies', node: 2, message: '' }, sides },
    }
    const list = checks(input({ test }))
    expect(status(list, 'nat')).toBe('warn')
    expect(value(list, 'nat')).toBe([d.value.defaultRoute({ name: 'a' }), d.value.symmetric({ name: 'b' })].join(' · '))
    // 对称型 NAT 比只是默认路由在梯子上确定：建议给它的。
    expect(nat(list)?.advice).toBe(d.advice.nat({ name: 'b' }))
    // 没有测直连：a 的说明和 b 的告警一起写。
    const untested = checks(
      input({ test: undefined, a: { ...A, diverted: 'default_route' }, b: { ...B, mapping_varies: true } }),
    )
    expect(status(untested, 'nat')).toBe('warn')
    expect(nat(untested)?.note).toBe(d.note.defaultRoute({ name: 'a' }))
    expect(nat(untested)?.advice).toBe(d.advice.nat({ name: 'b' }))
    // UDP 和映射都不知道（不在线、没有观察点）：说没测，但默认路由在梯子上的说明不丢。
    const unknown = checks(
      input({
        test: undefined,
        a: { ...A, online: false, mapping_varies: null },
        b: { ...B, online: false, mapping_varies: null, diverted: 'default_route' },
      }),
    )
    expect(status(unknown, 'nat')).toBe('skip')
    expect(nat(unknown)?.note).toBe(d.note.defaultRoute({ name: 'b' }))
    // UDP 不通排在最前，哪怕它在 b。
    const blocked = checks(input({ test: undefined, a: { ...A, diverted: 'addresses' }, b: { ...B, no_udp: true } }))
    expect(nat(blocked)?.advice).toBe(d.advice.udp({ name: 'b' }))
  })

  it('丢包到 1% 注意，到 5% 异常；抖动到 10 ms 注意', () => {
    const test = (loss: number, jitter = 500): TestView => ({
      ...TEST,
      direct_quality: { ...DIRECT_PATH, latency: { ...latency(10, loss), jitter_us: jitter } },
    })
    expect(status(checks(input({ test: test(10) })), 'loss')).toBe('warn')
    expect(status(checks(input({ test: test(60) })), 'loss')).toBe('fail')
    expect(status(checks(input({ test: test(0, 12_000) })), 'jitter')).toBe('warn')
  })

  it('两端主机：i3t 占满一个核、内存不够、到对端的连接丢包', () => {
    const test: TestView = {
      ...TEST,
      hosts: [
        host(1, {
          cpu_peak: { system_percent: 95, process_percent: 99 },
          memory: { total_bytes: 1000, available_bytes: 50, process_rss_bytes: null },
        }),
        host(2, {
          to_peer: {
            route: direct('203.0.113.1:1'),
            rtt_us: 10_000,
            cwnd_bytes: 1,
            mtu: 1420,
            congestion: 'bbr',
            sent_packets: 1000,
            lost_packets: 50,
            lost_bytes: 0,
            congestion_events: 0,
            bytes_sent: 0,
            bytes_received: 0,
            age_secs: 1,
          },
        }),
      ],
    }
    const list = checks(input({ test }))
    expect(status(list, 'cpu')).toBe('warn')
    expect(value(list, 'cpu')).toBe(
      [d.value.side({ name: 'a', value: '99%' }), d.value.side({ name: 'b', value: '30%' })].join(' · '),
    )
    expect(status(list, 'memory')).toBe('warn')
    // 计数是每一端发出的：b 发出的丢了 5%，是 b → a 这个方向不好。
    expect(status(list, 'connection')).toBe('warn')
    expect(value(list, 'connection')).toBe(d.value.sent({ name: 'b', loss: '5%' }))
    expect(list.find((item) => item.key === 'connection')?.advice).toBe(
      d.advice.connection({ direction: t.path.forward({ a: 'b', b: 'a' }), loss: '5%' }),
    )
    // 要注意、异常的项都有建议。
    expect(list.find((item) => item.key === 'cpu')?.advice).toBe(d.advice.cpu({ name: 'a' }))
  })

  it('主机数据：旧版本的节点不报、诊断还在跑，各写各的', () => {
    const old = checks(
      input({
        test: {
          ...TEST,
          hosts: [
            host(1, { state: 'skipped', problem: { code: 'not_supported', node: 1, message: '' } }),
            host(2, { state: 'skipped', problem: { code: 'not_supported', node: 2, message: '' } }),
          ],
        },
      }),
    )
    expect(value(old, 'cpu')).toBe(d.hostTooOld)
    const running = checks(input({ test: { ...TEST, hosts: [host(1, { state: 'pending' }), host(2)] } }))
    expect(status(running, 'memory')).not.toBe('skip')
  })

  it('版本不同：提示；上报过时：注意', () => {
    const list = checks(
      input({ a: { ...A, version: '0.1.22' }, b: { ...B, version: '0.1.23', reported_secs_ago: 300 } }),
    )
    expect(status(list, 'version')).toBe('info')
    expect(value(list, 'version')).toBe(d.value.versionDiffer({ a: 'a', av: '0.1.22', b: 'b', bv: '0.1.23' }))
    expect(status(list, 'report')).toBe('warn')
  })
})

describe('测了的路和进度', () => {
  it('最低延迟取平均最低的那条；吞吐取上下行里慢的那个最高的', () => {
    const paths = measuredPaths(TEST)
    expect(fastest(paths)?.direct).toBe(true)
    expect(widest(paths)).toBeNull()
  })

  it('进度：只列要了的项；几条中继路径合成一项，还有在测的就是在测', () => {
    const running: TestView = {
      ...TEST,
      state: 'running',
      relay_quality: [RELAY_PATH, { ...RELAY_PATH, state: 'pending' }],
      hosts: [host(1), host(2, { state: 'pending' })],
    }
    expect(steps(running)).toEqual([
      { key: 'direct', state: 'done' },
      { key: 'direct_quality', state: 'done' },
      { key: 'relay_quality', state: 'pending' },
      { key: 'host', state: 'pending' },
    ])
  })

  it('路的说法和拓扑一样：直连、经 r', () => {
    expect(routeName(direct('1.2.3.4:5'), NODES)).toBe(t.routes.direct)
    expect(routeName(viaRelays(3), NODES)).toBe(t.routes.via({ hops: 'r' }))
    expect(routeName(null, NODES)).toBe(t.tests.noRoute)
  })
})

describe('完整输出', () => {
  it('文本报告：两端、结论、现在怎么走、这次诊断的每一项', () => {
    const text = reportText(input({ test: { ...TEST, hosts: [host(1), host(2)] } }), 1_794_000_100)
    expect(text).toContain(d.report.title)
    expect(text).toContain(d.verdict.ok)
    expect(text).toContain(t.path.forward({ a: 'a', b: 'b' }))
    expect(text).toContain(d.report.test({ id: 7, state: t.tests.state.done }))
    expect(text).toContain(t.routes.via({ hops: 'r' }))
    expect(text).toContain(d.host.cpuValue({ system: '20%', process: '30%' }))
  })

  it('有要注意的项时报告里有建议', () => {
    const text = reportText(
      input({ path: { ...PATH, reverse: { ...PATH.reverse, route: viaRelays(3), relay_leg: 'tcp' } } }),
      1_794_000_100,
    )
    expect(text).toContain(d.adviceTitle)
    expect(text).toContain(d.advice.tcp({ name: 'b' }))
  })

  it('没诊断过：报告里照实说', () => {
    expect(reportText(input({ test: undefined }), 1_794_000_100)).toContain(d.report.noTest)
  })

  it('JSON 原样带上两端、路和诊断', () => {
    const json = JSON.parse(reportJson(input(), 1_794_000_100)) as Record<string, unknown>
    expect(Object.keys(json)).toEqual(['generated_at', 'a', 'b', 'path', 'test'])
    expect((json.test as TestView).id).toBe(7)
  })
})

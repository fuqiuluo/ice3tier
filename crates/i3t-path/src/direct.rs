//! 到一个对端的直连：候选地址、验证、打洞的重试、在用地址的保活。
//!
//! 这里是一台不做 I/O 的状态机：外面告诉它时间和收到了什么，它回答该发什么、直连现在可不可用。
//! 签名和验签都在外面做，交进来的 PING / PONG 都是已经验过签名的。
//!
//! 一个地址要先验证才能用：小包往返打通后，再用 1200 字节的探测确认两个方向都能传 QUIC 握手包。
//! 大包只发往回答过本端小包的地址，避免向伪造的来源地址发大包。验证过的地址每 5 秒交替探测大小包，
//! 连续超时才撤销地址。零散丢包只提示选路器复测，仍可通过这条路发包。没有可用地址时按固定的节奏重试：
//! 每次尝试向所有候选地址发几轮 PING，并且发信令请对端同时向本端发，这就是打洞。
//!
//! # 安全性与防滥用
//!
//! - PING 可能被截获并从伪造地址重放，且签名仍然有效。因此仅凭收到 PING 得知的地址仅在极短时间（[`PINGED_TTL`]）内临时采信，
//!   需由本端发出的 PING 收到应答后方视为验证通过。
//! - 对端候选地址由其自身上报或通过信令携带，可能包含任意地址。无法发送或不合法的地址将被过滤忽略
//!   （回环、组播、广播、链路本地；本节点绑定回环的测试场景除外）；信令触发的探测最高每 [`PUNCH_ATTEMPT`] 执行一轮，
//!   重试退避按常规推进，防止对端驱使本节点持续向任意地址发送探测。
//! - 本节点的虚拟网卡接管着的网段里的地址同样不当候选（`can_probe`）：发往它们的包会进自己的网卡。
//!   范围变了，里面已有的候选、在等回答的探测和在用的地址当场作废（[`DirectPath::set_guard`]）。
//! - 每个候选地址独立维护 PING 验签配额，伪造探测无法消耗其他地址的配额。
//! - 任何知晓对端公钥的节点都可伪造局域网信标，因此信标提供的地址仅作为线索（[`DirectPath::on_lan_sighting`]）：
//!   其占用独立的有限名额（[`MAX_SIGHTED`]），不会挤占其他来源学到的候选；单条信标最多触发一次受配额限制的探测；
//!   不会重置重试节奏或退避状态，也不因此发送打洞信令；在被其他来源确认前，该地址发来的 PING 不使用候选地址独立的验签配额。
//!   公网 IPv4 地址不会因信标被标记为本地网段地址，且信标停止一段时间后本地标记也会失效。

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use i3t_model::control::{RouteHint, Signal};
use i3t_proto::probe::Size;
use i3t_proto::session::Nonce;
use i3t_underlay::ifaddr;

use crate::budget::Budget;
use crate::estimate::{Estimate, Quality, Train};
use crate::identity::{LinkId, Sent, Uplink};
use crate::report::{DirectFailureCause, DirectKind, DirectState, DirectStatus};
use crate::timing::{MAX_TIMEOUTS, PROBE_INTERVAL, PUNCH_ATTEMPT, PUNCH_BACKOFF, PUNCH_IDLE_RETRY, PUNCH_VOLLEYS, Rtt, SILENCE};
#[cfg(test)]
use crate::timing::{TICK, Wait};
use crate::vnet::Guard;

/// 一个对端最多记多少个候选地址。对端上报的、信令里带来的、探测里看到的都算。
const MAX_CANDIDATES: usize = 16;
/// 一条信令里最多取多少个端点，多出来的不要。
const MAX_SIGNALLED: usize = 8;
/// 不是对端上报的候选地址多久没有再出现就忘掉；验证过的地址多久没有新的证明就不再认它发来的包。
const CANDIDATE_TTL: Duration = Duration::from_secs(120);
/// 只是收到过对端 PING 的地址，多久之内认它发来的连接包。对端在用这个地址时每 5 秒就有一个保活 PING，
/// 三个间隔够了；别人重放一个旧的 PING，也只能让这个地址被认这么久。
const PINGED_TTL: Duration = Duration::from_secs(15);
/// 一个候选地址来的 PING 每秒最多验多少个签名，最多攒多少个。对端打洞时一轮向本端的每个候选地址各发一个，
/// 三轮在 600ms 里发完，这些都从它的同一个地址来。
const CANDIDATE_VERIFIES_PER_SEC: f64 = 25.0;
const CANDIDATE_VERIFY_BURST: f64 = 50.0;
/// 仅通过局域网信标发现的候选地址上限。对端在本节点网段上通常仅有一至两个地址（每块网卡 IPv4、IPv6 各一），
/// 即使伪造大量信标，也仅在此配额内互相淘汰。
const MAX_SIGHTED: usize = 4;
/// 信标本地网段标记的有效期（超过该时长未再收到信标则清除标记；信标每 10 秒发送一次）。
const SIGHTING_TTL: Duration = Duration::from_secs(60);
/// 单个对端由信标触发探测的速率上限与突发上限（对端每个地址每 10 秒仅发送一次信标）。
const SIGHTING_PROBES_PER_SEC: f64 = 1.0;
const SIGHTING_PROBE_BURST: f64 = 4.0;
/// 已发出 PING 的最大等待超时时间（长于单次打洞尝试，超时前迟到的 PONG 仍有效）。
const PENDING_TTL: Duration = Duration::from_secs(5);
const MAX_PENDING: usize = 64;
/// 最近探测的丢包率达到这个百分比时建议复测直连与备选路径。
const LOSS_RECHECK_PERCENT: usize = 5;
/// 同一地址上由对端 PING 触发反向验证的最小间隔，防止重放旧 PING 触发高频回探。
const REVERSE_PROBE_INTERVAL: Duration = Duration::from_secs(1);
/// 两条信令通道（controller、连接里）会把同一个打洞请求各送来一份，这么短的时间里的第二份不再处理。
const REQUEST_DEDUP: Duration = Duration::from_millis(300);
/// 对端不活跃时，验证过的地址多久没有新的证明就丢掉。
const STALE: Duration = Duration::from_secs(30);

/// 外面决定的、这个对端此刻适用的限制。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Policy<'a> {
    /// 现在需要到这个对端的直连：它是活跃的（或者网络小，不等流量就试，见 `crate::control` 的 `EAGER_DIRECT_PEERS`），
    /// 并且没有禁用直连。
    pub(crate) wanted: bool,
    /// 可以由本端主动去探测它的候选地址。对端是只主动连接的节点时不行：它不理陌生的探测，只能等它来找本端。
    pub(crate) initiate: bool,
    /// 可以和它互发打洞信令。任何一方只主动连接时不行。
    pub(crate) signal: bool,
    /// 有数据包发往该对端，但已持续一段时间未从直连收到其数据包。
    pub(crate) silent: bool,
    /// 本节点自己的候选端点，放进信令里告诉对端。
    pub(crate) local: &'a [SocketAddr],
    /// 直连是正在评估的候选路径：给在用的地址定期发探测包列来估丢包。
    pub(crate) train: bool,
}

/// 要外面去做的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    /// 向 `to` 发一个带这个随机数的 PING。
    Ping { to: SocketAddr, nonce: Nonce, size: Size },
    /// 把这条信令送给对端。
    Signal(Signal),
}

/// 直连的可用状态变了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// `addr` 验证通过，从现在起可以往它发连接的包。也可能是从一个已验证的地址换到了另一个。
    Up {
        addr: SocketAddr,
    },
    Down {
        reason: DownReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownReason {
    /// 探测连续超时。
    Timeouts,
    /// 对端不活跃了，地址也很久没有验证过。
    Stale,
}

impl DownReason {
    /// 直连因此断了时，换路的起因。
    pub(crate) const fn hint(self) -> RouteHint {
        match self {
            Self::Timeouts => RouteHint::DirectTimeouts,
            Self::Stale => RouteHint::DirectStale,
        }
    }

    /// 用于界面展示的最近一次直连失败原因。
    const fn failure(self) -> DirectFailureCause {
        match self {
            Self::Timeouts => DirectFailureCause::Timeouts,
            Self::Stale => DirectFailureCause::Stale,
        }
    }
}

/// [`DirectPath::poll`] 的结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) actions: Vec<Action>,
    pub(crate) change: Option<Change>,
}

#[derive(Debug)]
struct Candidate {
    addr: SocketAddr,
    /// 在对端上报的端点里（netmap）。
    reported: bool,
    /// 最近一次从任何来源得知这个地址。
    refreshed: Instant,
    /// 最近一次本端发往这个地址的大 PING 得到了对端签了名的大 PONG。
    proven: Option<Instant>,
    /// 最近一次从这个地址收到对端签了名的 PING。
    pinged: Option<Instant>,
    /// 最近一次在本地网段上看到对端从这个地址发的信标。[`SIGHTING_TTL`] 里没有再看到就清掉。
    sighted: Option<Instant>,
    /// 只在信标里见过：对端没有上报它，信令里没有它，也没有从它收到过对端签了名的探测或者回答。
    sighted_only: bool,
    /// 最近一次本端往这个地址发探测。
    probed: Option<Instant>,
    /// 最近一次因为收到对端从这个地址来的 PING 而反过来验证它（每个地址最多每 [`REVERSE_PROBE_INTERVAL`] 一次）。
    reverse_probed: Option<Instant>,
    /// 最近一次收到对端从该地址主动发来的探测（当时本端未向其发送探测，也未处于打洞轮次中）。
    /// 这表明本端地址本身直接可达，无需 NAT 打洞即可建立直连（见 [`DirectPath::kind`]）。
    unsolicited: Option<Instant>,
    /// 该地址 PING 的验签配额。
    budget: Budget,
}

impl Candidate {
    fn new(addr: SocketAddr, sighted_only: bool, now: Instant) -> Self {
        Self {
            addr,
            reported: false,
            refreshed: now,
            proven: None,
            pinged: None,
            sighted: None,
            sighted_only,
            probed: None,
            reverse_probed: None,
            unsolicited: None,
            budget: Budget::new(CANDIDATE_VERIFIES_PER_SEC, CANDIDATE_VERIFY_BURST, now),
        }
    }
}

#[derive(Debug)]
struct Pending {
    nonce: Nonce,
    addr: SocketAddr,
    size: Size,
    sent: Sent,
    /// 发送该探测时正处于打洞协商轮次中（近期收到过对端打洞信令）。若收到应答则判定为打洞成功
    /// （除非对端此前已主动探测到本端，见 [`Candidate::unsolicited`]）；否则判定为对端地址直接可达。
    coordinated: bool,
}

#[derive(Debug)]
struct Active {
    addr: SocketAddr,
    /// 第几次验证。
    link: LinkId,
    rtt: Rtt,
    /// 最近一次得到回答。
    confirmed: Instant,
    /// 在现在这个上联网络里回答过没有，最近一次是什么时候。没有回答过就不等间隔，马上问。
    answered: Option<Instant>,
    last_probe: Instant,
    /// 本轮保活及重试的随机数和发送时刻，最多 MAX_TIMEOUTS 个。任一应答匹配即结束整轮。
    awaiting: Vec<(Nonce, Sent)>,
    /// 同一轮保活始终使用同一种大小。
    ping_size: Size,
    /// 给选路用的延迟、抖动和丢包估计。保活和探测包列的结果都记在这里。
    estimate: Estimate,
    train: Train,
    /// 这个地址是和对端协调之后才打通的。
    punched: bool,
    /// 这个地址验证通过的时刻。
    since: Instant,
}

impl Active {
    /// `sent` 时发的大包探测刚得到了回答。
    fn new(addr: SocketAddr, link: LinkId, sent: Sent, punched: bool, now: Instant) -> Self {
        let mut estimate = Estimate::new(sent.uplink);
        estimate.sample(sent, now);
        Self {
            addr,
            link,
            rtt: Rtt::new(sent.waited(now)),
            confirmed: now,
            answered: Some(now),
            last_probe: now,
            awaiting: Vec::with_capacity(usize::from(MAX_TIMEOUTS)),
            ping_size: Size::Large,
            estimate,
            train: Train::new(),
            punched,
            since: now,
        }
    }

    fn keepalive_sent(&self, nonce: &Nonce, size: Size) -> Option<Sent> {
        if size != self.ping_size {
            return None;
        }
        self.awaiting.iter().find_map(|(pending, sent)| (pending == nonce).then_some(*sent))
    }

    fn expects(&self, nonce: &Nonce, size: Size) -> bool {
        self.keepalive_sent(nonce, size).is_some() || self.train.expected_size(nonce) == Some(size)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Punch {
    /// 下一次 `poll` 就开始第一次尝试。
    Idle,
    /// 第 `round` 次重试（0 是头一次）正在进行，已经发了 `volleys` 轮探测。
    Attempt { round: usize, started: Instant, volleys: usize },
    /// 第 `round` 次尝试失败了，等到 `until` 再试。
    Backoff { round: usize, until: Instant },
    /// 一整轮都失败了。之后候选地址有变化就立刻重来，否则到 `retry_at` 再试一次。
    Exhausted { retry_at: Instant },
}

/// 到一个对端的直连状态。
#[derive(Debug)]
pub(crate) struct DirectPath {
    candidates: Vec<Candidate>,
    pending: VecDeque<Pending>,
    active: Option<Active>,
    /// 本节点现在在哪个上联网络里。换网之前发的探测，回答了也不算。
    uplink: Uplink,
    /// 已经用到第几个编号（[`LinkId::Direct`]）。
    links: u64,
    punch: Punch,
    last_request: Option<Instant>,
    /// 最近一次从对端收到打洞信令。
    signalled: Option<Instant>,
    /// 最近一次本端发打洞请求。
    requested: Option<Instant>,
    /// 双方公网地址相同，表明处于同一 NAT 之后，对端的私有地址通常位于同一局域网内。
    same_nat: bool,
    /// 上一次因为信令立刻发一轮探测的时刻。
    signal_volley: Option<Instant>,
    /// 信标引出的探测的额度。看到头一个信标时才有。
    sighting_probes: Option<Budget>,
    /// 回环地址可以当候选：本节点自己就绑在回环上（测试里几个节点在同一台机器上）。
    loopback: bool,
    /// 最近一次尝试开始的时刻，和最近一次失败的原因：只记下来给界面看（[`DirectPath::status`]），不影响什么时候去试。
    attempted: Option<Instant>,
    failure: Option<DirectFailureCause>,
    /// 本节点的虚拟网卡接管着的网段：里面的地址不当候选（[`can_probe`](Self::can_probe)）。
    guard: Guard,
}

impl DirectPath {
    pub(crate) const fn new(uplink: Uplink) -> Self {
        Self {
            candidates: Vec::new(),
            pending: VecDeque::new(),
            active: None,
            uplink,
            links: 0,
            punch: Punch::Idle,
            last_request: None,
            signalled: None,
            requested: None,
            same_nat: false,
            signal_volley: None,
            sighting_probes: None,
            loopback: false,
            attempted: None,
            failure: None,
            guard: Guard::none(),
        }
    }

    /// 本节点的端口绑在 `local` 上时用的。绑在回环上时，对端的回环地址也可以当候选；否则那是本节点自己的回环，不该往那里发。
    /// `guard` 是此刻的保护范围：新建的对端、换了密钥重建的对端从一开始就带着它。
    pub(crate) fn for_port(local: SocketAddr, guard: Guard, uplink: Uplink) -> Self {
        Self { loopback: local.ip().is_loopback(), guard, ..Self::new(uplink) }
    }

    /// 保护范围变了（本节点的虚拟网卡装上、拆掉，或者网络换了网段）。新范围里的候选、在等回答的探测和在用的地址全部作废。
    /// 返回在用的地址是不是被撤掉了；撤掉之后下一次推进就从头尝试别的候选。
    ///
    /// 范围缩小时这里什么都学不回来：之前被拒的地址要靠调用方再报一次（[`set_reported`](Self::set_reported)），
    /// 或者等对端的下一个信标、探测。
    pub(crate) fn set_guard(&mut self, guard: Guard) -> bool {
        if guard == self.guard {
            return false;
        }
        self.guard = guard;
        self.candidates.retain(|candidate| !guard.covers(candidate.addr.ip()));
        // 发往这些地址的探测不再等回答：迟到的 PONG 认不上，恢复不了被撤掉的地址。
        self.pending.retain(|pending| !guard.covers(pending.addr.ip()));
        let withdrawn = self.active.as_ref().is_some_and(|active| guard.covers(active.addr.ip()));
        if withdrawn {
            self.active = None;
            self.punch = Punch::Idle;
        }
        withdrawn
    }

    /// 在用的地址上测到的延迟、抖动和丢包。没有在用的地址，或者估计过期了，是 `None`。
    pub(crate) fn quality(&self, now: Instant) -> Option<Quality> {
        self.active.as_ref().and_then(|active| active.estimate.quality(now))
    }

    /// 当前地址验证通过或收到保活应答的最近时刻。探测包列只更新质量，不替保活续期。换网后还没有回答过时没有。
    pub(crate) fn last_answer(&self) -> Option<Instant> {
        self.active.as_ref().and_then(|active| active.answered)
    }

    /// 在用的直连是第几次验证的。同一个地址断开后重新验证、换网之后都是新的编号，以前的测量不再算它的。
    pub(crate) fn link(&self) -> Option<LinkId> {
        self.active.as_ref().map(|active| active.link)
    }

    fn next_link(&mut self) -> LinkId {
        self.links += 1;
        LinkId::Direct(self.links)
    }

    /// 本节点换网了：在用的地址照常用，但延迟和丢包从头测，并且马上问一次它还通不通。没有在用的地址就从头试一轮，
    /// 已经发出去的探测说的是以前的网络。对端从哪里找到过本节点、和对端在不在同一个局域网里，也都是以前的事。
    pub(crate) fn uplink_changed(&mut self, uplink: Uplink) {
        self.uplink = uplink;
        self.same_nat = false;
        for candidate in &mut self.candidates {
            candidate.unsolicited = None;
            candidate.sighted = None;
        }
        self.candidates_changed();
        let link = self.next_link();
        let Some(active) = &mut self.active else { return };
        active.link = link;
        active.answered = None;
        active.awaiting.clear();
        active.estimate = Estimate::new(uplink);
        active.train = Train::new();
    }

    /// 丢包率的样本够不够。地址每次验证通过后统计都从头开始，样本不够时没看到丢包不等于没有丢包。
    pub(crate) fn loss_measured(&self) -> bool {
        self.last_answer().and_then(|at| self.quality(at)).is_some_and(|q| q.probes > 0)
    }

    /// 第一次保活超时就建议复测。重试成功后，仍看最近的保活和探测包列的丢包率。
    /// 这里只是复测信号，不能据此撤销直连或认定某个方向丢包。
    pub(crate) fn loss_suspected(&self) -> bool {
        self.in_doubt()
            || self
                .last_answer()
                .and_then(|at| self.quality(at))
                .is_some_and(|q| q.probes > 0 && q.lost * 100 >= q.probes * LOSS_RECHECK_PERCENT)
    }

    /// 在用的直连是怎么建立起来的。
    ///
    /// `Punched` 表示需要双方在同一打洞轮次中并发发送探测方可连通，`Reachable` 表示无需打洞：本端探测在打洞前即获应答
    /// （对端地址直接可达），或对端在打洞前已探测到本端（本端地址直接可达）。两端各自依据本地观测判断，
    /// 一方率先探测到另一方时双方均判定为 `Reachable`。仅在打洞信令早于对端探测到达、且本端已在该轮次中发出探测时，
    /// 本端会判定为 `Punched`；这仅表示双方在同轮次建立连接，不代表任何一方地址不可直达。
    pub(crate) fn kind(&self) -> Option<DirectKind> {
        let active = self.active.as_ref()?;
        Some(if self.is_lan(active.addr) {
            DirectKind::Lan
        } else if active.addr.ip().to_canonical().is_ipv6() {
            DirectKind::Ipv6
        } else if active.punched {
            DirectKind::Punched
        } else {
            DirectKind::Reachable
        })
    }

    /// 直连现在在哪一步，给界面看：读的是尝试和退避的状态，不改它们。
    pub(crate) fn status(&self, now: Instant) -> DirectStatus {
        let state = match (self.kind(), self.punch, self.failure) {
            (Some(_), _, _) => DirectState::Verified,
            (None, Punch::Attempt { .. }, _) => DirectState::Trying,
            (None, Punch::Idle | Punch::Backoff { .. } | Punch::Exhausted { .. }, Some(_)) => DirectState::Failed,
            (None, Punch::Idle | Punch::Backoff { .. } | Punch::Exhausted { .. }, None) => DirectState::NotTried,
        };
        let attempted_ms = self.attempted.map(|at| u64::try_from(now.saturating_duration_since(at).as_millis()).unwrap_or(u64::MAX));
        let failure = if state == DirectState::Verified { None } else { self.failure };
        DirectStatus { state, kind: self.kind(), failure, attempted_ms }
    }

    /// 在用的直连是不是局域网直连。
    pub(crate) fn is_lan_active(&self) -> bool {
        self.active.as_ref().is_some_and(|active| self.is_lan(active.addr))
    }

    /// `addr` 是不是对端在本节点所在局域网里的地址：它是私有地址，并且要么对端的信标就是在本地网段上从它发来的，
    /// 要么两边的公网地址相同。只凭"是私有地址"不算：两个不相干的网络可以用同一个私有网段。
    fn is_lan(&self, addr: SocketAddr) -> bool {
        ifaddr::is_private(addr.ip()) && (self.same_nat || self.came_from_beacon(addr))
    }

    fn came_from_beacon(&self, addr: SocketAddr) -> bool {
        self.candidates.iter().any(|candidate| candidate.addr == addr && candidate.sighted.is_some())
    }

    /// 到 `addr` 的包是不是不经过地址转换：它是私有地址，或者是从局域网信标里得知的（公网 IPv4 地址不会是，
    /// 见 [`on_lan_sighting`](Self::on_lan_sighting)）。这样的地址上的对端看到的本节点地址，应该就是本节点网卡上的地址。
    pub(crate) fn is_local_network(&self, addr: SocketAddr) -> bool {
        ifaddr::is_private(addr.ip()) || self.came_from_beacon(addr)
    }

    /// `from` 是这个对端的候选地址时，从它的验签额度里扣一次，返回扣没扣到；不是候选地址返回 `None`。
    /// 只在信标里见过的地址不算候选地址：信标谁都造得出来，凭它拿不到一份自己的额度。
    pub(crate) fn charge(&mut self, from: SocketAddr, now: Instant) -> Option<bool> {
        self.candidate_mut(from).filter(|candidate| !candidate.sighted_only).map(|candidate| candidate.budget.take(now))
    }

    /// 本节点和对端是不是在同一个 NAT 后面（两边上报的公网地址里有相同的 IP）。
    pub(crate) const fn set_same_nat(&mut self, same_nat: bool) {
        self.same_nat = same_nat;
    }

    /// 在本地网段上看到了对端的信标，来源是 `addr`。它成为一个候选地址，照样要验证过才用。返回要不要马上向它发一个探测。
    ///
    /// 任何知晓对端公钥的节点均可构造信标，因此信标仅触发有限动作：占用独立的信标候选名额
    /// （[`learn_sighted`](Self::learn_sighted)）、在配额内触发最多一次探测，并在 [`SIGHTING_TTL`] 内将该地址标记为本地网段地址。
    /// 不会重置重试节奏，也不因此发送打洞信令：局域网内无需打洞，双方收到信标后各发一次探测即可连通；
    /// 若未立即连通，该地址也会参与后续每轮重试探测。
    pub(crate) fn on_lan_sighting(&mut self, addr: SocketAddr, now: Instant, policy: &Policy<'_>) -> Option<Action> {
        // IPv4 信标仅从私有地址发送。公网 IPv4 地址不能因收到信标而被视为无需 NAT：位于 NAT 后的节点，
        // 对端观测到的是其公网地址，若误标记为本地地址将导致后续应答地址校验始终不匹配。
        let ip = addr.ip().to_canonical();
        if ip.is_ipv4() && !ifaddr::is_private(ip) {
            return None;
        }
        if !self.learn_sighted(addr, now) {
            return None;
        }
        self.candidate_mut(addr)?.sighted = Some(now);
        // 有地址在用时不为它另发。还没有开始试的也不用：下一次推进就从头尝试，那一轮探测里有它。
        let due = policy.wanted && policy.initiate && self.active.is_none() && self.punch != Punch::Idle;
        if !due {
            return None;
        }
        let budget = self.sighting_probes.get_or_insert_with(|| Budget::new(SIGHTING_PROBES_PER_SEC, SIGHTING_PROBE_BURST, now));
        if !budget.take(now) {
            return None;
        }
        let coordinated = self.signalled_recently(now);
        Some(self.probe(addr, Size::Small, coordinated, now))
    }

    /// 在用的直连地址和到它的延迟。
    pub(crate) fn active(&self) -> Option<(SocketAddr, Rtt)> {
        self.active.as_ref().map(|active| (active.addr, active.rtt))
    }

    /// 在用的直连是什么时候验证通过的。
    pub(crate) fn established_at(&self) -> Option<Instant> {
        self.active.as_ref().map(|active| active.since)
    }

    /// 手上有几个对端的候选地址。
    pub(crate) fn candidate_count(&self) -> usize {
        self.candidates.len()
    }

    /// 主动测试触发的直连重试：当前无可用直连时跳过退避，下次推进立即重新尝试，
    /// 与候选地址变更处理一致，先前的失败记录随之清除。
    pub(crate) fn retry_now(&mut self) {
        self.candidates_changed();
    }

    /// 在用的地址是不是可疑：本轮保活已超时重试。
    pub(crate) fn in_doubt(&self) -> bool {
        self.active.as_ref().is_some_and(|active| active.awaiting.len() > 1)
    }

    /// 可以认作"这个对端发来的连接包"的来源地址：本端验证过的，加上刚收到过对端签了名的 PING 的。
    ///
    /// 后一种是为了对端先验证完、先改走直连的时候：它的包会比本端的反向验证早到一步。PING 可以被人重放，
    /// 所以这种地址只认 [`PINGED_TTL`] 那么久；同一个地址还被别的对端认领时谁优先，由收包表那边决定。
    pub(crate) fn sources(&self, now: Instant) -> impl Iterator<Item = SocketAddr> + '_ {
        let within = move |at: Option<Instant>, ttl: Duration| at.is_some_and(|at| now.saturating_duration_since(at) < ttl);
        let fresh = move |candidate: &&Candidate| within(candidate.proven, CANDIDATE_TTL) || within(candidate.pinged, PINGED_TTL);
        self.candidates.iter().filter(fresh).map(|candidate| candidate.addr)
    }

    /// netmap 里对端上报的端点。每次 netmap 更新都调用。返回里面有没有新的候选地址。
    pub(crate) fn set_reported(&mut self, endpoints: &[SocketAddr], now: Instant) -> bool {
        for candidate in &mut self.candidates {
            candidate.reported = endpoints.contains(&candidate.addr);
        }
        let mut appeared = false;
        for &addr in endpoints.iter().take(MAX_CANDIDATES) {
            appeared |= self.learn(addr, now);
            if let Some(candidate) = self.candidate_mut(addr) {
                candidate.reported = true;
            }
        }
        if appeared {
            self.candidates_changed();
        }
        appeared
    }

    /// 本节点自己的候选端点变了（换了网络、拿到了新的反射地址）。
    pub(crate) fn local_changed(&mut self) {
        self.candidates_changed();
    }

    /// 对端发来打洞信令。返回要发的东西：对请求的回答，以及立刻向它的候选地址发的一轮探测。
    pub(crate) fn on_signal(&mut self, signal: &Signal, now: Instant, policy: &Policy<'_>) -> Vec<Action> {
        if !policy.signal {
            return Vec::new();
        }
        let (endpoints, is_request) = match signal {
            Signal::PunchRequest { endpoints } => (endpoints, true),
            Signal::PunchReply { endpoints } => (endpoints, false),
        };
        if is_request {
            if self.last_request.is_some_and(|last| now.saturating_duration_since(last) < REQUEST_DEDUP) {
                return Vec::new();
            }
            self.last_request = Some(now);
        }
        for &addr in endpoints.iter().take(MAX_SIGNALLED) {
            self.learn(addr, now);
        }
        self.signalled = Some(now);
        let mut actions = Vec::new();
        if is_request {
            actions.push(Action::Signal(Signal::PunchReply { endpoints: policy.local.to_vec() }));
        }
        // 信令引出的探测最多每 `PUNCH_ATTEMPT` 一轮：对端发多少信令，本节点也只按一次尝试的节奏发。
        let volley_due = self.signal_volley.is_none_or(|at| now.saturating_duration_since(at) >= PUNCH_ATTEMPT);
        if self.active.is_none() && volley_due {
            // 对端此刻正在向本端发探测。本端也立刻发，并把这一次尝试的节奏对齐到现在，后面两轮跟着来。
            let round = match self.punch {
                Punch::Idle => 0,
                Punch::Attempt { round, started, .. } if now.saturating_duration_since(started) < PUNCH_ATTEMPT => round,
                // 上一轮已失败（或已到达失败判定时刻），推进至下一轮：退避按常规递进，
                // 防止外部信令导致本节点停留在低退避档位。
                Punch::Attempt { round, .. } | Punch::Backoff { round, .. } => round + 1,
                Punch::Exhausted { .. } => PUNCH_BACKOFF.len(),
            };
            self.signal_volley = Some(now);
            self.punch = Punch::Attempt { round, started: now, volleys: 1 };
            self.attempted = Some(now);
            actions.extend(self.volley(now));
        }
        actions
    }

    /// 从 `from` 收到了对端的 PING（签名已经验过，PONG 由外面去回）。返回要不要向 `from` 发一个反方向的 PING。
    pub(crate) fn on_ping(&mut self, from: SocketAddr, size: Size, now: Instant) -> Option<Action> {
        self.learn(from, now);
        let quiet = |at: Option<Instant>| at.is_none_or(|at| now.saturating_duration_since(at) >= PENDING_TTL);
        let in_round = !quiet(self.signalled);
        // 反向验证能够获答，依赖对端刚刚从该地址向本端发起了探测。若本端近期发过打洞请求，该探测通常由请求触发，
        // 因此所建立的连接归类为打洞成功，与收到对端信令情形一致（见 [`Pending::coordinated`]）。
        let coordinated = in_round || !quiet(self.requested);
        let in_use = self.active.as_ref().is_some_and(|active| active.addr == from);
        // 不可发送、不合法或超出候选容量上限的地址不执行反向验证：本端仅接受候选地址的数据包，
        // 即使验证通过也无法使用；同时将反向验证时间戳保存在候选条目中可限制状态内存上限。
        let candidate = self.candidate_mut(from)?;
        candidate.pinged = Some(now);
        if !in_round && quiet(candidate.probed) {
            candidate.unsolicited = Some(now);
        }
        // 大包可能是上一轮验证的第二步，抵达时已过反向探测间隔。照常记录来源，只让小包发起反向验证。
        if in_use || size == Size::Large {
            return None;
        }
        // 按地址记录上次反向验证时刻而非仅检查待应答队列：避免双方在非主用地址上循环互探。
        // 本端先前主动发出的探测不计入限频：其可能因对端未识别本端或 NAT 拦截而丢失，
        // 若等待 300ms 后的下一轮探测，期间对端率先建连并拨号会导致首轮握手 RTT 被拉高数百毫秒。
        if candidate.reverse_probed.is_some_and(|at| now.saturating_duration_since(at) < REVERSE_PROBE_INTERVAL) {
            return None;
        }
        candidate.reverse_probed = Some(now);
        Some(self.probe(from, Size::Small, coordinated, now))
    }

    /// 检查是否向 `from` 发送过带该随机数的 PING 且仍在等待应答（验签前预过滤，避免无效验签开销）。
    pub(crate) fn expects_pong(&self, from: SocketAddr, nonce: &Nonce, size: Size) -> bool {
        self.pending_index(from, nonce, size).is_some()
            || self.active.as_ref().is_some_and(|active| active.addr == from && active.expects(nonce, size))
    }

    fn pending_index(&self, from: SocketAddr, nonce: &Nonce, size: Size) -> Option<usize> {
        self.pending.iter().position(|pending| {
            pending.nonce == *nonce && pending.addr == from && pending.size == size && pending.sent.uplink == self.uplink
        })
    }

    /// 在用地址的探测不参与候选验证。探测包列只计入质量，不能重置保活超时。
    fn on_active_pong(&mut self, from: SocketAddr, nonce: &Nonce, size: Size, now: Instant) -> bool {
        let Some(active) = self.active.as_mut().filter(|active| active.addr == from) else { return false };
        let Some(sent) = active.keepalive_sent(nonce, size) else {
            active.train.on_reply(&(*nonce, size), now, &mut active.estimate);
            return true;
        };
        if sent.waited(now) <= PENDING_TTL && active.estimate.sample(sent, now) {
            match active.answered.replace(now) {
                Some(_) => active.rtt.update(sent.waited(now)),
                // 这个网络里的头一个回答：之前的延迟是以前那个网络的。
                None => active.rtt = Rtt::new(sent.waited(now)),
            }
            active.confirmed = now;
            active.awaiting.clear();
            active.ping_size = size.alternate();
            if let Some(candidate) = self.candidate_mut(from) {
                candidate.proven = Some(now);
            }
        }
        true
    }

    /// 候选的小包回答触发同一地址的大包验证。另取随机数，独立计时，避免把两次往返相加当成 RTT。
    pub(crate) fn on_small_pong(&mut self, from: SocketAddr, nonce: &Nonce, now: Instant) -> Option<Action> {
        if self.on_active_pong(from, nonce, Size::Small, now) {
            return None;
        }
        let index = self.pending_index(from, nonce, Size::Small)?;
        let answered = self.pending.remove(index)?;
        if answered.sent.waited(now) > PENDING_TTL {
            return None;
        }
        Some(self.probe(from, Size::Large, answered.coordinated, now))
    }

    /// 只有大包往返通过才能启用直连。
    pub(crate) fn on_large_pong(&mut self, from: SocketAddr, nonce: &Nonce, now: Instant) -> Option<Change> {
        if self.on_active_pong(from, nonce, Size::Large, now) {
            return None;
        }
        let index = self.pending_index(from, nonce, Size::Large)?;
        let answered = self.pending.remove(index)?;
        if answered.sent.waited(now) > PENDING_TTL {
            return None;
        }
        // 探测发出后，该地址可能已被其他候选淘汰。对端签名的应答是最强证明，因此重新记录；
        // 若无法写入（候选表已满且均为对端上报的地址）则放弃使用，因为收包仅接受候选表中的地址。
        self.learn(from, now);
        self.candidate_mut(from)?.proven = Some(now);
        match &mut self.active {
            // 局域网直连无条件优先：已经在用公网地址时，局域网地址验证通过就换过去。别的情况先到先得。
            Some(active) if !ifaddr::is_private(from.ip()) || ifaddr::is_private(active.addr.ip()) => None,
            Some(_) | None => {
                let unsolicited = self.candidates.iter().any(|candidate| {
                    candidate.addr == from && candidate.unsolicited.is_some_and(|at| now.saturating_duration_since(at) < PENDING_TTL)
                });
                self.pending.retain(|pending| pending.addr != from);
                let link = self.next_link();
                self.active = Some(Active::new(from, link, answered.sent, answered.coordinated && !unsolicited, now));
                self.punch = Punch::Idle;
                self.failure = None;
                Some(Change::Up { addr: from })
            }
        }
    }

    /// `wanted` 同 [`Policy::wanted`]：不需要直连时在用的地址不再保活，等得太久就丢掉。
    #[cfg(test)]
    pub(crate) fn waits(&self, wanted: bool, now: Instant) -> Vec<Wait> {
        // 写着 `_` 的没有要等的事：候选地址（各自的有效期在读的时候看）、身份、配置和额度、只给界面看的记录。
        let Self {
            candidates: _,
            pending,
            active,
            uplink: _,
            links: _,
            punch,
            last_request: _,
            signalled: _,
            requested: _,
            same_nat: _,
            signal_volley: _,
            sighting_probes: _,
            loopback: _,
            attempted: _,
            failure: _,
            guard: _,
        } = self;
        let mut waits: Vec<Wait> =
            pending.iter().map(|pending| Wait::from("候选地址的验证", pending.sent.at, PENDING_TTL + TICK)).collect();
        if let Some(active) = active {
            // 写着 `_` 的都是测量结果和这个地址的身份。
            let Active {
                addr: _,
                link: _,
                rtt,
                confirmed,
                answered: _,
                last_probe: _,
                awaiting,
                ping_size: _,
                estimate: _,
                train,
                punched: _,
                since: _,
            } = active;
            if wanted {
                waits.extend(awaiting.last().map(|(_, sent)| Wait::from("直连的保活", sent.at, rtt.probe_timeout())));
                waits.extend(train.waits(rtt.probe_timeout(), now));
            } else {
                waits.push(Wait::from("不用的直连", *confirmed, STALE + TICK));
            }
        }
        waits.extend(match *punch {
            Punch::Idle => None,
            Punch::Attempt { round: _, started, volleys: _ } => Some(Wait::from("一次打洞", started, PUNCH_ATTEMPT)),
            Punch::Backoff { round: _, until } => {
                Some(Wait { what: "打洞的退避", until, longest: PUNCH_BACKOFF[PUNCH_BACKOFF.len() - 1] })
            }
            Punch::Exhausted { retry_at } => Some(Wait { what: "下一轮打洞", until: retry_at, longest: PUNCH_IDLE_RETRY }),
        });
        waits
    }

    /// 推进定时器。隔一小段时间调用一次。
    pub(crate) fn poll(&mut self, now: Instant, policy: &Policy<'_>) -> Step {
        let mut step = Step::default();
        self.expire(now);
        if !policy.wanted {
            self.punch = Punch::Idle;
            if self.active.as_ref().is_some_and(|active| now.saturating_duration_since(active.confirmed) > STALE) {
                self.active = None;
                self.failure = Some(DownReason::Stale.failure());
                step.change = Some(Change::Down { reason: DownReason::Stale });
            }
            return step;
        }
        if self.active.is_some() {
            self.maintain(now, policy, &mut step);
        }
        if self.active.is_none() {
            if policy.initiate {
                self.punch(now, policy, &mut step);
            } else {
                // 对端改成了只主动连接：进行到一半的这一次不会再推进，不能一直算作正在试。
                self.punch = Punch::Idle;
            }
        }
        step
    }

    /// 给在用的地址保活，判断它还能不能用。
    fn maintain(&mut self, now: Instant, policy: &Policy<'_>, step: &mut Step) {
        let Some(active) = &mut self.active else { return };
        let since_probe = now.saturating_duration_since(active.last_probe);
        let due = match active.awaiting.last() {
            Some(_) if since_probe < active.rtt.probe_timeout() => false,
            Some(&(_, sent)) => {
                // 每次超时都影响质量，只有同一轮保活连续失败才说明地址已不可用。
                active.estimate.lost(sent);
                if active.awaiting.len() >= usize::from(MAX_TIMEOUTS) {
                    let reason = DownReason::Timeouts;
                    self.active = None;
                    self.failure = Some(reason.failure());
                    self.punch = Punch::Idle;
                    step.change = Some(Change::Down { reason });
                    return;
                }
                // 超时之后不等下一个探测间隔，立刻再问。
                true
            }
            None => active.answered.is_none() || since_probe >= PROBE_INTERVAL || (policy.silent && since_probe >= SILENCE),
        };
        if due {
            let nonce = i3t_underlay::random_bytes();
            active.awaiting.push((nonce, active.estimate.stamp(now)));
            active.last_probe = now;
            step.actions.push(Action::Ping { to: active.addr, nonce, size: active.ping_size });
        } else if let Some((nonce, size)) = active.train.poll(now, policy.train, active.rtt.probe_timeout(), &mut active.estimate) {
            step.actions.push(Action::Ping { to: active.addr, nonce, size });
        }
    }

    /// 没有可用地址时按节奏重试。
    fn punch(&mut self, now: Instant, policy: &Policy<'_>, step: &mut Step) {
        self.punch = match self.punch {
            Punch::Idle => Punch::Attempt { round: 0, started: now, volleys: 0 },
            Punch::Backoff { round, until } if now >= until => Punch::Attempt { round: round + 1, started: now, volleys: 0 },
            Punch::Exhausted { retry_at } if now >= retry_at => Punch::Attempt { round: PUNCH_BACKOFF.len(), started: now, volleys: 0 },
            waiting @ (Punch::Attempt { .. } | Punch::Backoff { .. } | Punch::Exhausted { .. }) => waiting,
        };
        let Punch::Attempt { round, started, volleys } = self.punch else { return };
        if started == now && volleys == 0 {
            // 这一次尝试是刚才开始的（从空闲、退避或者整轮失败里出来）。
            self.attempted = Some(now);
        }
        let elapsed = now.saturating_duration_since(started);
        if PUNCH_VOLLEYS.get(volleys).is_some_and(|&at| elapsed >= at) {
            if volleys == 0 && policy.signal {
                self.requested = Some(now);
                step.actions.push(Action::Signal(Signal::PunchRequest { endpoints: policy.local.to_vec() }));
            }
            step.actions.extend(self.volley(now));
            self.punch = Punch::Attempt { round, started, volleys: volleys + 1 };
        }
        if elapsed >= PUNCH_ATTEMPT {
            self.failure = Some(if self.candidates.is_empty() { DirectFailureCause::NoCandidates } else { DirectFailureCause::NoAnswer });
            self.punch = match PUNCH_BACKOFF.get(round) {
                Some(&wait) => Punch::Backoff { round, until: now + wait },
                None => Punch::Exhausted { retry_at: now + PUNCH_IDLE_RETRY },
            };
        }
    }

    /// 向每个候选地址发一个 PING。
    fn volley(&mut self, now: Instant) -> Vec<Action> {
        let targets: Vec<SocketAddr> = self.candidates.iter().map(|candidate| candidate.addr).collect();
        let coordinated = self.signalled_recently(now);
        targets.into_iter().map(|addr| self.probe(addr, Size::Small, coordinated, now)).collect()
    }

    /// 刚从对端收到过打洞信令：现在发的探测在打洞的那一轮里。
    fn signalled_recently(&self, now: Instant) -> bool {
        self.signalled.is_some_and(|signalled| now.saturating_duration_since(signalled) < PENDING_TTL)
    }

    fn probe(&mut self, to: SocketAddr, size: Size, coordinated: bool, now: Instant) -> Action {
        let nonce: Nonce = i3t_underlay::random_bytes();
        if self.pending.len() == MAX_PENDING {
            self.pending.pop_front();
        }
        if let Some(candidate) = self.candidate_mut(to) {
            candidate.probed = Some(now);
        }
        self.pending.push_back(Pending { nonce, addr: to, size, sent: Sent { at: now, uplink: self.uplink }, coordinated });
        Action::Ping { to, nonce, size }
    }

    /// 判断是否允许向 `addr` 发送探测。对端上报的端点与信令可能包含任意地址，不可发送或不合法的地址将被过滤。
    ///
    /// 私有地址仍予接纳：两节点可能处于同一局域网，或通过站点间隧道以私有地址互通，此处无法区分。
    /// 本节点的虚拟网卡接管着的网段里的地址不接纳：发往它们的包会进自己的网卡（见 [`crate::vnet`]）。
    ///
    /// 候选只从 [`learn`](Self::learn) 和 [`learn_sighted`](Self::learn_sighted) 进来，两个都先过这里，所以对端上报的、
    /// 信令里的、信标来源、探测来源、PONG 之后重新记下的地址都受它管。
    fn can_probe(&self, addr: SocketAddr) -> bool {
        let ip = addr.ip().to_canonical();
        let unusable = match ip {
            IpAddr::V4(ip) => ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() || ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unspecified() || ip.is_multicast() || ip.is_unicast_link_local(),
        };
        addr.port() != 0 && !unusable && (self.loopback || !ip.is_loopback()) && !self.guard.covers(ip)
    }

    /// 记下一个候选地址。返回它是不是新的：原来没有，或者原来只在信标里见过。
    fn learn(&mut self, addr: SocketAddr, now: Instant) -> bool {
        if !self.can_probe(addr) {
            return false;
        }
        if let Some(candidate) = self.candidate_mut(addr) {
            candidate.refreshed = now;
            // 别处也说到了它，不再只是信标里的线索。头一次这样说到时，和新来的一个候选一样算：
            // 信标先到一步，不该让对端上报这个地址时少了"候选变了、立刻重试"的那一下。
            return std::mem::replace(&mut candidate.sighted_only, false);
        }
        if self.candidates.len() >= MAX_CANDIDATES {
            // 满了就挤掉一个：先挤只在信标里见过的，没有了再挤最久没有出现的；对端上报的和在用的不动。
            let active = self.active.as_ref().map(|active| active.addr);
            let evictable =
                self.candidates.iter().enumerate().filter(|(_, candidate)| !candidate.reported && Some(candidate.addr) != active);
            let Some((oldest, _)) = evictable.min_by_key(|(_, candidate)| (!candidate.sighted_only, candidate.refreshed)) else {
                return false;
            };
            self.candidates.swap_remove(oldest);
        }
        self.candidates.push(Candidate::new(addr, false, now));
        true
    }

    /// 记下信标里来的地址。返回记没记下，本来就有也算。
    ///
    /// 新的地址只占信标自己的名额：名额满了、或者整张表满了，挤掉的也只是另一个只在信标里见过的地址（最久没有出现的那个），
    /// 没有可挤的就不记。对端上报的、信令和探测里来的候选不会被它挤掉。
    fn learn_sighted(&mut self, addr: SocketAddr, now: Instant) -> bool {
        if !self.can_probe(addr) {
            return false;
        }
        if let Some(candidate) = self.candidate_mut(addr) {
            candidate.refreshed = now;
            return true;
        }
        let sighted_only = self.candidates.iter().filter(|candidate| candidate.sighted_only).count();
        if sighted_only >= MAX_SIGHTED || self.candidates.len() >= MAX_CANDIDATES {
            let active = self.active.as_ref().map(|active| active.addr);
            let evictable =
                self.candidates.iter().enumerate().filter(|(_, candidate)| candidate.sighted_only && Some(candidate.addr) != active);
            let Some((oldest, _)) = evictable.min_by_key(|(_, candidate)| candidate.refreshed) else { return false };
            self.candidates.swap_remove(oldest);
        }
        self.candidates.push(Candidate::new(addr, true, now));
        true
    }

    fn candidate_mut(&mut self, addr: SocketAddr) -> Option<&mut Candidate> {
        self.candidates.iter_mut().find(|candidate| candidate.addr == addr)
    }

    /// 任何一方的候选端点变了：之前的失败记录清掉，立刻重新尝试。
    fn candidates_changed(&mut self) {
        if self.active.is_none() {
            self.punch = Punch::Idle;
        }
    }

    fn expire(&mut self, now: Instant) {
        while self.pending.front().is_some_and(|pending| pending.sent.waited(now) > PENDING_TTL) {
            self.pending.pop_front();
        }
        let active = self.active.as_ref().map(|active| active.addr);
        self.candidates.retain(|candidate| {
            candidate.reported || Some(candidate.addr) == active || now.saturating_duration_since(candidate.refreshed) < CANDIDATE_TTL
        });
        for candidate in &mut self.candidates {
            if candidate.sighted.is_some_and(|at| now.saturating_duration_since(at) >= SIGHTING_TTL) {
                candidate.sighted = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const HERE: Uplink = Uplink(0);

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    fn policy(local: &[SocketAddr]) -> Policy<'_> {
        Policy { wanted: true, initiate: true, signal: true, silent: false, local, train: false }
    }

    fn pings(actions: &[Action]) -> Vec<(SocketAddr, Nonce)> {
        actions.iter().filter_map(|action| if let Action::Ping { to, nonce, .. } = action { Some((*to, *nonce)) } else { None }).collect()
    }

    fn signals(actions: &[Action]) -> Vec<&Signal> {
        actions.iter().filter_map(|action| if let Action::Signal(signal) = action { Some(signal) } else { None }).collect()
    }

    impl DirectPath {
        fn answer_keepalive(&mut self, from: SocketAddr, nonce: &Nonce, now: Instant) {
            let size = self.active.as_ref().unwrap().ping_size;
            assert!(self.expects_pong(from, nonce, size));
            assert!(self.on_active_pong(from, nonce, size, now));
        }

        /// 模拟两次成功的往返。小包立即回答，大包在 `now` 回答，便于指定选路用的 RTT。
        fn verify(&mut self, from: SocketAddr, nonce: &Nonce, now: Instant) -> Option<Change> {
            let sent = self.pending[self.pending_index(from, nonce, Size::Small).unwrap()].sent.at;
            let Some(Action::Ping { to, nonce, size: Size::Large }) = self.on_small_pong(from, nonce, sent) else {
                panic!("小包通过后应验证大包")
            };
            assert_eq!(to, from);
            self.on_large_pong(from, &nonce, now)
        }
    }

    /// 一条已经验证通过的直连，返回它和验证通过的时刻。
    fn established(peer: SocketAddr) -> (DirectPath, Instant) {
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        let step = path.poll(start, &policy(&[]));
        let (to, nonce) = pings(&step.actions)[0];
        let up = start + 20 * MS;
        assert_eq!(path.verify(to, &nonce, up), Some(Change::Up { addr: peer }));
        (path, up)
    }

    #[test]
    fn the_status_tells_not_tried_from_trying_from_failed_without_changing_when_it_tries() {
        let start = Instant::now();
        let peer = addr("203.0.113.7:20330");
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        // 这一对节点还没有用过：不去试，也就说"还没有试过"。
        let idle = Policy { wanted: false, ..policy(&[]) };
        assert!(path.poll(start, &idle).actions.is_empty());
        let status = path.status(start);
        assert_eq!((status.state, status.failure, status.attempted_ms), (DirectState::NotTried, None, None));

        // 用到了：开始试。
        let step = path.poll(start, &policy(&[]));
        assert!(!pings(&step.actions).is_empty());
        assert_eq!(path.status(start + 100 * MS).state, DirectState::Trying);
        assert_eq!(path.status(start + 100 * MS).attempted_ms, Some(100));

        // 一次尝试的时限里没有回答：失败，原因是没有回答；退避照旧。
        let mut now = start;
        while now < start + PUNCH_ATTEMPT {
            now += 100 * MS;
            path.poll(now, &policy(&[]));
        }
        assert!(matches!(path.punch, Punch::Backoff { round: 0, .. }), "{:?}", path.punch);
        let failed = path.status(now);
        assert_eq!((failed.state, failed.failure, failed.kind), (DirectState::Failed, Some(DirectFailureCause::NoAnswer), None));
        assert_eq!(failed.attempted_ms, Some(u64::try_from((now - start).as_millis()).unwrap()), "最近一次尝试是开始时那一次");

        // 对端不再活跃：失败的记录还在，不会变回"没有试过"。
        path.poll(now + 10 * MS, &idle);
        assert_eq!(path.status(now + 10 * MS).state, DirectState::Failed);
    }

    #[test]
    fn a_verified_path_reports_its_kind_and_a_lost_one_why_it_went() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let status = path.status(up);
        assert_eq!((status.state, status.kind, status.failure), (DirectState::Verified, Some(DirectKind::Reachable), None));

        // 闲着太久，放下了。
        let idle = Policy { wanted: false, ..policy(&[]) };
        let later = up + STALE + MS;
        assert_eq!(path.poll(later, &idle).change, Some(Change::Down { reason: DownReason::Stale }));
        let status = path.status(later);
        assert_eq!((status.state, status.failure), (DirectState::Failed, Some(DirectFailureCause::Stale)));
    }

    #[test]
    fn an_attempt_is_not_left_half_way_when_the_peer_may_no_longer_be_approached() {
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[addr("203.0.113.7:20330")], start);
        path.poll(start, &policy(&[]));
        assert_eq!(path.status(start).state, DirectState::Trying);
        // 对端改成了只主动连接：再也不会由本端去试。
        let passive = Policy { initiate: false, ..policy(&[]) };
        path.poll(start + MS, &passive);
        assert_eq!(path.status(start + MS).state, DirectState::NotTried);
        // 又改回来：从头试。
        let step = path.poll(start + 2 * MS, &policy(&[]));
        assert_eq!(pings(&step.actions).len(), 1);
    }

    #[test]
    fn with_no_candidate_to_try_the_failure_says_so() {
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        let mut now = start;
        path.poll(now, &policy(&[]));
        while now <= start + PUNCH_ATTEMPT {
            now += 100 * MS;
            path.poll(now, &policy(&[]));
        }
        assert_eq!(path.status(now).failure, Some(DirectFailureCause::NoCandidates));
    }

    #[test]
    fn a_candidate_needs_both_round_trips_at_the_same_address() {
        let start = Instant::now();
        let peer = addr("203.0.113.7:20330");
        let local = [addr("198.51.100.1:20330")];
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        assert_eq!(path.active(), None);

        let step = path.poll(start, &policy(&local));
        assert_eq!(signals(&step.actions), [&Signal::PunchRequest { endpoints: local.to_vec() }], "尝试开始时请对端同时发");
        let [(to, nonce)] = pings(&step.actions)[..] else { panic!("应该向唯一的候选发一个 PING：{step:?}") };
        assert_eq!(to, peer);
        assert_eq!(path.active(), None, "发了 PING 还不算验证过");

        assert_eq!(path.on_small_pong(peer, &[0; 8], start + 10 * MS), None, "随机数不对");
        assert_eq!(path.on_small_pong(addr("203.0.113.8:20330"), &nonce, start + 10 * MS), None, "不是从被问的地址来的");
        assert_eq!(path.active(), None);

        assert_eq!(path.on_large_pong(peer, &nonce, start + 10 * MS), None, "大包不能替小包作答");
        let Some(Action::Ping { to, nonce: large, size: Size::Large }) = path.on_small_pong(peer, &nonce, start + 20 * MS) else {
            panic!("应继续验证大包")
        };
        assert_eq!(to, peer);
        assert_ne!(large, nonce);
        assert_eq!(path.on_small_pong(peer, &nonce, start + 21 * MS), None, "重放不再引出大包");
        assert_eq!(path.on_small_pong(peer, &large, start + 22 * MS), None, "小包不能替大包作答");
        assert_eq!(path.on_large_pong(addr("203.0.113.8:20330"), &large, start + 23 * MS), None);
        assert_eq!(path.active(), None);
        assert_eq!(path.sources(start + 24 * MS).count(), 0);
        assert_eq!(path.on_large_pong(peer, &large, start + 50 * MS), Some(Change::Up { addr: peer }));
        let (active, rtt) = path.active().unwrap();
        assert_eq!((active, rtt.get()), (peer, 30 * MS));
        assert_eq!(path.on_large_pong(peer, &large, start + 60 * MS), None, "同一个 PONG 不能用两次");
    }

    #[test]
    fn expired_replies_cannot_start_or_complete_large_validation_between_ticks() {
        let now = Instant::now();
        let peer = addr("203.0.113.7:20330");
        let mut path = DirectPath::new(HERE);
        let Some(Action::Ping { nonce, .. }) = path.on_ping(peer, Size::Small, now) else { panic!("应反向验证") };
        let late = now + PENDING_TTL + MS;
        assert_eq!(path.on_small_pong(peer, &nonce, late), None);

        let Some(Action::Ping { nonce, .. }) = path.on_ping(peer, Size::Small, late) else { panic!("应重新验证") };
        let Some(Action::Ping { nonce, .. }) = path.on_small_pong(peer, &nonce, late) else { panic!("应继续验证大包") };
        assert_eq!(path.on_large_pong(peer, &nonce, late + PENDING_TTL + MS), None);
        assert_eq!(path.active(), None);
    }

    #[test]
    fn an_address_validated_in_part_before_a_network_change_is_validated_from_the_start() {
        let start = Instant::now();
        let peer = addr("203.0.113.7:20330");
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        let asked = |path: &mut DirectPath, at: Instant| {
            let [(to, nonce)] = pings(&path.poll(at, &policy(&[])).actions)[..] else { panic!("应该向唯一的候选发一个 PING") };
            assert_eq!(to, peer);
            nonce
        };

        // 小包还没回答就换了网。
        let before = asked(&mut path, start);
        path.uplink_changed(Uplink(1));
        assert!(!path.expects_pong(peer, &before, Size::Small), "不为它验签");
        assert_eq!(path.on_small_pong(peer, &before, start + 10 * MS), None, "它说的是以前的网络，不接着发大包");
        let small = asked(&mut path, start + 10 * MS);
        assert_ne!(small, before, "换网之后马上从头问起");

        // 大包还没回答又换了网。
        let Some(Action::Ping { nonce: large, size: Size::Large, .. }) = path.on_small_pong(peer, &small, start + 20 * MS) else {
            panic!("应继续验证大包")
        };
        path.uplink_changed(Uplink(2));
        assert!(!path.expects_pong(peer, &large, Size::Large), "不为它验签");
        assert_eq!(path.on_large_pong(peer, &large, start + 30 * MS), None);
        assert_eq!(path.active(), None, "以前的网络里的往返不能让它在现在的网络里启用");

        let small = asked(&mut path, start + 30 * MS);
        assert_eq!(path.verify(peer, &small, start + 50 * MS), Some(Change::Up { addr: peer }), "在现在的网络里重新验证通过");
    }

    #[test]
    fn an_attempt_sends_three_volleys_and_then_backs_off_on_the_documented_schedule() {
        let start = Instant::now();
        let peer = addr("203.0.113.7:20330");
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        let policy = policy(&[]);

        // 每 10ms 推进一次，记下每个 PING 和每条信令发出的时刻。
        let mut ping_times = Vec::new();
        let mut request_times = Vec::new();
        for tick in 0..=6_000u32 {
            let now = start + 10 * MS * tick;
            let step = path.poll(now, &policy);
            assert_eq!(step.change, None);
            if !pings(&step.actions).is_empty() {
                ping_times.push(tick * 10);
            }
            if !signals(&step.actions).is_empty() {
                request_times.push(tick * 10);
            }
        }
        // 一次尝试 1.5 秒，然后等 1、1、2、4、4、8、8、16 秒。
        let expected: Vec<u32> = [0u32, 2500, 5000, 8500, 14000, 19500, 29000, 38500, 56000].to_vec();
        assert_eq!(request_times, expected, "每次尝试开始时发一条信令");
        let first_volleys: Vec<u32> = expected.iter().flat_map(|&at| [at, at + 300, at + 600]).collect();
        assert_eq!(ping_times, first_volleys, "每次尝试三轮探测");
    }

    #[test]
    fn after_the_schedule_is_exhausted_it_retries_once_a_minute_or_at_once_when_candidates_change() {
        let start = Instant::now();
        let peer = addr("203.0.113.7:20330");
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        let policy = policy(&[]);
        let exhausted_at = (0..).map(|tick| start + 100 * MS * tick).find(|&now| {
            path.poll(now, &policy);
            matches!(path.punch, Punch::Exhausted { .. })
        });
        let exhausted_at = exhausted_at.unwrap();

        assert!(path.poll(exhausted_at + Duration::from_secs(59), &policy).actions.is_empty());
        let retry = path.poll(exhausted_at + Duration::from_secs(60), &policy);
        assert_eq!(pings(&retry.actions).len(), 1, "一分钟之后再试一次");
        let failed = exhausted_at + Duration::from_secs(60) + PUNCH_ATTEMPT;
        path.poll(failed, &policy);
        assert!(matches!(path.punch, Punch::Exhausted { .. }), "再失败还是每分钟一次，不重走整个退避表");

        // 对端上报了新的端点：立刻重试，之前的失败记录清掉。
        let moved = addr("203.0.113.9:4000");
        path.set_reported(&[peer, moved], failed + 5 * MS);
        let step = path.poll(failed + 5 * MS, &policy);
        assert_eq!(pings(&step.actions).iter().map(|(to, _)| *to).collect::<Vec<_>>(), [peer, moved]);
        assert!(matches!(path.punch, Punch::Attempt { round: 0, .. }));

        // 本端的端点变了也一样。
        path.poll(failed + 5 * MS + PUNCH_ATTEMPT, &policy);
        assert!(matches!(path.punch, Punch::Backoff { round: 0, .. }));
        path.local_changed();
        assert_eq!(path.punch, Punch::Idle);
    }

    #[test]
    fn the_active_address_is_probed_every_five_seconds() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let policy = policy(&[]);
        assert!(path.poll(up + PROBE_INTERVAL - MS, &policy).actions.is_empty());
        let step = path.poll(up + PROBE_INTERVAL, &policy);
        let [(to, nonce)] = pings(&step.actions)[..] else { panic!("该发保活探测了：{step:?}") };
        assert_eq!(to, peer);
        assert!(signals(&step.actions).is_empty(), "保活不发信令");
        assert_eq!(path.on_large_pong(peer, &nonce, up + PROBE_INTERVAL + 10 * MS), None);
        assert!(!path.in_doubt());
        assert!(path.poll(up + PROBE_INTERVAL + 20 * MS, &policy).actions.is_empty());
        let step = path.poll(up + PROBE_INTERVAL * 2, &policy);
        let [Action::Ping { size: Size::Small, nonce, .. }] = step.actions.as_slice() else { panic!("{step:?}") };
        assert_eq!(path.on_small_pong(peer, nonce, up + PROBE_INTERVAL * 2 + 10 * MS), None);
        assert!(matches!(path.poll(up + PROBE_INTERVAL * 3, &policy).actions.as_slice(), [Action::Ping { size: Size::Large, .. }]));
    }

    #[test]
    fn small_train_replies_cannot_keep_a_path_alive_when_large_probes_time_out() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let training = Policy { train: true, ..policy(&[]) };
        let mut now = up + PROBE_INTERVAL;
        let timeout = path.active().unwrap().1.probe_timeout();
        for _ in 0..MAX_TIMEOUTS {
            let step = path.poll(now, &training);
            let [Action::Ping { size: Size::Large, nonce, .. }] = step.actions.as_slice() else { panic!("{step:?}") };
            assert!(!path.expects_pong(peer, nonce, Size::Small));
            assert_eq!(path.on_small_pong(peer, nonce, now + MS), None);
            for delay in [50, 100] {
                let step = path.poll(now + delay * MS, &training);
                let [Action::Ping { size, nonce, .. }] = step.actions.as_slice() else { panic!("{step:?}") };
                if *size == Size::Small {
                    assert_eq!(path.on_small_pong(peer, nonce, now + (delay + 10) * MS), None);
                }
            }
            assert_eq!(path.active.as_ref().unwrap().confirmed, up);
            now += timeout;
        }
        assert_eq!(path.poll(now, &training).change, Some(Change::Down { reason: DownReason::Timeouts }));
    }

    #[test]
    fn three_consecutive_timeouts_take_the_path_down_and_restart_punching_at_once() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let policy = policy(&[]);
        let timeout = path.active().unwrap().1.probe_timeout();

        let mut now = up + PROBE_INTERVAL;
        assert_eq!(pings(&path.poll(now, &policy).actions).len(), 1);
        for expected_timeouts in 1..MAX_TIMEOUTS {
            now += timeout;
            let step = path.poll(now, &policy);
            assert_eq!(step.change, None);
            assert_eq!(pings(&step.actions).len(), 1, "超时之后立刻再问，不等 5 秒");
            assert!(path.in_doubt());
            assert_eq!(path.active.as_ref().unwrap().awaiting.len(), usize::from(expected_timeouts) + 1);
        }
        now += timeout;
        let step = path.poll(now, &policy);
        assert_eq!(step.change, Some(Change::Down { reason: DownReason::Timeouts }));
        assert_eq!(path.active(), None);
        assert_eq!(pings(&step.actions).len(), 1, "同一步里就开始重新验证");
        assert!(matches!(path.punch, Punch::Attempt { round: 0, .. }));
    }

    #[test]
    fn a_late_keepalive_reply_after_a_retry_completes_its_round_once() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let policy = policy(&[]);
        let sent = up + PROBE_INTERVAL;
        let first = pings(&path.poll(sent, &policy).actions)[0].1;
        let retry = pings(&path.poll(sent + 300 * MS, &policy).actions)[0].1;
        assert!(path.in_doubt());
        assert!(!path.expects_pong(peer, &first, Size::Small));
        assert!(path.expects_pong(peer, &first, Size::Large));
        assert_eq!(path.on_large_pong(peer, &first, sent + 400 * MS), None);
        assert!(!path.in_doubt());
        let mut expected = Rtt::new(20 * MS);
        expected.update(400 * MS);
        assert_eq!(path.active(), Some((peer, expected)), "按原包的发送时刻计算 RTT");
        assert!(!path.expects_pong(peer, &first, Size::Large));
        assert!(!path.expects_pong(peer, &retry, Size::Large));
        assert!(path.poll(sent + 900 * MS, &policy).actions.is_empty());
        let next = path.poll(sent + 300 * MS + PROBE_INTERVAL, &policy);
        assert!(matches!(next.actions.as_slice(), [Action::Ping { size: Size::Small, .. }]));
    }

    #[test]
    fn an_answer_in_time_clears_the_timeout_count() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let policy = policy(&[]);
        let timeout = path.active().unwrap().1.probe_timeout();
        let mut now = up + PROBE_INTERVAL;
        path.poll(now, &policy);
        now += timeout;
        let retry = path.poll(now, &policy);
        let (_, nonce) = pings(&retry.actions)[0];
        assert!(path.in_doubt());
        assert_eq!(path.on_large_pong(peer, &nonce, now + 5 * MS), None);
        assert!(!path.in_doubt());
        assert_eq!(path.active().map(|(addr, _)| addr), Some(peer));
    }

    /// 反复三次应答、一次超时。重试也算一次，直到 40 次保活中有 10 次超时，最后一次重试成功。
    fn with_intermittent_loss(peer: SocketAddr) -> (DirectPath, Instant) {
        let (mut path, up) = established(peer);
        let policy = policy(&[]);
        let mut now = up + PROBE_INTERVAL;
        for attempt in 1..=41 {
            let step = path.poll(now, &policy);
            assert_eq!(step.change, None, "第 {attempt} 次保活前不应撤路");
            assert_eq!(path.established_at(), Some(up));
            let [Action::Ping { to, nonce, .. }] = step.actions.as_slice() else { panic!("{step:?}") };
            assert_eq!(*to, peer);
            if attempt % 4 == 0 {
                now += path.active().unwrap().1.probe_timeout();
            } else {
                if attempt > 1 && attempt % 4 == 1 {
                    assert!(path.in_doubt());
                    assert!(path.loss_suspected());
                }
                path.answer_keepalive(peer, nonce, now + 5 * MS);
                now += PROBE_INTERVAL;
            }
        }
        (path, now - PROBE_INTERVAL + 5 * MS)
    }

    #[test]
    fn intermittent_timeouts_prompt_a_recheck_without_withdrawing_the_only_address() {
        let peer = addr("203.0.113.7:20330");
        let (path, now) = with_intermittent_loss(peer);
        let quality = path.quality(now).unwrap();
        assert_eq!((quality.lost, quality.probes), (10, 40));
        assert_eq!(path.active().map(|(addr, _)| addr), Some(peer));
        assert_eq!(path.sources(now).collect::<Vec<_>>(), [peer]);
        assert_eq!(path.status(now).state, DirectState::Verified);
        assert_eq!(path.status(now).failure, None);
        assert_eq!(path.last_answer(), Some(now));
        assert!(!path.in_doubt(), "最近一次重试已应答");
        assert!(path.loss_suspected(), "累计丢包仍应触发质量复测");
    }

    #[test]
    fn the_first_keepalive_timeout_prompts_a_recheck_even_before_there_are_enough_samples() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let policy = policy(&[]);
        let sent = up + PROBE_INTERVAL;
        path.poll(sent, &policy);
        assert!(!path.loss_suspected());
        let retried = sent + path.active().unwrap().1.probe_timeout();
        let nonce = pings(&path.poll(retried, &policy).actions)[0].1;
        assert!(path.loss_suspected());
        assert_eq!(path.last_answer(), Some(up));
        path.answer_keepalive(peer, &nonce, retried + 5 * MS);
        assert_eq!(path.last_answer(), Some(retried + 5 * MS));
        assert!(!path.loss_suspected(), "样本不足时，重试成功就清除这次超时的提示");

        // 初次验证、保活超时、重试成功，再加 17 个成功的保活，刚好丢 1/20。
        for round in 1..=18 {
            let sent = retried + round * PROBE_INTERVAL;
            let nonce = pings(&path.poll(sent, &policy).actions)[0].1;
            path.answer_keepalive(peer, &nonce, sent + 5 * MS);
            if round == 17 {
                assert!(path.loss_suspected(), "恰好 5% 仍应复测");
            }
        }
        assert!(!path.loss_suspected(), "低于 5% 后清除提示");
    }

    #[test]
    fn a_few_losses_close_together_do_not_take_a_low_loss_path_down() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let policy = policy(&[]);
        let mut now = up;
        // 四十个保活里丢三个，三个挨得很近，其余都有回答。按最近 10 个探测算的时候，这样就判掉了。
        for round in 0..40 {
            now += PROBE_INTERVAL;
            let step = path.poll(now, &policy);
            let (_, mut nonce) = pings(&step.actions)[0];
            if matches!(round, 10 | 12 | 14) {
                now += path.active().unwrap().1.probe_timeout();
                let step = path.poll(now, &policy);
                assert_eq!(step.change, None);
                nonce = pings(&step.actions)[0].1;
            }
            path.answer_keepalive(peer, &nonce, now + 5 * MS);
        }
        assert_eq!(path.active().map(|(addr, _)| addr), Some(peer));
    }

    /// 在同一个局域网里的直连丢包也不离开。换了网就不知道还在不在同一个局域网里了，要重新听到信标、重新比过公网地址才算。
    #[test]
    fn a_direct_path_is_no_longer_taken_for_a_lan_one_after_a_network_change() {
        let lan = addr("192.168.1.7:20330");
        let (mut path, up) = established(lan);
        assert!(!path.is_lan_active(), "只凭是私有地址不算");
        for by_beacon in [true, false] {
            if by_beacon {
                path.on_lan_sighting(lan, up, &policy(&[]));
            } else {
                path.set_same_nat(true);
            }
            assert!(path.is_lan_active());
            path.uplink_changed(Uplink(1));
            assert!(!path.is_lan_active() && path.active().is_some(), "在用的地址照常用");
        }
    }

    #[test]
    fn a_newly_verified_lan_address_does_not_inherit_loss_from_the_old_address() {
        let peer = addr("203.0.113.7:20330");
        let lan = addr("192.168.1.7:20330");
        let (mut path, now) = with_intermittent_loss(peer);
        assert!(path.loss_suspected());
        let Some(Action::Ping { to, nonce, size: Size::Small }) = path.on_ping(lan, Size::Small, now) else {
            panic!("对端从新地址来的探测应该引出反向验证")
        };
        assert_eq!(to, lan);
        assert_eq!(path.verify(lan, &nonce, now + 20 * MS), Some(Change::Up { addr: lan }));
        assert_eq!(path.last_answer(), Some(now + 20 * MS));
        assert!(!path.loss_suspected());
    }

    #[test]
    fn silence_on_a_busy_path_triggers_an_early_probe() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let silent = Policy { silent: true, ..policy(&[]) };
        assert!(path.poll(up + SILENCE - MS, &silent).actions.is_empty());
        assert_eq!(pings(&path.poll(up + SILENCE, &silent).actions).len(), 1);
    }

    #[test]
    fn a_ping_from_the_peer_triggers_one_reverse_probe_per_second_per_address() {
        let start = Instant::now();
        let from = addr("203.0.113.7:4000");
        let mut path = DirectPath::new(HERE);
        assert_eq!(path.sources(start).count(), 0);

        let Some(Action::Ping { to, nonce, size: Size::Small }) = path.on_ping(from, Size::Small, start) else {
            panic!("应该反过来验证这个地址")
        };
        assert_eq!(to, from);
        assert_eq!(path.sources(start).collect::<Vec<_>>(), [from], "收到过签了名的 PING 的地址，可以认它发来的连接包");
        assert_eq!(path.active(), None, "但还不能往它发");
        assert_eq!(path.on_ping(from, Size::Small, start + 500 * MS), None, "重放同一个 PING 不会让本端多发");
        assert!(path.on_ping(from, Size::Small, start + REVERSE_PROBE_INTERVAL).is_some());

        assert_eq!(path.verify(from, &nonce, start + 30 * MS), Some(Change::Up { addr: from }));
        assert_eq!(path.on_ping(from, Size::Small, start + 5 * REVERSE_PROBE_INTERVAL), None, "已经在用的地址有自己的保活");
    }

    #[test]
    fn a_ping_from_the_peer_is_probed_back_even_while_our_own_probe_to_it_is_unanswered() {
        let start = Instant::now();
        let peer = addr("203.0.113.7:20330");
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        // 本端先探测了对端，这个探测没有回音：对端那时还不认识本端，丢掉了。
        assert_eq!(pings(&path.poll(start, &policy(&[])).actions).len(), 1);

        // 对端随后探测本端：不等本端的下一轮（300ms 之后），马上反过来验证，两边差不多同时改走直连。
        let Some(Action::Ping { to, nonce, size: Size::Small }) = path.on_ping(peer, Size::Small, start + 5 * MS) else {
            panic!("应该反过来验证这个地址")
        };
        assert_eq!(to, peer);
        assert_eq!(path.verify(peer, &nonce, start + 6 * MS), Some(Change::Up { addr: peer }));

        // 反向验证本身还是每秒最多一次：重放对端的 PING 不会让本端多发。
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[peer], start);
        path.poll(start, &policy(&[]));
        assert!(path.on_ping(peer, Size::Small, start + 5 * MS).is_some());
        assert_eq!(path.on_ping(peer, Size::Small, start + 500 * MS), None);
    }

    #[test]
    fn an_answered_reverse_probe_still_counts_against_the_once_a_second_limit() {
        // 两边之间通着两个地址，已经在用其中一个。对端从另一个地址探测本端，本端反过来验证、得到了回答：
        // 对端紧接着从那里来的 PING（多半就是被本端的反向验证引出来的）不能再引出一个，不然两边一来一回停不下来。
        let (primary, spare) = (addr("203.0.113.7:20330"), addr("198.51.100.4:20330"));
        let (mut path, up) = established(primary);
        let Some(Action::Ping { to, nonce, size: Size::Small }) = path.on_ping(spare, Size::Small, up) else {
            panic!("应该反过来验证这个地址")
        };
        assert_eq!(to, spare);
        assert_eq!(path.verify(spare, &nonce, up + 20 * MS), None, "两个地址一样快，保留原路");
        assert_eq!(path.on_ping(spare, Size::Small, up + 21 * MS), None, "一秒之内这个地址已经反向验证过了");
        assert!(path.on_ping(spare, Size::Small, up + REVERSE_PROBE_INTERVAL).is_some());
        assert_eq!(path.active().map(|(addr, _)| addr), Some(primary));
    }

    #[test]
    fn a_ping_from_an_address_that_cannot_be_a_candidate_is_not_probed_back() {
        // 没法发、不该发的地址（这里是链路本地地址）不记成候选，也就不反过来验证：那里的直连本来就用不了。
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        assert_eq!(path.on_ping(addr("169.254.1.2:20330"), Size::Small, start), None);

        // 候选地址记满了、又都挤不掉（对端上报的）：新来的地址也不反过来验证，每个来源地址的频率限制就不用另外记。
        let mut full = DirectPath::new(HERE);
        let reported: Vec<SocketAddr> =
            (0..MAX_CANDIDATES).map(|index| SocketAddr::from(([203, 0, 113, 1], 20330 + u16::try_from(index).unwrap()))).collect();
        full.set_reported(&reported, start);
        assert_eq!(full.candidates.len(), MAX_CANDIDATES);
        assert_eq!(full.on_ping(addr("198.51.100.4:20330"), Size::Small, start), None);
        assert!(full.on_ping(reported[0], Size::Small, start).is_some(), "记着的地址照常反过来验证");
    }

    #[test]
    fn a_punch_both_sides_signalled_for_is_punched_whichever_answer_brings_it_up() {
        // 两边都在 NAT 后面，A 发起：A 发打洞请求、向 B 发头一轮探测（被 B 的 NAT 挡掉）。B 收到请求后探测 A，
        // 这个探测穿过 A 的 NAT（A 刚往 B 发过）。A 收到它时自己的探测还没有回音，就反过来验证。之后哪个回答先到都行：
        // A 的反向验证的、A 收到回应信令之后那一轮的；B 那边也一样。两边都要说是打洞打通的。
        let start = Instant::now();
        let (pa, pb) = (addr("198.51.100.1:20330"), addr("203.0.113.7:20330"));
        let begin = || {
            let mut a = DirectPath::new(HERE);
            a.set_reported(&[pb], start);
            let first = a.poll(start, &policy(&[pa])).actions;
            assert!(matches!(signals(&first)[..], [Signal::PunchRequest { .. }]), "{first:?}");
            let mut b = DirectPath::new(HERE);
            let answer = b.on_signal(&Signal::PunchRequest { endpoints: vec![pa] }, start + 40 * MS, &policy(&[pb]));
            let (_, b_probe) = pings(&answer)[0];
            let Some(Action::Ping { nonce: a_reverse, .. }) = a.on_ping(pb, Size::Small, start + 41 * MS) else {
                panic!("A 应该反过来验证 B")
            };
            (a, b, b_probe, a_reverse)
        };
        let reply = Signal::PunchReply { endpoints: vec![pb] };

        // A 的反向验证先得到回答，回应信令还没到。
        let (mut a, _, _, a_reverse) = begin();
        assert_eq!(a.verify(pb, &a_reverse, start + 42 * MS), Some(Change::Up { addr: pb }));
        assert_eq!(a.kind(), Some(DirectKind::Punched), "反向验证先到");

        // 回应信令先到，A 跟着发一轮；反向验证的回答先到，或者那一轮的回答先到。
        for volley_first in [false, true] {
            let (mut a, _, _, a_reverse) = begin();
            let (_, a_volley) = pings(&a.on_signal(&reply, start + 45 * MS, &policy(&[pa])))[0];
            let first = if volley_first { a_volley } else { a_reverse };
            assert_eq!(a.verify(pb, &first, start + 46 * MS), Some(Change::Up { addr: pb }));
            assert_eq!(a.kind(), Some(DirectKind::Punched), "回应信令之后，那一轮的回答先到：{volley_first}");
        }

        // B 这边：A 的反向验证的 PING 先到（B 自己的探测还没有回音），之后哪个回答先到都一样。
        for own_first in [false, true] {
            let (_, mut b, b_probe, _) = begin();
            let Some(Action::Ping { nonce: b_reverse, .. }) = b.on_ping(pa, Size::Small, start + 42 * MS) else {
                panic!("B 应该反过来验证 A")
            };
            let first = if own_first { b_probe } else { b_reverse };
            assert_eq!(b.verify(pa, &first, start + 43 * MS), Some(Change::Up { addr: pa }));
            assert_eq!(b.kind(), Some(DirectKind::Punched), "B 自己那一轮的回答先到：{own_first}");
        }

        // 对照：B 的地址本来就连得上，A 头一轮的探测直接得到了回答，B 还没来得及做什么：这是"本来就连得上"。
        let mut reachable = DirectPath::new(HERE);
        reachable.set_reported(&[pb], start);
        let (_, first) = pings(&reachable.poll(start, &policy(&[pa])).actions)[0];
        assert_eq!(reachable.verify(pb, &first, start + 5 * MS), Some(Change::Up { addr: pb }));
        assert_eq!(reachable.kind(), Some(DirectKind::Reachable));
    }

    #[test]
    fn a_ping_alone_vouches_for_its_source_only_briefly_unless_the_reverse_probe_is_answered() {
        let start = Instant::now();
        // 别人截下对端的一个 PING，从 `spoofed` 重放过来：签名是对的，但对端并不在那里。
        let spoofed = addr("203.0.113.7:4000");
        let mut path = DirectPath::new(HERE);
        let Some(Action::Ping { nonce, .. }) = path.on_ping(spoofed, Size::Small, start) else {
            panic!("应该反过来验证这个地址")
        };
        assert_eq!(path.sources(start).collect::<Vec<_>>(), [spoofed], "对端可能已经先改走直连了，它的包先认着");
        assert_eq!(path.sources(start + PINGED_TTL).count(), 0, "反向的验证一直没有回答：过一阵就不认了");

        // 对端确实在那里：反向的验证有了回答，这个地址就按验证过的地址认。
        let mut path = DirectPath::new(HERE);
        let Some(Action::Ping { nonce: reverse, .. }) = path.on_ping(spoofed, Size::Small, start) else {
            panic!("应该反过来验证这个地址")
        };
        path.verify(spoofed, &reverse, start + 20 * MS);
        assert_eq!(path.sources(start + PINGED_TTL).collect::<Vec<_>>(), [spoofed]);
        assert_ne!(nonce, reverse);
    }

    #[test]
    fn each_candidate_address_has_its_own_budget_for_signature_checks() {
        let start = Instant::now();
        let (reported, other) = (addr("203.0.113.7:20330"), addr("198.51.100.4:20330"));
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[reported, other], start);
        assert_eq!(path.charge(addr("192.0.2.1:9"), start), None, "不是候选地址：交给陌生地址的额度");
        let spent = (0..1000).take_while(|_| path.charge(reported, start) == Some(true)).count();
        assert_eq!(spent, 50);
        assert_eq!(path.charge(reported, start), Some(false));
        assert_eq!(path.charge(other, start), Some(true), "一个地址的额度用完了，不影响别的地址");
        assert_eq!(path.charge(reported, start + Duration::from_millis(40)), Some(true), "之后每秒 25 个");
    }

    #[test]
    fn a_peer_flooding_punch_signals_gets_one_volley_per_attempt_and_the_backoff_still_advances() {
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        let local = [addr("198.51.100.1:20330")];
        let theirs: Vec<SocketAddr> = (1..=8u16).map(|port| SocketAddr::from(([203, 0, 113, 7], port))).collect();
        let reply = Signal::PunchReply { endpoints: theirs.clone() };
        // 对端每 100ms 发一条回应信令，一共 15 秒。
        let mut volleys = 0;
        let mut pinged = 0;
        for tick in 0..150u32 {
            let now = start + 100 * MS * tick;
            let actions = path.on_signal(&reply, now, &policy(&local));
            volleys += usize::from(!pings(&actions).is_empty());
            pinged += pings(&actions).len() + pings(&path.poll(now, &policy(&local)).actions).len();
        }
        assert!(volleys <= 10, "15 秒里信令引出的探测最多每 1.5 秒一轮：{volleys}");
        // 每一次尝试三轮，每轮向 8 个候选各发一个；不比按退避表自己重试多多少。
        assert!(pinged <= 10 * 3 * theirs.len(), "{pinged}");
        let advanced = match path.punch {
            Punch::Attempt { round, .. } | Punch::Backoff { round, .. } => round >= 2,
            Punch::Exhausted { .. } => true,
            Punch::Idle => false,
        };
        assert!(advanced, "退避在往前走：{:?}", path.punch);
    }

    #[test]
    fn addresses_that_cannot_or_should_not_be_probed_never_become_candidates() {
        let start = Instant::now();
        let refused = [
            "127.0.0.1:20330",
            "[::1]:20330",
            "224.0.0.251:5353",
            "[ff02::1]:20330",
            "255.255.255.255:20330",
            "169.254.1.2:20330",
            "[fe80::1]:20330",
            "0.0.0.0:20330",
            "203.0.113.7:0",
        ];
        let mut path = DirectPath::new(HERE);
        path.set_reported(&refused.map(addr), start);
        let signal = Signal::PunchRequest { endpoints: refused[..8].iter().map(|text| addr(text)).collect() };
        path.on_signal(&signal, start, &policy(&[]));
        assert!(path.candidates.is_empty(), "{:?}", path.candidates);
        // 私有地址照样收：可能就在同一个局域网里。
        path.set_reported(&[addr("192.168.1.5:20330"), addr("[fd00::5]:20330")], start);
        assert_eq!(path.candidates.len(), 2);
        // 本节点自己绑在回环上（测试）时，对端的回环地址就是它真的地址。
        let mut on_loopback = DirectPath::for_port(addr("127.0.0.1:4000"), Guard::none(), HERE);
        on_loopback.set_reported(&[addr("127.0.0.1:20330")], start);
        assert_eq!(on_loopback.candidates.len(), 1);
    }

    #[test]
    fn a_punch_request_is_answered_and_both_sides_probe_at_once() {
        let start = Instant::now();
        let local = [addr("198.51.100.1:20330")];
        let theirs = vec![addr("203.0.113.7:4000"), addr("192.168.1.5:20330")];
        let mut path = DirectPath::new(HERE);
        let request = Signal::PunchRequest { endpoints: theirs.clone() };

        let actions = path.on_signal(&request, start, &policy(&local));
        assert_eq!(signals(&actions), [&Signal::PunchReply { endpoints: local.to_vec() }]);
        assert_eq!(pings(&actions).iter().map(|(to, _)| *to).collect::<Vec<_>>(), theirs);
        assert!(path.on_signal(&request, start + 50 * MS, &policy(&local)).is_empty(), "另一条通道送来的同一个请求");

        // 后面两轮探测跟着这次请求的时刻走，并且不再发自己的请求。
        let step = path.poll(start + 300 * MS, &policy(&local));
        assert_eq!(pings(&step.actions).len(), 2);
        assert!(signals(&step.actions).is_empty());

        // 回答只带来候选和一轮探测，不再回信令。
        let mut requester = DirectPath::new(HERE);
        let actions = requester.on_signal(&Signal::PunchReply { endpoints: theirs.clone() }, start, &policy(&local));
        assert!(signals(&actions).is_empty());
        assert_eq!(pings(&actions).len(), 2);
    }

    #[test]
    fn signals_are_ignored_when_punching_is_not_allowed() {
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        let no_signal = Policy { signal: false, ..policy(&[]) };
        let request = Signal::PunchRequest { endpoints: vec![addr("203.0.113.7:4000")] };
        assert!(path.on_signal(&request, start, &no_signal).is_empty());
        assert!(path.candidates.is_empty());

        // 不许发信令时，尝试照常进行，只是不带信令。
        path.set_reported(&[addr("203.0.113.7:20330")], start);
        let step = path.poll(start, &no_signal);
        assert!(signals(&step.actions).is_empty());
        assert_eq!(pings(&step.actions).len(), 1);
    }

    #[test]
    fn nothing_is_initiated_towards_a_peer_that_only_dials_out() {
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[addr("203.0.113.7:20330")], start);
        let passive = Policy { initiate: false, signal: false, ..policy(&[]) };
        assert_eq!(path.poll(start, &passive), Step::default());
        // 它来找本端时照样反向验证，验证过的地址照样保活。
        let from = addr("203.0.113.7:5555");
        let Some(Action::Ping { nonce, .. }) = path.on_ping(from, Size::Small, start) else { panic!("应该反向验证") };
        assert_eq!(path.verify(from, &nonce, start + 10 * MS), Some(Change::Up { addr: from }));
        assert_eq!(pings(&path.poll(start + PROBE_INTERVAL + 10 * MS, &passive).actions).len(), 1);
    }

    #[test]
    fn an_inactive_peer_is_not_probed_and_its_address_goes_stale() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let idle = Policy { wanted: false, ..policy(&[]) };
        assert_eq!(path.poll(up + PROBE_INTERVAL, &idle), Step::default());
        assert!(path.active().is_some(), "刚不活跃时地址还留着，马上又有流量的话不用重新验证");
        let step = path.poll(up + STALE + MS, &idle);
        assert_eq!(step, Step { actions: Vec::new(), change: Some(Change::Down { reason: DownReason::Stale }) });

        // 重新活跃之后从头开始。
        let step = path.poll(up + STALE + 2 * MS, &policy(&[]));
        assert_eq!(pings(&step.actions).len(), 1);
    }

    #[test]
    fn an_address_that_was_idle_is_probed_as_soon_as_the_peer_is_wanted_again() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let idle = Policy { wanted: false, ..policy(&[]) };
        path.poll(up + 2 * PROBE_INTERVAL, &idle);
        let step = path.poll(up + 2 * PROBE_INTERVAL + MS, &policy(&[]));
        assert_eq!(pings(&step.actions).len(), 1, "隔了超过一个探测间隔，先确认它还在");
    }

    #[test]
    fn a_lan_address_replaces_a_public_one_but_not_the_other_way_round() {
        let start = Instant::now();
        let (public, lan) = (addr("203.0.113.7:4000"), addr("192.168.1.5:20330"));
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[public, lan], start);
        let step = path.poll(start, &policy(&[]));
        let probes = pings(&step.actions);
        let nonce_of = |target: SocketAddr| probes.iter().find(|(to, _)| *to == target).unwrap().1;

        assert_eq!(path.verify(public, &nonce_of(public), start + 30 * MS), Some(Change::Up { addr: public }));
        assert_eq!(path.verify(lan, &nonce_of(lan), start + 40 * MS), Some(Change::Up { addr: lan }), "局域网地址优先");

        let mut path = DirectPath::new(HERE);
        path.set_reported(&[public, lan], start);
        let probes = pings(&path.poll(start, &policy(&[])).actions);
        let nonce_of = |target: SocketAddr| probes.iter().find(|(to, _)| *to == target).unwrap().1;
        assert_eq!(path.verify(lan, &nonce_of(lan), start + 30 * MS), Some(Change::Up { addr: lan }));
        assert_eq!(path.verify(public, &nonce_of(public), start + 40 * MS), None, "已经在用局域网地址就不换");
        assert_eq!(path.sources(start + 40 * MS).count(), 2, "两个地址来的包都认");
    }

    /// 让一条通着的直连一直通到 `until`：每秒推进一次，保活探测都有回答。
    fn kept_alive(path: &mut DirectPath, from: Instant, until: Instant) {
        let mut now = from;
        while now < until {
            now = (now + Duration::from_secs(1)).min(until);
            for (to, nonce) in pings(&path.poll(now, &policy(&[])).actions) {
                path.answer_keepalive(to, &nonce, now);
            }
        }
    }

    #[test]
    fn a_peer_seen_through_a_lan_beacon_becomes_a_candidate_that_still_has_to_be_validated() {
        let start = Instant::now();
        let lan = addr("192.168.1.7:20330");
        let mut path = DirectPath::new(HERE);
        // 对端没有上报任何端点；信标是唯一的线索。
        assert!(path.poll(start, &policy(&[])).actions.iter().all(|action| !matches!(action, Action::Ping { .. })));
        let probe = path.on_lan_sighting(lan, start + 10 * MS, &policy(&[]));
        let Some(Action::Ping { to, nonce, size: Size::Small }) = probe else {
            panic!("应该立刻去探测信标里的地址：{probe:?}")
        };
        assert_eq!(to, lan);
        assert_eq!(path.active(), None, "看到信标不等于验证过");
        assert_eq!(path.verify(lan, &nonce, start + 12 * MS), Some(Change::Up { addr: lan }));
        assert_eq!(path.kind(), Some(DirectKind::Lan));
        assert!(path.is_lan_active());

        // 还没有开始试的不另发：下一次推进就从头尝试，那一轮探测里有它。
        let mut fresh = DirectPath::new(HERE);
        assert_eq!(fresh.on_lan_sighting(lan, start, &policy(&[])), None);
        let step = fresh.poll(start, &policy(&[]));
        assert_eq!(pings(&step.actions).iter().map(|(to, _)| *to).collect::<Vec<_>>(), [lan]);

        // 用不到这个对端时只是记下，不探测；只主动连接的对端也不由本端去探测。
        let idle = Policy { wanted: false, ..policy(&[]) };
        let dial_out_only = Policy { initiate: false, ..policy(&[]) };
        for unwanted in [idle, dial_out_only] {
            let mut path = DirectPath::new(HERE);
            path.poll(start, &unwanted);
            assert_eq!(path.on_lan_sighting(lan, start, &unwanted), None);
            assert!(pings(&path.poll(start, &unwanted).actions).is_empty());
            assert_eq!(path.candidate_count(), 1);
        }
    }

    #[test]
    fn repeated_beacons_refresh_the_candidate_without_restarting_the_retry_schedule() {
        let start = Instant::now();
        let lan = addr("192.168.1.7:20330");
        let mut path = DirectPath::new(HERE);
        path.on_lan_sighting(lan, start, &policy(&[]));
        path.poll(start, &policy(&[]));
        // 这一次尝试失败之后进入退避。信标每隔几秒再来一个，不该每次都把退避清掉重来。
        path.poll(start + PUNCH_ATTEMPT, &policy(&[]));
        assert!(matches!(path.punch, Punch::Backoff { round: 0, .. }));
        path.on_lan_sighting(lan, start + PUNCH_ATTEMPT + 10 * MS, &policy(&[]));
        assert!(matches!(path.punch, Punch::Backoff { round: 0, .. }));
        // 信标一直在来，这个候选就一直留着（不是对端上报的候选本来两分钟不出现就忘掉）。
        let later = start + CANDIDATE_TTL + Duration::from_secs(1);
        path.on_lan_sighting(lan, later - Duration::from_secs(5), &policy(&[]));
        path.poll(later, &Policy { wanted: false, ..policy(&[]) });
        assert_eq!(path.candidates.len(), 1);
    }

    #[test]
    fn forged_beacons_neither_restart_the_retry_schedule_nor_crowd_out_other_candidates() {
        let start = Instant::now();
        let local = [addr("198.51.100.1:20330")];
        let policy = policy(&local);
        let (reported, signalled, pinged) = (addr("203.0.113.7:20330"), addr("203.0.113.7:4000"), addr("203.0.113.7:4001"));
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[reported], start);
        path.on_signal(&Signal::PunchReply { endpoints: vec![signalled] }, start, &policy);
        path.on_ping(pinged, Size::Small, start);
        // 一整轮都没有打通，之后每分钟才再试一次。
        let mut now = start;
        while !matches!(path.punch, Punch::Exhausted { .. }) {
            now += 100 * MS;
            path.poll(now, &policy);
        }
        let exhausted = path.punch;
        let known = |path: &DirectPath| {
            [reported, signalled, pinged].iter().all(|addr| path.candidates.iter().any(|candidate| candidate.addr == *addr))
        };
        assert!(known(&path));

        // 知道对端公钥的人在网段上灌信标，每个的来源都不一样：每秒 50 个，灌 20 秒。
        let mut probes = Vec::new();
        for forged in 0..1000u16 {
            now += 20 * MS;
            let from = SocketAddr::from(([192, 168, 1, 66], 1000 + forged));
            if let Some(action) = path.on_lan_sighting(from, now, &policy) {
                let Action::Ping { to, .. } = action else { panic!("信标只会引出探测：{action:?}") };
                assert_eq!(to, from, "只探测信标里的那个地址");
                probes.push(now);
            }
            assert!(path.poll(now, &policy).actions.is_empty(), "不为它另发一轮探测，也不发信令");
            assert_eq!(path.punch, exhausted, "重试的节奏不因为它重来");
            assert!(path.candidates.iter().filter(|candidate| candidate.sighted_only).count() <= MAX_SIGHTED);
        }
        // 攒着的 4 个，加上 20 秒里每秒补的一个。
        assert!((20..=24).contains(&probes.len()), "{}", probes.len());
        assert!(known(&path), "别处学来的候选没有被挤掉");
        assert!(path.candidates.len() <= 3 + MAX_SIGHTED);

        // 到了该再试的时候照常再试。
        let Punch::Exhausted { retry_at } = exhausted else { unreachable!() };
        let step = path.poll(retry_at, &policy);
        assert_eq!(signals(&step.actions).len(), 1);
        assert_eq!(pings(&step.actions).len(), path.candidates.len());
    }

    #[test]
    fn incoming_probes_signals_and_beacons_do_not_reset_a_lossy_active_path() {
        let peer = addr("192.168.1.7:20330");
        let (mut path, now) = with_intermittent_loss(peer);
        let policy = policy(&[]);
        let later = now + MS;
        assert_eq!(path.on_lan_sighting(peer, later, &policy), None);
        assert_eq!(path.on_ping(peer, Size::Small, later), None);
        let actions = path.on_signal(&Signal::PunchRequest { endpoints: vec![peer] }, later, &policy);
        assert!(matches!(signals(&actions)[..], [Signal::PunchReply { .. }]), "{actions:?}");
        assert!(pings(&actions).is_empty());
        assert_eq!(path.last_answer(), Some(now));
        assert!(path.loss_suspected());
    }

    #[test]
    fn a_beacon_cannot_make_a_public_address_count_as_the_local_network() {
        let public = addr("203.0.113.7:20330");
        let (mut path, up) = established(public);
        assert!(!path.is_local_network(public));
        // 有人造了一个来源是对端公网地址的信标。本节点在地址转换后面的话，对端看到的是本节点的公网地址：
        // 把这个地址当成本地网络里的，对端的回答就再也对不上，直连断了也回不来。
        assert_eq!(path.on_lan_sighting(public, up, &policy(&[])), None);
        assert!(!path.is_local_network(public));
        assert_eq!(path.kind(), Some(DirectKind::Reachable));
        // 没有听说过的公网地址也不因为信标成为候选。
        let unknown = addr("198.51.100.3:9");
        let mut idle = DirectPath::new(HERE);
        idle.poll(up, &policy(&[]));
        assert_eq!(idle.on_lan_sighting(unknown, up, &policy(&[])), None);
        assert_eq!(idle.candidate_count(), 0);
    }

    #[test]
    fn an_address_stops_counting_as_seen_on_the_lan_once_the_beacons_stop() {
        // 对端上报的地址不会过期，信标给它的记号会。
        for peer in ["192.168.1.7:20330", "[2001:db8::7]:20330"].map(addr) {
            let (mut path, up) = established(peer);
            let private = ifaddr::is_private(peer.ip());
            assert_eq!(path.is_local_network(peer), private);
            path.on_lan_sighting(peer, up, &policy(&[]));
            assert!(path.is_local_network(peer));
            assert_eq!(path.is_lan_active(), private, "公网的 IPv6 地址在同一个网段上也不叫局域网直连");

            // 信标还在来的时候一直算。
            let seen_again = up + SIGHTING_TTL - Duration::from_secs(1);
            kept_alive(&mut path, up, seen_again);
            path.on_lan_sighting(peer, seen_again, &policy(&[]));
            let almost = seen_again + SIGHTING_TTL - Duration::from_secs(1);
            kept_alive(&mut path, seen_again, almost);
            assert!(path.is_local_network(peer));
            // 信标停了。
            kept_alive(&mut path, almost, seen_again + SIGHTING_TTL);
            assert_eq!(path.active().map(|(addr, _)| addr), Some(peer), "直连本身不受影响");
            assert_eq!(path.is_local_network(peer), private);
            assert!(!path.is_lan_active());
        }
    }

    #[test]
    fn an_address_known_only_from_a_beacon_has_no_verify_budget_of_its_own() {
        let start = Instant::now();
        let (lan, reported, signalled) = (addr("192.168.1.7:20330"), addr("192.168.1.8:20330"), addr("203.0.113.7:4000"));
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[reported], start);
        path.on_signal(&Signal::PunchReply { endpoints: vec![signalled] }, start, &policy(&[]));
        path.on_lan_sighting(lan, start, &policy(&[]));
        path.on_lan_sighting(reported, start, &policy(&[]));
        // 对端上报的、信令里的地址来的 PING 用那个地址自己的额度，信标里也看到了它不改变这一点。
        assert_eq!((path.charge(reported, start), path.charge(signalled, start)), (Some(true), Some(true)));
        // 只在信标里见过的照陌生地址算：造几个信标换不来几份额度。
        assert_eq!(path.charge(lan, start), None);
        // 对端签了名的探测从这个地址来过之后，它就是一个普通的候选了。
        path.on_ping(lan, Size::Small, start + MS);
        assert_eq!(path.charge(lan, start + MS), Some(true));
    }

    #[test]
    fn a_full_table_gives_up_addresses_known_only_from_beacons_first() {
        let start = Instant::now();
        let reported = addr("203.0.113.7:20330");
        let mut path = DirectPath::new(HERE);
        path.set_reported(&[reported], start);
        // 探测里来的 11 个，然后是信标里来的 4 个：表满了，信标里的那几个最新。
        let pinged: Vec<SocketAddr> = (1..=11u16).map(|port| SocketAddr::from(([198, 51, 100, 1], port))).collect();
        for from in &pinged {
            path.on_ping(*from, Size::Small, start + MS * u32::from(from.port()));
        }
        for port in 1..=4 {
            path.on_lan_sighting(SocketAddr::from(([192, 168, 1, 66], port)), start + Duration::from_secs(1), &policy(&[]));
        }
        assert_eq!(path.candidates.len(), MAX_CANDIDATES);
        let has = |path: &DirectPath, addr: SocketAddr| path.candidates.iter().any(|candidate| candidate.addr == addr);
        let sighted_only = |path: &DirectPath| path.candidates.iter().filter(|candidate| candidate.sighted_only).count();

        // 又有一个地址来了对端的探测：让出位置的是信标里的线索，不是更早从探测里得知的地址。
        let newcomer = addr("198.51.100.2:9");
        path.on_ping(newcomer, Size::Small, start + Duration::from_secs(2));
        assert!(has(&path, newcomer) && has(&path, reported));
        assert!(pinged.iter().all(|from| has(&path, *from)), "别处学来的候选一个都没有少");
        assert_eq!(sighted_only(&path), 3);

        // 信标里的挤完了，才轮到最久没有出现的那个。
        for port in 10..=13 {
            path.on_ping(SocketAddr::from(([198, 51, 100, 2], port)), Size::Small, start + Duration::from_secs(3));
        }
        assert_eq!((sighted_only(&path), path.candidates.len()), (0, MAX_CANDIDATES));
        assert!(!has(&path, pinged[0]) && has(&path, pinged[1]) && has(&path, reported));
    }

    #[test]
    fn an_address_first_seen_in_a_beacon_still_counts_as_new_when_the_peer_reports_it() {
        let start = Instant::now();
        let lan = addr("192.168.1.7:20330");
        let mut path = DirectPath::new(HERE);
        path.poll(start, &policy(&[]));
        assert!(path.on_lan_sighting(lan, start + MS, &policy(&[])).is_some());
        // 探测没有得到回答，这一次尝试失败了，正在退避。
        path.poll(start + PUNCH_ATTEMPT, &policy(&[]));
        assert!(matches!(path.punch, Punch::Backoff { round: 0, .. }));

        // 对端自己上报了这个地址：候选端点变了，立刻从头试，和信标没有先到一步时一样。
        let reported = start + PUNCH_ATTEMPT + 10 * MS;
        assert!(path.set_reported(&[lan], reported), "要算作新的地址");
        let step = path.poll(reported, &policy(&[]));
        assert_eq!((signals(&step.actions).len(), pings(&step.actions).len()), (1, 1), "{step:?}");
        // 同一份 netmap 再来一次不算，正在进行的尝试不被打断。
        let attempt = path.punch;
        assert!(!path.set_reported(&[lan], reported + MS));
        assert_eq!(path.punch, attempt);
        // 信标再来也不让它变回"只在信标里见过"。
        path.on_lan_sighting(lan, reported + 2 * MS, &policy(&[]));
        assert!(!path.set_reported(&[lan], reported + 3 * MS));
    }

    #[test]
    fn an_answer_from_an_address_crowded_out_meanwhile_puts_it_back_among_the_candidates() {
        let start = Instant::now();
        let lan = addr("192.168.1.7:20330");
        let mut path = DirectPath::new(HERE);
        path.poll(start, &policy(&[]));
        let probe = path.on_lan_sighting(lan, start + MS, &policy(&[]));
        let Some(Action::Ping { to, nonce, size: Size::Small }) = probe else { panic!("应该探测信标里的地址：{probe:?}") };
        // 回答还在路上，造出来的信标把它从信标的名额里挤了出去。
        for port in 1..=4 {
            path.on_lan_sighting(SocketAddr::from(([192, 168, 1, 66], port)), start + 2 * MS, &policy(&[]));
        }
        assert!(path.candidates.iter().all(|candidate| candidate.addr != lan));
        assert_eq!(path.verify(to, &nonce, start + 3 * MS), Some(Change::Up { addr: lan }));
        assert!(path.sources(start + 3 * MS).any(|source| source == lan), "它发来的连接包要认得出来");
        assert_eq!(path.charge(lan, start + 3 * MS), Some(true));
        // 在用的地址不会再被挤掉。
        for port in 5..=20 {
            path.on_lan_sighting(SocketAddr::from(([192, 168, 1, 66], port)), start + 4 * MS, &policy(&[]));
        }
        assert!(path.sources(start + 4 * MS).any(|source| source == lan));
    }

    #[test]
    fn a_private_address_counts_as_lan_only_with_a_beacon_or_a_shared_public_address() {
        let start = Instant::now();
        let private = addr("192.168.1.7:20330");
        let (mut path, _up) = established(private);
        // 两个不相干的网络可以用同一个私有网段（比如经站点之间的隧道连得上）：只凭地址是私有的不算局域网。
        assert_eq!(path.kind(), Some(DirectKind::Reachable));
        assert!(!path.is_lan_active());
        // 两边的公网地址相同，说明在同一个 NAT 后面。
        path.set_same_nat(true);
        assert_eq!(path.kind(), Some(DirectKind::Lan));
        path.set_same_nat(false);
        // 或者对端的信标就是从这个地址发来的。
        path.on_lan_sighting(private, start + Duration::from_secs(1), &policy(&[]));
        assert_eq!(path.kind(), Some(DirectKind::Lan));

        // 公网地址不管怎样都不是局域网。
        let (mut public, _up) = established(addr("203.0.113.7:20330"));
        public.set_same_nat(true);
        assert_eq!(public.kind(), Some(DirectKind::Reachable));
        assert_eq!(DirectPath::new(HERE).kind(), None);
    }

    #[test]
    fn the_kind_of_a_direct_path_tells_reachable_punched_and_ipv6_apart() {
        let start = Instant::now();
        let local = [addr("198.51.100.1:20330")];
        // 对端的地址本来就连得上：头一个探测就得到了回答，那时还没有从对端收到过任何东西。
        let (reachable, _up) = established(addr("203.0.113.7:20330"));
        assert_eq!(reachable.kind(), Some(DirectKind::Reachable));

        // 打洞：头一轮探测被对面的 NAT 挡掉，收到对端的回应信令之后发的那一轮才通。
        let peer = addr("203.0.113.7:4000");
        let mut punched = DirectPath::new(HERE);
        punched.set_reported(&[peer], start);
        punched.poll(start, &policy(&local));
        let actions = punched.on_signal(&Signal::PunchReply { endpoints: vec![peer] }, start + 100 * MS, &policy(&local));
        let (to, nonce) = pings(&actions)[0];
        assert_eq!(punched.verify(to, &nonce, start + 130 * MS), Some(Change::Up { addr: peer }));
        assert_eq!(punched.kind(), Some(DirectKind::Punched));

        // 对端在打洞之前就探测到了本端，本端反过来验证通过：本端的地址本来就连得上，这条路不用打洞，
        // 和对端那边（它的探测头一次就得到了回答）说的一样。
        let mut dialled = DirectPath::new(HERE);
        let Some(Action::Ping { to, nonce, size: Size::Small }) = dialled.on_ping(peer, Size::Small, start) else {
            panic!("应该反向验证")
        };
        dialled.verify(to, &nonce, start + 20 * MS);
        assert_eq!(dialled.kind(), Some(DirectKind::Reachable));

        // 打洞信令先到，本端已经在那一轮里往对端发了探测，对端的探测才到：两边是在同一轮里碰上的。
        let mut met = DirectPath::new(HERE);
        met.set_reported(&[peer], start);
        let volley = met.on_signal(&Signal::PunchRequest { endpoints: vec![peer] }, start, &policy(&local));
        assert!(!pings(&volley).is_empty());
        assert!(met.on_ping(peer, Size::Small, start + 10 * MS).is_some(), "本端那一轮的探测可能被对面挡掉了，照样反向验证");
        let (to, nonce) = pings(&volley)[0];
        met.verify(to, &nonce, start + 30 * MS);
        assert_eq!(met.kind(), Some(DirectKind::Punched));

        let (v6, _up) = established(addr("[2001:db8::7]:20330"));
        assert_eq!(v6.kind(), Some(DirectKind::Ipv6));
    }

    #[test]
    fn a_probe_train_on_the_active_address_measures_loss_for_the_cost_comparison() {
        let peer = addr("203.0.113.7:20330");
        let (mut path, up) = established(peer);
        let training = Policy { train: true, ..policy(&[]) };
        let mut sent = 0;
        // 一秒里每 50ms 推进一步：探测包列发出 10 个，每五个丢一个。
        for step in 1..20u32 {
            let now = up + 50 * MS * step;
            for (to, nonce) in pings(&path.poll(now, &training).actions) {
                assert_eq!(to, peer);
                sent += 1;
                let size = if sent % 2 == 1 { Size::Small } else { Size::Large };
                assert!(path.expects_pong(peer, &nonce, size));
                assert!(!path.expects_pong(peer, &nonce, size.alternate()));
                if sent % 5 != 0 {
                    assert!(path.on_active_pong(peer, &nonce, size, now + 20 * MS));
                }
            }
        }
        assert_eq!(sent, 10);
        // 等没有回答的那两个超时。
        path.poll(up + Duration::from_secs(3), &training);
        let quality = path.quality(up + Duration::from_secs(3)).unwrap();
        assert_eq!((quality.lost, quality.probes), (2, 11), "验证时的一个样本，加上 10 个探测里丢的 2 个");
        assert!(!path.in_doubt(), "探测包列丢了回答不算保活超时");

        assert!(path.loss_suspected(), "探测包列的丢包也触发复测");
        assert_eq!(path.last_answer(), Some(up), "探测包列不能刷新保活时刻");

        // 未开启额外测量时，不发探测包列。
        let (mut quiet, up) = established(peer);
        assert!((1..20u32).all(|step| quiet.poll(up + 50 * MS * step, &policy(&[])).actions.is_empty()));
        assert_eq!(quiet.quality(up).map(|quality| quality.probes), Some(0), "样本不够时不报丢包率");
    }

    #[test]
    fn the_candidate_list_is_bounded_and_forgets_what_is_no_longer_seen() {
        let start = Instant::now();
        let mut path = DirectPath::new(HERE);
        let reported = addr("203.0.113.7:20330");
        path.set_reported(&[reported], start);
        for port in 1..=100u16 {
            path.on_ping(SocketAddr::from(([198, 51, 100, 1], port)), Size::Small, start + MS * u32::from(port));
        }
        assert_eq!(path.candidates.len(), MAX_CANDIDATES);
        assert!(path.candidates.iter().any(|candidate| candidate.addr == reported), "对端上报的不会被挤掉");
        assert!(path.pending.len() <= MAX_PENDING);

        path.poll(start + CANDIDATE_TTL + Duration::from_secs(1), &Policy { wanted: false, ..policy(&[]) });
        assert_eq!(path.candidates.iter().map(|candidate| candidate.addr).collect::<Vec<_>>(), [reported]);
        assert!(path.pending.is_empty());

        // 上报的端点换了，旧的也跟着过期。
        let later = start + 2 * CANDIDATE_TTL + Duration::from_secs(2);
        path.set_reported(&[], later);
        path.poll(later, &Policy { wanted: false, ..policy(&[]) });
        assert!(path.candidates.is_empty());
        assert!(!path.learn(addr("0.0.0.0:5"), later) && !path.learn(addr("203.0.113.7:0"), later), "没法发的地址不记");
    }

    fn guard(network: &str) -> Guard {
        Guard::of(Some(network.parse().unwrap()))
    }

    #[test]
    fn addresses_inside_the_range_this_nodes_adapter_took_over_never_become_candidates() {
        let now = Instant::now();
        let local = [addr("192.0.2.1:20330")];
        let policy = policy(&local);
        let mut path = DirectPath::for_port(addr("0.0.0.0:20330"), guard("10.66.0.0/16"), HERE);
        let inside = [addr("10.66.0.2:20330"), addr("[::ffff:10.66.0.2]:20330"), addr("10.66.200.9:4000")];
        // 对端上报的、信令里的、信标来源、探测来源，哪条路来的都不记。
        assert!(!path.set_reported(&inside, now));
        let answer = path.on_signal(&Signal::PunchRequest { endpoints: inside.to_vec() }, now, &policy);
        assert!(pings(&answer).is_empty(), "信令照常回答，但不向这些地址发探测");
        assert_eq!(path.on_lan_sighting(inside[0], now, &policy), None);
        assert_eq!(path.on_ping(inside[2], Size::Small, now), None, "不反过来验证");
        assert_eq!(path.candidate_count(), 0);
        assert!(path.sources(now).next().is_none(), "也不认它发来的连接包");
        assert!(pings(&path.poll(now, &policy).actions).is_empty());

        // 范围外的照常，哪怕就差一位。
        assert!(path.set_reported(&[addr("10.67.0.2:20330"), inside[0]], now));
        assert_eq!(path.candidate_count(), 1);
    }

    #[test]
    fn taking_over_a_range_withdraws_every_address_inside_it() {
        let (peer, other) = (addr("10.66.0.2:20330"), addr("203.0.113.9:20330"));
        let (mut path, up) = established(peer);
        path.set_reported(&[peer, other], up);
        // 保活的探测发出去了，还在等回答。
        let later = up + PROBE_INTERVAL;
        let (to, nonce) = pings(&path.poll(later, &policy(&[])).actions)[0];
        assert_eq!(to, peer);
        assert!(path.expects_pong(peer, &nonce, Size::Large));

        assert!(path.set_guard(guard("10.66.0.0/16")), "在用的地址被撤掉了");
        assert_eq!(path.active(), None);
        assert_eq!(path.candidate_count(), 1, "范围外的候选留着");
        assert!(path.sources(later).next().is_none(), "不再认它发来的连接包");
        assert!(!path.expects_pong(peer, &nonce, Size::Large), "在等的回答作废");
        assert_eq!(path.on_large_pong(peer, &nonce, later + MS), None, "迟到的 PONG 恢复不了它");
        assert_eq!(path.active(), None);
        assert!(!path.set_guard(guard("10.66.0.0/16")), "范围没变就什么都不做");

        // 下一次推进从头尝试，只向范围外的候选发。
        let targets: Vec<SocketAddr> = pings(&path.poll(later + MS, &policy(&[])).actions).iter().map(|(to, _)| *to).collect();
        assert_eq!(targets, [other]);
    }

    #[test]
    fn the_guard_withdraws_a_lossy_address_and_forgets_its_quality() {
        let peer = addr("10.66.0.2:20330");
        let (mut path, now) = with_intermittent_loss(peer);
        assert!(path.loss_suspected());
        assert!(path.set_guard(guard("10.66.0.0/16")));
        assert_eq!(path.punch, Punch::Idle);
        assert_eq!(path.candidate_count(), 0);
        assert_eq!(path.active(), None);
        assert_eq!(path.quality(now), None);
        assert_eq!(path.last_answer(), None);
        assert!(!path.loss_suspected());
        assert_eq!(path.on_ping(peer, Size::Small, now + MS), None);
        assert!(pings(&path.poll(now + MS, &policy(&[])).actions).is_empty());
    }

    #[test]
    fn giving_the_range_back_lets_addresses_in_again_once_they_are_told_again() {
        let now = Instant::now();
        let (reported, seen) = (addr("192.168.1.6:20330"), addr("192.168.1.7:20330"));
        let mut path = DirectPath::for_port(addr("0.0.0.0:20330"), guard("192.168.0.0/16"), HERE);
        assert!(!path.set_reported(&[reported], now));

        assert!(!path.set_guard(Guard::none()));
        assert_eq!(path.candidate_count(), 0, "放开范围本身不带回任何地址");
        assert!(path.set_reported(&[reported], now), "对端上报的：再报一次就回来了");
        // 信标来源、探测来源从此可学。
        let _probe = path.on_lan_sighting(seen, now, &policy(&[]));
        assert_eq!(path.candidate_count(), 2);
        assert!(path.is_local_network(seen));
    }
}

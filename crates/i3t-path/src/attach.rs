//! 节点一侧的中转会话：握手、保活、测延迟。帧的格式见 [`i3t_proto::session`]。
//!
//! 一台不做 I/O 的状态机，UDP 和 TCP 上各用一份：外面告诉它时间和 relay 发来了什么，它回答该发什么、会话还在不在。
//! 签名在外面做：它只说"该发 AUTH 了"，OK 的签名由外面验过才交进来。
//!
//! relay 的 ERROR 帧不带签名，伪造来源地址的一方也可冒充发送。因此仅在回显内容匹配时采信（格式见
//! [`i3t_proto::session`]）：指示无会话的错误帧须回显待响应保活 PING 的随机数；指示路径不可达的错误帧
//! 须回显本次会话握手的随机数。若指示无会话但回显无法核对（relay 响应中继帧时只能如此），仅作提示：立即发送 PING 核实。
//!
//! 等着回答的每一帧都记着它是在哪个上联网络里发的（[`Sent`]）。换网之后，以前发的那些不再等：握手从头来，保活马上重问一次。
//! 一个帧是不是在回答还在等的那个，只由 [`Session::awaited`] 判断，不管它是应答还是拒绝：以前的网络里的回答迟到了，不算样本，
//! 里面报的本节点地址不算，说会话没了也不算。会话本身照旧，还通不通由新网络里的保活判断。
//!
//! 唯一的例外是回显握手随机数的那些（[`Session::is_session_echo`]）：它们说的是 relay 和对端、relay 和下一段之间，
//! 和本节点在哪个网络里无关。

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use i3t_proto::probe::Size;
use i3t_proto::session::{Accepted, Challenge, Cookie, Echo, Nonce, Pong};

use crate::estimate::{Estimate, Quality, Train};
use crate::identity::{Sent, Uplink};
#[cfg(test)]
use crate::timing::Wait;
use crate::timing::{HANDSHAKE_RETRY, HANDSHAKE_TRIES, MAX_TIMEOUTS, PROBE_INTERVAL, Rtt, SILENCE, TCP_HANDSHAKE_STEP};

/// 回显无法匹配的“无会话”错误帧触发核实 PING 的最小间隔。真实 relay 对中继帧返回错误帧的频率本就为每秒一次；
/// 即使收到大量伪造帧，本节点也至多每秒多发送一次 PING。
const NO_SESSION_CHECK_GAP: Duration = Duration::from_secs(1);

/// 要外面去发的帧。节点编号和签名由外面填。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Send {
    Init { nonce: Nonce },
    Auth { nonce: Nonce, cookie: Cookie },
    Ping { nonce: Nonce, size: Size },
}

/// 会话的状态变了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    /// 握手成功。`observed` 是 relay 看到的本节点地址。
    Up { observed: SocketAddr },
    /// 会话没了，或者握手失败。
    Down { reason: &'static str },
    /// 收到了 CHALLENGE，但握手被要求停在这里（见 [`Session::start`] 的 `hold`）。
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Step {
    pub(crate) send: Option<Send>,
    pub(crate) event: Option<Event>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    AwaitChallenge {
        nonce: Nonce,
        sent: Sent,
        tries: u8,
        hold: bool,
    },
    /// 有 cookie 了，等外面说可以继续。
    Held {
        nonce: Nonce,
        cookie: Cookie,
    },
    AwaitOk {
        nonce: Nonce,
        cookie: Cookie,
        sent: Sent,
        tries: u8,
    },
    Up {
        /// 握手时的随机数。relay 回给会话主人的错误帧回显它。
        nonce: Nonce,
        last_ping: Instant,
        awaiting: Option<(Nonce, Sent)>,
        missed: u8,
    },
}

/// 到一个 relay、走一种传输（UDP 或 TCP）的中转会话。
#[derive(Debug)]
pub(crate) struct Session {
    state: State,
    /// 大小保活交替。只在匹配的回答到达后切换，超时继续验证丢包的那种大小。
    ping_size: Size,
    /// 该段链路的延迟、抖动与丢包统计，汇总保活探测与探测包列的测量结果。
    estimate: Estimate,
    train: Train,
    /// 这段链路是不是在正在评估的候选路径上：是的话定期发探测包列。
    training: bool,
    /// 保活的间隔。挂靠的 relay 是 5 秒，relay 和 relay 之间是 2 秒。
    interval: Duration,
    /// 上一次因无法核对回显的“无会话”提示而提前发送 PING 的时刻。
    checked: Option<Instant>,
    /// 这个会话走在 TCP 里：帧不会丢，只会迟到，所以握手不重发、每一步等得更久。
    reliable: bool,
}

impl Session {
    /// 走 UDP 的会话。
    pub(crate) const fn new(uplink: Uplink) -> Self {
        Self {
            state: State::Idle,
            ping_size: Size::Large,
            estimate: Estimate::new(uplink),
            train: Train::new(),
            training: false,
            interval: PROBE_INTERVAL,
            checked: None,
            reliable: false,
        }
    }

    /// 运行在 TCP 上的会话。`estimate` 沿用同一链路前一会话保留的测量数据（见 [`measured`](Self::measured)）。
    pub(crate) const fn over_tcp(estimate: Estimate) -> Self {
        Self {
            state: State::Idle,
            ping_size: Size::Large,
            estimate,
            train: Train::new(),
            training: false,
            interval: PROBE_INTERVAL,
            checked: None,
            reliable: true,
        }
    }

    /// 该段链路的累计测量数据。会话断开后链路物理条件未变，可保留供下一会话继续使用。
    pub(crate) const fn measured(&self) -> &Estimate {
        &self.estimate
    }

    /// 换网了：从头测。在等回答的那些由下一次 [`poll`](Self::poll) 重新发。
    pub(crate) fn uplink_changed(&mut self, uplink: Uplink) {
        self.estimate.uplink_changed(uplink);
        self.train.clear();
        // 迟到的 NoSession 可能在下一次 poll 之前就引出新保活，旧的等待和计数必须一起作废。
        if let State::Up { awaiting, missed, .. } = &mut self.state {
            *awaiting = None;
            *missed = 0;
        }
    }

    /// 现在等着哪个随机数的回答，它是什么时候发的。换网之前发的不算。
    fn awaited(&self) -> Option<(Nonce, Sent)> {
        let awaited = match self.state {
            State::Idle | State::Held { .. } => None,
            State::AwaitChallenge { nonce, sent, .. } | State::AwaitOk { nonce, sent, .. } => Some((nonce, sent)),
            State::Up { awaiting, .. } => awaiting,
        };
        awaited.filter(|(_, sent)| self.estimate.covers(*sent))
    }

    /// 帧里的 `nonce` 是不是在回答还在等的那个。是的话返回它是什么时候发的。
    fn answers(&self, nonce: &Nonce) -> Option<Sent> {
        self.awaited().filter(|(awaited, _)| awaited == nonce).map(|(_, sent)| sent)
    }

    pub(crate) const fn set_interval(&mut self, interval: Duration) {
        self.interval = interval;
    }

    pub(crate) const fn set_training(&mut self, training: bool) {
        self.training = training;
    }

    pub(crate) const fn is_up(&self) -> bool {
        matches!(self.state, State::Up { .. })
    }

    /// 没有在握手，也没有会话。
    pub(crate) const fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// 会话可疑：有保活没有得到回答。
    pub(crate) const fn in_doubt(&self) -> bool {
        matches!(self.state, State::Up { missed: 1.., .. })
    }

    pub(crate) const fn rtt(&self) -> Option<Rtt> {
        self.estimate.rtt()
    }

    /// 这段链路现在的估计；没有测到过或者过期了是 `None`。走在 TCP 里的会话按 TCP 的算法（[`Estimate::over_tcp`]）。
    pub(crate) fn quality(&self, now: Instant) -> Option<Quality> {
        if self.reliable { self.estimate.over_tcp(now) } else { self.estimate.quality(now) }
    }

    /// 开始握手，返回要发的 INIT。
    ///
    /// `hold` 为真时在获取 cookie 后暂停，等待 [`release`](Self::release)：并行尝试 TCP 与 UDP 时，TCP 先完成至此
    /// 以验证连通性，但暂不发送 AUTH。因为 relay 对每个节点仅保留一个会话，后完成的握手会覆盖前者，防止 TCP 抢先导致流量走 TCP。
    pub(crate) fn start(&mut self, now: Instant, hold: bool) -> Send {
        let nonce: Nonce = i3t_underlay::random_bytes();
        self.state = State::AwaitChallenge { nonce, sent: self.estimate.stamp(now), tries: 1, hold };
        Send::Init { nonce }
    }

    /// 停在 cookie 那一步的握手可以继续了。返回要发的 AUTH；不在那一步时返回 `None`。
    pub(crate) fn release(&mut self, now: Instant) -> Option<Send> {
        let State::Held { nonce, cookie } = self.state else { return None };
        self.state = State::AwaitOk { nonce, cookie, sent: self.estimate.stamp(now), tries: 1 };
        Some(Send::Auth { nonce, cookie })
    }

    /// 放弃：不再握手，也不再保活。relay 那边的会话会自己过期。
    pub(crate) fn stop(&mut self) {
        self.state = State::Idle;
        self.train.clear();
    }

    pub(crate) fn on_challenge(&mut self, challenge: &Challenge, now: Instant) -> Step {
        let State::AwaitChallenge { nonce, tries, hold, .. } = self.state else { return Step::default() };
        let Some(sent) = self.answers(&challenge.nonce) else { return Step::default() };
        // 握手的第一个往返顺便当一个延迟样本。重发过的话分不清这是在回答哪一个 INIT，就不取样。
        if tries == 1 {
            self.estimate.sample(sent, now);
        }
        if hold {
            self.state = State::Held { nonce, cookie: challenge.cookie };
            return Step { send: None, event: Some(Event::Held) };
        }
        self.state = State::AwaitOk { nonce, cookie: challenge.cookie, sent: self.estimate.stamp(now), tries: 1 };
        Step { send: Some(Send::Auth { nonce, cookie: challenge.cookie }), event: None }
    }

    /// 这个 OK 是不是在回答本会话发出去的 AUTH。是的话外面要先验它的签名，再交给 [`on_ok`](Self::on_ok)。
    pub(crate) fn expects_ok(&self, ok: &Accepted) -> bool {
        matches!(self.state, State::AwaitOk { .. }) && self.answers(&ok.nonce).is_some()
    }

    /// 签名已经验过的 OK。
    pub(crate) fn on_ok(&mut self, ok: &Accepted, now: Instant) -> Step {
        let State::AwaitOk { nonce, tries, .. } = self.state else { return Step::default() };
        let Some(sent) = self.answers(&ok.nonce) else { return Step::default() };
        // 握手的第二个往返同样可以当延迟样本，重发过就不取。
        if tries == 1 {
            self.estimate.sample(sent, now);
        }
        self.ping_size = Size::Large;
        self.state = State::Up { nonce, last_ping: now, awaiting: None, missed: 0 };
        Step { send: None, event: Some(Event::Up { observed: ok.observed }) }
    }

    /// 处理 PONG 帧。返回 relay 观察到的本节点地址；随机数或包大小不匹配、或者回答的是换网之前的 PING 时返回 `None`。
    pub(crate) fn on_pong(&mut self, pong: &Pong, now: Instant) -> Option<SocketAddr> {
        let State::Up { nonce: session, last_ping, .. } = self.state else { return None };
        let Some(sent) = self.answers(&pong.nonce) else {
            // 不是在回答保活，那就看是不是探测包列里的一个。
            return self.train.on_reply(&(pong.nonce, pong.size), now, &mut self.estimate).then_some(pong.observed);
        };
        if pong.size != self.ping_size || !self.estimate.sample(sent, now) {
            return None;
        }
        self.ping_size = self.ping_size.alternate();
        self.state = State::Up { nonce: session, last_ping, awaiting: None, missed: 0 };
        Some(pong.observed)
    }

    /// 这是不是会话握手时的随机数：relay 回给会话主人的错误帧回显它，回显对得上才是这个 relay 说的。
    pub(crate) fn is_session_echo(&self, echo: &Echo) -> bool {
        matches!(self.state, State::Up { nonce, .. } if nonce == *echo)
    }

    /// relay 说本节点在它那里没有会话，错误帧回显的是 `echo`。
    ///
    /// 若回显匹配待响应（或刚超时）的保活 PING 随机数，则确认 relay 已无对应会话。
    /// 其余无法核对的回显仅作为提示：立即发送 PING 向 relay 核实，以 relay 的实际响应为准。
    pub(crate) fn on_no_session(&mut self, echo: &Echo, now: Instant) -> Step {
        let State::Up { nonce, last_ping, missed, .. } = self.state else { return Step::default() };
        if self.answers(echo).is_some() || self.train.expected_size(echo).is_some() {
            return self.fail("relay 报告本节点无会话");
        }
        if self.awaited().is_some() || self.checked.is_some_and(|at| now.saturating_duration_since(at) < NO_SESSION_CHECK_GAP) {
            return Step::default();
        }
        self.checked = Some(now);
        let ping: Nonce = i3t_underlay::random_bytes();
        self.state = State::Up { nonce, last_ping: last_ping.max(now), awaiting: Some((ping, self.estimate.stamp(now))), missed };
        Step { send: Some(Send::Ping { nonce: ping, size: self.ping_size }), event: None }
    }

    #[cfg(test)]
    pub(crate) fn waits(&self, now: Instant) -> Vec<Wait> {
        let Self { state, ping_size: _, estimate, train, training: _, interval: _, checked, reliable } = self;
        let step = if *reliable { TCP_HANDSHAKE_STEP } else { HANDSHAKE_RETRY };
        let timeout = estimate.rtt().map_or(crate::timing::PROBE_TIMEOUT_MAX, Rtt::probe_timeout);
        let mut waits = train.waits(timeout, now);
        waits.extend(Wait::limit("再核对一次会话", checked.map(|at| at + NO_SESSION_CHECK_GAP), NO_SESSION_CHECK_GAP, now));
        waits.extend(match state {
            // 停在 cookie 那一步的，由外面决定什么时候继续或者放弃。
            State::Idle | State::Held { .. } => None,
            State::AwaitChallenge { sent, .. } | State::AwaitOk { sent, .. } => Some(Wait::from("中继的握手", sent.at, step)),
            State::Up { awaiting, .. } => awaiting.map(|(_, sent)| Wait::from("中继会话的保活", sent.at, timeout)),
        });
        waits
    }

    /// 推进定时器。`urgent` 表示近期持续经该 relay 发包但一段时间内未收到任何回包。
    pub(crate) fn poll(&mut self, now: Instant, urgent: bool) -> Step {
        match self.state {
            State::Idle | State::Held { .. } => Step::default(),
            // 握手的这一步是换网之前发的：从头握手，重发的次数也重新数。
            State::AwaitChallenge { sent, hold, .. } if !self.estimate.covers(sent) => {
                Step { send: Some(self.start(now, hold)), event: None }
            }
            State::AwaitOk { sent, .. } if !self.estimate.covers(sent) => Step { send: Some(self.start(now, false)), event: None },
            State::AwaitChallenge { nonce, sent, tries, hold } => match self.retry(sent, tries, now) {
                Retry::Wait => Step::default(),
                Retry::Again => {
                    self.state = State::AwaitChallenge { nonce, sent: self.estimate.stamp(now), tries: tries + 1, hold };
                    Step { send: Some(Send::Init { nonce }), event: None }
                }
                Retry::GiveUp => self.fail("握手无响应"),
            },
            State::AwaitOk { nonce, cookie, sent, tries } => match self.retry(sent, tries, now) {
                Retry::Wait => Step::default(),
                Retry::Again => {
                    self.state = State::AwaitOk { nonce, cookie, sent: self.estimate.stamp(now), tries: tries + 1 };
                    Step { send: Some(Send::Auth { nonce, cookie }), event: None }
                }
                Retry::GiveUp => self.fail("握手确认阶段无响应"),
            },
            State::Up { nonce, last_ping, awaiting, missed } => self.keep_alive(now, urgent, nonce, last_ping, awaiting, missed),
        }
    }

    fn keep_alive(
        &mut self,
        now: Instant,
        urgent: bool,
        session: Nonce,
        last_ping: Instant,
        awaiting: Option<(Nonce, Sent)>,
        missed: u8,
    ) -> Step {
        let since_ping = now.saturating_duration_since(last_ping);
        let timeout = self.rtt().map_or(crate::timing::PROBE_TIMEOUT_MAX, Rtt::probe_timeout);
        let (due, missed) = match awaiting {
            Some((_, sent)) if sent.waited(now) < timeout => (false, missed),
            // 超时之后不等下一个保活间隔，立刻再问。它的回答要是迟到了（走 TCP 时常见：TCP 在重传），照样记下延迟。
            Some((nonce, sent)) => {
                self.estimate.lost(sent);
                self.train.overdue((nonce, self.ping_size), sent);
                (true, missed + 1)
            }
            // 这个网络里还什么都没有量到：刚换过网，或者握手两步都重发过。不等保活间隔，马上量一次。
            None if self.estimate.last_answer().is_none() => (true, missed),
            None => (since_ping >= self.interval || (urgent && since_ping >= SILENCE), missed),
        };
        if missed >= MAX_TIMEOUTS {
            // 走在 TCP 里的：最早那个没有回答的探测等了多久就是这一次停顿至少多长，它的回答再也不会来了（见 `crate::estimate`）。
            if let Some(sent) = self.train.oldest_overdue().filter(|_| self.reliable) {
                self.estimate.stalled(sent, now);
            }
            return self.fail("保活连续无响应");
        }
        if !due {
            // 不到发保活的时候：探测包列该发的话发一个。它的回答只用来估丢包，不影响会话还在不在的判断。
            let probe = self.train.poll(now, self.training, timeout, &mut self.estimate);
            return Step { send: probe.map(|(nonce, size)| Send::Ping { nonce, size }), event: None };
        }
        let nonce: Nonce = i3t_underlay::random_bytes();
        self.state = State::Up { nonce: session, last_ping: now, awaiting: Some((nonce, self.estimate.stamp(now))), missed };
        Step { send: Some(Send::Ping { nonce, size: self.ping_size }), event: None }
    }

    /// 决定当前握手步骤发送后的等待与重试策略：UDP 按间隔重发直至达到上限后放弃；TCP 不重发，仅延长等待超时。
    fn retry(&self, sent: Sent, tries: u8, now: Instant) -> Retry {
        let waited = sent.waited(now);
        if self.reliable {
            return if waited < TCP_HANDSHAKE_STEP { Retry::Wait } else { Retry::GiveUp };
        }
        if waited < HANDSHAKE_RETRY {
            Retry::Wait
        } else if tries < HANDSHAKE_TRIES {
            Retry::Again
        } else {
            Retry::GiveUp
        }
    }

    fn fail(&mut self, reason: &'static str) -> Step {
        self.state = State::Idle;
        self.train.clear();
        Step { send: None, event: Some(Event::Down { reason }) }
    }
}

enum Retry {
    Wait,
    Again,
    GiveUp,
}

#[cfg(test)]
mod tests {
    use i3t_proto::session::{COOKIE_LEN, SIGNATURE_LEN};

    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const COOKIE: Cookie = [7; COOKIE_LEN];
    const HERE: Uplink = Uplink(0);

    fn observed() -> SocketAddr {
        "203.0.113.7:4000".parse().unwrap()
    }

    fn ok(nonce: Nonce) -> Accepted {
        Accepted { nonce, valid_for: 30, observed: observed(), signature: [0; SIGNATURE_LEN] }
    }

    /// 握手成功的会话，返回它和成功的时刻。
    fn established() -> (Session, Instant) {
        let start = Instant::now();
        let mut session = Session::new(HERE);
        let Send::Init { nonce } = session.start(start, false) else { panic!("握手从 INIT 开始") };
        session.on_challenge(&Challenge { nonce, cookie: COOKIE }, start + 20 * MS);
        let up = start + 40 * MS;
        assert_eq!(session.on_ok(&ok(nonce), up).event, Some(Event::Up { observed: observed() }));
        (session, up)
    }

    #[test]
    fn the_handshake_goes_init_challenge_auth_ok() {
        let start = Instant::now();
        let mut session = Session::new(HERE);
        assert!(session.is_idle());
        let Send::Init { nonce } = session.start(start, false) else { panic!("握手从 INIT 开始") };
        assert!(!session.is_idle() && !session.is_up());

        assert_eq!(
            session.on_challenge(&Challenge { nonce: [0; 8], cookie: COOKIE }, start + 10 * MS),
            Step::default(),
            "随机数不对的 CHALLENGE 不理"
        );
        let step = session.on_challenge(&Challenge { nonce, cookie: COOKIE }, start + 20 * MS);
        assert_eq!(step, Step { send: Some(Send::Auth { nonce, cookie: COOKIE }), event: None });
        assert_eq!(session.rtt().map(Rtt::get), Some(20 * MS), "握手的第一个往返就是一个延迟样本");

        assert!(!session.expects_ok(&ok([0; 8])));
        assert_eq!(session.on_ok(&ok([0; 8]), start + 30 * MS), Step::default());
        assert!(session.expects_ok(&ok(nonce)));
        assert_eq!(session.on_ok(&ok(nonce), start + 40 * MS), Step { send: None, event: Some(Event::Up { observed: observed() }) });
        assert!(session.is_up() && !session.in_doubt());
        assert_eq!(session.on_ok(&ok(nonce), start + 50 * MS), Step::default(), "同一个 OK 不算两次");
    }

    #[test]
    fn each_handshake_step_is_retried_and_then_given_up() {
        let start = Instant::now();
        let mut session = Session::new(HERE);
        let Send::Init { nonce } = session.start(start, false) else { panic!("握手从 INIT 开始") };
        assert_eq!(session.poll(start + HANDSHAKE_RETRY - MS, false), Step::default());
        let mut now = start;
        for _ in 1..HANDSHAKE_TRIES {
            now += HANDSHAKE_RETRY;
            assert_eq!(session.poll(now, false).send, Some(Send::Init { nonce }), "重发用同一个随机数，哪个 CHALLENGE 回来都对得上");
        }
        now += HANDSHAKE_RETRY;
        assert_eq!(session.poll(now, false).event, Some(Event::Down { reason: "握手无响应" }));
        assert!(session.is_idle());

        // 第二步同样。
        let Send::Init { nonce } = session.start(now, false) else { panic!("握手从 INIT 开始") };
        session.on_challenge(&Challenge { nonce, cookie: COOKIE }, now);
        for _ in 1..HANDSHAKE_TRIES {
            now += HANDSHAKE_RETRY;
            assert_eq!(session.poll(now, false).send, Some(Send::Auth { nonce, cookie: COOKIE }));
        }
        now += HANDSHAKE_RETRY;
        assert!(matches!(session.poll(now, false).event, Some(Event::Down { .. })));
    }

    #[test]
    fn a_retransmitted_init_does_not_yield_a_misleading_rtt_sample() {
        let start = Instant::now();
        let mut session = Session::new(HERE);
        let Send::Init { nonce } = session.start(start, false) else { panic!("握手从 INIT 开始") };
        session.poll(start + HANDSHAKE_RETRY, false);
        // 这个 CHALLENGE 可能是回答第一个 INIT 的，也可能是第二个的，算不出往返时间。
        let step = session.on_challenge(&Challenge { nonce, cookie: COOKIE }, start + HANDSHAKE_RETRY + 30 * MS);
        assert!(step.send.is_some(), "握手照常继续");
        assert_eq!(session.rtt(), None);

        // 第二步也重发了：握手完成时还是不知道延迟，所以马上发一个保活去量。
        let resent = start + 2 * HANDSHAKE_RETRY + 30 * MS;
        assert!(matches!(session.poll(resent, false).send, Some(Send::Auth { .. })));
        assert!(session.on_ok(&ok(nonce), resent + 10 * MS).event.is_some());
        assert_eq!(session.rtt(), None);
        let Some(Send::Ping { nonce, size }) = session.poll(resent + 11 * MS, false).send else { panic!("应该马上量一次延迟") };
        session.on_pong(&Pong { size, nonce, observed: observed() }, resent + 31 * MS);
        assert_eq!(session.rtt().map(Rtt::get), Some(20 * MS));
    }

    #[test]
    fn a_handshake_begun_in_another_network_starts_over() {
        let start = Instant::now();
        let mut session = Session::new(HERE);
        let Send::Init { nonce: old } = session.start(start, false) else { panic!("握手从 INIT 开始") };
        session.uplink_changed(Uplink(1));
        let challenge = |nonce| Challenge { nonce, cookie: COOKIE };
        assert_eq!(session.on_challenge(&challenge(old), start + 20 * MS), Step::default(), "它回答的是换网之前的 INIT");
        let Some(Send::Init { nonce }) = session.poll(start + 50 * MS, false).send else { panic!("应该马上重新握手") };
        assert_ne!(nonce, old);

        // 停在第二步时换网也一样：OK 里的地址是以前那个网络的，不能当成现在的。
        assert!(session.on_challenge(&challenge(nonce), start + 70 * MS).send.is_some());
        session.uplink_changed(Uplink(2));
        assert!(!session.expects_ok(&ok(nonce)));
        assert_eq!(session.on_ok(&ok(nonce), start + 90 * MS), Step::default());
        let Some(Send::Init { nonce }) = session.poll(start + 100 * MS, false).send else { panic!("应该马上重新握手") };
        assert!(session.on_challenge(&challenge(nonce), start + 130 * MS).send.is_some());
        assert!(session.on_ok(&ok(nonce), start + 160 * MS).event.is_some());
        assert_eq!(session.quality(start + 160 * MS).map(|quality| quality.rtt), Some(30 * MS), "只有新网络里的两个往返");
    }

    /// 在以前的网络里发的保活、探测包列和转发的业务引出的"没有会话"，换网之后才到：新网络里的会话不能因此没了。
    #[test]
    fn a_refusal_of_a_ping_sent_in_another_network_does_not_end_the_session() {
        let refused = |trained: bool, moved: bool| {
            let (mut session, up) = established();
            session.set_training(trained);
            let at = if trained { up + 10 * MS } else { up + PROBE_INTERVAL };
            let Some(Send::Ping { nonce, .. }) = session.poll(at, false).send else { panic!("该发一个探测") };
            if moved {
                session.uplink_changed(Uplink(1));
            }
            let step = session.on_no_session(&nonce, at + 20 * MS);
            (session, step, at + 20 * MS)
        };
        for trained in [false, true] {
            let (session, step, _) = refused(trained, false);
            assert!(matches!(step.event, Some(Event::Down { .. })) && session.is_idle(), "没换网：说的就是这个会话");

            let (mut session, step, at) = refused(trained, true);
            assert!(step.event.is_none() && session.is_up(), "说的是以前的网络");
            let Some(Send::Ping { nonce, .. }) = step.send else { panic!("应该在新网络里问一次") };
            assert_eq!(session.poll(at + 10 * MS, false), Step::default(), "只问一次");
            assert!(matches!(session.on_no_session(&nonce, at + 20 * MS).event, Some(Event::Down { .. })), "新网络里也这样说才算");
        }
    }

    /// 换网之后、下一次 poll 之前，旧保活的拒绝先引出一次核实。新网络要独立数满三次超时。
    #[test]
    fn a_recheck_before_the_first_poll_on_a_new_uplink_starts_with_no_misses() {
        let (mut session, up) = established();
        let timeout = session.rtt().unwrap().probe_timeout();
        let start = up + PROBE_INTERVAL;
        session.poll(start, false);
        session.poll(start + timeout, false);
        let at = start + timeout * 2;
        let Some(Send::Ping { nonce: old, .. }) = session.poll(at, false).send else { panic!("应发出第三次保活") };
        assert!(session.in_doubt());

        session.uplink_changed(Uplink(1));
        assert!(!session.in_doubt());
        let recheck = at + 20 * MS;
        assert!(matches!(session.on_no_session(&old, recheck).send, Some(Send::Ping { .. })));
        for missed in 1..MAX_TIMEOUTS {
            let step = session.poll(recheck + timeout * u32::from(missed), false);
            assert!(matches!(step.send, Some(Send::Ping { .. })) && session.is_up(), "新网络才超时 {missed} 次：{step:?}");
        }
        let step = session.poll(recheck + timeout * u32::from(MAX_TIMEOUTS), false);
        assert!(matches!(step.event, Some(Event::Down { .. })));
    }

    #[test]
    fn a_ping_sent_in_another_network_is_asked_again_at_once_and_its_answer_tells_nothing() {
        let (mut session, up) = established();
        let timeout = session.rtt().unwrap().probe_timeout();
        let at = up + PROBE_INTERVAL;
        session.poll(at, false);
        let Some(Send::Ping { nonce: old, size }) = session.poll(at + timeout, false).send else { panic!("该重发保活了") };
        assert!(session.in_doubt());

        session.uplink_changed(Uplink(1));
        let moved = at + timeout + 10 * MS;
        assert_eq!(session.on_pong(&Pong { size, nonce: old, observed: observed() }, moved), None, "里面的地址也是以前的");
        assert_eq!(session.quality(moved), None);
        let Some(Send::Ping { nonce, size }) = session.poll(moved, false).send else { panic!("应该马上在新网络里问一次") };
        assert!(session.is_up() && !session.in_doubt(), "以前没有等到的回答说明不了现在的网络");
        assert_eq!(session.poll(moved + 10 * MS, false), Step::default(), "只问一次");
        assert_eq!(session.on_pong(&Pong { size, nonce, observed: observed() }, moved + 60 * MS), Some(observed()));
        assert_eq!(session.quality(moved + 60 * MS).map(|quality| quality.rtt), Some(60 * MS));
    }

    #[test]
    fn a_held_handshake_stops_at_the_cookie_until_released() {
        let start = Instant::now();
        let mut session = Session::new(HERE);
        let Send::Init { nonce } = session.start(start, true) else { panic!("握手从 INIT 开始") };
        let step = session.on_challenge(&Challenge { nonce, cookie: COOKIE }, start + 20 * MS);
        assert_eq!(step, Step { send: None, event: Some(Event::Held) });
        assert!(!session.is_idle() && !session.is_up());
        assert_eq!(session.poll(start + Duration::from_secs(60), false), Step::default(), "停着的时候什么都不发，也不超时");

        assert_eq!(session.release(start + Duration::from_secs(61)), Some(Send::Auth { nonce, cookie: COOKIE }));
        assert_eq!(session.release(start + Duration::from_secs(61)), None);
        assert!(session.on_ok(&ok(nonce), start + Duration::from_secs(61) + 20 * MS).event.is_some());
    }

    #[test]
    fn the_session_is_pinged_every_five_seconds_and_pong_updates_rtt_and_observed_address() {
        let (mut session, up) = established();
        assert_eq!(session.poll(up + PROBE_INTERVAL - MS, false), Step::default());
        let Some(Send::Ping { nonce, size }) = session.poll(up + PROBE_INTERVAL, false).send else { panic!("该发保活了") };

        let moved: SocketAddr = "203.0.113.7:4001".parse().unwrap();
        assert_eq!(session.on_pong(&Pong { size, nonce: [0; 8], observed: moved }, up + PROBE_INTERVAL + 5 * MS), None, "随机数不对");
        assert_eq!(session.on_pong(&Pong { size, nonce, observed: moved }, up + PROBE_INTERVAL + 60 * MS), Some(moved));
        assert_eq!(session.on_pong(&Pong { size, nonce, observed: moved }, up + PROBE_INTERVAL + 70 * MS), None, "同一个 PONG 不算两次");
        assert_eq!(session.rtt().map(Rtt::get), Some(25 * MS), "握手的两个往返都是 20ms，再加上一个 60ms 的样本");
    }

    #[test]
    fn small_replies_cannot_keep_a_relay_session_alive_when_large_packets_are_lost() {
        let (mut session, up) = established();
        let mut now = up + PROBE_INTERVAL;
        for expected in [Size::Large, Size::Small] {
            let Some(Send::Ping { nonce, size }) = session.poll(now, false).send else { panic!("该发保活了") };
            assert_eq!(size, expected);
            assert!(session.on_pong(&Pong { nonce, size, observed: observed() }, now + 10 * MS).is_some());
            now += PROBE_INTERVAL;
        }
        for _ in 0..MAX_TIMEOUTS {
            let Some(Send::Ping { nonce, size: Size::Large }) = session.poll(now, false).send else { panic!("应继续验证大包") };
            assert_eq!(session.on_pong(&Pong { nonce, size: Size::Small, observed: observed() }, now + MS), None);
            now += session.rtt().unwrap().probe_timeout();
        }
        assert!(matches!(session.poll(now, false).event, Some(Event::Down { .. })));
    }

    #[test]
    fn three_unanswered_pings_take_the_session_down() {
        let (mut session, up) = established();
        let timeout = session.rtt().unwrap().probe_timeout();
        let mut now = up + PROBE_INTERVAL;
        assert!(session.poll(now, false).send.is_some());
        for _ in 1..MAX_TIMEOUTS {
            now += timeout;
            let step = session.poll(now, false);
            assert!(matches!(step, Step { send: Some(Send::Ping { .. }), event: None }), "超时之后立刻再问：{step:?}");
            assert!(session.in_doubt());
        }
        now += timeout;
        assert_eq!(session.poll(now, false).event, Some(Event::Down { reason: "保活连续无响应" }));
        assert!(session.is_idle());
    }

    #[test]
    fn an_answer_clears_the_missed_count() {
        let (mut session, up) = established();
        let timeout = session.rtt().unwrap().probe_timeout();
        session.poll(up + PROBE_INTERVAL, false);
        let Some(Send::Ping { nonce, size }) = session.poll(up + PROBE_INTERVAL + timeout, false).send else {
            panic!("该重发保活了")
        };
        assert!(session.in_doubt());
        assert!(session.on_pong(&Pong { size, nonce, observed: observed() }, up + PROBE_INTERVAL + timeout + 5 * MS).is_some());
        assert!(session.is_up() && !session.in_doubt());
    }

    #[test]
    fn silence_while_traffic_flows_brings_the_next_ping_forward() {
        let (mut session, up) = established();
        assert_eq!(session.poll(up + SILENCE - MS, true), Step::default());
        assert!(matches!(session.poll(up + SILENCE, true).send, Some(Send::Ping { .. })));
    }

    #[test]
    fn a_refusal_that_answers_a_keepalive_ends_the_session_so_that_it_can_be_rebuilt() {
        let (mut session, up) = established();
        let Some(Send::Ping { nonce, .. }) = session.poll(up + PROBE_INTERVAL, false).send else { panic!("该发保活了") };
        assert_eq!(
            session.on_no_session(&nonce, up + PROBE_INTERVAL + 10 * MS).event,
            Some(Event::Down { reason: "relay 报告本节点无会话" })
        );
        assert!(session.is_idle());
        assert_eq!(session.on_no_session(&nonce, up + PROBE_INTERVAL + 20 * MS), Step::default(), "没有会话时这种帧没有意义");
    }

    #[test]
    fn a_refusal_that_echoes_nothing_this_node_sent_only_makes_it_ask_the_relay() {
        let (mut session, up) = established();
        // 伪造来源地址的人冒充 relay 说本节点没有会话：会话不拆，只是马上发一个 PING 去问。
        let at = up + Duration::from_secs(1);
        let step = session.on_no_session(&[0xee; 8], at);
        let Some(Send::Ping { nonce, size }) = step.send else { panic!("应该马上发一个 PING 去问：{step:?}") };
        assert!(session.is_up() && step.event.is_none());
        // 再多伪造的也不会让它多发：问的那个还在等回答，或者一秒之内问过。
        assert_eq!(session.on_no_session(&[0xef; 8], at + 10 * MS), Step::default());
        session.on_pong(&Pong { size, nonce, observed: observed() }, at + 20 * MS);
        assert!(session.is_up(), "relay 照常回答了：是伪造的");
        assert_eq!(session.on_no_session(&[0xef; 8], at + 30 * MS), Step::default(), "一秒之内问过了");
        assert!(session.on_no_session(&[0xef; 8], at + NO_SESSION_CHECK_GAP).send.is_some());

        // 会话握手的随机数是另一回事：它不是在回答保活，不能用来拆会话。
        let (mut session, up) = established();
        let State::Up { nonce: session_nonce, .. } = session.state else { panic!("会话已经建好了") };
        assert!(session.is_session_echo(&session_nonce) && !session.is_session_echo(&[0; 8]));
        assert!(session.on_no_session(&session_nonce, up + MS).send.is_some());
        assert!(session.is_up());
    }

    #[test]
    fn a_backbone_session_is_pinged_every_two_seconds() {
        let (mut session, up) = established();
        session.set_interval(crate::timing::BACKBONE_PROBE_INTERVAL);
        assert_eq!(session.poll(up + Duration::from_secs(2) - MS, false), Step::default());
        assert!(matches!(session.poll(up + Duration::from_secs(2), false).send, Some(Send::Ping { .. })));
    }

    #[test]
    fn a_probe_train_measures_loss_without_disturbing_the_keepalive() {
        let (mut session, up) = established();
        session.set_training(true);
        let mut pings = Vec::new();
        // 两秒里每 50ms 推进一步：探测包列发出 10 个，每三个回答两个。
        for step in 1..40u32 {
            let now = up + 50 * MS * step;
            if let Some(Send::Ping { nonce, size }) = session.poll(now, false).send {
                pings.push(nonce);
                if pings.len() % 3 != 0 {
                    assert_eq!(session.on_pong(&Pong { size, nonce, observed: observed() }, now + 20 * MS), Some(observed()));
                }
            }
        }
        assert_eq!(pings.len(), 10, "一组 10 个，发完就停到下一组");
        assert!(session.is_up() && !session.in_doubt(), "探测包列丢了回答不算保活超时");
        let quality = session.quality(up + Duration::from_secs(3)).unwrap();
        assert_eq!((quality.lost, quality.probes), (3, 12), "握手的两个样本，加上 10 个探测里丢的 3 个");

        // 不在候选路径上的会话不发探测包列。
        let (mut idle, up) = established();
        assert!((1..40u32).all(|step| idle.poll(up + 50 * MS * step, false).send.is_none()));
    }

    #[test]
    fn keepalive_timeouts_count_as_loss_and_the_estimate_expires() {
        let (mut session, up) = established();
        let timeout = session.rtt().unwrap().probe_timeout();
        session.poll(up + PROBE_INTERVAL, false);
        let Some(Send::Ping { nonce, size }) = session.poll(up + PROBE_INTERVAL + timeout, false).send else {
            panic!("该重发保活了")
        };
        session.on_pong(&Pong { size, nonce, observed: observed() }, up + PROBE_INTERVAL + timeout + 5 * MS);
        for _ in 0..7 {
            let answered = up + PROBE_INTERVAL + timeout + 5 * MS;
            session.estimate.sample(session.estimate.stamp(answered - 20 * MS), answered);
        }
        let quality = session.quality(up + PROBE_INTERVAL + timeout + 6 * MS).unwrap();
        assert_eq!((quality.lost, quality.probes), (1, 11));
        assert_eq!(session.quality(up + PROBE_INTERVAL + timeout + crate::timing::ESTIMATE_TTL + 6 * MS), None, "过期作废");
    }

    /// 一条 TCP 的中转腿：每个探测都会被回答（TCP 不丢包），但 `stalls` 为真时每三个里有一个要等一次重传，迟到 900ms。
    /// 跑一分钟，返回这段链路按代价公式（`crate::cost`）算出来的代价。
    fn leg_cost(stalls: bool) -> f64 {
        let (mut session, up) = established();
        session.set_training(true);
        let mut answers: Vec<(Instant, Nonce, Size)> = Vec::new();
        let mut sent = 0u32;
        for step in 1..1200u32 {
            let now = up + 50 * MS * step;
            for (at, nonce, size) in answers.extract_if(.., |(at, ..)| *at <= now) {
                session.on_pong(&Pong { size, nonce, observed: observed() }, at);
            }
            if let Some(Send::Ping { nonce, size }) = session.poll(now, false).send {
                sent += 1;
                let delay = if stalls && sent.is_multiple_of(3) { 900 * MS } else { 20 * MS };
                answers.push((now + delay, nonce, size));
            }
            assert!(session.is_up(), "停顿不到连续三次保活超时，会话一直在");
        }
        let quality = session.quality(up + Duration::from_secs(60)).unwrap();
        crate::cost::path_cost(&[quality.segment()], 0, 0.0)
    }

    #[test]
    fn a_tcp_leg_that_keeps_stalling_costs_far_more_than_a_smooth_one() {
        let (smooth, stalling) = (leg_cost(false), leg_cost(true));
        assert!((19.0..25.0).contains(&smooth), "顺畅的那条差不多就是它的延迟：{smooth}");
        // 一个只看平滑延迟的比较会觉得两条差不多；停顿让抖动、延迟和丢包一起涨，代价差出好几倍。
        assert!(stalling > 5.0 * smooth, "顺畅 {smooth:.1}ms，停顿 {stalling:.1}ms");
    }

    #[test]
    fn a_tcp_session_dropped_for_silence_counts_how_long_it_stalled_in_its_delay() {
        let start = Instant::now();
        let mut session = Session::over_tcp(Estimate::new(HERE));
        let Send::Init { nonce } = session.start(start, false) else { panic!("握手从 INIT 开始") };
        session.on_challenge(&Challenge { nonce, cookie: COOKIE }, start + 250 * MS);
        let up = start + 500 * MS;
        assert!(session.on_ok(&ok(nonce), up).event.is_some());
        assert_eq!(session.quality(up).map(|quality| quality.rtt), Some(250 * MS), "握手的两个往返");

        // 之后这条 TCP 卡死了：保活一个也没有回答，三次超时之后会话拆掉。
        let (mut now, mut first_ping) = (up, None);
        let reason = loop {
            now += 50 * MS;
            assert!(now < up + Duration::from_secs(30), "保活没有回答，会话早该断了");
            let step = session.poll(now, false);
            if matches!(step.send, Some(Send::Ping { .. })) {
                first_ping.get_or_insert(now);
            }
            if let Some(Event::Down { reason }) = step.event {
                break reason;
            }
        };
        assert_eq!(reason, "保活连续无响应");
        let stall = now.saturating_duration_since(first_ping.unwrap());
        assert!(stall >= Duration::from_secs(3), "三次超时，每次 1 秒（延迟的 4 倍）：{stall:?}");
        // 这一次停顿按它至少有多长算进平均：重连之后这条 TCP 不会只剩握手那两个漂亮的样本。
        let quality = session.quality(now).unwrap();
        assert_eq!(quality.rtt, (250 * MS * 2 + stall) / 3);
        assert_eq!((quality.jitter, quality.lost), (Duration::ZERO, 0));
    }

    #[test]
    fn a_udp_session_dropped_for_silence_does_not_turn_the_silence_into_delay() {
        let (mut session, up) = established();
        let mut now = up;
        while session.is_up() {
            now += 50 * MS;
            session.poll(now, false);
        }
        // UDP 上没有回答的保活照旧记成丢失（丢包率要攒够样本才报），不记成一个长延迟的样本。
        assert_eq!(session.quality(now).map(|quality| quality.rtt), Some(20 * MS));
        assert_eq!(session.measured().over_tcp(now).map(|quality| quality.rtt), Some(20 * MS));
    }

    #[test]
    fn stopping_makes_the_session_forget_everything_but_its_rtt() {
        let (mut session, up) = established();
        session.stop();
        assert!(session.is_idle());
        assert_eq!(session.poll(up + Duration::from_secs(60), true), Step::default());
        assert!(session.rtt().is_some());
    }
}

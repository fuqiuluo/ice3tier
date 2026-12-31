//! 成对复测：同一时段在直连和一条中继上发同样的样本，比较两条去程各丢多少。
//!
//! ```text
//! 0x12 请求 / 0x13 应答 | 来源 4 | 目的 4 | 编号 8 | 步骤 1 | 参数 1 | 甲 8 | 乙 8 | 签名 64 | 大包填充到 1200 字节
//! ```
//!
//! | 类型 | 步骤 | 编号 | 参数 | 甲 | 乙 |
//! |---|---|---|---|---|---|
//! | `0x12` | 0 `Open` | 发起方选的轮号 | 0 | 0 | 0 |
//! | `0x12` | 1 `Sample` | 令牌 | 序号，最高位表示经中继发出 | 0 | 0 |
//! | `0x12` | 2 `Query` | 令牌 | 0 | 0 | 0 |
//! | `0x13` | 0 `Accept` | 轮号 | 0 | 令牌 | 0 |
//! | `0x13` | 1 `Refuse` | 轮号或令牌 | 多少秒后再来 | 0 | 0 |
//! | `0x13` | 2 `Report` | 令牌 | 0 | 直连的接收掩码 | 中继的接收掩码 |
//! | `0x13` | 3 `Unknown` | 令牌 | 0 | 0 | 0 |
//!
//! - 令牌由接收端生成。发起方收到 `Accept` 之后才发样本，所以接收端没有开始记录的包不会算成丢失。
//! - 序号 0～59 对应掩码从低到高的 60 位，偶数发大包，奇数发小包。其余各步都是小包，长度相同，不能用来放大流量。
//! - 用不到的字段必须是零。请求与应答的签名用途不同，步骤和参数都在签名里，不能互相冒充。

use super::{HEAD_LEN, Head, KIND_QUALITY_PING, KIND_QUALITY_PONG, LARGE_LEN, NodeId, SIGNATURE_LEN};

/// 每条路径一轮的样本数，也是接收掩码的有效位数。
pub const ROUND_SAMPLES: u8 = 60;
const RELAYED: u8 = 0x80;

/// 成对复测的一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundStep {
    /// 请求开始一轮。两条路各发一份，任一份到达就行。
    Open {
        round: u64,
    },
    /// 一个样本。`relayed` 是发送方说自己走的路，接收端要和实际收到的路核对。
    Sample {
        token: u64,
        seq: u8,
        relayed: bool,
    },
    /// 询问两条路各收到哪些样本。
    Query {
        token: u64,
    },
    Accept {
        round: u64,
        token: u64,
    },
    /// 现在不能收这一轮，或者这一轮因为限频没有收全。`id` 抄回请求里的编号。
    Refuse {
        id: u64,
        wait_secs: u8,
    },
    Report {
        token: u64,
        direct: u64,
        relayed: u64,
    },
    /// 不认识这个令牌：接收端重启过，或者已经在收另一轮。
    Unknown {
        token: u64,
    },
}

impl RoundStep {
    #[must_use]
    pub const fn is_request(self) -> bool {
        matches!(self, Self::Open { .. } | Self::Sample { .. } | Self::Query { .. })
    }

    /// 编号、步骤、参数和两个八字节字段。
    const fn fields(self) -> (u64, u8, u8, u64, u64) {
        match self {
            Self::Open { round } => (round, 0, 0, 0, 0),
            Self::Sample { token, seq, relayed } => (token, 1, if relayed { seq | RELAYED } else { seq }, 0, 0),
            Self::Query { token } => (token, 2, 0, 0, 0),
            Self::Accept { round, token } => (round, 0, 0, token, 0),
            Self::Refuse { id, wait_secs } => (id, 1, wait_secs, 0, 0),
            Self::Report { token, direct, relayed } => (token, 2, 0, direct, relayed),
            Self::Unknown { token } => (token, 3, 0, 0, 0),
        }
    }

    fn from_fields(request: bool, fields: (u64, u8, u8, u64, u64)) -> Option<Self> {
        let (id, code, arg, a, b) = fields;
        let step = match (request, code) {
            (true, 0) => Self::Open { round: id },
            (true, 1) => Self::Sample { token: id, seq: arg & !RELAYED, relayed: arg & RELAYED != 0 },
            (true, 2) => Self::Query { token: id },
            (false, 0) => Self::Accept { round: id, token: a },
            (false, 1) => Self::Refuse { id, wait_secs: arg },
            (false, 2) => Self::Report { token: id, direct: a, relayed: b },
            (false, 3) => Self::Unknown { token: id },
            _ => return None,
        };
        let in_range = match step {
            Self::Sample { seq, .. } => seq < ROUND_SAMPLES,
            Self::Report { direct, relayed, .. } => (direct | relayed) >> ROUND_SAMPLES == 0,
            _ => true,
        };
        // 重新编码一次，没用到的字段只要不是零就对不上。
        (in_range && step.fields() == fields).then_some(step)
    }

    /// 序号决定样本的长度，不能通过增减填充冒充另一种大小。
    const fn frame_len(self) -> usize {
        match self {
            Self::Sample { seq, .. } if seq.is_multiple_of(2) => LARGE_LEN,
            _ => RoundFrame::LEN,
        }
    }
}

/// 成对复测的一帧。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundFrame {
    pub src: NodeId,
    pub dst: NodeId,
    pub step: RoundStep,
    pub signature: [u8; SIGNATURE_LEN],
}

impl RoundFrame {
    const FIELDS_LEN: usize = 1 + 1 + 8 + 8;
    /// 小包的长度，除偶数样本外的每一帧都是这么长。
    pub const LEN: usize = HEAD_LEN + Self::FIELDS_LEN + SIGNATURE_LEN;

    fn head(&self) -> Head {
        Head { src: self.src, dst: self.dst, nonce: self.step.fields().0.to_be_bytes() }
    }

    fn put_fields(&self, buf: &mut Vec<u8>) {
        let (_, step, arg, a, b) = self.step.fields();
        buf.extend_from_slice(&[step, arg]);
        buf.extend_from_slice(&a.to_be_bytes());
        buf.extend_from_slice(&b.to_be_bytes());
    }

    #[must_use]
    pub const fn purpose(&self) -> &'static str {
        if self.step.is_request() { "quality-ping" } else { "quality-pong" }
    }

    /// 请求还是应答由用途标签区分，除签名和填充外的所有字段都参与签名。
    #[must_use]
    pub fn signed_message(&self) -> Vec<u8> {
        let mut message = self.head().signed_message(Self::FIELDS_LEN);
        self.put_fields(&mut message);
        message
    }

    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let len = self.step.frame_len();
        let mut bytes = Vec::with_capacity(len);
        self.head().put(if self.step.is_request() { KIND_QUALITY_PING } else { KIND_QUALITY_PONG }, &mut bytes);
        self.put_fields(&mut bytes);
        bytes.extend_from_slice(&self.signature);
        bytes.resize(len, 0);
        bytes
    }

    /// 只校验帧格式。验签、核对实际路径和去重由路径层完成。
    #[must_use]
    pub fn parse(datagram: &[u8]) -> Option<Self> {
        let kind = *datagram.first()?;
        let request = match kind {
            KIND_QUALITY_PING => true,
            KIND_QUALITY_PONG => false,
            _ => return None,
        };
        let (head, rest) = Head::take(datagram, kind)?;
        let (&[step, arg], rest) = rest.split_first_chunk::<2>()?;
        let (&a, rest) = rest.split_first_chunk::<8>()?;
        let (&b, rest) = rest.split_first_chunk::<8>()?;
        let fields = (u64::from_be_bytes(head.nonce), step, arg, u64::from_be_bytes(a), u64::from_be_bytes(b));
        let step = RoundStep::from_fields(request, fields)?;
        if datagram.len() != step.frame_len() {
            return None;
        }
        Some(Self { src: head.src, dst: head.dst, step, signature: *rest.first_chunk::<SIGNATURE_LEN>()? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{Ends, Frame, KIND_TEST_PING, Ping, TestPong};

    const SIGNATURE: [u8; SIGNATURE_LEN] = [0x5a; SIGNATURE_LEN];
    const ID: u64 = 0x0102_0304_0506_0708;

    fn frame(step: RoundStep) -> RoundFrame {
        RoundFrame { src: NodeId::new(1).unwrap(), dst: NodeId::new(2).unwrap(), step, signature: SIGNATURE }
    }

    fn steps() -> Vec<RoundStep> {
        let full = (1 << ROUND_SAMPLES) - 1;
        let samples = (0..ROUND_SAMPLES).flat_map(|seq| [false, true].map(|relayed| RoundStep::Sample { token: ID, seq, relayed }));
        [
            RoundStep::Open { round: ID },
            RoundStep::Query { token: ID },
            RoundStep::Accept { round: ID, token: u64::MAX },
            RoundStep::Refuse { id: ID, wait_secs: 255 },
            RoundStep::Report { token: ID, direct: full, relayed: 0 },
            RoundStep::Report { token: ID, direct: 0, relayed: full },
            RoundStep::Unknown { token: ID },
        ]
        .into_iter()
        .chain(samples)
        .collect()
    }

    #[test]
    fn a_frame_has_the_documented_layout_and_signs_everything_but_the_padding() {
        let sample = frame(RoundStep::Sample { token: ID, seq: 59, relayed: true });
        let bytes = sample.to_bytes();
        assert_eq!(bytes.len(), 99);
        assert_eq!(&bytes[..19], [0x12, 0, 0, 0, 1, 0, 0, 0, 2, 1, 2, 3, 4, 5, 6, 7, 8, 1, 59 | 0x80]);
        assert_eq!(&bytes[19..35], [0; 16]);
        assert_eq!(&bytes[35..], SIGNATURE);
        assert_eq!(sample.signed_message(), &bytes[1..35]);

        let report = frame(RoundStep::Report { token: ID, direct: (1 << 59) | 1, relayed: 2 });
        let bytes = report.to_bytes();
        assert_eq!((bytes[0], bytes[17], bytes[18]), (0x13, 2, 0));
        assert_eq!(&bytes[19..35], [8, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2]);
        assert_eq!(report.signed_message(), &bytes[1..35]);
        for other in [Ping::PURPOSE, TestPong::PURPOSE] {
            assert!(sample.purpose() != other && report.purpose() != other);
        }
        assert_ne!(sample.purpose(), report.purpose());
    }

    #[test]
    fn every_step_round_trips_at_exactly_one_length_and_signs_a_different_message() {
        let mut signed = std::collections::HashSet::new();
        for step in steps() {
            let frame = frame(step);
            let mut bytes = frame.to_bytes();
            let large = matches!(step, RoundStep::Sample { seq, .. } if seq % 2 == 0);
            assert_eq!(bytes.len(), if large { 1200 } else { 99 }, "{step:?}");
            assert_eq!(Frame::parse(&bytes), Some(Frame::Round(frame)));
            assert_eq!(Frame::Round(frame).ends(), Ends { src: frame.src, dst: frame.dst });
            assert!(signed.insert((frame.purpose(), frame.signed_message())), "{step:?} 和别的步骤签了同样的内容");
            assert_eq!(Frame::parse(&bytes[..bytes.len() - 1]), None);
            bytes.resize(if large { 99 } else { 1200 }, 0);
            assert_eq!(Frame::parse(&bytes), None, "大小包不能互换");
        }
    }

    #[test]
    fn unused_fields_must_be_zero_and_used_ones_in_range() {
        let changed = |step, offset: usize, byte| {
            let mut bytes = frame(step).to_bytes();
            bytes[offset] = byte;
            RoundFrame::parse(&bytes)
        };
        let open = RoundStep::Open { round: ID };
        for (offset, byte) in [(0, KIND_TEST_PING), (4, 0), (8, 0), (17, 3), (18, 1), (26, 1), (34, 1)] {
            assert_eq!(changed(open, offset, byte), None, "位置 {offset}，字节 {byte}");
        }
        let sample = RoundStep::Sample { token: ID, seq: 59, relayed: false };
        for (offset, byte) in [(18, 60), (18, 0x80 | 61), (26, 1), (34, 1)] {
            assert_eq!(changed(sample, offset, byte), None, "位置 {offset}，字节 {byte}");
        }
        let accept = RoundStep::Accept { round: ID, token: 7 };
        assert_eq!(changed(accept, 17, 4), None);
        assert_eq!(changed(accept, 34, 1), None);
        let report = RoundStep::Report { token: ID, direct: 0, relayed: 0 };
        for offset in [19, 27] {
            assert_eq!(changed(report, offset, 0x10), None, "掩码只有 60 位");
            assert!(changed(report, offset, 0x08).is_some());
        }
    }
}

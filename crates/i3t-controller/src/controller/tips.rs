//! 公司出口授权的版本，和认出"数据库比节点见过的旧"。
//!
//! 每个节点的出口授权有自己的版本（[`NetmapState::internet_revision`]），内容每变一次加一，和它的摘要一起记进签发记录
//! （`internet_tips` 表），随 netmap 下发时带一个凭据（[`Internet::tag`]）。节点只记最后确认的那一版，重连时原样报回
//! （[`InternetTip`]）。
//!
//! 数据库被恢复到旧的备份之后，备份里可能有后来撤掉的授权、放宽之前的转发范围。节点手上那一版是本 controller 签发的、
//! 签发记录里却没有，就是证据：这时整个网络的出口授权停发（[`ExitHold`](crate::store::ExitHold)），管理员核对出口的
//! 配置之后确认，才照当前的配置重新下发。哪些关系该不该有，只在这里、由管理员判断；节点不逐条判断，没有记忆的节点
//! （新成员、重装的机器）也因此受到同样的保护。
//!
//! 三样东西各管一件事：
//!
//! - **签发记录**：节点报来的版本号可能和数据库里的一样大甚至更小（恢复之后管理员先改了几次，节点才连上来），
//!   只比大小认不出来，要看这一版在不在记录里。
//! - **凭据是签过名的**：不然任何一个入了网的节点随口报一个版本，就能让全网的出口停下来。验不过的直接忽略。
//! - **代数**（版本号的高 32 位）：管理员每确认一次加一。确认之后才重连的节点，手上还是确认之前的版本，同样不在记录里；
//!   它的代数比现在的小，说明那次恢复已经核对过，不再停一次。

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use i3t_crypto::NodeKey;
use i3t_model::control::InternetTip;
use i3t_model::netmap::Internet;
use i3t_proto::NodeId;
use ring::hmac;

use crate::store::{DIGEST_LEN, NetmapState};

/// 授权代数在版本号里的位置：高 32 位。低 32 位是这一代里的序号。
const EPOCH_SHIFT: u32 = 32;

/// 版本 `revision` 是第几代签发的。
pub(crate) const fn epoch_of(revision: u64) -> u64 {
    revision >> EPOCH_SHIFT
}

/// `current` 的下一个版本，至少落在第 `epoch` 代里。
pub(crate) fn next_revision(current: u64, epoch: u64) -> u64 {
    current.saturating_add(1).max(epoch << EPOCH_SHIFT)
}

/// 凭据的内容：这一版授权的摘要（没有任何授权时没有）加上签名。
const MAC_LEN: usize = 32;

/// 给每一版出口授权签发凭据，核对节点报回来的。
///
/// 密钥从 controller 的私钥派生：恢复备份时私钥必须一起放回去（不然 controller 不启动），所以恢复之前签发的凭据
/// 恢复之后照样验得过。
pub(crate) struct TipSigner(hmac::Key);

impl TipSigner {
    pub(crate) fn new(key: &NodeKey) -> Self {
        Self(hmac::Key::new(hmac::HMAC_SHA256, &key.derive_secret("i3t internet tip")))
    }

    /// 签名盖住的内容：哪个节点、哪一版、什么内容。换一个节点、换一个版本号都验不过。
    fn message(node: NodeId, revision: u64, digest: Option<&[u8; DIGEST_LEN]>) -> Vec<u8> {
        let mut message = Vec::with_capacity(NodeId::WIRE_LEN + 8 + 1 + DIGEST_LEN);
        message.extend_from_slice(&node.to_be_bytes());
        message.extend_from_slice(&revision.to_be_bytes());
        message.push(u8::from(digest.is_some()));
        message.extend_from_slice(digest.map_or(&[][..], |digest| &digest[..]));
        message
    }

    fn tag(&self, node: NodeId, revision: u64, digest: Option<&[u8; DIGEST_LEN]>) -> String {
        let mac = hmac::sign(&self.0, &Self::message(node, revision, digest));
        let mut bytes = digest.map_or_else(Vec::new, |digest| digest.to_vec());
        bytes.extend_from_slice(mac.as_ref());
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// 把 `node` 当前这一版的版本号和凭据写进要下发的 netmap。从没有过授权的节点什么都不写。
    pub(crate) fn stamp(&self, node: NodeId, state: &NetmapState, policy: &mut Internet) {
        policy.revision = state.internet_revision;
        policy.tag = match state.internet_revision {
            0 => String::new(),
            revision => self.tag(node, revision, state.internet_digest.as_ref()),
        };
    }

    /// 节点报来的这一版是不是本 controller 给它签发的。是的话返回那一版内容的摘要（没有任何授权的一版是 `None`）。
    pub(crate) fn verify(&self, node: NodeId, tip: &InternetTip) -> Option<Option<[u8; DIGEST_LEN]>> {
        let bytes = URL_SAFE_NO_PAD.decode(&tip.tag).ok()?;
        let (digest, mac) = match bytes.len() {
            MAC_LEN => (None, &bytes[..]),
            len if len == DIGEST_LEN + MAC_LEN => (Some(<[u8; DIGEST_LEN]>::try_from(&bytes[..DIGEST_LEN]).ok()?), &bytes[DIGEST_LEN..]),
            _ => return None,
        };
        hmac::verify(&self.0, &Self::message(node, tip.revision, digest.as_ref()), mac).ok()?;
        Some(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(raw: u32) -> NodeId {
        NodeId::new(raw).unwrap()
    }

    fn issued(signer: &TipSigner, id: NodeId, revision: u64, digest: Option<[u8; DIGEST_LEN]>) -> InternetTip {
        let state = NetmapState { internet_revision: revision, internet_digest: digest, ..NetmapState::default() };
        let mut policy = Internet::default();
        signer.stamp(id, &state, &mut policy);
        InternetTip { revision: policy.revision, tag: policy.tag }
    }

    #[test]
    fn a_tip_verifies_only_for_the_node_revision_and_content_it_was_issued_for() {
        let key = NodeKey::generate().unwrap();
        let signer = TipSigner::new(&key);
        let granted = issued(&signer, node(3), 7, Some([9; DIGEST_LEN]));
        assert_eq!(signer.verify(node(3), &granted), Some(Some([9; DIGEST_LEN])));
        let revoked = issued(&signer, node(3), 8, None);
        assert_eq!(signer.verify(node(3), &revoked), Some(None));
        // 同一把私钥重启之后还是同一把签名密钥：恢复备份之前签发的照样认。
        assert_eq!(TipSigner::new(&NodeKey::from_pem(&key.to_pem()).unwrap()).verify(node(3), &granted), Some(Some([9; DIGEST_LEN])));

        assert_eq!(signer.verify(node(4), &granted), None, "别的节点拿去报");
        assert_eq!(signer.verify(node(3), &InternetTip { revision: 1 << 40, ..granted.clone() }), None, "改大版本号");
        assert_eq!(signer.verify(node(3), &InternetTip { revision: 7, tag: revoked.tag.clone() }), None, "换成另一版的凭据");
        assert_eq!(TipSigner::new(&NodeKey::generate().unwrap()).verify(node(3), &granted), None, "别的 controller 签的");
        for tag in ["", "!", "AAAA", &granted.tag[1..]] {
            assert_eq!(signer.verify(node(3), &InternetTip { revision: 7, tag: tag.to_owned() }), None, "{tag:?}");
        }
        let never = issued(&signer, node(3), 0, None);
        assert!(never.is_none() && never.tag.is_empty(), "从没有过授权的节点不带凭据");
    }

    #[test]
    fn revisions_count_up_within_an_epoch_and_jump_to_a_later_one() {
        assert_eq!(next_revision(0, 0), 1);
        assert_eq!(next_revision(41, 0), 42);
        let second = next_revision(41, 2);
        assert_eq!((epoch_of(second), second), (2, 2 << 32));
        assert_eq!(next_revision(second, 2), second + 1);
        assert_eq!(epoch_of(next_revision(second + 5, 1)), 2, "代数只增不减");
        assert_eq!(epoch_of(41), 0);
    }
}

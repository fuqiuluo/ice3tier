//! 完整的持久规则只在未提交的 BFE 事务中验证。收发实测使用独立动态子层，
//! 拒绝规则只匹配测试地址。句柄关闭或测试进程退出时 BFE 回收整个子层。
use super::*;
use crate::desktop::{Shell, probe::TARGET};

const TEST_LAYER: GUID = GUID::from_u128(0x9166cbd7_e2a2_4982_b921_2ded1f96e2be);

pub(in crate::desktop) struct Scope {
    engine: Engine,
    ids: Vec<u64>,
}

impl Scope {
    pub(in crate::desktop) fn new() -> Self {
        {
            let dry = Engine::open(false).unwrap();
            // SAFETY: 会话有效。完整阻断只暂存，测试中绝不提交这笔事务。
            unsafe {
                result(FwpmTransactionBegin0(dry.0, 0)).unwrap();
                let staged = dry
                    .stage_lock(&blocks(&Policy::default()))
                    .and_then(|()| dry.stage_lock(&blocks(&Policy::default())))
                    .and_then(|()| dry.stage_unlock())
                    .and_then(|()| dry.stage_unlock());
                result(FwpmTransactionAbort0(dry.0)).unwrap();
                staged.unwrap();
            }
        }
        let engine = Engine::open(true).unwrap();
        let mut name = wide("ice3tier scoped test");
        let layer = FWPM_SUBLAYER0 {
            subLayerKey: TEST_LAYER,
            displayData: FWPM_DISPLAY_DATA0 { name: name.as_mut_ptr(), ..Default::default() },
            weight: 0xe300,
            ..Default::default()
        };
        engine
            .transaction(|| {
                // SAFETY: 动态会话和子层名称在同步调用期间有效。
                result(unsafe { FwpmSubLayerAdd0(engine.0, &layer, null_mut()) })?;
                for (layer, v4, _) in LAYERS {
                    if v4 {
                        let mut external =
                            condition(FWPM_CONDITION_FLAGS, FWP_UINT32, FWP_CONDITION_VALUE0_0 { uint32: FWP_CONDITION_FLAG_IS_LOOPBACK });
                        external.matchType = FWP_MATCH_FLAGS_NONE_SET;
                        engine.add(
                            layer,
                            TEST_LAYER,
                            FWP_ACTION_BLOCK,
                            None,
                            &mut [external, ipv4(FWPM_CONDITION_IP_REMOTE_ADDRESS, TARGET)],
                        )?;
                    }
                }
                Ok(())
            })
            .unwrap();
        Self { engine, ids: Vec::new() }
    }
    pub(in crate::desktop) fn apply(&mut self, policy: &Policy) {
        self.ids = self
            .engine
            .transaction(|| {
                for &id in &self.ids {
                    // SAFETY: 仅回收同一动态会话里上次提交的许可。
                    result(unsafe { FwpmFilterDeleteById0(self.engine.0, id) })?;
                }
                self.engine.stage_permits(TEST_LAYER, policy)
            })
            .unwrap();
    }
    pub(in crate::desktop) fn route(&self, plan: &Plan) {
        assert_eq!(plan.device, format!("i3t-test-{}-30", std::process::id()));
        let mut prod = plan.clone();
        prod.device = crate::device::WINDOWS_NAME.into();
        let script = route_script(&prod, None, &Policy::default())
            .unwrap()
            .replace("'i3t0'", &format!("'{}'", plan.device))
            .replace("'0.0.0.0/1','128.0.0.0/1'", &format!("'{TARGET}/32'"));
        assert!(script.contains(&format!("'{TARGET}/32'")));
        assert!(!script.contains("/1") && !script.contains("i3t0") && !script.contains("DnsClient"));
        powershell(&mut Shell, &script).unwrap();
    }
}

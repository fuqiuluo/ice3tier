//! 独立的 WFP 子层。持久化拒绝和临时许可使用不同会话，进程退出只撤销许可。
//! ALE 按程序身份限制新连接，传输层同时覆盖模式切换前已经建立的连接。
#[cfg(test)]
pub(super) mod probe;

use super::windows_plan::{Permit, permits, route_script};
use super::{CommandError, Ipv4Addr, Machine, Path, Plan, Policy, Program, error};
use std::net::IpAddr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{FWP_E_ALREADY_EXISTS, FWP_E_FILTER_NOT_FOUND, FWP_E_SUBLAYER_NOT_FOUND, HANDLE};
#[allow(clippy::wildcard_imports, reason = "WFP 条件、动作和结构均使用 SDK 前缀")]
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::NetworkManagement::{
    IpHelper::{ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex},
    Ndis::NET_LUID_LH,
};
use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_WINNT;
use windows_sys::core::GUID;

const SUBLAYER: GUID = GUID::from_u128(0x33fcafa9_31e5_431c_a5be_7b7a0ff55a11);
const BASE: u128 = 0x6dea0381_123d_4146_8134_68112f130000;
const LAYERS: [(GUID, bool, bool); 4] = [
    (FWPM_LAYER_ALE_AUTH_CONNECT_V4, true, true),
    (FWPM_LAYER_ALE_AUTH_CONNECT_V6, false, true),
    (FWPM_LAYER_OUTBOUND_TRANSPORT_V4, true, false),
    (FWPM_LAYER_OUTBOUND_TRANSPORT_V6, false, false),
];

fn same(a: GUID, b: GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

fn result(code: u32) -> Result<(), CommandError> {
    if code == 0 { Ok(()) } else { Err(error(Program::Wfp, format!("WFP error {code:#x}"))) }
}

struct Engine(HANDLE);
// SAFETY: BFE 会话不绑定线程。所有操作均由 CLIENT 互斥锁串行。
unsafe impl Send for Engine {}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: 本对象独占 FwpmEngineOpen0 返回的有效句柄。
        unsafe {
            FwpmEngineClose0(self.0);
        }
    }
}

impl Engine {
    fn open(dynamic: bool) -> Result<Self, CommandError> {
        let session = FWPM_SESSION0 { flags: if dynamic { FWPM_SESSION_FLAG_DYNAMIC } else { 0 }, ..Default::default() };
        let mut handle = null_mut();
        // SAFETY: 使用本机 BFE，session 与输出指针在调用期间有效。
        result(unsafe { FwpmEngineOpen0(null(), RPC_C_AUTHN_WINNT, null(), &session, &mut handle) })?;
        Ok(Self(handle))
    }

    fn transaction<T>(&self, f: impl FnOnce() -> Result<T, CommandError>) -> Result<T, CommandError> {
        // SAFETY: 当前线程独占会话，任何失败均放弃整笔更改。
        unsafe {
            result(FwpmTransactionBegin0(self.0, 0))?;
            let outcome = f().and_then(|v| result(FwpmTransactionCommit0(self.0)).map(|()| v));
            if outcome.is_err() {
                FwpmTransactionAbort0(self.0);
            }
            outcome
        }
    }

    fn blocked(&self, index: usize) -> Result<bool, CommandError> {
        let mut filter = null_mut();
        let key = GUID::from_u128(BASE + index as u128);
        // SAFETY: GetByKey 成功才读取，分配的对象用同一 API 释放。
        unsafe {
            let code = FwpmFilterGetByKey0(self.0, &key, &mut filter);
            if code == FWP_E_FILTER_NOT_FOUND as u32 {
                return Ok(false);
            }
            result(code)?;
            let f = &*filter;
            let ok = f.action.r#type == FWP_ACTION_BLOCK
                && same(f.layerKey, LAYERS[index].0)
                && same(f.subLayerKey, SUBLAYER)
                && f.numFilterConditions == 1
                && f.flags & FWPM_FILTER_FLAG_PERSISTENT != 0
                && f.flags & FWPM_FILTER_FLAG_DISABLED == 0
                && !f.filterCondition.is_null()
                && same((*f.filterCondition).fieldKey, FWPM_CONDITION_FLAGS)
                && (*f.filterCondition).matchType == FWP_MATCH_FLAGS_NONE_SET
                && (*f.filterCondition).conditionValue.r#type == FWP_UINT32
                && (*f.filterCondition).conditionValue.Anonymous.uint32 == FWP_CONDITION_FLAG_IS_LOOPBACK;
            FwpmFreeMemory0((&raw mut filter).cast());
            if !ok {
                return Err(error(Program::Wfp, "unexpected filter at company exit key"));
            }
            Ok(true)
        }
    }

    fn add(
        &self,
        layer: GUID,
        sublayer: GUID,
        action: FWP_ACTION_TYPE,
        persistent: Option<usize>,
        cond: &mut [FWPM_FILTER_CONDITION0],
    ) -> Result<u64, CommandError> {
        let mut name = wide("ice3tier company exit");
        let mut weight: u64 = if action == FWP_ACTION_BLOCK { 1 } else { 10 };
        let filter = FWPM_FILTER0 {
            displayData: FWPM_DISPLAY_DATA0 { name: name.as_mut_ptr(), ..Default::default() },
            layerKey: layer,
            subLayerKey: sublayer,
            filterKey: persistent.map_or_else(GUID::default, |i| GUID::from_u128(BASE + i as u128)),
            flags: if persistent.is_some() { FWPM_FILTER_FLAG_PERSISTENT } else { 0 },
            weight: FWP_VALUE0 { r#type: FWP_UINT64, Anonymous: FWP_VALUE0_0 { uint64: &mut weight } },
            numFilterConditions: u32::try_from(cond.len()).expect("bounded filter conditions"),
            filterCondition: if cond.is_empty() { null_mut() } else { cond.as_mut_ptr() },
            action: FWPM_ACTION0 { r#type: action, ..Default::default() },
            ..Default::default()
        };
        let mut id = 0;
        // SAFETY: 名字、权重、条件及各条件的值都由调用方保持到同步调用结束，WFP 复制数据。
        result(unsafe { FwpmFilterAdd0(self.0, &filter, null_mut(), &mut id) })?;
        Ok(id)
    }

    fn lock(&self) -> Result<(), CommandError> {
        self.transaction(|| self.stage_lock())
    }

    /// 显式关闭也能从旧版卸载留下的孤立阻断恢复。事务内逐项核实过滤器，键被别的规则占用就整笔回滚。
    fn stage_unlock(&self) -> Result<(), CommandError> {
        let mut found = false;
        for i in 0..LAYERS.len() {
            if self.blocked(i)? {
                // SAFETY: 同一事务中已核实固定键、子层、方向、动作、持久性和条件。
                result(unsafe { FwpmFilterDeleteByKey0(self.0, &GUID::from_u128(BASE + i as u128)) })?;
                found = true;
            }
        }
        if found {
            // SAFETY: 子层属于刚才核实的过滤器，句柄有效。
            let code = unsafe { FwpmSubLayerDeleteByKey0(self.0, &SUBLAYER) };
            if code != FWP_E_SUBLAYER_NOT_FOUND as u32 {
                result(code)?;
            }
        }
        Ok(())
    }

    fn stage_lock(&self) -> Result<(), CommandError> {
        let mut name = wide("ice3tier company exit");
        let layer = FWPM_SUBLAYER0 {
            subLayerKey: SUBLAYER,
            displayData: FWPM_DISPLAY_DATA0 { name: name.as_mut_ptr(), ..Default::default() },
            flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
            weight: 0xe300,
            ..Default::default()
        };
        // SAFETY: 子层和字符串在同步调用期间有效。
        let code = unsafe { FwpmSubLayerAdd0(self.0, &layer, null_mut()) };
        if code != FWP_E_ALREADY_EXISTS as u32 {
            result(code)?;
        }
        for (i, &(layer, _, _)) in LAYERS.iter().enumerate() {
            if !self.blocked(i)? {
                // 回环是本机 RPC 的恢复通道。即使服务异常退出也不能把本机管理锁在外面。
                let mut external =
                    condition(FWPM_CONDITION_FLAGS, FWP_UINT32, FWP_CONDITION_VALUE0_0 { uint32: FWP_CONDITION_FLAG_IS_LOOPBACK });
                external.matchType = FWP_MATCH_FLAGS_NONE_SET;
                self.add(layer, SUBLAYER, FWP_ACTION_BLOCK, Some(i), &mut [external])?;
            }
        }
        Ok(())
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn condition(field: GUID, kind: FWP_DATA_TYPE, value: FWP_CONDITION_VALUE0_0) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 { r#type: kind, Anonymous: value },
    }
}
fn protocol(id: u8) -> FWPM_FILTER_CONDITION0 {
    condition(FWPM_CONDITION_IP_PROTOCOL, FWP_UINT8, FWP_CONDITION_VALUE0_0 { uint8: id })
}
fn local(port: u16) -> FWPM_FILTER_CONDITION0 {
    condition(FWPM_CONDITION_IP_LOCAL_PORT, FWP_UINT16, FWP_CONDITION_VALUE0_0 { uint16: port })
}
fn peer(port: u16) -> FWPM_FILTER_CONDITION0 {
    condition(FWPM_CONDITION_IP_REMOTE_PORT, FWP_UINT16, FWP_CONDITION_VALUE0_0 { uint16: port })
}
fn ipv4(field: GUID, ip: Ipv4Addr) -> FWPM_FILTER_CONDITION0 {
    condition(field, FWP_UINT32, FWP_CONDITION_VALUE0_0 { uint32: u32::from(ip) })
}

struct App(*mut FWP_BYTE_BLOB);
impl App {
    fn current() -> Result<Self, CommandError> {
        let path: Vec<_> =
            std::env::current_exe().map_err(|e| error(Program::Wfp, e.to_string()))?.as_os_str().encode_wide().chain([0]).collect();
        let mut id = null_mut();
        // SAFETY: 输入是以零结尾的本机程序路径，成功时返回的所有权交给 App。
        result(unsafe { FwpmGetAppIdFromFileName0(path.as_ptr(), &mut id) })?;
        Ok(Self(id))
    }
}
impl Drop for App {
    fn drop(&mut self) {
        // SAFETY: 只释放一次，已完成所有引用这个程序标识的同步调用。
        unsafe {
            FwpmFreeMemory0((&raw mut self.0).cast());
        }
    }
}

impl Engine {
    fn stage_permits(&self, sublayer: GUID, policy: &Policy) -> Result<Vec<u64>, CommandError> {
        let app = App::current()?;
        let mut ids = Vec::new();
        for (layer, v4, ale) in LAYERS {
            let mut allow = |mut conditions: Vec<_>, service| -> Result<(), CommandError> {
                if ale && service {
                    conditions.push(condition(FWPM_CONDITION_ALE_APP_ID, FWP_BYTE_BLOB_TYPE, FWP_CONDITION_VALUE0_0 { byteBlob: app.0 }));
                }
                ids.push(self.add(layer, sublayer, FWP_ACTION_PERMIT, None, &mut conditions)?);
                Ok(())
            };
            for permit in permits(policy, v4) {
                match permit {
                    Permit::Dhcp => allow(vec![protocol(17), local(68), peer(67)], false)?,
                    Permit::Neighbor(kind) => allow(vec![protocol(58), local(kind)], false)?,
                    Permit::Node(port) => allow(vec![protocol(17), local(port)], true)?,
                    Permit::Tunnel(plan) => {
                        let mut luid = NET_LUID_LH::default();
                        // SAFETY: 显式获取 Wintun 的接口标识。同步 FilterAdd 返回前保持 LUID 有效。
                        unsafe {
                            result(ConvertInterfaceAliasToLuid(wide(&plan.device).as_ptr(), &mut luid))?;
                            let interface = condition(
                                FWPM_CONDITION_IP_LOCAL_INTERFACE,
                                FWP_UINT64,
                                FWP_CONDITION_VALUE0_0 { uint64: &mut luid.Value },
                            );
                            let mut conditions = vec![interface, ipv4(FWPM_CONDITION_IP_LOCAL_ADDRESS, plan.own)];
                            // 传输层还要核对实际出接口，不能只看源地址所属的接口。
                            if !ale {
                                let mut index = 0;
                                result(ConvertInterfaceLuidToIndex(&luid, &mut index))?;
                                conditions.push(condition(
                                    FWPM_CONDITION_INTERFACE_INDEX,
                                    FWP_UINT32,
                                    FWP_CONDITION_VALUE0_0 { uint32: index },
                                ));
                            }
                            allow(conditions, false)?;
                        }
                    }
                    Permit::Dial(port, remote) => {
                        let mut bytes;
                        let destination = match remote.ip() {
                            IpAddr::V4(ip) => ipv4(FWPM_CONDITION_IP_REMOTE_ADDRESS, ip),
                            IpAddr::V6(ip) => {
                                bytes = FWP_BYTE_ARRAY16 { byteArray16: ip.octets() };
                                condition(
                                    FWPM_CONDITION_IP_REMOTE_ADDRESS,
                                    FWP_BYTE_ARRAY16_TYPE,
                                    FWP_CONDITION_VALUE0_0 { byteArray16: &mut bytes },
                                )
                            }
                        };
                        allow(vec![protocol(6), local(port), peer(remote.port()), destination], true)?;
                    }
                }
            }
        }
        Ok(ids)
    }
}

#[derive(Default)]
pub(super) struct Guard {
    permits: Option<Engine>,
    ids: Vec<u64>,
    has_tunnel: bool,
}

impl Guard {
    pub(super) fn init(&self, _: &Path) {}

    pub(super) fn check(&self, _: &mut impl Machine) -> Result<bool, CommandError> {
        let engine = Engine::open(false)?;
        for i in 0..LAYERS.len() {
            if !engine.blocked(i)? {
                return Ok(false);
            }
        }
        // BFE 重启后持久规则仍在，原动态会话已经失效。
        let Some(permits) = &self.permits else { return Ok(false) };
        if let Some(&id) = self.ids.first() {
            let mut filter = null_mut();
            // SAFETY: 有效会话返回的单个对象在取得后立即释放。
            unsafe {
                result(FwpmFilterGetById0(permits.0, id, &mut filter))?;
                FwpmFreeMemory0((&raw mut filter).cast());
            }
        }
        Ok(true)
    }

    pub(super) fn apply(&mut self, _: &mut impl Machine, policy: &Policy) -> Result<(), CommandError> {
        // 撤回网卡许可时，即使之后的 BFE 操作失败，也不要留下旧的放行会话。
        if policy.udp.is_none() || (self.has_tunnel && policy.tunnel.is_none()) {
            self.permits = None;
            self.has_tunnel = false;
        }
        Engine::open(false)?.lock()?;
        // 用新会话一次提交全部许可。旧会话关闭时仅回收其自有许可，永久拒绝始终存在。
        let engine = Engine::open(true)?;
        let ids = engine.transaction(|| engine.stage_permits(SUBLAYER, policy))?;
        self.permits = Some(engine);
        self.has_tunnel = policy.tunnel.is_some();
        self.ids = ids;
        Ok(())
    }

    pub(super) fn remove(&mut self, _: &mut impl Machine) -> Result<(), CommandError> {
        self.permits = None;
        self.ids.clear();
        let engine = Engine::open(false)?;
        engine.transaction(|| engine.stage_unlock())
    }

    pub(super) fn clear_dns(&self, _: &mut impl Machine) -> Result<(), CommandError> {
        // DNS 只设置在非持久 Wintun 网卡上，关闭最后一个句柄时随它移除。
        Ok(())
    }

    pub(super) fn routes(&self, machine: &mut impl Machine, plan: &Plan, dns: Option<Ipv4Addr>) -> Result<(), CommandError> {
        powershell(machine, &route_script(plan, dns)?)?;
        Ok(())
    }
}

fn powershell(machine: &mut impl Machine, script: &str) -> Result<String, CommandError> {
    machine.run(Program::PowerShell, &crate::plan::windows::invocation(script), None)
}

pub(super) fn uplink(machine: &mut impl Machine) -> Result<u32, CommandError> {
    let script = "$r=Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -PolicyStore ActiveStore | Where-Object { $_.InterfaceAlias -ne 'i3t0' -and $_.State -ne 'Dead' } | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1; $r.InterfaceIndex";
    powershell(machine, script)?.trim().parse::<u32>().map_err(|e| error(Program::PowerShell, e.to_string()))
}

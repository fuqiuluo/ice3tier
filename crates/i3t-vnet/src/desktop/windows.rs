//! 独立的 WFP 子层。持久化拒绝和临时许可使用不同会话，进程退出只撤销许可。
//! ALE 按程序身份限制新连接，传输层同时覆盖模式切换前已经建立的连接。
#[cfg(test)]
pub(super) mod probe;

use super::windows_plan::{Permit, clear_dns_script, dns_script, permits, route_script};
use super::{CommandError, Ipv4Addr, Machine, Path, Plan, Policy, Program, error};
use ipnet::Ipv4Net;
use std::net::IpAddr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{FWP_E_ALREADY_EXISTS, FWP_E_SUBLAYER_NOT_FOUND, HANDLE};
#[allow(clippy::wildcard_imports, reason = "WFP 条件、动作和结构均使用 SDK 前缀")]
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::NetworkManagement::{
    IpHelper::{ConvertInterfaceAliasToLuid, ConvertInterfaceIndexToLuid, ConvertInterfaceLuidToIndex},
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

// 0..4 是原有全局阻断键。之后每对键分别对应一条 IPv4 网段的 ALE 和传输层。
type Blocks = std::collections::BTreeMap<usize, Option<Ipv4Net>>;

fn blocks(policy: &Policy) -> Blocks {
    if !policy.scope.subnets_only {
        return (0..LAYERS.len()).map(|index| (index, None)).collect();
    }
    let mut nets = policy.blocked_nets();
    if nets.is_empty() {
        // 只有域名、还没有网卡的阶段也保留可识别的持久子层。
        nets.push(Ipv4Net::from(super::scope::DNS_SINK));
    }
    nets.into_iter().flat_map(|net| [net, net]).enumerate().map(|(i, net)| (i + LAYERS.len(), Some(net))).collect()
}

fn layer_for(index: usize) -> GUID {
    LAYERS[if index < LAYERS.len() { index } else { (index % 2) * 2 }].0
}

fn prefix(net: Ipv4Net) -> FWP_V4_ADDR_AND_MASK {
    FWP_V4_ADDR_AND_MASK { addr: net.network().into(), mask: net.netmask().into() }
}

fn remote(mask: &mut FWP_V4_ADDR_AND_MASK) -> FWPM_FILTER_CONDITION0 {
    condition(FWPM_CONDITION_IP_REMOTE_ADDRESS, FWP_V4_ADDR_MASK, FWP_CONDITION_VALUE0_0 { v4AddrMask: mask })
}

/// 从 BFE 返回的条目只转存固定键、子层、方向和匹配条件都属于本程序的规则。
unsafe fn collect_filter(f: &FWPM_FILTER0, entries: &mut Blocks) -> Result<(), CommandError> {
    let key = f.filterKey;
    let index = usize::from(u16::from_be_bytes([key.data4[6], key.data4[7]]));
    if !same(key, GUID::from_u128(BASE + index as u128)) {
        return Ok(());
    }
    let invalid = || error(Program::Wfp, "unexpected filter at company exit key");
    if f.action.r#type != FWP_ACTION_BLOCK
        || !same(f.layerKey, layer_for(index))
        || !same(f.subLayerKey, SUBLAYER)
        || f.numFilterConditions != 1 + u32::from(index >= LAYERS.len())
        || f.flags & FWPM_FILTER_FLAG_PERSISTENT == 0
        || f.flags & FWPM_FILTER_FLAG_DISABLED != 0
        || f.filterCondition.is_null()
    {
        return Err(invalid());
    }
    // SAFETY: 只在调用方持有 BFE 枚举缓冲区时读取。按条件类型选择对应的 union 分支。
    let conditions = unsafe { std::slice::from_raw_parts(f.filterCondition, f.numFilterConditions as usize) };
    if !conditions.iter().any(|c| {
        same(c.fieldKey, FWPM_CONDITION_FLAGS) && c.matchType == FWP_MATCH_FLAGS_NONE_SET
        && c.conditionValue.r#type == FWP_UINT32
        // SAFETY: 已核对类型为 FWP_UINT32。
        && unsafe { c.conditionValue.Anonymous.uint32 } == FWP_CONDITION_FLAG_IS_LOOPBACK
    }) {
        return Err(invalid());
    }
    let net = if index >= LAYERS.len() {
        let cond = conditions
            .iter()
            .find(|c| {
                same(c.fieldKey, FWPM_CONDITION_IP_REMOTE_ADDRESS)
                    && c.matchType == FWP_MATCH_EQUAL
                    && c.conditionValue.r#type == FWP_V4_ADDR_MASK
            })
            .ok_or_else(invalid)?;
        // SAFETY: 已核实类型，指针在枚举缓冲区释放前有效。
        let mask = unsafe { cond.conditionValue.Anonymous.v4AddrMask.as_ref() }.ok_or_else(invalid)?;
        Some(Ipv4Net::with_netmask(mask.addr.into(), mask.mask.into()).map_err(|_| invalid())?)
    } else {
        None
    };
    entries.insert(index, net);
    Ok(())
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

    /// 按键枚举，不能在第一个缺口停下。重启后也能发现外部删除部分规则留下的尾部网段。
    fn installed(&self) -> Result<Blocks, CommandError> {
        let mut handle = null_mut();
        let mut entries = Blocks::new();
        // SAFETY: 同步调用持有有效会话。每页在迭代后释放，所有退出路径都销毁枚举句柄。
        unsafe {
            result(FwpmFilterCreateEnumHandle0(self.0, null(), &mut handle))?;
            let outcome = loop {
                let mut filters = null_mut();
                let mut count = 0;
                if let Err(cause) = result(FwpmFilterEnum0(self.0, handle, 256, &mut filters, &mut count)) {
                    break Err(cause);
                }
                let page = (0..count).try_for_each(|i| collect_filter(&**filters.add(i as usize), &mut entries));
                if !filters.is_null() {
                    FwpmFreeMemory0((&raw mut filters).cast());
                }
                if page.is_err() || count < 256 {
                    break page;
                }
            };
            result(FwpmFilterDestroyEnumHandle0(self.0, handle))?;
            outcome?;
        }
        Ok(entries)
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

    fn delete(&self, index: usize) -> Result<(), CommandError> {
        // SAFETY: 在本事务中已从 installed 读回并核实此键的归属。
        result(unsafe { FwpmFilterDeleteByKey0(self.0, &GUID::from_u128(BASE + index as u128)) })
    }

    fn stage_unlock(&self) -> Result<(), CommandError> {
        let installed = self.installed()?;
        for &index in installed.keys() {
            self.delete(index)?;
        }
        if !installed.is_empty() {
            // SAFETY: 子层属于刚才核实的过滤器，句柄有效。
            let code = unsafe { FwpmSubLayerDeleteByKey0(self.0, &SUBLAYER) };
            if code != FWP_E_SUBLAYER_NOT_FOUND as u32 {
                result(code)?;
            }
        }
        Ok(())
    }

    fn stage_lock(&self, expected: &Blocks) -> Result<(), CommandError> {
        if expected.last_key_value().is_some_and(|(&i, _)| i > usize::from(u16::MAX)) {
            return Err(error(Program::Wfp, "too many company subnets"));
        }
        let installed = self.installed()?;
        if installed == *expected {
            return Ok(());
        }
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
        for (&i, net) in &installed {
            if expected.get(&i) != Some(net) {
                self.delete(i)?;
            }
        }
        for (&i, net) in expected {
            if installed.get(&i) == Some(net) {
                continue;
            }
            let mut external =
                condition(FWPM_CONDITION_FLAGS, FWP_UINT32, FWP_CONDITION_VALUE0_0 { uint32: FWP_CONDITION_FLAG_IS_LOOPBACK });
            external.matchType = FWP_MATCH_FLAGS_NONE_SET;
            let mut conditions = vec![external];
            let mut mask;
            if let Some(net) = net {
                mask = prefix(*net);
                conditions.push(remote(&mut mask));
            }
            self.add(layer_for(i), SUBLAYER, FWP_ACTION_BLOCK, Some(i), &mut conditions)?;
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
            if v4 {
                for lan in policy.lan_permits() {
                    let mut luid = NET_LUID_LH::default();
                    let mut mask = prefix(lan.net);
                    let mut not_dns = peer(53);
                    not_dns.matchType = FWP_MATCH_NOT_EQUAL;
                    // SAFETY: FilterAdd 同步复制所用的 LUID 和地址掩码。
                    unsafe {
                        result(ConvertInterfaceIndexToLuid(lan.index, &mut luid))?;
                        let mut conditions = vec![
                            remote(&mut mask),
                            not_dns,
                            condition(FWPM_CONDITION_IP_LOCAL_INTERFACE, FWP_UINT64, FWP_CONDITION_VALUE0_0 { uint64: &mut luid.Value }),
                        ];
                        if !ale {
                            conditions.push(condition(
                                FWPM_CONDITION_INTERFACE_INDEX,
                                FWP_UINT32,
                                FWP_CONDITION_VALUE0_0 { uint32: lan.index },
                            ));
                        }
                        allow(conditions, false)?;
                    }
                }
            }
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
    expected: Blocks,
    has_tunnel: bool,
}

impl Guard {
    pub(super) fn init(&self, _: &Path) {}

    pub(super) fn check(&self, _: &mut impl Machine) -> Result<bool, CommandError> {
        let engine = Engine::open(false)?;
        if self.expected.is_empty() || engine.installed()? != self.expected {
            return Ok(false);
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
        let expected = blocks(policy);
        if self.expected != expected {
            self.permits = None;
        }
        let firewall = Engine::open(false)?;
        firewall.transaction(|| firewall.stage_lock(&expected))?;
        if firewall.installed()? != expected {
            return Err(error(Program::Wfp, "company exit filters not installed"));
        }
        self.expected = expected;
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
        engine.transaction(|| engine.stage_unlock())?;
        if !engine.installed()?.is_empty() {
            return Err(error(Program::Wfp, "company exit filters remain"));
        }
        self.expected.clear();
        Ok(())
    }

    pub(super) fn clear_dns(&self, machine: &mut impl Machine) -> Result<(), CommandError> {
        powershell(machine, &clear_dns_script())?;
        Ok(())
    }

    pub(super) fn split_dns(&self, machine: &mut impl Machine, domains: &[String], ip: Ipv4Addr) -> Result<(), CommandError> {
        powershell(machine, &dns_script(domains, ip, true)?)?;
        Ok(())
    }

    pub(super) fn dns_matches(&self, machine: &mut impl Machine, domains: &[String], ip: Ipv4Addr) -> Result<bool, CommandError> {
        powershell(machine, &dns_script(domains, ip, false)?)?;
        Ok(true)
    }

    pub(super) fn routes(
        &self,
        machine: &mut impl Machine,
        plan: &Plan,
        dns: Option<Ipv4Addr>,
        policy: &Policy,
    ) -> Result<(), CommandError> {
        powershell(machine, &route_script(plan, dns, policy)?)?;
        Ok(())
    }
}

fn powershell(machine: &mut impl Machine, script: &str) -> Result<String, CommandError> {
    machine.run(Program::PowerShell, &crate::plan::windows::invocation(script), None)
}

pub(super) fn residual(machine: &mut impl Machine) -> Result<bool, CommandError> {
    if !Engine::open(false)?.installed()?.is_empty() {
        return Ok(true);
    }
    match powershell(machine, &super::windows_plan::has_dns_script())?.trim() {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(error(Program::PowerShell, "unknown company DNS state")),
    }
}

pub(super) fn uplink(machine: &mut impl Machine) -> Result<u32, CommandError> {
    let script = "$r=Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -PolicyStore ActiveStore | Where-Object { $_.InterfaceAlias -ne 'i3t0' -and $_.State -ne 'Dead' } | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1; $r.InterfaceIndex";
    powershell(machine, script)?.trim().parse::<u32>().map_err(|e| error(Program::PowerShell, e.to_string()))
}

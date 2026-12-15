//! Windows/macOS 客户端。入口锁的生命周期独立于虚拟网卡和节点。
//! 仅允许物理接口上的节点 UDP、已登记的底层 TCP 和维持链路所需的报文。
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Mutex;

use crate::{CommandError, ExitScope, Machine, Plan, Program, machine::Shell};
mod scope;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(test)]
mod probe;
#[cfg(target_os = "macos")]
use macos as native;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_plan;
#[cfg(windows)]
use windows as native;

#[derive(Default, Clone, PartialEq, Eq)]
struct Policy {
    scope: ExitScope,
    connected: Vec<scope::Lan>,
    dns: Option<Ipv4Addr>,
    tunnel: Option<Plan>,
    udp: Option<u16>,
    tcp: Vec<(u16, SocketAddr)>,
}

impl Policy {
    fn register(&mut self, port: u16, remote: SocketAddr) {
        self.tcp.retain(|(local, _)| *local != port);
        if self.tcp.len() >= 256 {
            self.tcp.remove(0);
        }
        self.tcp.push((port, remote));
    }
}

#[derive(Default)]
struct Client {
    desired: ExitScope,
    policy: Policy,
    guard: native::Guard,
    /// 系统里可能还设着公司的解析器：[`route`] 设过（或者设到一半），还没确认撤掉。收回放行时照着它撤，撤成了才清掉，
    /// 撤不掉的下一轮接着撤。
    resolver: bool,
}

static CLIENT: Mutex<Option<Client>> = Mutex::new(None);

/// 由 Core 在持久化选择之后设置。下一次建立保护或巡检时一起应用，避免覆盖仍生效的旧规则。
pub fn set_scope(scope: &ExitScope) {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    locked.get_or_insert_with(Client::default).desired.clone_from(scope);
}

fn error(program: Program, detail: impl Into<String>) -> CommandError {
    CommandError::Io { program, detail: detail.into() }
}

fn permit_tcp(port: u16, remote: SocketAddr) -> std::io::Result<()> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    let state = locked.as_mut().filter(|s| s.policy.udp.is_some()).ok_or_else(|| std::io::Error::other("exit guard inactive"))?;
    // 只有连接层的拨号才会进来。绑定后才登记，限定源端口、远端和服务身份。
    let mut next = state.policy.clone();
    next.register(port, remote);
    state.guard.apply(&mut Shell, &next).map_err(std::io::Error::other)?;
    state.policy = next;
    Ok(())
}

fn uplink(machine: &mut impl Machine) {
    // 无网络时也必须能安装阻断。接口恢复后下一次发送使用新索引。
    let index = native::uplink(machine).unwrap_or_else(|cause| {
        tracing::debug!(%cause, "等待物理网络恢复");
        0
    });
    i3t_underlay::desktop::configure(index, permit_tcp);
}

/// 独立于进程内状态检查系统残留。不将读不到的规则当作已清空。
///
/// # Errors
/// 无法读取系统防火墙或解析器状态。
pub fn residual(machine: &mut impl Machine) -> Result<bool, CommandError> {
    native::residual(machine)
}

/// 先封锁，后建卡。尚未建卡或关闭网卡时不允许业务连接。
pub fn engage(machine: &mut impl Machine, root: &Path) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    let state = locked.get_or_insert_with(Client::default);
    state.guard.init(root);
    // 巡检、策略刷新会重建 TUN，但节点可能仍在运行，不能收回它维持组网的许可。
    if state.policy.udp.is_some() {
        base(state, machine)?;
        withdraw(state, machine)?;
    } else {
        lock_down(state, machine)?;
    }
    uplink(machine);
    Ok(())
}

pub fn start_node(port: u16) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    let Some(state) = locked.as_mut() else { return Err(error(Program::Route, "exit guard not initialized")) };
    let next = Policy { udp: Some(port), tunnel: None, tcp: Vec::new(), ..state.policy.clone() };
    if port == 0 {
        return Err(error(Program::Route, "missing node port"));
    }
    state.guard.apply(&mut Shell, &next)?;
    state.policy = next;
    Ok(())
}

pub fn protected(machine: &mut impl Machine) -> Result<bool, CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    let Some(state) = locked.as_mut() else { return Ok(false) };
    if state.desired != state.policy.scope || !state.guard.check(machine)? {
        return Ok(false);
    }
    if split_dns(&state.policy) {
        return state.guard.dns_matches(machine, &state.policy.scope.domains, state.policy.dns.unwrap_or(scope::DNS_SINK));
    }
    Ok(true)
}

fn split_dns(policy: &Policy) -> bool {
    policy.scope.subnets_only && !policy.scope.domains.is_empty()
}

fn client(locked: &mut Option<Client>) -> Result<&mut Client, CommandError> {
    locked.as_mut().ok_or_else(|| error(Program::Route, "exit guard not initialized"))
}

/// 巡检的基础阻断：PF 锚点或 WFP 拒绝规则还是本程序装的那一份。不是就按不放行网卡重装，放行等这一轮其余各步
/// 确认之后再加回去（[`permit`]）。顺便重新找一次物理出口。
///
/// # Errors
///
/// 阻断没能确认。
pub fn protect(machine: &mut impl Machine) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    let result = base(client(&mut locked)?, machine);
    uplink(machine);
    result
}

fn base(state: &mut Client, machine: &mut impl Machine) -> Result<(), CommandError> {
    let connected = scope::connected()?;
    if state.policy.scope != state.desired || state.policy.connected != connected || !matches!(state.guard.check(machine), Ok(true)) {
        let next = Policy { scope: state.desired.clone(), connected, tunnel: None, ..state.policy.clone() };
        install(state, machine, next)?;
    } else if split_dns(&state.policy) {
        state.guard.split_dns(machine, &state.policy.scope.domains, state.policy.dns.unwrap_or(scope::DNS_SINK))?;
    }
    Ok(())
}

/// 经网卡的路由和解析器，缺了就装。不放行：放行之前业务包进了网卡也出不去（引擎那边也不转）。
///
/// # Errors
///
/// 路由或解析器装不上，或者装上之后查不到。
pub fn route(machine: &mut impl Machine, plan: &Plan, dns: Option<Ipv4Addr>) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    routes(client(&mut locked)?, machine, plan, dns)
}

fn routes(state: &mut Client, machine: &mut impl Machine, plan: &Plan, dns: Option<Ipv4Addr>) -> Result<(), CommandError> {
    if state.policy.scope.subnets_only {
        if split_dns(&state.policy) {
            // 公司 DNS 只能由本机 TUN 解析器代查，不能把上游地址写成系统分域服务器。
            if dns.is_none() {
                clear_resolver(state, machine)?;
            } else {
                let ip = plan.own;
                if state.policy.dns != Some(ip) {
                    let next = Policy { dns: Some(ip), ..state.policy.clone() };
                    state.guard.apply(machine, &next)?;
                    state.policy = next;
                }
                state.resolver = true;
                state.guard.split_dns(machine, &state.policy.scope.domains, ip)?;
            }
        }
        return state.guard.routes(machine, plan, None, &state.policy);
    }
    // 解析器绑定失败时不能把系统查询交给占用 53 端口的程序，已知 IP 的路由仍可使用。
    state.resolver = true;
    state.guard.routes(machine, plan, Some(dns.unwrap_or(scope::DNS_SINK)), &state.policy)
}

/// 放行经网卡的业务（`Some`），或者收回（`None`，连同解析器）。和现在的一样就不动。
///
/// # Errors
///
/// 规则装不上，或者解析器撤不掉。收回规则失败时下一轮的 [`protect`] 查得出来，按不放行重装；解析器下一轮收回时接着撤。
pub fn permit(machine: &mut impl Machine, tunnel: Option<&Plan>) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    grant(client(&mut locked)?, machine, tunnel)
}

fn grant(state: &mut Client, machine: &mut impl Machine, tunnel: Option<&Plan>) -> Result<(), CommandError> {
    match tunnel {
        Some(plan) if state.policy.tunnel.as_ref() != Some(plan) => {
            let mut next = state.policy.clone();
            next.tunnel = Some(plan.clone());
            state.guard.apply(machine, &next)?;
            state.policy = next;
            Ok(())
        }
        None if state.policy.tunnel.is_some() || state.resolver => withdraw(state, machine),
        _ => Ok(()),
    }
}

/// 节点已停，无需保留任何拨号或监听端口许可。阻断一直生效。
pub fn stop_node(machine: &mut impl Machine) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    if let Some(state) = locked.as_mut() {
        lock_down(state, machine)?;
    }
    Ok(())
}

fn lock_down(state: &mut Client, machine: &mut impl Machine) -> Result<(), CommandError> {
    let next = Policy { scope: state.desired.clone(), connected: scope::connected()?, ..Policy::default() };
    install(state, machine, next)?;
    clear_resolver(state, machine)
}

fn install(state: &mut Client, machine: &mut impl Machine, next: Policy) -> Result<(), CommandError> {
    // 从全局保护或已接管的分域切换时，先改解析器再撤旧阻断。首次接管则先封锁占位地址。
    let split = split_dns(&next);
    let covered = split && (!state.policy.scope.subnets_only || split_dns(&state.policy)) && state.guard.check(machine)?;
    if covered {
        state.guard.split_dns(machine, &next.scope.domains, next.dns.unwrap_or(scope::DNS_SINK))?;
    }
    state.guard.apply(machine, &next)?;
    state.policy = next;
    if split && !covered {
        state.guard.split_dns(machine, &state.policy.scope.domains, state.policy.dns.unwrap_or(scope::DNS_SINK))?;
    }
    Ok(())
}

fn withdraw(state: &mut Client, machine: &mut impl Machine) -> Result<(), CommandError> {
    if state.policy.tunnel.is_some() {
        state.policy.tunnel = None;
        state.guard.apply(machine, &state.policy)?;
    }
    clear_resolver(state, machine)
}

/// 撤掉公司的解析器。撤成了才记下已经撤掉。
fn clear_resolver(state: &mut Client, machine: &mut impl Machine) -> Result<(), CommandError> {
    state.resolver = true;
    if split_dns(&state.policy) {
        state.guard.split_dns(machine, &state.policy.scope.domains, scope::DNS_SINK)?;
        state.policy.dns = None;
    } else {
        state.guard.clear_dns(machine)?;
    }
    state.resolver = false;
    Ok(())
}

/// 节点已经停下，只有用户确认后才会到这里。
pub fn disable(machine: &mut impl Machine, root: &Path) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    // 服务可能在上次清理过程中退出，持久规则和 PF 令牌仍在，进程内的许可已不存在。
    let state = locked.get_or_insert_with(Client::default);
    state.guard.init(root);
    let dns = state.guard.clear_dns(machine);
    let firewall = state.guard.remove(machine);
    dns.and(firewall)?;
    *locked = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redial_replaces_the_previous_destination_and_bounds_permits() {
        let mut policy = Policy::default();
        let a = "192.0.2.2:443".parse().unwrap();
        let b = "[2001:db8::1]:8443".parse().unwrap();
        policy.register(41000, a);
        policy.register(41000, b);
        assert_eq!(policy.tcp, [(41000, b)]);
        for port in 42000..42256 {
            policy.register(port, a);
        }
        assert_eq!(policy.tcp.len(), 256);
        assert!(policy.tcp.iter().all(|(_, addr)| *addr == a));
        assert!(policy.tunnel.is_none());
    }

    #[test]
    fn windows_link_loss_leaves_only_scoped_control_traffic() {
        use windows_plan::{Permit, permits};
        let plan = Plan { device: "i3t0".into(), own: Ipv4Addr::new(10, 66, 1, 2), cidr: "10.66.0.0/16".parse().unwrap() };
        let mut policy = Policy::default();
        let nd = [Permit::Neighbor(133), Permit::Neighbor(135), Permit::Neighbor(136)];
        assert_eq!(permits(&policy, true), [Permit::Dhcp]);
        assert_eq!(permits(&policy, false), nd);
        policy.udp = Some(20330);
        let peer = "192.0.2.1:443".parse().unwrap();
        policy.register(44000, peer);
        policy.tunnel = Some(plan.clone());
        assert_eq!(permits(&policy, true), [Permit::Dhcp, Permit::Node(20330), Permit::Tunnel(&plan), Permit::Dial(44000, peer)]);
        assert_eq!(permits(&policy, false), nd);
        policy.tunnel = None;
        assert_eq!(permits(&policy, true), [Permit::Dhcp, Permit::Node(20330), Permit::Dial(44000, peer)]);
        assert_eq!(permits(&policy, false), nd);
    }

    #[test]
    fn windows_changes_only_the_verified_wintun_interface() {
        let mut plan = Plan { device: "i3t0".to_owned(), own: Ipv4Addr::new(10, 66, 1, 2), cidr: "10.66.0.0/16".parse().unwrap() };
        let script = windows_plan::route_script(&plan, Some(Ipv4Addr::new(1, 1, 1, 1)), &Policy::default()).unwrap();
        let args = crate::plan::windows::invocation(&script);
        assert!(args.last().unwrap().contains("$ErrorActionPreference = 'Stop'"));
        assert!(script.contains("Get-NetAdapter -Name 'i3t0'"));
        assert!(script.contains("$_.IPAddress -eq '10.66.1.2'"));
        assert!(script.contains("@('0.0.0.0/1','128.0.0.0/1')"));
        assert!(script.contains(
            "New-NetRoute -DestinationPrefix $prefix -InterfaceIndex $idx -NextHop '0.0.0.0' -RouteMetric 1 -PolicyStore ActiveStore"
        ));
        assert!(script.contains("Set-DnsClientServerAddress -InterfaceIndex $idx -ServerAddresses '1.1.1.1'"));
        assert!(!script.contains("Remove-NetRoute") && !script.contains("0.0.0.0/0"));
        assert!(!windows_plan::route_script(&plan, None, &Policy::default()).unwrap().contains("Set-DnsClientServerAddress"));
        plan.device = "Ethernet".into();
        assert!(windows_plan::route_script(&plan, None, &Policy::default()).is_err());
    }
}

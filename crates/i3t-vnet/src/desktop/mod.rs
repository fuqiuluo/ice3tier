//! Windows/macOS 客户端。入口锁的生命周期独立于虚拟网卡和节点。
//! 仅允许物理接口上的节点 UDP、已登记的底层 TCP 和维持链路所需的报文。
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Mutex;

use crate::{CommandError, Machine, Plan, Program, machine::Shell};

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
    policy: Policy,
    guard: native::Guard,
    /// 系统里可能还设着公司的解析器：[`route`] 设过（或者设到一半），还没确认撤掉。收回放行时照着它撤，撤成了才清掉，
    /// 撤不掉的下一轮接着撤。
    resolver: bool,
}

static CLIENT: Mutex<Option<Client>> = Mutex::new(None);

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

/// 先封锁，后建卡。尚未建卡或关闭网卡时不允许业务连接。
pub fn engage(machine: &mut impl Machine, root: &Path) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    let state = locked.get_or_insert_with(Client::default);
    state.guard.init(root);
    lock_down(state, machine)?;
    uplink(machine);
    Ok(())
}

pub fn start_node(port: u16) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    let Some(state) = locked.as_mut() else { return Err(error(Program::Route, "exit guard not initialized")) };
    let next = Policy { udp: Some(port), ..Policy::default() };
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
    state.guard.check(machine)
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
    if matches!(state.guard.check(machine), Ok(true)) {
        return Ok(());
    }
    // 解析器不在这里撤：这一轮没能放行时由 [`permit`] 收回，它照着 `resolver` 撤。
    state.policy.tunnel = None;
    state.guard.apply(machine, &state.policy)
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
    state.resolver |= dns.is_some();
    state.guard.routes(machine, plan, dns)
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
    state.policy = Policy::default();
    state.guard.apply(machine, &state.policy)?;
    clear_resolver(state, machine)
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
    state.guard.clear_dns(machine)?;
    state.resolver = false;
    Ok(())
}

/// 节点已经停下，只有用户确认后才会到这里。
pub fn disable(machine: &mut impl Machine, root: &Path) -> Result<(), CommandError> {
    let mut locked = CLIENT.lock().expect("exit mutex poisoned");
    // 服务可能在上次清理过程中退出，持久规则和 PF 令牌仍在，进程内的许可已不存在。
    let state = locked.get_or_insert_with(Client::default);
    state.guard.init(root);
    state.guard.clear_dns(machine)?;
    state.guard.remove(machine)?;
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
        let script = windows_plan::route_script(&plan, Some(Ipv4Addr::new(1, 1, 1, 1))).unwrap();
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
        assert!(!windows_plan::route_script(&plan, None).unwrap().contains("Set-DnsClientServerAddress"));
        plan.device = "Ethernet".into();
        assert!(windows_plan::route_script(&plan, None).is_err());
    }
}

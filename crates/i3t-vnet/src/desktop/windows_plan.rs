use super::{CommandError, Ipv4Addr, Plan, Policy, Program, SocketAddr, error};

/// 连接层和传输层使用同一份白名单。没有网卡时禁止应用程序的公网流量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Permit<'a> {
    Dhcp,
    Neighbor(u16),
    Node(u16),
    Tunnel(&'a Plan),
    Dial(u16, SocketAddr),
}

pub(super) fn permits(policy: &Policy, v4: bool) -> Vec<Permit<'_>> {
    let mut entries = if v4 {
        let mut entries = vec![Permit::Dhcp];
        entries.extend(policy.udp.map(Permit::Node));
        entries.extend(policy.tunnel.as_ref().map(Permit::Tunnel));
        entries
    } else {
        vec![Permit::Neighbor(133), Permit::Neighbor(135), Permit::Neighbor(136)]
    };
    for &(port, destination) in &policy.tcp {
        if destination.is_ipv4() == v4 {
            entries.push(Permit::Dial(port, destination));
        }
    }
    entries
}

pub(super) fn route_script(plan: &Plan, dns: Option<Ipv4Addr>) -> Result<String, CommandError> {
    if plan.device != crate::device::WINDOWS_NAME {
        return Err(error(Program::PowerShell, "invalid Wintun adapter"));
    }
    let dns = dns.map_or_else(String::new, |ip| format!(
        "if (@((Get-DnsClientServerAddress -InterfaceIndex $idx -AddressFamily IPv4).ServerAddresses) -join ',' -ne '{ip}') {{ Set-DnsClientServerAddress -InterfaceIndex $idx -ServerAddresses '{ip}' }}"));
    Ok(format!(
        r#"$idx=(Get-NetAdapter -Name 'i3t0' -IncludeHidden).ifIndex;
if (!$idx -or !(Get-NetIPAddress -InterfaceIndex $idx -AddressFamily IPv4 | Where-Object {{ $_.IPAddress -eq '{}' }})) {{ throw 'unexpected Wintun address' }};
if ((Get-NetIPInterface -InterfaceIndex $idx -AddressFamily IPv4).InterfaceMetric -ne 1) {{ Set-NetIPInterface -InterfaceIndex $idx -AddressFamily IPv4 -InterfaceMetric 1 -PolicyStore ActiveStore }};
foreach ($prefix in @('0.0.0.0/1','128.0.0.0/1')) {{
    if (!(Get-NetRoute -InterfaceIndex $idx -AddressFamily IPv4 -PolicyStore ActiveStore | Where-Object {{ $_.DestinationPrefix -eq $prefix -and $_.NextHop -eq '0.0.0.0' }})) {{
        New-NetRoute -DestinationPrefix $prefix -InterfaceIndex $idx -NextHop '0.0.0.0' -RouteMetric 1 -PolicyStore ActiveStore | Out-Null
    }}
}};
{dns}"#,
        plan.own
    ))
}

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

pub(super) fn route_script(plan: &Plan, dns: Option<Ipv4Addr>, policy: &Policy) -> Result<String, CommandError> {
    if plan.device != crate::device::WINDOWS_NAME {
        return Err(error(Program::PowerShell, "invalid Wintun adapter"));
    }
    let prefixes = policy.prefixes().iter().map(|net| format!("'{net}'")).collect::<Vec<_>>().join(",");
    let dns = dns.map_or_else(String::new, |ip| format!(
        "if (@((Get-DnsClientServerAddress -InterfaceIndex $idx -AddressFamily IPv4).ServerAddresses) -join ',' -ne '{ip}') {{ Set-DnsClientServerAddress -InterfaceIndex $idx -ServerAddresses '{ip}' }}; if (@((Get-DnsClientServerAddress -InterfaceIndex $idx -AddressFamily IPv4).ServerAddresses) -join ',' -ne '{ip}') {{ throw 'Wintun DNS missing' }}"));
    Ok(format!(
        r#"$idx=(Get-NetAdapter -Name 'i3t0' -IncludeHidden).ifIndex;
if (!$idx -or !(Get-NetIPAddress -InterfaceIndex $idx -AddressFamily IPv4 | Where-Object {{ $_.IPAddress -eq '{}' }})) {{ throw 'unexpected Wintun address' }};
if ((Get-NetIPInterface -InterfaceIndex $idx -AddressFamily IPv4).InterfaceMetric -ne 1) {{ Set-NetIPInterface -InterfaceIndex $idx -AddressFamily IPv4 -InterfaceMetric 1 -PolicyStore ActiveStore }};
foreach ($prefix in @({prefixes})) {{
    if (!(Get-NetRoute -InterfaceIndex $idx -AddressFamily IPv4 -PolicyStore ActiveStore | Where-Object {{ $_.DestinationPrefix -eq $prefix -and $_.NextHop -eq '0.0.0.0' }})) {{
        New-NetRoute -DestinationPrefix $prefix -InterfaceIndex $idx -NextHop '0.0.0.0' -RouteMetric 1 -PolicyStore ActiveStore | Out-Null
        if (!(Get-NetRoute -InterfaceIndex $idx -DestinationPrefix $prefix -PolicyStore ActiveStore | Where-Object {{ $_.NextHop -eq '0.0.0.0' }})) {{ throw 'Wintun route missing' }}
    }}
}};
{dns}"#,
        plan.own
    ))
}

/// 分域规则保存在本机 NRPT，不依赖 Wintun 句柄的生命周期。只管理带固定双重标识的规则。
const OWN: &str = r#"$tag='ice3tier-exit-33fcafa9-31e5-431c-a5be-7b7a0ff55a11';
function Find-I3tRule { Get-DnsClientNrptRule | Where-Object { $_.Comment -eq $tag -and $_.DisplayName -eq 'ice3tier company exit' } };
$own=@(Find-I3tRule);
if ($own.Count -gt 1) { throw 'ambiguous company DNS rules' };"#;

pub(super) fn has_dns_script() -> String {
    format!("{OWN}\n$own.Count")
}

pub(super) fn clear_dns_script() -> String {
    format!(
        "{OWN}\nif ($own.Count) {{ Remove-DnsClientNrptRule -Name $own[0].Name -Force; if (Find-I3tRule) {{ throw 'company DNS remains' }} }}"
    )
}

pub(super) fn dns_script(domains: &[String], ip: Ipv4Addr, repair: bool) -> Result<String, CommandError> {
    super::scope::validate_domains(domains)?;
    let names = domains.iter().map(|name| format!("'{name}','.{name}'")).collect::<Vec<_>>().join(",");
    let apply = if repair {
        r#"if (!(Test-I3tRule)) {
    if ($own.Count) {
        Set-DnsClientNrptRule -Name $own[0].Name -Namespace $names -NameServers $server
    } else {
        Add-DnsClientNrptRule -Namespace $names -NameServers $server -Comment $tag -DisplayName 'ice3tier company exit'
    }
    Clear-DnsClientCache
};"#
    } else {
        ""
    };
    Ok(format!(
        r#"{OWN}
$names=@({names}); $server='{ip}';
function Test-I3tRule {{
    $r=Find-I3tRule;
    return ($null -ne $r -and (($r.NameServers -join ',') -eq $server) -and !(Compare-Object $r.Namespace $names))
}};
{apply}
if (!(Test-I3tRule)) {{ throw 'company DNS rule not installed' }};
$effective=@(Get-DnsClientNrptPolicy -Effective);
foreach ($name in $names) {{
    if (!($effective | Where-Object {{ $_.Namespace -contains $name -and ($_.NameServers -join ',') -eq $server }})) {{ throw 'company DNS policy inactive' }}
}}"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_mode_keeps_default_routes_and_uses_only_validated_suffixes() {
        let plan = Plan { device: "i3t0".into(), own: Ipv4Addr::new(10, 66, 1, 2), cidr: "10.66.0.0/16".parse().unwrap() };
        let mut policy = Policy::default();
        policy.scope.subnets_only = true;
        policy.scope.subnets = vec!["192.168.2.0/24".parse().unwrap()];
        let script = route_script(&plan, None, &policy).unwrap();
        assert!(script.contains("@('192.168.2.0/24')"));
        assert!(!script.contains("0.0.0.0/1") && !script.contains("Set-DnsClientServerAddress"));
        let dns = dns_script(&["corp.example".into()], plan.own, true).unwrap();
        assert!(dns.contains("'corp.example','.corp.example'"));
        assert!(dns.contains("Get-DnsClientNrptPolicy -Effective"));
        assert!(!dns_script(&["corp.example".into()], plan.own, false).unwrap().contains("Set-DnsClientNrptRule"));
        assert!(dns_script(&["x'; exit".into()], plan.own, false).is_err());
        assert!(has_dns_script().ends_with("$own.Count"));
        assert!(clear_dns_script().contains("Remove-DnsClientNrptRule -Name $own[0].Name"));
    }
}

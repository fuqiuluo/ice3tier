//! 系统 traceroute 的数字输出。应答 IP 对应的起源 AS 只是线索，不能据此还原 BGP AS_PATH。

use std::net::IpAddr;
use std::time::Duration;

use i3t_conn::Origins;
use i3t_model::local::live::TraceAs;
use tokio::process::Command;

const MAX_HOPS: usize = 24;

pub(super) async fn observe(ip: IpAddr, origins: &Origins) -> Option<TraceAs> {
    if !Origins::is_public(ip) {
        return None;
    }
    let cmd = command(ip)?;
    let output = super::capture(cmd, Duration::from_secs(30), 32 * 1024).await?;
    parse(&String::from_utf8_lossy(&output), ip, origins)
}

#[cfg(unix)]
fn command(ip: IpAddr) -> Option<Command> {
    // 不查 PATH，不调用 shell，不反查 DNS。用 ICMP Echo，不向业务端口发送数据。
    let executable = if cfg!(target_os = "macos") && ip.is_ipv6() { "traceroute6" } else { "traceroute" };
    let path =
        ["/usr/sbin", "/usr/bin", "/sbin", "/bin"].iter().map(|dir| std::path::Path::new(dir).join(executable)).find(|p| p.is_file())?;
    let mut cmd = Command::new(path);
    cmd.env_clear().env("LC_ALL", "C").current_dir("/");
    if cfg!(target_os = "linux") {
        cmd.arg(if ip.is_ipv6() { "-6" } else { "-4" });
    }
    cmd.args(["-n", "-I", "-q", "1", "-w", "1", "-m"]).arg(MAX_HOPS.to_string()).arg(ip.to_string());
    Some(cmd)
}

#[cfg(windows)]
fn command(ip: IpAddr) -> Option<Command> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let mut buffer = [0u16; 512];
    // SAFETY: 提供了可写的 WCHAR 数组，大小按 WCHAR 计，使用前检查实际返回长度。
    let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), u32::try_from(buffer.len()).ok()?) } as usize;
    if n == 0 || n >= buffer.len() {
        return None;
    }
    let dir = PathBuf::from(OsString::from_wide(&buffer[..n]));
    let mut cmd = Command::new(dir.join("tracert.exe"));
    cmd.current_dir(&dir).creation_flags(CREATE_NO_WINDOW);
    cmd.args(["-d", "-w", "350", "-h"]).arg(MAX_HOPS.to_string()).arg(ip.to_string());
    Some(cmd)
}

#[cfg(not(any(unix, windows)))]
fn command(_: IpAddr) -> Option<Command> {
    None
}

fn parse(text: &str, target: IpAddr, origins: &Origins) -> Option<TraceAs> {
    let mut hops = Vec::new();
    let mut previous = 0;
    let mut reached = false;
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(ttl) = fields.next().and_then(|n| n.parse::<usize>().ok()) else { continue };
        if !(1..=MAX_HOPS).contains(&ttl) || ttl <= previous {
            return None;
        }
        if ttl > previous + 1 {
            hops.push(None);
        }
        previous = ttl;
        // Unix 的 IP 在耗时前，Windows 在耗时后。一个 TTL 回了多个不同地址时不能任选一个。
        let mut replies = fields.filter_map(|field| field.parse::<IpAddr>().ok()).map(|ip| ip.to_canonical());
        let reply = replies.next().filter(|ip| ip.is_ipv4() == target.is_ipv4() && replies.all(|other| other == *ip));
        let asn = reply.and_then(|ip| origins.origin_asn(ip));
        hops.push(asn);
        if reply == Some(target) && !line.contains('!') {
            reached = true;
            break;
        }
    }
    // 同一 AS 连续多跳只显示一次。未知段两边不合并，未到达时也不补写目标的起源 AS。
    hops.dedup();
    hops.iter().any(Option::is_some).then(|| TraceAs { hops, reached, from_bgp_tools: origins.from_bgp_tools(), age_secs: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str, dest: &str) -> Option<TraceAs> {
        let table = Origins::parse(&b"11.0.0.0/8 64512\n12.0.0.0/8 64513\n12.0.0.0/24 1\n12.0.0.0/24 2\n2606::/16 64514\n"[..]).unwrap();
        parse(text, dest.parse().unwrap(), &table)
    }

    #[test]
    fn private_ambiguous_and_unanswered_hops_break_as_runs() {
        let output = "traceroute to 12.0.1.7 (12.0.1.7), 24 hops max\n\
            1  10.0.0.1 1 ms\n2 11.0.0.1 1.2 ms\n3 11.0.0.2 1.5 ms\n4 *\n5 12.0.0.1 3 ms\n\
            6 11.0.0.3 2 ms\n7 12.0.1.7 4 ms\n8 11.0.0.4 5 ms";
        let trace = sample(output, "12.0.1.7").unwrap();
        assert_eq!(trace.hops, [None, Some(64512), None, Some(64512), Some(64513)]);
        assert!(trace.reached);
        assert!(!trace.from_bgp_tools);
    }

    #[test]
    fn a_partial_trace_never_invents_the_last_as() {
        let trace = sample("1 11.0.0.7\n2 11.0.0.3 1 ms 12.0.1.2 2 ms\n3 *\n4 *", "12.0.1.8").unwrap();
        assert!(!trace.reached);
        assert_eq!(trace.hops, [Some(64512), None]);
        assert!(!sample("1 11.0.0.7 2 ms !H", "11.0.0.7").unwrap().reached);
        for invalid in ["1 *\n2 *", "traceroute to 11.0.0.7", "1 11.0.0.1\n1 11.0.0.2", "25 11.0.0.7"] {
            assert!(sample(invalid, "11.0.0.7").is_none());
        }
    }

    #[test]
    fn tracert_timing_first_and_missing_ttls_are_supported() {
        let trace = sample("  1    <1 ms    <1 ms    <1 ms    2606::a\r\n  3    12 ms     *    23 ms    2606::b\r\n", "2606::b").unwrap();
        assert!(trace.reached);
        assert_eq!(trace.hops, [Some(64514), None, Some(64514)]);
    }
}

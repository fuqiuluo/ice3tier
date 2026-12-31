//! 仅查询本机 FRR 默认 VRF 的 IPv4/IPv6 单播表。传入地址（不附带掩码）以获取最长匹配。
//! [FRR 命令](https://docs.frrouting.org/en/latest/bgp.html#displaying-bgp-information)
//! 和 [vtysh 批处理与历史文件](https://manpages.debian.org/bookworm/frr/vtysh.1.en.html)。

use std::net::IpAddr;
use std::time::Duration;

use i3t_conn::Origins;
use i3t_model::local::live::LocalBgp;
use ipnet::IpNet;
use serde::Deserialize;
use tokio::process::Command;

pub(super) const TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
async fn vtysh() -> Option<&'static str> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    // 只在标准运行目录里有 bgpd 的 Unix 套接字时才启动查询。不跟随工具文件的符号链接。
    let socket = tokio::fs::symlink_metadata("/run/frr/bgpd.vty").await.ok()?;
    if !socket.file_type().is_socket() {
        return None;
    }
    for path in ["/usr/bin/vtysh", "/usr/sbin/vtysh"] {
        if let Ok(file) = tokio::fs::symlink_metadata(path).await
            && file.is_file()
            && file.uid() == 0
            && file.mode() & 0o022 == 0
            && file.mode() & 0o111 != 0
        {
            return Some(path);
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
async fn vtysh() -> Option<&'static str> {
    None
}

pub(super) async fn selected(ip: IpAddr) -> Option<LocalBgp> {
    let ip = ip.to_canonical();
    if !Origins::is_public(ip) {
        return None;
    }
    let mut cmd = Command::new(vtysh().await?);
    let family = if ip.is_ipv4() { "ipv4" } else { "ipv6" };
    // -u 停留在查看模式。唯一的变量来自 IpAddr，不能插入额外命令。禁止读取或追加用户历史。
    cmd.env_clear()
        .current_dir("/")
        .env("HOME", "/nonexistent")
        .env("INPUTRC", "/dev/null")
        .env("VTYSH_HISTFILE", "/dev/null")
        .args(["-u", "-d", "bgpd", "--vty_socket", "/run/frr", "-c"])
        .arg(format!("show bgp {family} unicast {ip} json"));
    let output = super::capture(cmd, TIMEOUT, 256 * 1024).await?;
    parse(ip, &output)
}

// FRR 单前缀详情的字段见 bgpd/bgp_route.c 中的 bgp_show_path_info 和 route_vty_out_detail。
// https://github.com/FRRouting/frr/blob/stable/10.3/bgpd/bgp_route.c#L10763-L10788
#[derive(Deserialize)]
struct Entry {
    prefix: IpNet,
    paths: Vec<Path>,
}

#[derive(Deserialize)]
struct Path {
    #[serde(default)]
    valid: bool,
    #[serde(default)]
    stale: bool,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    multipath: bool,
    #[serde(default)]
    bestpath: Best,
    aspath: Option<AsPath>,
}

#[derive(Default, Deserialize)]
struct Best {
    // bestpathFromAs 只说明在同一邻居 AS 内胜出。
    #[serde(default)]
    overall: bool,
}

#[derive(Deserialize)]
struct AsPath {
    segments: Vec<Segment>,
    length: Option<usize>,
    string: Option<String>,
}

#[derive(Deserialize)]
struct Segment {
    #[serde(rename = "type")]
    kind: String,
    list: Vec<Asn>,
}

// FRR 的 as-notation dot/dot+ 将 ASN 输出为两个 16 位数，默认格式则是 JSON 整数。
// https://github.com/FRRouting/frr/blob/stable/10.3/lib/asn.c#L199-L211
#[derive(Deserialize)]
#[serde(untagged)]
enum Asn {
    Plain(u32),
    Dot(String),
}

impl Asn {
    fn number(self) -> Option<u32> {
        match self {
            Self::Plain(n) => Some(n),
            Self::Dot(s) => {
                let (high, low) = s.split_once('.')?;
                if !high.bytes().chain(low.bytes()).all(|b| b.is_ascii_digit()) {
                    return None;
                }
                Some((u32::from(high.parse::<u16>().ok()?) << 16) | u32::from(low.parse::<u16>().ok()?))
            }
        }
    }
}

fn parse(ip: IpAddr, output: &[u8]) -> Option<LocalBgp> {
    let Entry { prefix, paths } = serde_json::from_slice(output).ok()?;
    if prefix.prefix_len() == 0 || prefix != prefix.trunc() || !prefix.contains(&ip) {
        return None;
    }
    let mut overall = false;
    let mut sequence = None;
    for path in paths.into_iter().filter(|p| p.bestpath.overall || p.multipath) {
        if !path.valid || path.stale || path.removed || (overall && path.bestpath.overall) {
            return None;
        }
        overall |= path.bestpath.overall;
        let attr = path.aspath?;
        let mut words = attr.string.as_deref().map(str::split_ascii_whitespace);
        let mut hops = Vec::new();
        for segment in attr.segments {
            // AS_SET 和联盟段无法还原为有序的公网 AS 路径，也不能只保留它们前后的部分。
            if segment.kind != "as-sequence" || segment.list.is_empty() || hops.len() + segment.list.len() > 255 {
                return None;
            }
            for asn in segment.list {
                if let Some(words) = &mut words {
                    let word = words.next()?;
                    let matches = match &asn {
                        Asn::Plain(n) => word.parse::<u32>().ok() == Some(*n),
                        Asn::Dot(s) => word == s,
                    };
                    if !matches {
                        return None;
                    }
                }
                hops.push(asn.number().filter(|n| *n != 0)?);
            }
        }
        if hops.is_empty() || attr.length.is_some_and(|len| len != hops.len()) || words.is_some_and(|mut words| words.next().is_some()) {
            return None;
        }
        // ECMP 的其他入选路径也必须有相同的 AS 序列，否则无法给出唯一结果。
        if sequence.as_ref().is_some_and(|s| *s != hops) {
            return None;
        }
        sequence = Some(hops);
    }
    overall.then_some(LocalBgp { prefix, as_path: sequence?, age_secs: 0 })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    // 根据 FRR 实际详情输出精简，改用非默认前缀并加入 prepend 和另一条未选中的路径。
    // https://github.com/FRRouting/frr/issues/16643
    fn entry() -> Value {
        json!({
            "prefix": "8.8.8.0/24",
            "paths": [
                {"valid": true, "bestpath":{"bestpathFromAs": 65010}},
                {"valid": true, "bestpath":{"overall": true, "selectionReason":"Local Pref"},
                 "aspath": {"string":"3356 3356 15169", "length":3,
                            "segments":[{"type":"as-sequence","list":[3356,3356,15169]}]}}
            ]
        })
    }

    fn read(doc: &Value) -> Option<LocalBgp> {
        parse("8.8.8.8".parse().unwrap(), doc.to_string().as_bytes())
    }

    #[test]
    fn uses_the_overall_best_and_keeps_prepends() {
        let mut doc = entry();
        let route = read(&doc).unwrap();
        assert_eq!(route.prefix, "8.8.8.0/24".parse::<IpNet>().unwrap());
        assert_eq!(route.as_path, [3356, 3356, 15169]);
        assert_eq!(route.age_secs, 0);
        doc["prefix"] = json!("2606:4700::/32");
        doc["paths"][1]["aspath"] = json!({"segments":[{"type":"as-sequence","list":["1.10",13335]}]});
        let ip = "2606:4700:4700::1111".parse().unwrap();
        assert_eq!(parse(ip, doc.to_string().as_bytes()).unwrap().as_path, [65546, 13335]);
    }

    #[test]
    fn rejects_nonmatching_prefixes_and_incomplete_output() {
        for prefix in ["0.0.0.0/0", "8.8.4.0/24", "8.8.8.8/24", "::/0", "8.8.8.0"] {
            let mut doc = entry();
            doc["prefix"] = json!(prefix);
            assert!(read(&doc).is_none(), "{prefix}");
        }
        let ip = "8.8.8.8".parse().unwrap();
        assert!(parse(ip, b"{").is_none());
        assert!(parse(ip, format!("{}{}", entry(), entry()).as_bytes()).is_none());
    }

    #[test]
    fn requires_a_unique_valid_selection_and_an_ordered_path() {
        for (field, value) in [
            ("valid", json!(false)),
            ("removed", json!(true)),
            ("stale", json!(true)),
            ("bestpath", json!({"bestpathFromAs":3356})),
            ("aspath", json!({"string":"3356 15169"})),
            ("aspath", json!({"segments":[]})),
        ] {
            let mut doc = entry();
            doc["paths"][1][field] = value;
            assert!(read(&doc).is_none(), "{field}");
        }
        for kind in ["as-set", "as-confed-sequence", "as-confed-set"] {
            let mut doc = entry();
            doc["paths"][1]["aspath"]["segments"][0]["type"] = json!(kind);
            assert!(read(&doc).is_none(), "{kind}");
        }
        let mut doc = entry();
        doc["paths"][0] = doc["paths"][1].clone();
        assert!(read(&doc).is_none());
        doc["paths"][0]["bestpath"]["overall"] = json!(false);
        doc["paths"][0]["multipath"] = json!(true);
        assert!(read(&doc).is_some());
        doc["paths"][0]["aspath"]["segments"][0]["list"][0] = json!(64513);
        doc["paths"][0]["aspath"]["string"] = json!("64513 3356 15169");
        assert!(read(&doc).is_none());
    }

    #[test]
    fn malformed_or_contradictory_as_numbers_are_unknown() {
        for item in [json!(0), json!(-1), json!(4294967296_u64), json!("1.65536"), json!("1.+3")] {
            let mut doc = entry();
            doc["paths"][1]["aspath"] = json!({"segments":[{"type":"as-sequence","list":[item]}]});
            assert!(read(&doc).is_none());
        }
        let mut doc = entry();
        doc["paths"][1]["aspath"]["string"] = json!("3356 15169");
        assert!(read(&doc).is_none());
    }
}

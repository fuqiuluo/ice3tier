//! 本地 BGP 快照。只查实际下一跳的公网地址；前缀的起源 AS 不能说明去程经过哪些 AS。
//!
//! 支持解压的 [CAIDA prefix2as](https://www.caida.org/catalog/datasets/routeviews-prefix2as/)
//! 三列文本和 `CIDR ASN [path=ASN,ASN,...]`。可选的 AS 序列应取自本端出口的路由表，按邻居到起源的顺序，
//! 保留重复的 ASN。一个前缀有多个起源，或更具体的路由有歧义时，查询结果为未知。

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use i3t_model::local::live::Origin;
use ipnet::{IpNet, Ipv4Net, Ipv6Net};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OriginRef<'a> {
    pub(crate) prefix: IpNet,
    pub(crate) asn: u32,
    pub(crate) as_path: &'a [u32],
    from_bgp_tools: bool,
}

impl OriginRef<'_> {
    pub(crate) fn to_owned(self) -> Origin {
        Origin { prefix: self.prefix, asn: self.asn, as_path: self.as_path.to_vec(), from_bgp_tools: self.from_bgp_tools }
    }
}

// 按前缀长度分组，组内按网络地址排序。百万条 IPv4 前缀只需约 8 MB；仅有显式路径时才另外存 AS 序列。
type Index<A> = BTreeMap<u8, Vec<(A, u32)>>;

/// 一份只读的本地 BGP 前缀表。构建好后可通过 [`crate::Paths::replace_origins`] 整表替换。
#[derive(Debug, Default)]
pub struct Origins {
    v4: Index<Ipv4Addr>,
    v6: Index<Ipv6Addr>,
    paths: HashMap<IpNet, Box<[u32]>>,
    from_bgp_tools: bool,
}

// 不把有歧义的行删掉。否则更宽的前缀会错误地接管这些地址。AS0 为保留值。
const UNKNOWN: u32 = 0;

fn prepare<A: Ord>(index: &mut Index<A>) {
    for entries in index.values_mut() {
        entries.sort_unstable();
        entries.dedup_by(|next, kept| {
            if next.0 != kept.0 {
                return false;
            }
            if next.1 != kept.1 {
                kept.1 = UNKNOWN;
            }
            true
        });
        entries.shrink_to_fit();
    }
}

fn longest<A: Ord + Copy>(index: &Index<A>, network: impl Fn(u8) -> A) -> Option<(u8, u32)> {
    index.iter().rev().find_map(|(&len, entries)| {
        let i = entries.binary_search_by_key(&network(len), |&(address, _)| address).ok()?;
        Some((len, entries[i].1))
    })
}

fn known_prefixes<A>(index: &Index<A>) -> usize {
    index.values().flatten().filter(|(_, asn)| *asn != UNKNOWN).count()
}

impl Origins {
    /// 启动时在阻塞任务里读一次，不下载外部数据。读取失败不影响基础选路。
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let file = std::env::var_os("I3T_BGP_ROUTES").filter(|value| !value.is_empty())?;
        match Self::load(Path::new(&file)) {
            Ok(table) => Some(table),
            Err(error) => {
                tracing::warn!(%error, "无法加载 I3T_BGP_ROUTES 指定的 BGP 前缀表，继续使用路径测量选路");
                None
            }
        }
    }

    /// 从本机的普通文件读取完整前缀表。格式见 [`Self::parse`]。
    pub fn load(path: &Path) -> io::Result<Self> {
        if !path.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "需要普通文件"));
        }
        Self::parse(BufReader::new(File::open(path)?))
    }

    /// 读取解压后的 CAIDA prefix2as 三列文本或 `CIDR ASN [path=ASN,ASN,...]`，遇到格式错误整表拒绝。
    pub fn parse(reader: impl BufRead) -> io::Result<Self> {
        Self::read(reader, false)
    }

    /// 读取解压后的 [bgp.tools 全球前缀表](https://bgp.tools/table.txt)，每行只接受 `CIDR ASN`。
    /// 去重后分别检查两种地址族的规模，避免明显截断的文件替换可用快照。调用方负责限制总解压字节数。
    pub fn parse_global(reader: impl BufRead) -> io::Result<Self> {
        let table = Self::read(reader, true)?;
        if known_prefixes(&table.v4) < 500_000 || known_prefixes(&table.v6) < 100_000 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "BGP 全球前缀表缺少足够的 IPv4 或 IPv6 前缀"));
        }
        Ok(table)
    }

    fn read(mut reader: impl BufRead, from_bgp_tools: bool) -> io::Result<Self> {
        const MAX_LINE: u64 = 16 * 1024;
        const MAX_GLOBAL_ROWS: usize = 3_000_000;
        let mut table = Self { from_bgp_tools, ..Self::default() };
        let mut line = String::new();
        for number in 1.. {
            line.clear();
            let size = reader.by_ref().take(MAX_LINE + 1).read_line(&mut line)?;
            if size == 0 {
                break;
            }
            let invalid = || io::Error::new(io::ErrorKind::InvalidData, format!("第 {number} 行的 BGP 前缀、ASN 或 AS 路径无效"));
            if size as u64 > MAX_LINE {
                return Err(invalid());
            }
            let (prefix, asn, path) = if from_bgp_tools {
                if number > MAX_GLOBAL_ROWS {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "BGP 全球前缀表行数超限"));
                }
                let (prefix, asn) = parse_global_row(&line).ok_or_else(invalid)?;
                (prefix, asn, Vec::new())
            } else {
                let text = line.split_once('#').map_or(line.as_str(), |(data, _)| data).trim();
                if text.is_empty() {
                    continue;
                }
                parse_route(text).ok_or_else(invalid)?
            };
            let len = prefix.prefix_len();
            if len == 0 {
                // 默认路由只表示出口，无法判断全网前缀归属。
                continue;
            }
            match prefix {
                IpNet::V4(net) => table.v4.entry(len).or_default().push((net.addr(), asn)),
                IpNet::V6(net) => table.v6.entry(len).or_default().push((net.addr(), asn)),
            }
            if !path.is_empty() {
                // 相同起源的多条不同路径没有唯一的 AS 序列。只保留前缀归属，结果与文件行序无关。
                table
                    .paths
                    .entry(prefix)
                    .and_modify(|old| {
                        if old.as_ref() != path {
                            *old = Box::default();
                        }
                    })
                    .or_insert_with(|| path.into_boxed_slice());
            }
        }
        prepare(&mut table.v4);
        prepare(&mut table.v6);
        Ok(table)
    }

    /// 此公网地址是否适合查询起源 AS。IPv4 映射地址与原 IPv4 地址处理相同。
    #[must_use]
    pub fn is_public(ip: IpAddr) -> bool {
        public_unicast(ip.to_canonical())
    }

    /// 用本地最长前缀匹配查询地址的起源 AS。非公网地址、未知和多起源前缀都返回 `None`。
    #[must_use]
    pub fn origin_asn(&self, ip: IpAddr) -> Option<u32> {
        self.lookup(ip).map(|origin| origin.asn)
    }

    /// 本表是否来自 bgp.tools 全球前缀表，与单个地址是否命中无关。
    #[must_use]
    pub fn from_bgp_tools(&self) -> bool {
        self.from_bgp_tools
    }

    pub(crate) fn lookup(&self, addr: IpAddr) -> Option<OriginRef<'_>> {
        let addr = addr.to_canonical();
        if !public_unicast(addr) {
            return None;
        }
        // 长度来自同一地址族的已验证前缀。匹配过程中不分配，也不复制整条 AS 路径。
        let (len, asn) = match addr {
            IpAddr::V4(ip) => longest(&self.v4, |len| Ipv4Net::new_assert(ip, len).network()),
            IpAddr::V6(ip) => longest(&self.v6, |len| Ipv6Net::new_assert(ip, len).network()),
        }?;
        if asn == UNKNOWN {
            return None;
        }
        let prefix = IpNet::new_assert(addr, len).trunc();
        let as_path = self.paths.get(&prefix).map_or(&[][..], AsRef::as_ref);
        Some(OriginRef { prefix, asn, as_path, from_bgp_tools: self.from_bgp_tools })
    }
}

fn parse_global_row(line: &str) -> Option<(IpNet, u32)> {
    let mut fields = line.split_ascii_whitespace();
    let prefix: IpNet = fields.next()?.parse().ok()?;
    let digits = fields.next()?;
    if fields.next().is_some() || prefix != prefix.trunc() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let asn = digits.parse().ok()?;
    (asn != UNKNOWN).then_some((prefix, asn))
}

fn number(field: &str) -> Option<u32> {
    let digits = field.strip_prefix("AS").unwrap_or(field);
    digits.as_bytes().first()?.is_ascii_digit().then_some(())?;
    digits.parse().ok()
}

fn parse_route(line: &str) -> Option<(IpNet, u32, Vec<u32>)> {
    let mut fields = line.split_ascii_whitespace();
    let first = fields.next()?;
    let prefix: IpNet =
        if first.contains('/') { first.parse().ok()? } else { IpNet::new(first.parse().ok()?, fields.next()?.parse().ok()?).ok()? };
    if prefix != prefix.trunc() {
        return None;
    }
    let origin = fields.next()?;
    // CAIDA 用下划线分隔多个起源、逗号分隔 AS_SET 成员，二者都不表示 AS_PATH。
    let asn = if origin.contains(['_', ',']) {
        for component in origin.split(['_', ',']) {
            number(component)?;
        }
        UNKNOWN
    } else {
        number(origin)?
    };
    let mut path = Vec::new();
    if let Some(extra) = fields.next() {
        for component in extra.strip_prefix("path=")?.split(',') {
            let hop = number(component)?;
            if hop == UNKNOWN || path.len() >= 255 {
                return None;
            }
            path.push(hop);
        }
        if fields.next().is_some() || path.last() != Some(&asn) {
            return None;
        }
    }
    Some((prefix, asn, path))
}

/// 即使快照里有覆盖范围很大的聚合前缀，也不对内网、运营商级 NAT、文档和保留地址推断起源 AS。
fn public_unicast(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && a > 0
                && a < 224
                && !matches!((a, b, c), (100, 64..=127, _) | (198, 18..=19, _) | (192, 0, 0))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a) && !matches!((a, b), (0x2001, 0xdb8 | 2) | (0x3fff, 0..=0xfff))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn global_snapshots_require_two_columns_and_count_only_unambiguous_prefixes() {
        let routes = b"8.8.8.0/24 15169\n8.8.8.0/24 15169\n9.9.9.0/24 1\n9.9.9.0/24 2\n2606:4700::/32 13335\n";
        let partial = Origins::read(&routes[..], true).unwrap();
        assert!(partial.from_bgp_tools());
        assert_eq!((known_prefixes(&partial.v4), known_prefixes(&partial.v6)), (1, 1));
        let hit = partial.lookup(ip("8.8.8.8")).unwrap().to_owned();
        assert!(hit.from_bgp_tools && hit.as_path.is_empty());
        assert_eq!(partial.origin_asn(ip("9.9.9.9")), None);
        assert_eq!(partial.origin_asn(ip("::ffff:8.8.8.8")), Some(15169));
        assert_eq!(Origins::parse_global(&routes[..]).unwrap_err().kind(), io::ErrorKind::InvalidData);
        for invalid in [
            "8.8.8.0 24 15169",
            "8.8.8.0/24 AS15169",
            "8.8.8.0/24 15169 path=3356,15169",
            "8.8.8.0/24 1_2",
            "8.8.8.0/24 0",
            "8.8.8.8/24 15169",
            "# comment",
            "\n",
        ] {
            assert!(Origins::read(invalid.as_bytes(), true).is_err(), "{invalid}");
        }
    }

    #[test]
    fn longest_prefix_keeps_family_and_explicit_path_distinct() {
        let data = "# 本地路由和 CAIDA 两种记录可混用\n8.8.8.0/24 AS15169 path=AS3356,3356,15169\n\
                    8.0.0.0\t8\t123456\n2606:4700::\t32\t13335\n2606:4700:1234::1/128 42\n";
        let table = Origins::parse(data.as_bytes()).unwrap();
        let best = table.lookup(ip("8.8.8.8")).unwrap();
        assert!(!table.from_bgp_tools());
        assert_eq!(best.prefix, "8.8.8.0/24".parse().unwrap());
        assert_eq!(best.asn, 15169);
        assert_eq!(best.as_path, [3356, 3356, 15169]);
        assert_eq!(table.lookup(ip("::ffff:8.8.8.8")), Some(best));
        let broad = table.lookup(ip("8.8.4.4")).unwrap().to_owned();
        assert_eq!(broad.asn, 123456);
        assert!(!broad.from_bgp_tools);
        assert!(broad.as_path.is_empty());
        let json = serde_json::to_value(&broad).unwrap();
        assert!(json.get("as_path").is_none());
        assert_eq!(serde_json::from_value::<Origin>(json).unwrap(), broad);
        assert_eq!(table.lookup(ip("2606:4700:1234::1")).unwrap().asn, 42);
        assert_eq!(table.lookup(ip("2606:4700:1234::2")).unwrap().asn, 13335);
        assert_eq!(table.lookup(ip("1.1.1.1")), None);
    }

    #[test]
    fn ambiguity_masks_less_specific_prefixes() {
        let data = "8.0.0.0/8 1\n8.8.0.0 16 12_13\n8.8.8.0/24 15169\n8.9.0.0 16 10_11,12\n\
                    8.10.0.0/16 3\n8.10.0.0/16 4\n8.10.0.0/16 4\n8.11.0.0/16 10,11\n";
        let table = Origins::parse(data.as_bytes()).unwrap();
        for addr in ["8.8.4.4", "8.9.0.1", "8.10.0.1", "8.11.0.1"] {
            assert_eq!(table.lookup(ip(addr)), None, "{addr}");
        }
        assert_eq!(table.lookup(ip("8.8.8.8")).unwrap().asn, 15169);
        assert_eq!(table.lookup(ip("8.12.1.1")).unwrap().asn, 1);
    }

    #[test]
    fn conflicting_paths_retain_only_the_origin() {
        let data = "1.1.1.0/24 13335 path=174,13335\n1.1.1.0/24 13335 path=3356,13335\n1.1.1.0/24 13335 path=174,13335";
        let table = Origins::parse(data.as_bytes()).unwrap();
        let result = table.lookup(ip("1.1.1.1")).unwrap();
        assert_eq!(result.asn, 13335);
        assert!(result.as_path.is_empty());
    }

    #[test]
    fn local_and_special_addresses_do_not_inherit_an_asn() {
        assert!(Origins::is_public(ip("::ffff:8.8.8.8")));
        let table = Origins::parse(&b"0.0.0.0/0 42\n::/0 42\n0.0.0.0/1 1\n128.0.0.0/1 2\n::/1 3\n8000::/1 4\n"[..]).unwrap();
        for addr in [
            "0.0.0.0",
            "127.0.0.1",
            "10.1.2.3",
            "::ffff:192.168.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "172.16.0.1",
            "169.254.0.1",
            "203.0.113.1",
            "224.1.2.3",
            "::1",
            "fe80::1",
            "fd00::2",
            "ff00::1",
            "2001:db8::1",
        ] {
            assert!(!Origins::is_public(ip(addr)), "{addr}");
            assert_eq!(table.lookup(ip(addr)), None, "{addr}");
        }
        let defaults = Origins::parse(&b"0.0.0.0/0 42\n::/0 42\n"[..]).unwrap();
        assert_eq!(defaults.lookup(ip("1.1.1.1")), None);
        assert_eq!(defaults.lookup(ip("2606:4700::1")), None);
    }

    #[test]
    fn malformed_input_cannot_supply_a_partial_snapshot() {
        for row in [
            "1.1.1.0/33 1",
            "1.1.1.1/24 1",
            "1.1.1.0/24 1 path=2,3",
            "1.1.1.0/24 1 path=0,1",
            "1.1.1.0/24 1 path=2,1 extra",
            "1.1.1.0/24 1__2",
            "1.1.1.0 24 4294967296",
            "1.1.1.0 24",
        ] {
            let data = format!("8.8.8.0/24 15169\n{row}");
            let err = Origins::parse(data.as_bytes()).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{row}");
            assert!(err.to_string().contains("第 2 行"));
        }
        assert!(Origins::parse("1".repeat(16_385).as_bytes()).is_err());
    }
}

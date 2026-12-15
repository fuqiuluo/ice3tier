//! 透明上网和代理出口共用的 IPv4 特殊地址范围。还需在节点检查覆盖网和本机地址。
use ipnet::Ipv4Net;
use std::net::Ipv4Addr;

const fn v4(a: u8, b: u8, c: u8, d: u8, prefix_len: u8) -> Ipv4Net {
    Ipv4Net::new_assert(Ipv4Addr::new(a, b, c, d), prefix_len)
}

/// 不放行的 IPv4 网段，以及它是什么。
const BLOCKED_V4: [(Ipv4Net, &str); 16] = [
    (v4(0, 0, 0, 0, 8), "「本网络」地址"),
    (v4(10, 0, 0, 0, 8), "私有地址"),
    (v4(100, 64, 0, 0, 10), "运营商级 NAT 地址"),
    (v4(127, 0, 0, 0, 8), "回环地址"),
    (v4(169, 254, 0, 0, 16), "链路本地地址"),
    (v4(172, 16, 0, 0, 12), "私有地址"),
    (v4(192, 0, 0, 0, 24), "协议保留地址"),
    (v4(192, 0, 2, 0, 24), "文档用地址"),
    (v4(192, 88, 99, 0, 24), "6to4 中继地址"),
    (v4(192, 168, 0, 0, 16), "私有地址"),
    (v4(198, 18, 0, 0, 15), "基准测试用地址"),
    (v4(198, 51, 100, 0, 24), "文档用地址"),
    (v4(203, 0, 113, 0, 24), "文档用地址"),
    (v4(224, 0, 0, 0, 4), "组播地址"),
    (v4(240, 0, 0, 0, 4), "保留地址"),
    // Azure 的平台服务地址。它是一个公网地址，只在云主机内部可达，作用和元数据地址一样。
    (v4(168, 63, 129, 16, 32), "云平台的元数据地址"),
];

#[must_use]
pub fn not_public(ip: Ipv4Addr) -> Option<&'static str> {
    BLOCKED_V4.iter().find(|(net, _)| net.contains(&ip)).map(|&(_, what)| what)
}

/// Linux 出口网卡名。只允许单个参数，排除回环及本程序的虚拟网卡。
#[must_use]
pub fn valid_interface(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 15
        && !matches!(name, "lo" | "." | "..")
        && !name.strip_prefix("i3t").is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

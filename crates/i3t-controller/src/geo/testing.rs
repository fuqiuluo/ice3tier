//! 测试用：现做一份很小的城市级地址库，和一个只会给几个文件的 HTTP 服务。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

use flate2::Compression;
use flate2::write::GzEncoder;
use ipnet::Ipv4Net;

/// 搜索树里一个节点的一边。
#[derive(Clone, Copy)]
enum Side {
    Empty,
    Node(usize),
    Data(usize),
}

/// 库里的一条：前缀、国家代码，和城市、纬度、经度（只到国家的库没有）。
pub(crate) type Record<'a> = (&'a str, &'a str, Option<(&'a str, f64, f64)>);

/// 按 MaxMind DB 的格式写一份只有几个 IPv4 前缀的库。前缀之间不能重叠。
pub(crate) fn city_database(kind: &str, built_at: u64, records: &[Record<'_>]) -> Vec<u8> {
    let mut tree = vec![[Side::Empty; 2]];
    let mut data = Vec::new();
    for (prefix, country, place) in records {
        let prefix: Ipv4Net = prefix.parse().unwrap();
        let bits = u32::from(prefix.network());
        let mut node = 0;
        for depth in 0..prefix.prefix_len() {
            let bit = usize::from(bits >> (31 - depth) & 1 == 1);
            if depth + 1 == prefix.prefix_len() {
                tree[node][bit] = Side::Data(data.len());
            } else if let Side::Node(next) = tree[node][bit] {
                node = next;
            } else {
                tree.push([Side::Empty; 2]);
                tree[node][bit] = Side::Node(tree.len() - 1);
                node = tree.len() - 1;
            }
        }
        map(&mut data, if place.is_some() { 3 } else { 1 });
        text(&mut data, "country");
        map(&mut data, 1);
        text(&mut data, "iso_code");
        text(&mut data, country);
        let Some((city, lat, lon)) = place else { continue };
        text(&mut data, "city");
        map(&mut data, 1);
        text(&mut data, "names");
        map(&mut data, 1);
        text(&mut data, "en");
        text(&mut data, city);
        text(&mut data, "location");
        map(&mut data, 2);
        text(&mut data, "latitude");
        double(&mut data, *lat);
        text(&mut data, "longitude");
        double(&mut data, *lon);
    }
    let count = tree.len();
    let mut out = Vec::new();
    for side in tree.iter().flatten() {
        let value = match side {
            Side::Empty => count,
            Side::Node(node) => *node,
            Side::Data(offset) => count + 16 + offset,
        };
        // 每边 24 位。
        out.extend_from_slice(&u32::try_from(value).unwrap().to_be_bytes()[1..]);
    }
    out.extend_from_slice(&[0; 16]);
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\xab\xcd\xefMaxMind.com");
    map(&mut out, 9);
    text(&mut out, "binary_format_major_version");
    number(&mut out, 5, 2);
    text(&mut out, "binary_format_minor_version");
    number(&mut out, 5, 0);
    text(&mut out, "build_epoch");
    number(&mut out, 9, built_at);
    text(&mut out, "database_type");
    text(&mut out, kind);
    text(&mut out, "description");
    map(&mut out, 0);
    text(&mut out, "ip_version");
    number(&mut out, 5, 4);
    text(&mut out, "languages");
    // 空的数组（扩展类型 11）。
    out.extend_from_slice(&[0, 4]);
    text(&mut out, "node_count");
    number(&mut out, 6, u64::try_from(count).unwrap());
    text(&mut out, "record_size");
    number(&mut out, 5, 24);
    out
}

fn map(out: &mut Vec<u8>, entries: u8) {
    out.push(7 << 5 | entries);
}

fn text(out: &mut Vec<u8>, value: &str) {
    // 测试里的字都短，用不到长度的扩展写法。
    let len = u8::try_from(value.len()).unwrap();
    assert!(len < 29, "{value} 太长");
    out.push(2 << 5 | len);
    out.extend_from_slice(value.as_bytes());
}

fn double(out: &mut Vec<u8>, value: f64) {
    out.push(3 << 5 | 8);
    out.extend_from_slice(&value.to_be_bytes());
}

/// 无符号整数：`kind` 是格式里的类型编号（5 是 16 位，6 是 32 位，9 是 64 位），写最少的几个字节。
fn number(out: &mut Vec<u8>, kind: u8, value: u64) {
    let bytes = value.to_be_bytes();
    let start = bytes.iter().position(|byte| *byte != 0).unwrap_or(bytes.len());
    let digits = &bytes[start..];
    let len = u8::try_from(digits.len()).unwrap();
    if kind <= 7 {
        out.push(kind << 5 | len);
    } else {
        out.extend_from_slice(&[len, kind - 7]);
    }
    out.extend_from_slice(digits);
}

/// 一个只会给几个文件的 HTTP 服务，别的路径都是 404。随测试进程结束。
pub(crate) struct Mirror {
    addr: SocketAddr,
}

impl Mirror {
    pub(crate) fn serve(files: impl IntoIterator<Item = (&'static str, Vec<u8>)>) -> Self {
        let files: BTreeMap<_, _> = files.into_iter().collect();
        Self::answer(move |path| files.get(path).cloned())
    }

    /// 不管问什么都给这一份。
    pub(crate) fn serve_any(content: Vec<u8>) -> Self {
        Self::answer(move |_| Some(content.clone()))
    }

    /// 不管问什么，这一份只给一半，然后不关连接、也不再给。
    pub(crate) fn stall(content: Vec<u8>) -> Self {
        let mut held = Vec::new();
        Self::listen(move |mut stream, _| {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", content.len());
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&content[..content.len() / 2]).unwrap();
            held.push(stream);
        })
    }

    fn answer(find: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static) -> Self {
        Self::listen(move |mut stream, path| {
            let (status, body) = find(path).map_or(("404 Not Found", Vec::new()), |body| ("200 OK", body));
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        })
    }

    /// 读完一个请求的头，把连接和问的路径交给 `reply`。
    fn listen(mut reply: impl FnMut(TcpStream, &str) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                // 把请求头读完再答，不然对方可能先看到连接被重置。
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                reply(stream, request.split(' ').nth(1).unwrap());
            }
        });
        Self { addr }
    }

    pub(crate) fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub(crate) fn gzip(content: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(content).unwrap();
        encoder.finish().unwrap()
    }
}

//! PF 父锚将全部子规则限定在一个测试地址。生产锚、默认路由和解析器均不参与。
use super::{ANCHOR, Guard, pf, run};
use crate::desktop::{
    CommandError, Machine, Plan, Policy, Program, Shell,
    probe::{LOCAL, TARGET},
};
use std::path::PathBuf;

/// 与生产的各段一样是网段路由，不能使用 Darwin 特殊处理的 HOST 路由。
const ROUTE: &str = "192.0.2.120/30";

struct Fixture(String);

impl Machine for Fixture {
    fn run(&mut self, program: Program, args: &[String], input: Option<&str>) -> Result<String, CommandError> {
        let mut args = args.to_vec();
        match program {
            Program::Pfctl if args[0] == "-a" => {
                assert_eq!(args[1], ANCHOR);
                args[1] = format!("{}/inside", self.0);
            }
            Program::Pfctl if args[0] == "-k" => {
                if args[1] != LOCAL.to_string() {
                    return Ok(String::new());
                }
                args.extend(["-k".into(), TARGET.to_string()]);
            }
            Program::Pfctl => {}
            // 公网的各段都换成同一条测试路由来查，查到了再把网段和掩码换回问的那一段。
            Program::Route if args[1] == "get" && args[3].contains('/') => {
                let asked = args[3].parse::<ipnet::Ipv4Net>().unwrap();
                let test = ROUTE.parse::<ipnet::Ipv4Net>().unwrap();
                args[3] = ROUTE.into();
                let text = Shell.run(program, &args, input)?;
                return Ok(text
                    .replace(&format!("destination: {}", test.network()), &format!("destination: {}", asked.network()))
                    .replace(&format!("mask: {}", test.netmask()), &format!("mask: {}", asked.netmask())));
            }
            Program::Route if args[1] == "get" => args[3] = TARGET.to_string(),
            Program::Route if args[1] == "add" => args[3] = ROUTE.into(),
            _ => panic!("unexpected command {program} {args:?}"),
        }
        Shell.run(program, &args, input)
    }
}

pub(in crate::desktop) struct Scope {
    guard: Guard,
    fixture: Fixture,
    root: PathBuf,
}

impl Scope {
    pub(in crate::desktop) fn new() -> Self {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("i3t-probe-{id}"));
        std::fs::create_dir(&root).unwrap();
        let mut guard = Guard::default();
        guard.init(&root);
        let name = format!("com.apple/000.ice3tier-test-{id}");
        let select = format!("anchor \"inside\" out inet to {TARGET}\n");
        run(&mut Shell, Program::Pfctl, &["-a", &name, "-f", "-"], Some(&select)).unwrap();
        Self { guard, fixture: Fixture(name), root }
    }
    pub(in crate::desktop) fn apply(&mut self, policy: &Policy) {
        self.guard.apply(&mut self.fixture, policy).unwrap();
        assert!(self.guard.check(&mut self.fixture).unwrap());
        assert!(self.guard.token(&mut self.fixture).unwrap().is_some(), "PF reference not found");
    }
    pub(in crate::desktop) fn diagnose(&self) {
        let stats = pf(&mut Shell, &["-a", &format!("{}/inside", self.fixture.0), "-vvsr"]);
        println!("probe PF stats: {stats:?}");
    }
    pub(in crate::desktop) fn route(&mut self, plan: &Plan) {
        self.guard.routes(&mut self.fixture, plan, None, &Policy::default()).unwrap();
        // 实际上联有默认路由。这里第一块 utun 只有自动生成的非作用域网段路由；
        // 当更精确的网段路由出现后，Darwin 可能无法再对该接口单独选路。
        let interfaces = if_addrs::get_if_addrs().unwrap();
        let local = &interfaces.iter().find(|i| i.ip() == LOCAL).unwrap().name;
        let get = |name: &str| {
            run(&mut Shell, Program::Route, &["-n", "get", "-inet", "-ifscope", name, &TARGET.to_string()], None)
                .ok()
                .and_then(|text| super::interface(&text).map(str::to_owned))
        };
        let physical = super::uplink(&mut Shell).unwrap();
        let name = &interfaces.iter().find(|i| i.index == Some(physical)).unwrap().name;
        println!("default interface {name}, scoped lookup {:?}; test interface {local}, scoped lookup {:?}", get(name), get(local));
        // 生产的上联就是这块网卡。目的地址已经由网卡路由接管，绑在上联上的套接字靠退回默认路由出去（#128）。
        assert_eq!(get(name).as_ref(), Some(name), "a socket bound to the uplink lost its route");
        if get(local).as_ref() != Some(local) {
            run(&mut Shell, Program::Route, &["-n", "add", "-net", "192.0.2.112/28", "-interface", local, "-ifscope", local], None)
                .unwrap();
            assert_eq!(get(local).as_ref(), Some(local), "missing scoped test uplink");
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let child = self.guard.remove(&mut self.fixture);
        let parent = pf(&mut Shell, &["-a", &self.fixture.0, "-F", "rules"]);
        let dir = std::fs::remove_dir(&self.root);
        for name in [self.fixture.0.clone(), format!("{}/inside", self.fixture.0)] {
            let rules = pf(&mut Shell, &["-a", &name, "-sr"]);
            println!("after cleanup {name}: {rules:?}");
        }
        if !std::thread::panicking() {
            child.unwrap();
            parent.unwrap();
            dir.unwrap();
        }
    }
}

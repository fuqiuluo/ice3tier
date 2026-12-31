//! 在 [`World`] 里跑的场景和随机事件序列。

use super::world::{A, B, Shape, World};
use super::*;

fn directs(world: &World) -> bool {
    [A, B].iter().all(|&id| matches!(world.nodes[&node(id)].history.last(), Some((_, RouteKey::Direct(_), _))))
}

#[test]
fn a_quiet_network_settles_on_the_direct_path_and_stays_there() {
    let mut world = World::new(1, Shape { max_hops: 2, hosted: true, lan: false });
    world.run(Duration::from_secs(120));
    assert!(directs(&world));
    assert!(world.settled() > Duration::from_secs(115), "直连一通就用，之后不再换");
}

/// 局域网直连丢三成的包，经 relay 一个不丢，还更快：照样不离开。
#[test]
fn a_lossy_lan_path_is_not_left_while_it_answers() {
    let mut world = World::new(1, Shape { max_hops: 1, hosted: false, lan: true });
    world.run(Duration::from_secs(20));
    assert!(world.nodes.values().all(|machine| machine.control.peers.values().all(|peer| peer.direct.is_lan_active())));
    for (from, to) in [(A, B), (B, A)] {
        world.link(node(from), node(to), |link| (link.loss, link.delay) = (30, 60 * MS));
    }
    // 连续几次保活都丢了时会短暂地退回中继，那是不通，不是嫌它丢包：每次都是超时引起的，检查在 `World` 里。
    world.run(Duration::from_secs(600));
    let causes = world.nodes.values().flat_map(|machine| &machine.history).map(|(_, _, cause)| cause);
    let quality = causes.filter(|cause| matches!(cause, RouteCause::AutoReliable { .. } | RouteCause::AutoFaster { .. })).count();
    assert_eq!(quality, 0);
    assert_eq!(world.reports, 0, "局域网直连不用成对复测");
}

/// 直连的去程丢三成。经自己的 relay 走的是同一段，经 relay 3 的后一段也丢三成，都只比直连慢一点。
/// 每条都要轮得到，直到找到不丢的（relay 4，或者对端后来改挂的 relay 5）。
#[test]
fn every_relay_gets_its_paired_check_until_the_clean_one_is_found() {
    for seed in 1..=4 {
        let mut world = World::new(seed, Shape { max_hops: 1, hosted: true, lan: false });
        for (from, to, delay) in
            [(A, B, 40), (B, A, 40), (A, 3, 21), (3, A, 21), (B, 3, 21), (3, B, 21), (A, 4, 22), (4, A, 22), (B, 4, 22), (4, B, 22)]
        {
            world.link(node(from), node(to), |link| link.delay = delay * MS);
        }
        world.run(Duration::from_secs(30));
        assert!(directs(&world));
        for from in [A, 3] {
            world.link(node(from), node(B), |link| link.loss = 30);
        }
        let clean = |world: &World| {
            let last = world.nodes[&node(A)].history.last();
            last.is_some_and(|(_, route, cause)| {
                matches!(route, RouteKey::Relay { path, .. } if path.first().get() >= 4) && matches!(cause, RouteCause::AutoReliable { .. })
            })
        };
        let start = world.now;
        while !clean(&world) {
            assert!(world.now < start + Duration::from_secs(600), "十分钟都没有找到不丢包的中继");
            world.run(Duration::from_secs(1));
        }
    }
}

/// 到什么时候为止的一件事，和到时候怎么恢复。
type Undo = (Instant, Box<dyn FnOnce(&mut World)>);

/// 随机挑一件事让它发生。需要恢复的，把恢复的办法放进 `undo`。
fn disturb(world: &mut World, undo: &mut Vec<Undo>) {
    let relay = World::relays()[world.rng.below(3) as usize];
    let id = node(A + world.rng.below(2));
    let peer = node(A + B - id.get());
    let hosts = [id, peer, relay];
    let from = hosts[world.rng.below(3) as usize];
    let to = if from == id { peer } else { id };
    let until = world.now + world.rng.secs(3, 90);
    let mut later = |back: Box<dyn FnOnce(&mut World)>| undo.push((until, back));
    match world.rng.below(16) {
        0 => world.restart_relay(relay),
        1 => {
            world.forwarding(relay, false);
            later(Box::new(move |world| world.forwarding(relay, true)));
        }
        2 => {
            world.power(relay, false);
            later(Box::new(move |world| world.power(relay, true)));
        }
        3 | 4 => {
            let loss = 5 + world.rng.below(40);
            world.link(from, to, |link| link.loss = loss);
            later(Box::new(move |world| world.link(from, to, |link| link.loss = 0)));
        }
        5 => {
            world.link(id, peer, |link| link.up = false);
            later(Box::new(move |world| world.link(id, peer, |link| link.up = true)));
        }
        6 => {
            let delay = MS * (5 + world.rng.below(200));
            let usual = if from.get().max(to.get()) <= 2 { 15 * MS } else { 20 * MS };
            for (from, to) in [(from, to), (to, from)] {
                world.link(from, to, |link| link.delay = delay);
                later(Box::new(move |world| world.link(from, to, |link| link.delay = usual)));
            }
        }
        7 => world.restart(id),
        8 => world.move_uplink(id),
        9 => {
            let to = if from == id { relay } else { from };
            world.refuse(id, to, true);
            later(Box::new(move |world| world.refuse(id, to, false)));
        }
        10 => {
            world.set_mode(id, RoutingMode::LowestCost);
            later(Box::new(move |world| world.set_mode(id, RoutingMode::DirectFirst)));
        }
        11 => {
            for (from, to) in [(id, relay), (relay, id)] {
                world.link(from, to, |link| link.up = false);
                later(Box::new(move |world| world.link(from, to, |link| link.up = true)));
            }
        }
        12 => {
            let state = if world.rng.below(3) == 0 { RelayState::Draining } else { RelayState::Overloaded };
            world.announce(relay, state);
            later(Box::new(move |world| world.announce(relay, RelayState::Serving)));
        }
        13 => {
            world.traffic(false);
            later(Box::new(|world| world.traffic(true)));
        }
        14 => {
            let relay = World::relays()[world.rng.below(3) as usize];
            world.link(relay, id, |link| link.up = false);
            later(Box::new(move |world| world.link(relay, id, |link| link.up = true)));
        }
        _ => {
            world.hide(relay, true);
            later(Box::new(move |world| world.hide(relay, false)));
        }
    }
}

/// 随机的一串事件：一路检查 [`World`] 里的性质，恢复正常之后双方都要回到直连并且停在那里。
fn shake(seed: u64) -> usize {
    let shape = Shape { max_hops: if seed.is_multiple_of(2) { 1 } else { 2 }, hosted: seed.is_multiple_of(3), lan: seed.is_multiple_of(5) };
    let mut world = World::new(seed, shape);
    let mut undo: Vec<Undo> = Vec::new();
    let calm = world.now + world.rng.secs(120, 300);
    let mut next = world.now + world.rng.secs(5, 40);
    while world.now < calm {
        while let Some(due) = undo.iter().position(|(at, _)| *at <= world.now) {
            undo.swap_remove(due).1(&mut world);
        }
        if world.now >= next {
            disturb(&mut world, &mut undo);
            next = world.now + world.rng.secs(1, 25);
        }
        world.tick();
    }
    world.heal();
    // 反复换路之后停留期最长八分钟，再加上回切要看的半分钟。
    let limit = world.now + crate::timing::MAX_DWELL + Duration::from_secs(120);
    while !directs(&world) || world.settled() < Duration::from_secs(60) {
        assert!(world.now < limit, "恢复之后没有都回到直连并且停在那里");
        world.run(Duration::from_secs(5));
    }
    let built = world.builds();
    world.run(Duration::from_secs(30));
    let built = world.builds() - built;
    // 每个节点六七个评估窗口；恢复之后对端上报的延迟还在变，每变一次也算一次。每 50 毫秒一次的话是 1200 次。
    assert!(built <= 100, "什么都没有发生，半分钟里重新枚举了 {built} 次候选");
    world.reports
}

/// 出错时会打印种子、事件和两个节点的情况。`I3T_SIM_COUNT=数量` 多跑一些，再加上 `I3T_SIM_SEED=种子` 就反复跑那一个：
/// 事件每次都一样，但随机数和哈希表的遍历顺序不受种子控制，差几毫秒的先后可能不同，不一定每次都出错。
#[test]
fn whatever_happens_routing_keeps_its_promises() {
    let number = |name| std::env::var(name).ok().and_then(|text| text.parse::<u64>().ok());
    let only = number("I3T_SIM_SEED");
    let asked = number("I3T_SIM_COUNT");
    let count = asked.unwrap_or(8);
    let next = std::sync::atomic::AtomicU64::new(1);
    let seeds = || std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)).filter(|&seed| seed <= count));
    let reports: usize = std::thread::scope(|scope| {
        // 和别的测试一起跑时只占一个线程：它们有的按真实时间等包，不能把核都占满。
        let threads = asked.map_or(1, |_| std::thread::available_parallelism().map_or(2, usize::from).min(8));
        let workers: Vec<_> =
            (0..threads).map(|_| scope.spawn(|| seeds().map(|seed| shake(only.unwrap_or(seed))).sum::<usize>())).collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).sum()
    });
    assert!(reports > 0, "一轮成对复测都没有做完，等于没有检查丢包统计");
}

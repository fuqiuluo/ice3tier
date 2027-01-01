//! 在 [`World`] 里跑的场景和随机事件序列。

use super::world::{A, B, Shape, World};
use super::*;

fn directs(world: &World) -> bool {
    [A, B].iter().all(|&id| matches!(world.nodes[&node(id)].history.last(), Some((_, RouteKey::Direct(_), _))))
}

#[test]
fn a_quiet_network_settles_on_the_direct_path_and_stays_there() {
    let mut world = World::new(1, Shape { max_hops: 2, hosted: true, lan: false, split: false });
    world.run(Duration::from_secs(120));
    assert!(directs(&world));
    assert!(world.settled() > Duration::from_secs(115), "直连一通就用，之后不再换");
}

/// 局域网直连丢三成的包，经 relay 一个不丢，还更快：照样不离开。
#[test]
fn a_lossy_lan_path_is_not_left_while_it_answers() {
    let mut world = World::new(1, Shape { max_hops: 1, hosted: false, lan: true, split: false });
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

/// 直连的去程丢四分之一。经自己的 relay 走的是同一段，经 relay 3 的后一段也一样丢，都只比直连慢一点。
/// 每条都要轮得到，直到找到不丢的（relay 4，或者对端后来改挂的 relay 5）。
#[test]
fn every_relay_gets_its_paired_check_until_the_clean_one_is_found() {
    for seed in 1..=4 {
        let mut world = World::new(seed, Shape { max_hops: 1, hosted: true, lan: false, split: false });
        for (from, to, delay) in
            [(A, B, 40), (B, A, 40), (A, 3, 21), (3, A, 21), (B, 3, 21), (3, B, 21), (A, 4, 22), (4, A, 22), (B, 4, 22), (4, B, 22)]
        {
            world.link(node(from), node(to), |link| link.delay = delay * MS);
        }
        world.run(Duration::from_secs(30));
        assert!(directs(&world));
        let clean = |world: &World| {
            let last = world.nodes[&node(A)].history.last();
            last.is_some_and(|(_, route, cause)| {
                matches!(route, RouteKey::Relay { path, .. } if path.first().get() >= 4) && matches!(cause, RouteCause::AutoReliable { .. })
            })
        };
        let start = world.now;
        while !clean(&world) {
            assert!(world.now < start + Duration::from_secs(600), "十分钟都没有找到不丢包的中继");
            flicker(&mut world, Duration::from_secs(1), 500 * MS, &[(A, B), (3, B)]);
        }
    }
}

/// 直连往返 240 ms，还一直丢一点包，所以总有成对复测可做。唯一的中继快得多，也丢一点，成对复测每次都说它不比直连可靠。
/// 它是因为快才该用的：成对复测不能让它的普通复核永远轮不到，也不能替它退避。
#[test]
fn a_much_faster_relay_is_taken_even_while_loss_checks_keep_running() {
    for seed in 1..=6 {
        let mut world = World::new(seed, Shape { max_hops: 1, hosted: false, lan: false, split: false });
        for relay in [4, 5] {
            world.hide(node(relay), true);
        }
        world.run(Duration::from_secs(20));
        assert!(directs(&world));
        for (from, to) in [(A, B), (B, A)] {
            world.link(node(from), node(to), |link| link.delay = 120 * MS);
        }
        world.link(node(3), node(B), |link| link.loss = 6);
        let limit = world.now + Duration::from_secs(300);
        while !matches!(world.nodes[&node(A)].history.last(), Some((_, RouteKey::Relay { .. }, RouteCause::AutoFaster { .. }))) {
            assert!(world.now < limit, "种子 {seed}：五分钟都没有换到明显更快的中继");
            flicker(&mut world, Duration::from_secs(1), 200 * MS, &[(A, B), (B, A)]);
        }
    }
}

/// 因为丢包离开直连之后，成对复测做不了了：对端换成了不支持的版本，或者帧根本到不了。直连好了照样要能回去。
#[test]
fn a_path_left_for_its_losses_is_taken_back_even_if_it_can_no_longer_be_rechecked() {
    for (seed, unsupported) in [(1, true), (2, true), (3, false), (4, false)] {
        let mut world = World::new(seed, Shape { max_hops: 1, hosted: false, lan: false, split: false });
        world.run(Duration::from_secs(20));
        let reliable = |world: &World| {
            matches!(world.nodes[&node(A)].history.last(), Some((_, RouteKey::Relay { .. }, RouteCause::AutoReliable { .. })))
        };
        while !reliable(&world) {
            assert!(world.elapsed() < 600., "直连一直丢包，却没有换到不丢的中继");
            patchy(&mut world, Duration::from_secs(1));
        }
        if unsupported {
            world.pairing(false);
        } else {
            world.mute(true);
        }
        for (from, to) in [(A, B), (B, A)] {
            world.link(node(from), node(to), |link| link.up = true);
        }
        let limit = world.now + Duration::from_secs(if unsupported { 120 } else { 600 });
        while !directs(&world) {
            assert!(world.now < limit, "直连早就不丢包了，却回不去：不支持复测={unsupported}");
            world.run(Duration::from_secs(1));
        }
    }
}

/// 推进 `time`，其间直连每 2 秒断半秒：每一轮成对复测都要丢掉它四分之一的样本，保活却不会连续丢三个。
fn patchy(world: &mut World, time: Duration) {
    flicker(world, time, 500 * MS, &[(A, B), (B, A)]);
}

/// 推进 `time`，其间 `links` 每 2 秒断 `off`。随机丢包总有连续丢掉三个保活的时候，那时换路是因为不通，不是因为丢包；
/// 要看丢包怎么处理的场景用这个。
fn flicker(world: &mut World, time: Duration, off: Duration, links: &[(u32, u32)]) {
    let until = world.now + time;
    while world.now < until {
        let up = (world.now - world.start).as_millis() % 2000 >= off.as_millis();
        for (from, to) in links.iter().map(|&(from, to)| (node(from), node(to))) {
            if world.up(from, to) != up {
                world.link(from, to, |link| link.up = up);
            }
        }
        world.tick();
    }
}

/// 直连从第 20 秒起一直丢包，推进到第一轮成对复测开始。之后经中继的那条路出事，这一轮的报告随后才到：它证明不了那条路还能走，
/// 换过去用的必须是之后才开始的一轮。[`World`] 在每次换路时核对。
fn until_compared(world: &mut World) {
    world.run(Duration::from_secs(20));
    while world.opened() == 0 {
        assert!(world.elapsed() < 120., "直连一直丢包，却没有开始成对复测");
        patchy(world, 50 * MS);
    }
}

/// 有没有哪个节点因为直连丢包换到了中继。
fn reliable(world: &World) -> bool {
    let to_relay = |step: &(Instant, RouteKey, RouteCause)| matches!(step.2, RouteCause::AutoReliable { .. });
    world.nodes.values().any(|machine| machine.history.iter().any(to_relay))
}

/// 中继在一轮成对复测快测完时不再转发：普通探测先超时，这一轮随后才测完，经中继的样本只丢了最后几个，仍然比直连好得多。
#[test]
fn a_relay_that_fails_while_it_is_compared_is_not_taken_on_the_result() {
    let mut compared = 0;
    for offset in (0..20).map(|step| Duration::from_secs(8) + step * 250 * MS) {
        let mut world = World::new(1, Shape { max_hops: 1, hosted: false, lan: false, split: false });
        let [only, others @ ..] = World::relays();
        others.into_iter().for_each(|relay| world.hide(relay, true));
        until_compared(&mut world);
        patchy(&mut world, offset);
        // 中继变得明显更快，所以成对复测的同时也有普通探测。它们什么时候发，每次都不一样。
        for (from, to) in [(A, B), (B, A)] {
            world.link(node(from), node(to), |link| link.delay = 100 * MS);
        }
        patchy(&mut world, Duration::from_millis(28_500) - offset);
        world.forwarding(only, false);
        compared += usize::from(world.sampled() > 50);
        patchy(&mut world, Duration::from_secs(65));
        assert!(!reliable(&world), "中继早就不转发了，却因为直连丢包换了过去");
    }
    assert!(compared > 0, "中继出事时没有哪一轮快要测完，等于没有检查");
}

/// 两个中继之间的骨干在一轮成对复测的中途断了一小会，节点得知它断过，随后又得知它恢复了。
#[test]
fn a_backbone_that_breaks_while_its_path_is_compared_starts_the_comparison_over() {
    for (offset, pause) in [(5, 300), (15, 900), (25, 2000), (29, 6000)] {
        let mut world = World::new(1, Shape { max_hops: 2, hosted: false, lan: false, split: true });
        until_compared(&mut world);
        patchy(&mut world, Duration::from_secs(offset));
        for up in [false, true] {
            for relay in [4, 5].map(node) {
                world.backbone([node(3), relay], up, true);
            }
            patchy(&mut world, pause * MS);
        }
        while !reliable(&world) {
            assert!(world.elapsed() < 600., "骨干早就恢复了，却一直没有换过去");
            patchy(&mut world, Duration::from_secs(1));
        }
    }
}

/// 经两个中继明显更快。先看没有事时什么时候换过去，再重来，让两个中继之间的骨干在那之前断一小会：以前证实的都不算了，
/// 要重新证实一遍才能换。
#[test]
fn a_backbone_break_takes_back_what_was_proved_before_it() {
    let faster = |world: &World| matches!(world.nodes[&node(A)].history.last(), Some((_, _, RouteCause::AutoFaster { .. })));
    let run = |broken: Option<Duration>| {
        let mut world = World::new(1, Shape { max_hops: 2, hosted: false, lan: false, split: true });
        world.run(Duration::from_secs(20));
        for (from, to) in [(A, B), (B, A)] {
            world.link(node(from), node(to), |link| link.delay = 150 * MS);
        }
        if let Some(at) = broken {
            while world.now < world.start + at {
                world.tick();
            }
            for up in [false, true] {
                for relay in [4, 5].map(node) {
                    world.backbone([node(3), relay], up, true);
                }
                world.run(200 * MS);
            }
        }
        while !faster(&world) {
            assert!(world.elapsed() < 300., "经中继明显更快，却一直没有换过去");
            world.tick();
        }
        world.now - world.start
    };
    let usual = run(None);
    for early in (1..20).map(|step| step * 300 * MS) {
        let taken = run(Some(usual - early));
        assert!(taken > usual, "骨干在 {early:?} 之前才断过，没有重新证实就换了过去");
    }
}

/// 应答在路上要走半秒多，本机的网卡却隔几秒就变一次：每次换网时都有各种探测还没有等到应答，它们随后都会到。
/// [`World`] 核对每一个这样的应答都不改变此刻读得到的测量。
#[test]
fn answers_to_probes_from_before_a_network_change_do_not_measure_the_new_network() {
    for (seed, hosted) in [(1, false), (2, true)] {
        let mut world = World::new(seed, Shape { max_hops: 2, hosted, lan: false, split: false });
        world.run(Duration::from_secs(20));
        for (from, to) in [(A, B), (B, A), (A, 3), (3, A), (B, 3), (3, B)] {
            world.link(node(from), node(to), |link| link.delay = 300 * MS);
        }
        world.link(node(A), node(B), |link| link.loss = 15);
        for _ in 0..150 {
            let id = node(A + world.rng.below(2));
            world.add_interface(id);
            let pause = world.rng.below(9000);
            world.run(pause * MS);
        }
        assert!(world.stale >= 50, "没有碰到多少换网之前的应答，等于没有检查：{}", world.stale);
    }
}

/// 到对端的去程断了，它在本机中继上的会话过一阵也没了。这时沿会话发的采样还有没得到应答的：不会再有结果了，不能一直留着。
#[test]
fn samples_in_flight_end_with_the_session_they_were_sent_on() {
    let mut world = World::new(1, Shape { max_hops: 1, hosted: true, lan: false, split: false });
    world.set_mode(node(A), RoutingMode::LowestCost);
    world.run(Duration::from_secs(20));
    let waiting = |world: &World| !world.nodes[&node(A)].control.peers[&node(B)].local.waits(world.now).is_empty();
    world.link(node(A), node(B), |link| link.up = false);
    world.run(Duration::from_secs(10));
    assert!(waiting(&world), "一直没有采样，等于没有检查");
    world.run(Duration::from_secs(60));
    assert!(!waiting(&world));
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
    match world.rng.below(22) {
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
            let usual = world.shape.usual(from, to).delay;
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
            let usual = world.shape.usual(id, relay).up;
            for (from, to) in [(id, relay), (relay, id)] {
                world.link(from, to, |link| link.up = false);
                later(Box::new(move |world| world.link(from, to, |link| link.up = usual)));
            }
        }
        12 => {
            let relay = if world.shape.hosted && world.rng.below(3) == 0 { node(A) } else { relay };
            let state = if world.rng.below(3) == 0 { RelayState::Draining } else { RelayState::Overloaded };
            world.announce(relay, state);
            later(Box::new(move |world| world.announce(relay, RelayState::Serving)));
        }
        13 => {
            world.traffic(false);
            later(Box::new(|world| world.traffic(true)));
        }
        14 => {
            let usual = world.shape.usual(relay, id).up;
            world.link(relay, id, |link| link.up = false);
            later(Box::new(move |world| world.link(relay, id, |link| link.up = usual)));
        }
        15 => {
            world.hide(relay, true);
            later(Box::new(move |world| world.hide(relay, false)));
        }
        16 => world.add_interface(id),
        17 => {
            world.mute(true);
            if world.rng.below(2) == 0 {
                later(Box::new(|world| world.mute(false)));
            }
        }
        18..=20 => {
            // 骨干可能只断一小会，不到一个评估窗口。
            let between = world.segment();
            let told = world.rng.below(2) == 0;
            world.backbone(between, false, told);
            let until = if world.rng.below(2) == 0 { world.now + world.rng.below(4000) * MS } else { until };
            undo.push((until, Box::new(move |world| world.backbone(between, true, told))));
        }
        _ => {
            world.pairing(false);
            // 有时候一直不恢复。
            if world.rng.below(2) == 0 {
                later(Box::new(|world| world.pairing(true)));
            }
        }
    }
}

/// 一切正常之后，最久多久两边都回到直连。换路后的停留最长八分钟；等的时候可能先换到更便宜的中继，又从头停留一次。
const RETURN: Duration = Duration::from_secs(2 * crate::timing::MAX_DWELL.as_secs() + 120);

/// 直连变得很慢，还可能一直丢一点包：经中继明显更快，两边最后都要换过去。之后一切复原，还要回得来。
fn improve(world: &mut World) {
    let loss = world.rng.below(3) * 4;
    let only = World::relays()[world.rng.below(3) as usize];
    for relay in World::relays() {
        world.hide(relay, relay != only);
    }
    for (from, to) in [(A, B), (B, A)] {
        world.link(node(from), node(to), |link| (link.loss, link.delay) = (loss, 120 * MS));
        world.link(only, node(to), |link| link.loss = loss / 2);
    }
    let relayed =
        |world: &World| world.nodes.values().all(|machine| matches!(machine.history.last(), Some((_, RouteKey::Relay { .. }, _))));
    // 一直在丢包，中途偶尔会连丢三个保活、退回去重新停留，所以比 `RETURN` 再多给一次。
    let limit = world.now + RETURN + crate::timing::MAX_DWELL;
    while !relayed(world) {
        assert!(world.now < limit, "中继 {only} 一直明显更快，却没有换过去");
        world.run(Duration::from_secs(5));
    }
    world.heal();
    let limit = world.now + RETURN;
    while !directs(world) {
        assert!(world.now < limit, "直连复原之后没有回去");
        world.run(Duration::from_secs(5));
    }
}

/// 随机的一串事件：一路检查 [`World`] 里的性质，恢复正常之后双方都要回到直连并且停在那里。
fn shake(seed: u64) -> usize {
    let split = seed % 4 == 3;
    let max_hops = if seed.is_multiple_of(2) { 1 } else { 2 };
    let shape = Shape { max_hops, hosted: seed.is_multiple_of(3), lan: seed.is_multiple_of(5) && !split, split };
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
    // 成对复测可能从此做不了，也要在这么久之内回去。
    let limit = world.now + RETURN;
    while !directs(&world) || world.settled() < Duration::from_secs(60) {
        assert!(world.now < limit, "恢复之后没有都回到直连并且停在那里");
        world.run(Duration::from_secs(5));
    }
    if !shape.lan && seed.is_multiple_of(4) {
        improve(&mut world);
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

//! 用户选择、持久化的保护范围和本轮实况分别管理。旧版 client 标记按全局阻断恢复。
//! 切换时先记下两份范围。config.toml 的原子替换是提交点，断电后比较目标即可确定方向。
use super::{ClientLock, ExitLock, Obstacle, Phase, Platform, Protection, Shell, System, client, client_lock, exit_lock, selectable};
use crate::config::{Change, Config, ExitMode, Network};
use crate::state::{StateDir, ensure_not_reparse_or_symlink, replace_config_file};
use anyhow::{Context, ensure};
use i3t_model::Netmap;
use i3t_model::control::ExitProblem;
use i3t_proto::NodeId;
use i3t_vnet::ExitScope;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    gateway: NodeId,
    mode: ExitMode,
    allow_lan: bool,
}

impl Choice {
    fn of(network: Network) -> Option<Self> {
        Some(Self { gateway: network.exit_node?, mode: network.exit_mode, allow_lan: network.exit_allow_lan })
    }

    fn changes(&self) -> [Change; 3] {
        [Change::ExitNode(Some(self.gateway)), Change::ExitMode(self.mode), Change::ExitAllowLan(self.allow_lan)]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    choice: Choice,
    controller: Option<String>,
    node: NodeId,
    scope: ExitScope,
}

impl Selection {
    fn new(state: &StateDir, choice: Choice, map: &Netmap) -> anyhow::Result<Self> {
        let id = choice.gateway;
        let subnets_only = choice.mode == ExitMode::Subnets;
        let scope = ExitScope {
            subnets_only,
            allow_lan: subnets_only || choice.allow_lan,
            subnets: map.exit_subnets(id).to_vec(),
            domains: map.exit_domains(id).to_vec(),
        };
        ensure!(scope.subnets.iter().all(|s| i3t_model::netmap::valid_company_subnet(*s, map.network.cidr)), "invalid company subnet");
        Ok(Self { choice, node: map.me.id, controller: state.controller()?.map(|c| c.key.to_string()), scope })
    }

    fn same_network(&self, other: &Self) -> bool {
        self.node == other.node && self.controller == other.controller
    }
}

fn union(old: &ExitScope, target: &ExitScope) -> ExitScope {
    let mut result = target.clone();
    result.subnets_only &= old.subnets_only;
    result.allow_lan &= old.allow_lan;
    for subnet in &old.subnets {
        if !result.subnets.contains(subnet) {
            result.subnets.push(*subnet);
        }
    }
    for domain in &old.domains {
        if !result.domains.contains(domain) {
            result.domains.push(domain.clone());
        }
    }
    result
}

/// 只在切换还没提交时使用。没有这一项的旧记录都是本机发起的切换。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OnRetry {
    /// 本机接管出口：提交切换的同时收回 controller 的许可。
    WithdrawControl,
    /// controller 的要求可能已过时。保留本机已提交的选择，等在线后重新判断。
    KeepCurrent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    /// 首次开启在配置提交前不动系统。重选相同网关时，选择值相同，须另记范围确认的提交点。
    #[serde(default)]
    initial: bool,
    #[serde(default)]
    confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    on_retry: Option<OnRetry>,
    target: Selection,
    previous: Option<Selection>,
}

impl Record {
    fn committed(target: Selection) -> Self {
        Self { target, previous: None, initial: false, confirmed: true, on_retry: None }
    }

    fn save(&self, root: &Path) -> anyhow::Result<()> {
        replace_config_file(&root.join("internet.active"), &serde_json::to_vec(self)?)?;
        Ok(())
    }

    fn scope(&self) -> ExitScope {
        match &self.previous {
            Some(old) => union(&old.scope, &self.target.scope),
            None => self.target.scope.clone(),
        }
    }

    fn phase(&self, choice: Option<&Choice>) -> Phase {
        if self.initial && choice.is_none() {
            return Phase::Off;
        }
        if !self.confirmed && self.previous.as_ref().is_some_and(|old| Some(&old.choice) == choice) {
            return Phase::Preparing;
        }
        if choice == Some(&self.target.choice) {
            if self.previous.is_some() { Phase::Finishing } else { Phase::Arming }
        } else {
            Phase::Review
        }
    }
}

fn record(root: &Path) -> anyhow::Result<Option<Record>> {
    let path = root.join("internet.active");
    ensure_not_reparse_or_symlink(&path)?;
    match fs::read(path) {
        Ok(data) if data == b"client" || data == b"server" || data == b"releasing" => Ok(None),
        Ok(data) => {
            let r: Record = serde_json::from_slice(&data).context("unreadable exit recovery record")?;
            ensure!(!r.initial || (!r.confirmed && r.previous.is_none()), "contradictory exit recovery record");
            for s in std::iter::once(&r.target).chain(&r.previous) {
                ensure!(
                    s.same_network(&r.target)
                        && s.scope.subnets_only == (s.choice.mode == ExitMode::Subnets)
                        && s.scope.allow_lan == (s.scope.subnets_only || s.choice.allow_lan)
                        && s.scope
                            .subnets
                            .iter()
                            .all(|n| n.network().is_private() && n.broadcast().is_private() && n.addr() == n.network()),
                    "inconsistent exit recovery record"
                );
            }
            Ok(Some(r))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl ClientLock {
    fn claim(&mut self) -> anyhow::Result<()> {
        if self.owner.is_none() {
            self.owner = Some(super::ownership::acquire().context("another Core may be managing this host's network")?);
        }
        Ok(())
    }

    /// 待核查：范围核实不了，所以按最宽的装（[`ExitScope::default`]，全局阻断、不放行局域网），不转发，不收窄，
    /// 只有管理员恢复才放开。重启之后系统里什么规则都没有，这里照样装：记录坏了不等于同意直出。
    fn review<T>(&mut self, root: &Path, message: &str) -> anyhow::Result<T> {
        let installed = self.install(root, ExitScope::default(), Phase::Review);
        // 主机的网络归别的 Core 管时装不了，阶段照样记下：这个 Core 不能接着转发或者解锁。
        self.phase = Phase::Review;
        self.tunnel = None;
        self.failure = Some(installed.map_or_else(|error| format!("{message}: {error:#}"), |()| message.to_owned()));
        anyhow::bail!("{message}")
    }

    fn install(&mut self, root: &Path, scope: ExitScope, phase: Phase) -> anyhow::Result<()> {
        self.claim()?;
        self.generation = self.generation.wrapping_add(1);
        self.phase = phase;
        client::set_scope(&scope);
        self.scope = Some(scope);
        // 切换期间旧 TUN 还存在。保留它的归属证据，但立即停止旧引擎收发。
        let result = if let Some(tunnel) = self.tunnel.take() {
            tunnel.ready.set(false);
            self.retiring = Some(tunnel.plan.clone());
            client::protect(&mut Shell, self.retiring.as_ref()).and_then(|()| client::permit(&mut Shell, None))
        } else if self.retiring.is_some() {
            client::protect(&mut Shell, self.retiring.as_ref()).and_then(|()| client::permit(&mut Shell, None))
        } else {
            self.engage(&mut System, root)
        };
        self.verified = result.is_ok();
        self.failure = result.as_ref().err().map(ToString::to_string);
        result?;
        Ok(())
    }
}

/// 提交之前再次从 Core 读最新策略，避免在安装规则期间撤权或改变范围。
pub(crate) fn select_client(
    state: &StateDir,
    network: Network,
    updated: &str,
    automatic: bool,
    latest: impl Fn() -> anyhow::Result<Option<Netmap>>,
) -> anyhow::Result<()> {
    let root = state.path();
    let mut lock = client_lock();
    let selected = Choice::of(network).context("missing exit selection")?;
    let path = state.config_path();
    let configured = Config::load(&path)?.network;
    ensure!(!automatic || (configured.exit_control && network.exit_control), "exit control is no longer enabled");
    let current = Choice::of(configured);
    let candidate = || -> anyhow::Result<Selection> {
        let map = latest()?.context("missing exit authorization")?;
        ensure!(
            network.exit_node.is_some() && (current.is_some() || map.me.exit.as_ref().is_none_or(|e| e.internet_interface.is_none())),
            Obstacle::new(ExitProblem::IsGateway, "disable this node's gateway before selecting an exit")
        );
        selectable(&map, selected.gateway, configured.exit_node)?;
        let target = Selection::new(state, selected.clone(), &map)?;
        ensure!(
            !target.scope.subnets_only || !target.scope.subnets.is_empty() || !target.scope.domains.is_empty(),
            Obstacle::new(ExitProblem::NoSubnets, "no company subnets or domains configured")
        );
        Ok(target)
    };
    let target = candidate()?;
    let existing = record(root)?;
    ensure!(exit_lock(root) != Some(ExitLock::Releasing), Obstacle::new(ExitProblem::Releasing, "exit cleanup is in progress"));
    ensure!(lock.phase != Phase::Review, Obstacle::new(ExitProblem::Review, "check the exit recovery record first"));
    if let Some(r) = &existing {
        ensure!(r.target.same_network(&target), "network identity changed");
        let phase = r.phase(current.as_ref());
        ensure!(phase != Phase::Review, "inconsistent exit selection");
        // 未提交的代选可以由新的选择替代。本机待提交的选择不能被代选覆盖，即使碰巧选了同一个网关。
        ensure!(
            r.previous.is_none()
                || (phase == Phase::Preparing && r.on_retry == Some(OnRetry::KeepCurrent))
                || (!automatic && r.target.choice == selected),
            Obstacle::new(ExitProblem::Switching, "a different switch is in progress")
        );
    } else {
        ensure!(exit_lock(root).is_none(), "previous protection requires verification");
        ensure!(!root.join("internet.active").try_exists()?, "stop the gateway before selecting an exit");
    }
    if existing.is_none() {
        client::preflight(&mut Shell)?;
    }
    lock.claim()?;
    let previous = existing.and_then(|r| r.previous.or(Some(r.target)));
    let switching = previous.is_some();
    let on_retry = if !switching {
        None
    } else if automatic {
        Some(OnRetry::KeepCurrent)
    } else if configured.exit_control && !network.exit_control {
        Some(OnRetry::WithdrawControl)
    } else {
        None
    };
    let mut r = Record { target, previous, initial: !switching, confirmed: false, on_retry };
    r.save(root)?;
    if switching {
        lock.install(root, r.scope(), Phase::Preparing)?;
    }
    // 预检和安装可能很慢。初选尚未碰系统，失败时把临时记录一起撤掉。切换时旧范围仍要保护。
    let abandon = |lock: &mut ClientLock| -> anyhow::Result<()> {
        if !switching {
            fs::remove_file(root.join("internet.active"))?;
            lock.owner = None;
        }
        Ok(())
    };
    if switching || automatic {
        let check = candidate().and_then(|now| {
            ensure!(now == r.target, "exit authorization or policy changed during switch");
            Ok(())
        });
        if let Err(error) = check {
            abandon(&mut lock)?;
            return Err(error);
        }
    }
    if let Err(error) = replace_config_file(&path, updated.as_bytes()) {
        // 改名成功后目录同步仍可能失败。重选同一网关时必须核对整份配置，尤其是收回许可有没有写进去。
        match Config::load(&path) {
            Ok(config) if config.network == network => {}
            Ok(config) if config.network == configured => {
                abandon(&mut lock)?;
                return Err(error.into());
            }
            _ => return lock.review(root, "unknown result of saving exit selection"),
        }
    }
    r.initial = false;
    r.confirmed = true;
    r.on_retry = None;
    if !switching {
        if let Err(error) = lock.install(root, r.scope(), Phase::Arming) {
            // 选择已提交。仍须重建节点，避免旧的 Off 实例在修复阻断后一直没有客户端引擎。
            tracing::error!(%error, "已记住公司出口选择，保护尚未就绪");
            return Ok(());
        }
    } else {
        if let Err(error) = r.save(root) {
            if current.as_ref() == Some(&selected) {
                return Err(error);
            }
            tracing::error!(%error, "已提交切换，将按配置恢复收尾");
        }
        lock.phase = Phase::Finishing;
        // 旧 TUN 由 Core 停止。之后才放开旧范围，避免旧的专用路由仍被使用。
        if lock.retiring.is_some() {
            return Ok(());
        }
        if let Err(error) = lock.install(root, r.target.scope.clone(), Phase::Finishing) {
            tracing::error!(%error, "切换收尾将继续重试");
            return Ok(());
        }
        r.previous = None;
    }
    if let Err(error) = r.save(root) {
        tracing::error!(%error, "选择已提交，等待重试写入恢复记录");
    }
    lock.phase = Phase::Arming;
    Ok(())
}

/// 管理员更新只能自动扩大保护范围。缩小由用户再次明确选择或关闭。
pub(super) fn refresh(state: &StateDir, network: Network, map: &Netmap) -> anyhow::Result<u64> {
    let mut lock = client_lock();
    let root = state.path();
    let choice = Choice::of(network).context("missing exit selection")?;
    ensure!(
        exit_lock(root) == Some(ExitLock::Engaged) && Choice::of(Config::load(&state.config_path())?.network).as_ref() == Some(&choice),
        "stale exit selection"
    );
    ensure!(lock.phase != Phase::Review, "unverified exit state");
    let mut target = Selection::new(state, choice.clone(), map)?;
    if let Some(r) = record(root)? {
        if !r.target.same_network(&target) {
            return lock.review(root, "network identity changed");
        }
        ensure!(r.target.choice == choice && r.phase(Some(&choice)) != Phase::Preparing, "exit switch not committed");
        target.scope = union(&r.target.scope, &target.scope);
    } else {
        ensure!(
            !target.scope.subnets_only || !target.scope.subnets.is_empty() || !target.scope.domains.is_empty(),
            "unknown company scope"
        );
    }
    let r = Record::committed(target);
    r.save(root)?;
    lock.install(root, r.target.scope, Phase::Arming)?;
    Ok(lock.generation)
}

/// 启动恢复。系统启动前任务不提交未核实的切换，Core 拿到可信策略后才继续。
///
/// # Errors
/// 记录无法核实，或系统拒绝安装、清理规则。
pub fn restore_client(state: &StateDir) -> anyhow::Result<()> {
    let mut lock = client_lock();
    let root = state.path();
    match exit_lock(root) {
        Some(ExitLock::Releasing) => {
            lock.claim()?;
            return lock.resume_release(&mut System, root);
        }
        None => {
            if !Config::load(&state.config_path()).is_ok_and(|c| c.network.exit_node.is_some()) {
                if fs::read(root.join("internet.active")).is_ok_and(|s| s == b"server") {
                    return lock.close_gateway(root);
                }
                if !root.join("internet.active").try_exists()? && client::residual(&mut Shell).unwrap_or(false) {
                    lock.claim()?;
                    replace_config_file(&root.join("internet.active"), b"review")?;
                    return lock.review(root, "unclaimed exit protection, use network recover");
                }
                return Ok(());
            }
            lock.claim()?;
            if root.join("internet.active").try_exists()? {
                #[cfg(target_os = "linux")]
                i3t_vnet::gateway::disable(&mut Shell, None)?;
            }
            replace_config_file(&root.join("internet.active"), b"client")?;
        }
        Some(ExitLock::Engaged) => lock.claim()?,
    }
    // 走到这里，标记表示上锁。每一种判定都装阻断（除了系统从没动过的那一种），核实不了的按最宽的装。
    let choice = Config::load(&state.config_path()).map(|config| Choice::of(config.network));
    let controller = state.controller().map(|controller| controller.map(|c| c.key.to_string()));
    match Restore::judge(record(root), choice, controller) {
        Restore::Uncommitted => {
            fs::remove_file(root.join("internet.active"))?;
            lock.owner = None;
            Ok(())
        }
        Restore::Legacy => lock.install(root, ExitScope::default(), Phase::Arming),
        Restore::Resume(r, phase) => {
            lock.install(root, r.scope(), phase)?;
            if phase == Phase::Finishing {
                lock.install(root, r.target.scope.clone(), Phase::Finishing)?;
                Record::committed(r.target).save(root)?;
                lock.phase = Phase::Arming;
            }
            Ok(())
        }
        Restore::Unconfirmed(r, error) => {
            lock.install(root, r.scope(), Phase::Arming)?;
            lock.failure = Some(error.clone());
            anyhow::bail!(error)
        }
        Restore::Review(message) => lock.review(root, &message),
    }
}

/// 冷启动时标记表示上锁：装多宽，进哪个阶段。先得出判定，[`restore_client`] 再按它安装，判定里没有"什么都不装就返回"这一项。
#[derive(Debug, PartialEq, Eq)]
enum Restore {
    /// 首次选择还没提交，系统没动过：删掉记录，保留原来的网络。
    Uncommitted,
    /// 旧版的标记，没有范围记录：按最宽的装。
    Legacy,
    /// 记录、配置和控制器身份对得上：按记录恢复。
    Resume(Record, Phase),
    /// 记录和配置对得上，控制器身份这次没读出来：按记录的范围装，报错，等下次。
    Unconfirmed(Record, String),
    /// 核实不了：按最宽的装，等管理员（[`ClientLock::review`]）。
    Review(String),
}

impl Restore {
    fn judge(
        record: anyhow::Result<Option<Record>>,
        choice: anyhow::Result<Option<Choice>>,
        controller: anyhow::Result<Option<String>>,
    ) -> Self {
        let record = match record {
            Ok(Some(record)) => record,
            Ok(None) => return Self::Legacy,
            Err(error) => return Self::Review(format!("{error:#}")),
        };
        let Ok(choice) = choice else { return Self::Review("unable to verify exit configuration".to_owned()) };
        match record.phase(choice.as_ref()) {
            Phase::Off => Self::Uncommitted,
            Phase::Review => Self::Review("exit selection and recovery record disagree".to_owned()),
            phase => match controller {
                Ok(controller) if controller == record.target.controller => Self::Resume(record, phase),
                Ok(_) => Self::Review("controller identity changed".to_owned()),
                Err(error) => Self::Unconfirmed(record, format!("{error:#}")),
            },
        }
    }
}

pub(crate) fn resume_switch(state: &StateDir, latest: impl Fn() -> anyhow::Result<Option<Netmap>>) -> anyhow::Result<()> {
    let Some(r) = record(state.path())? else { return Ok(()) };
    let path = state.config_path();
    let current = Choice::of(Config::load(&path)?.network);
    if r.phase(current.as_ref()) == Phase::Preparing {
        if r.on_retry == Some(OnRetry::KeepCurrent) {
            // 不能用本机缓存确认代选。保留已提交的出口，等待 Core 收到 controller 确认的选择。
            let mut lock = client_lock();
            ensure!(lock.phase != Phase::Review, "check the exit recovery record first");
            let previous = r.previous.context("missing previous exit selection")?;
            let controller = state.controller()?.map(|c| c.key.to_string());
            ensure!(controller == previous.controller, "controller identity changed");
            lock.install(state.path(), previous.scope.clone(), Phase::Preparing)?;
            Record::committed(previous).save(state.path())?;
            lock.phase = Phase::Arming;
            return Ok(());
        }
        let mut changes = r.target.choice.changes().to_vec();
        if r.on_retry == Some(OnRetry::WithdrawControl) {
            changes.push(Change::ExitControl(false));
        }
        let updated = Config::edited(&path, &changes)?;
        select_client(state, Config::parse(&updated)?.network, &updated, false, latest)?;
    }
    Ok(())
}

pub(crate) fn begin_release(
    state: &StateDir,
    updated: &str,
    automatic: bool,
    verify: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut lock = client_lock();
    let root = state.path();
    ensure!(
        lock.phase != Phase::Review,
        Obstacle::new(ExitProblem::Review, "stop Core and use i3t network recover to resolve ambiguous protection")
    );
    let locked = exit_lock(root).is_some();
    if locked {
        lock.claim()?;
        let pending = record(root)?;
        ensure!(
            !automatic || pending.is_none_or(|r| r.previous.is_none() || r.on_retry == Some(OnRetry::KeepCurrent)),
            Obstacle::new(ExitProblem::Switching, "a different switch is in progress")
        );
    }
    verify()?;
    if locked {
        replace_config_file(&root.join("internet.active"), b"releasing")?;
        lock.tunnel = None;
        lock.state = Protection::Releasing(root.to_owned());
    }
    replace_config_file(&state.config_path(), updated.as_bytes())?;
    Ok(())
}

pub(crate) fn prepare_internet(state: &StateDir, network: Network, serving: bool, map: &Netmap) -> anyhow::Result<()> {
    let root = state.path();
    let marker = root.join("internet.active");
    ensure_not_reparse_or_symlink(&marker)?;
    if network.exit_node.is_some() {
        ensure!(!serving, "disable gateway before selecting an exit");
        if exit_lock(root).is_none() {
            restore_client(state)?;
        }
        if matches!(client_lock().phase, Phase::Review | Phase::Preparing) {
            return Ok(());
        }
        return refresh(state, network, map).map(|_| ());
    }
    let mut lock = client_lock();
    if let Some(stage) = exit_lock(root) {
        if stage == ExitLock::Releasing {
            lock.claim()?;
            lock.resume_release(&mut System, root)?;
        } else {
            ensure!(!serving, "disable client protection before serving as gateway");
            return Ok(());
        }
    }
    if marker.try_exists()? {
        lock.close_gateway(root)?;
    }
    Ok(())
}

impl ClientLock {
    /// 关闭失败时保留主机管理权和待清理目录。巡检与下一次申请网关角色共用这个入口。
    pub(super) fn close_gateway(&mut self, root: &Path) -> anyhow::Result<()> {
        let marker = root.join("internet.active");
        ensure_not_reparse_or_symlink(&marker)?;
        ensure!(matches!(self.state, Protection::Off) && fs::read(&marker)? == b"server", "unrecognized gateway marker");
        self.gateway_cleanup = Some(root.to_owned());
        *super::GATEWAY.lock().expect("gateway status") = super::GatewayStatus { phase: "cleaning", ..Default::default() };
        self.claim()?;
        #[cfg(target_os = "linux")]
        i3t_vnet::gateway::disable(&mut Shell, None)?;
        fs::remove_file(marker)?;
        self.owner = None;
        self.gateway_cleanup = None;
        *super::GATEWAY.lock().expect("gateway status") = super::GatewayStatus { phase: "off", ..Default::default() };
        Ok(())
    }

    pub(super) fn retry_gateway_cleanup(&mut self) -> anyhow::Result<()> {
        if let Some(root) = self.gateway_cleanup.clone() {
            self.close_gateway(&root)?;
        }
        Ok(())
    }
}

/// 只有实际接管系统转发的网关才写 server。仅上报候选网卡不会占用客户端角色。
pub(super) fn claim_gateway(root: &Path) -> anyhow::Result<()> {
    let mut lock = client_lock();
    let marker = root.join("internet.active");
    ensure_not_reparse_or_symlink(&marker)?;
    lock.retry_gateway_cleanup()?;
    ensure!(matches!(lock.state, Protection::Off) && exit_lock(root).is_none(), "client protection is active");
    ensure!(!marker.try_exists()?, "unfinished gateway cleanup");
    lock.claim()?;
    if let Err(error) = replace_config_file(&marker, b"server") {
        if fs::read(&marker).is_ok_and(|s| s == b"server") {
            lock.gateway_cleanup = Some(root.to_owned());
        } else {
            lock.owner = None;
        }
        return Err(error.into());
    }
    Ok(())
}

/// 显式离线恢复与 Core 互斥。调用者负责确认管理员身份和用户的退出意图。
///
/// # Errors
/// 仍有 Core 在运行，无法确认资源归属或清理未完成。
pub fn recover(state: &StateDir) -> anyhow::Result<()> {
    let _lease = state.network_lease()?;
    let _system = super::ownership::acquire().context("another Core may be managing this host's network")?;
    let root = state.path();
    let mut lock = client_lock();
    let marker = root.join("internet.active");
    ensure_not_reparse_or_symlink(&marker)?;
    ensure!(!fs::read(&marker).is_ok_and(|s| s == b"server"), "gateway cleanup must complete first");
    let path = state.config_path();
    let cleanup = exit_lock(root).is_some() || client::residual(&mut Shell)? || Config::load(&path)?.network.exit_node.is_some();
    if cleanup {
        replace_config_file(&marker, b"releasing")?;
    }
    // 即使本机没选出口，也可能允许 controller 下次上线后选择。写不进配置也先解除阻断，最后再报。
    let withdrawn = Config::load(&path)
        .and_then(|config| if config.network.exit_control { Config::set(&path, Change::ExitControl(false)) } else { Ok(()) });
    if cleanup {
        lock.resume_release(&mut System, root)?;
    } else if Platform::CURRENT == Platform::Windows {
        lock.release(&mut System, root, Platform::CURRENT)?;
    }
    withdrawn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(id: u32, mode: ExitMode, lan: bool, subnet: &str, domain: &str) -> Selection {
        Selection {
            choice: Choice { gateway: NodeId::new(id).unwrap(), mode, allow_lan: lan },
            controller: Some("controller".to_owned()),
            node: NodeId::new(1).unwrap(),
            scope: ExitScope {
                subnets_only: mode == ExitMode::Subnets,
                allow_lan: mode == ExitMode::Subnets || lan,
                subnets: vec![subnet.parse().unwrap()],
                domains: vec![domain.to_owned()],
            },
        }
    }

    #[test]
    fn cold_start_distinguishes_uncommitted_selection_preparation_and_finishing() {
        let dir = tempfile::tempdir().unwrap();
        let previous = selection(2, ExitMode::Full, false, "10.1.0.0/16", "sh.example");
        let target = selection(3, ExitMode::Subnets, true, "10.2.0.0/16", "bj.example");
        let mut r = Record { target: target.clone(), initial: true, confirmed: false, previous: None, on_retry: None };
        r.save(dir.path()).unwrap();
        let text = fs::read_to_string(dir.path().join("internet.active")).unwrap();
        assert!(!text.contains("on_retry"), "没有待重试的就不写，和以前的记录一样：{text}");
        let saved = record(dir.path()).unwrap().unwrap();
        assert_eq!(saved.phase(None), Phase::Off);
        assert_eq!(saved.phase(Some(&target.choice)), Phase::Arming);
        r.initial = false;
        r.previous = Some(previous.clone());
        r.save(dir.path()).unwrap();
        let saved = record(dir.path()).unwrap().unwrap();
        assert_eq!(saved.phase(Some(&previous.choice)), Phase::Preparing);
        assert_eq!(saved.phase(Some(&target.choice)), Phase::Finishing);
        assert_eq!(saved.phase(None), Phase::Review);
        let stricter = saved.scope();
        assert!(!stricter.subnets_only && !stricter.allow_lan);
        assert_eq!(stricter.subnets.len(), 2);
        assert_eq!(stricter.domains.len(), 2);
        assert_eq!(union(&stricter, &stricter), stricter);
        r.confirmed = true;
        assert_eq!(r.phase(Some(&previous.choice)), Phase::Review);
        r.previous = None;
        assert_eq!(r.scope(), target.scope);
    }

    #[test]
    fn reselecting_the_same_gateway_does_not_commit_a_range_reduction_early() {
        let old = selection(2, ExitMode::Subnets, true, "192.168.1.0/24", "old.example");
        let target = selection(2, ExitMode::Subnets, true, "192.168.2.0/24", "new.example");
        let mut r = Record { target, previous: Some(old.clone()), initial: false, confirmed: false, on_retry: None };
        assert_eq!(r.phase(Some(&old.choice)), Phase::Preparing);
        assert!(r.scope().domains.contains(&"old.example".to_owned()));
        r.confirmed = true;
        assert_eq!(r.phase(Some(&old.choice)), Phase::Finishing);
    }

    #[test]
    fn invalid_or_cross_network_records_are_not_implicitly_released() {
        let dir = tempfile::tempdir().unwrap();
        let mut old = selection(2, ExitMode::Full, true, "10.1.0.0/16", "sh.example");
        let target = selection(3, ExitMode::Full, true, "10.2.0.0/16", "bj.example");
        Record { target: target.clone(), previous: Some(old.clone()), initial: true, confirmed: false, on_retry: None }
            .save(dir.path())
            .unwrap();
        assert!(record(dir.path()).is_err());
        old.controller = Some("other".to_owned());
        Record { target, previous: Some(old), initial: false, confirmed: false, on_retry: None }.save(dir.path()).unwrap();
        assert!(record(dir.path()).is_err());
        fs::write(dir.path().join("internet.active"), b"{").unwrap();
        assert!(record(dir.path()).is_err());
        assert_eq!(exit_lock(dir.path()), Some(ExitLock::Engaged));
    }

    /// 标记表示上锁时，冷启动的每一种判定都要装阻断。只有"首次选择没提交"不装：那时系统从没动过。
    /// 核实不了的（记录坏了、配置读不出来、和配置对不上、换了控制器）一律待核查，不能当成没有保护要恢复。
    #[test]
    fn every_cold_start_verdict_installs_protection_unless_nothing_was_ever_committed() {
        let target = selection(3, ExitMode::Subnets, true, "10.2.0.0/16", "bj.example");
        let previous = selection(2, ExitMode::Full, false, "10.1.0.0/16", "sh.example");
        let armed = Record { target: target.clone(), previous: None, initial: false, confirmed: true, on_retry: None };
        let switching =
            Record { target: target.clone(), previous: Some(previous.clone()), initial: false, confirmed: false, on_retry: None };
        let fresh = Record { target: target.clone(), previous: None, initial: true, confirmed: false, on_retry: None };
        let controller = || Ok(Some("controller".to_owned()));
        let chosen = |selection: &Selection| Ok(Some(selection.choice.clone()));
        fn broken<T>() -> anyhow::Result<T> {
            Err(anyhow::anyhow!("unreadable"))
        }
        let review = |verdict: Restore| matches!(verdict, Restore::Review(_));

        assert_eq!(Restore::judge(Ok(Some(armed.clone())), chosen(&target), controller()), Restore::Resume(armed.clone(), Phase::Arming));
        assert_eq!(
            Restore::judge(Ok(Some(switching.clone())), chosen(&previous), controller()),
            Restore::Resume(switching.clone(), Phase::Preparing)
        );
        assert_eq!(
            Restore::judge(Ok(Some(switching.clone())), chosen(&target), controller()),
            Restore::Resume(switching.clone(), Phase::Finishing)
        );
        assert_eq!(Restore::judge(Ok(None), broken(), broken()), Restore::Legacy, "旧版标记不看别的");
        assert_eq!(Restore::judge(Ok(Some(fresh.clone())), Ok(None), controller()), Restore::Uncommitted);
        assert_eq!(Restore::judge(Ok(Some(fresh.clone())), chosen(&target), controller()), Restore::Resume(fresh.clone(), Phase::Arming));
        assert_eq!(
            Restore::judge(Ok(Some(armed.clone())), chosen(&target), broken()),
            Restore::Unconfirmed(armed.clone(), "unreadable".to_owned())
        );

        assert!(review(Restore::judge(broken(), chosen(&target), controller())), "记录损坏");
        assert!(review(Restore::judge(Ok(Some(armed.clone())), broken(), controller())), "配置读不出来");
        assert!(review(Restore::judge(Ok(Some(fresh)), broken(), controller())), "配置读不出来时不能当成没提交");
        assert!(review(Restore::judge(Ok(Some(armed.clone())), Ok(None), controller())), "配置里已经没有出口");
        assert!(review(Restore::judge(Ok(Some(armed.clone())), chosen(&previous), controller())), "配置选的是别的网关");
        assert!(review(Restore::judge(Ok(Some(armed.clone())), chosen(&target), Ok(Some("other".to_owned())))), "换了控制器");
        assert!(review(Restore::judge(Ok(Some(armed)), chosen(&target), Ok(None))), "离开了网络");
        // 待核查装的是最宽的范围：任何一份记录的范围和它取并集都还是它。
        let widest = ExitScope::default();
        assert!(!widest.subnets_only && !widest.allow_lan);
        let narrowed = union(&switching.scope(), &widest);
        assert!(!narrowed.subnets_only && !narrowed.allow_lan);
    }

    fn gateways(ids: &[u8]) -> Netmap {
        let mut map = crate::control::testing::netmap(1);
        let peer = |&id: &u8| {
            serde_json::from_value(serde_json::json!({
                "id": id, "key": i3t_proto::PublicKey::from_bytes([id; 32]).to_string(), "name": format!("gw{id}"),
                "virtual_ip": format!("10.66.0.{id}"), "inbound": false, "outbound": false
            }))
            .unwrap()
        };
        map.peers = ids.iter().map(peer).collect();
        map.internet.gateways = ids.iter().map(|&id| NodeId::new(id.into()).unwrap()).collect();
        map
    }

    fn choose(
        state: &StateDir,
        changes: &[Change],
        automatic: bool,
        latest: impl Fn() -> anyhow::Result<Option<Netmap>>,
    ) -> anyhow::Result<()> {
        let updated = Config::edited(&state.config_path(), changes)?;
        select_client(state, Config::parse(&updated)?.network, &updated, automatic, latest)
    }

    /// 切换写好记录、还没提交时断了，只能接着提交本机的决定。controller 的选择等上线再看。
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[tokio::test]
    async fn a_switch_that_was_cut_short_remembers_who_chose_it() {
        for local in [true, false] {
            let _alone = super::super::testing::alone().await;
            let dir = tempfile::tempdir().unwrap();
            let state = StateDir::open(dir.path()).unwrap();
            let gateway = |id: u32| Change::ExitNode(NodeId::new(id));
            let network = || Config::load(&state.config_path()).unwrap().network;
            choose(&state, &[Change::ExitControl(true), gateway(5)], false, || Ok(Some(gateways(&[5, 6])))).unwrap();
            assert_eq!((network().exit_node, network().exit_control), (NodeId::new(5), true));

            let mut changes = vec![gateway(6)];
            changes.extend(local.then_some(Change::ExitControl(false)));
            // 装规则期间撤掉了授权：不提交，记录留着。
            let asked = std::cell::Cell::new(0);
            let latest = || {
                asked.set(asked.get() + 1);
                Ok(Some(gateways(if asked.get() == 1 { &[5, 6] } else { &[5] })))
            };
            choose(&state, &changes, !local, latest).unwrap_err();
            assert_eq!((network().exit_node, network().exit_control), (NodeId::new(5), true), "什么都没提交");

            super::super::testing::reset();
            restore_client(&state).unwrap();
            resume_switch(&state, || Ok(Some(gateways(&[5, 6])))).unwrap();
            assert_eq!((network().exit_node, network().exit_control), (NodeId::new(if local { 6 } else { 5 }), !local));
            assert!(!super::super::switch_pending());
            if !local {
                // 6 重新获得授权，不代表 controller 还选它。新的选择仍能提交。
                choose(&state, &[gateway(7)], true, || Ok(Some(gateways(&[5, 7])))).unwrap();
                assert_eq!(network().exit_node, NodeId::new(7));
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[tokio::test]
    async fn a_pending_assignment_cannot_outlive_consent_or_be_replayed_offline() {
        let _alone = super::super::testing::alone().await;
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let path = state.config_path();
        let gateway = |id| Change::ExitNode(NodeId::new(id));
        Config::set(&path, Change::ExitControl(true)).unwrap();
        let stale = || {
            let first = std::cell::Cell::new(true);
            move || {
                ensure!(first.replace(false), "assignment changed");
                Ok(Some(gateways(&[5, 6])))
            }
        };
        choose(&state, &[gateway(5)], true, stale()).unwrap_err();
        assert!(record(dir.path()).unwrap().is_none());
        assert!(Config::load(&path).unwrap().network.exit_node.is_none());

        choose(&state, &[gateway(5)], true, || Ok(Some(gateways(&[5, 6])))).unwrap();
        let previous = record(dir.path()).unwrap().unwrap();
        let off = Config::edited(&path, &[Change::ExitNode(None)]).unwrap();
        begin_release(&state, &off, true, || anyhow::bail!("assignment changed")).unwrap_err();
        assert_eq!(record(dir.path()).unwrap().unwrap(), previous);

        choose(&state, &[gateway(6)], true, stale()).unwrap_err();
        Config::set(&path, Change::ExitControl(false)).unwrap();
        super::super::testing::reset();
        restore_client(&state).unwrap();
        resume_switch(&state, || panic!("不使用缓存代选")).unwrap();
        assert_eq!(record(dir.path()).unwrap().unwrap(), previous);
        let current = Config::load(&path).unwrap().network;
        assert_eq!((current.exit_node, current.exit_control), (NodeId::new(5), false));
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[tokio::test]
    async fn choosing_the_same_gateway_still_has_to_persist_the_withdrawal() {
        let _alone = super::super::testing::alone().await;
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let network = || Config::load(&state.config_path()).unwrap().network;
        let gateway = Change::ExitNode(NodeId::new(5));
        let latest = || Ok(Some(gateways(&[5])));
        choose(&state, &[gateway, Change::ExitControl(true)], false, latest).unwrap();
        let blocked = dir.path().join("config.toml.tmp");
        fs::create_dir(&blocked).unwrap();
        choose(&state, &[gateway, Change::ExitControl(false)], false, latest).unwrap_err();
        assert!(network().exit_control);
        fs::remove_dir(blocked).unwrap();

        // 还没提交的本机决定不能被控制台覆盖。
        choose(&state, &[gateway], true, latest).unwrap_err();
        let off = Config::edited(&state.config_path(), &[Change::ExitNode(None)]).unwrap();
        begin_release(&state, &off, true, || Ok(())).unwrap_err();
        resume_switch(&state, latest).unwrap();
        assert_eq!((network().exit_node, network().exit_control), (NodeId::new(5), false));
    }

    /// 管理员在本机离线恢复直连，controller 不能等 Core 起来又替他选回去。
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[tokio::test]
    async fn an_offline_recovery_also_withdraws_the_permission() {
        let _alone = super::super::testing::alone().await;
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::open(dir.path()).unwrap();
        let network = || Config::load(&state.config_path()).unwrap().network;
        choose(&state, &[Change::ExitControl(true), Change::ExitNode(NodeId::new(5))], false, || Ok(Some(gateways(&[5])))).unwrap();
        recover(&state).unwrap();
        assert_eq!((network().exit_node, network().exit_control), (None, false));
        assert_eq!(exit_lock(dir.path()), None);
        // 当前没有保护记录，也要撤回许可。
        Config::set(&state.config_path(), Change::ExitControl(true)).unwrap();
        recover(&state).unwrap();
        assert!(!network().exit_control);
        assert_eq!(exit_lock(dir.path()), None);
    }

    #[test]
    fn the_directory_lock_outlives_rpc_and_is_reusable_after_shutdown() {
        let root = tempfile::tempdir().unwrap();
        let state = StateDir::open(root.path()).unwrap();
        let running = state.network_lease().unwrap();
        assert!(state.network_lease().is_err());
        drop(running);
        state.network_lease().unwrap();
    }
}

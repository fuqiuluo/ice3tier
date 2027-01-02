//! Android 进程内的节点入口。由 VpnService 管理生命周期，不启动本机 RPC 和自更新。

use std::os::fd::OwnedFd;
use std::sync::{Arc, Weak};

use anyhow::Context;
use i3t_model::Netmap;
use i3t_model::local::{LiveStatus, PingOutcome, PingReport};
use i3t_model::update::SelfUpdateBlocker;
use i3t_proto::NodeId;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use crate::node::{self, Source, Start};
use crate::ping::Measurement;
use crate::program::Program;
use crate::runtime::Runtime;
use crate::state::StateDir;

pub(crate) struct Vpn {
    pub(crate) fd: OwnedFd,
    pub(crate) failed: oneshot::Sender<String>,
}

pub fn program() -> Program {
    Program {
        version: env!("CARGO_PKG_VERSION").parse().expect("工作区版本号"),
        path: "ice3tier.apk".into(),
        blocker: Some(SelfUpdateBlocker::PackageManager),
    }
}

/// 注册中途进程被系统回收时，用原设备密钥核实提交结果。
pub async fn recover(state: &StateDir) -> anyhow::Result<()> {
    if let Some(pending) = state.pending_enrollment()? {
        pending.resolve(state, &program()).await?;
    }
    Ok(())
}

pub fn pending(state: &StateDir) -> anyhow::Result<bool> {
    Ok(state.pending_enrollment()?.is_some())
}

/// 释放句柄会通知节点退出。重新启动前需等待 stop，保证只有一个状态目录写入者。
pub struct Node {
    runtime: Weak<Runtime>,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<anyhow::Result<()>>,
}

impl Node {
    pub async fn start(state: StateDir, fd: OwnedFd) -> anyhow::Result<Self> {
        let (shutdown, stopping) = oneshot::channel();
        let (failed, failure) = oneshot::channel();
        let (ready, started) = oneshot::channel();
        let start = Start {
            state,
            program: program(),
            source: Source::Controller,
            vpn: Some(Vpn { fd, failed }),
            threads: 2,
            ready: Box::new(move |runtime| {
                let _ = ready.send(Arc::downgrade(&runtime));
            }),
            ending: Box::new(|_| {}),
            updates: Arc::default(),
            exit_problem: watch::channel(None).1,
        };
        let task = tokio::spawn(async move {
            let mut error = None;
            node::run(start, async {
                tokio::select! {
                    _ = stopping => (),
                    reason = failure => error = Some(reason.unwrap_or_else(|_| "node.tunnel_closed".into())),
                }
            })
            .await?;
            if let Some(reason) = error {
                anyhow::bail!("{reason}");
            }
            Ok(())
        });
        let Ok(runtime) = started.await else {
            task.await??;
            anyhow::bail!("node.start_failed");
        };
        Ok(Self { runtime, shutdown, task })
    }

    pub fn finished(&self) -> bool {
        self.task.is_finished()
    }

    pub fn status(&self) -> anyhow::Result<(Arc<Netmap>, LiveStatus)> {
        let runtime = self.runtime.upgrade().context("node.offline")?;
        let map = runtime.netmap.borrow().clone();
        Ok((map, crate::status::live_status(&runtime)))
    }

    /// 探测只借用节点运行时，不持有 JNI 的状态锁。调用方在停机前取消任务。
    pub fn start_ping(&self, target: u32, handle: &tokio::runtime::Handle) -> anyhow::Result<JoinHandle<Measurement>> {
        let runtime = self.runtime.upgrade().context("node.offline")?;
        Ok(handle.spawn(async move {
            // 继任节点可以复用 IP 和名称。只探测用户选中的节点。
            let map = runtime.netmap.borrow().clone();
            let Some(peer) = NodeId::new(target).and_then(|id| map.peer(id)) else {
                let report = PingReport { outcome: PingOutcome::UnknownNode, ..PingReport::default() };
                return Measurement { report, route_changed: false };
            };
            crate::ping::ping_peer(&runtime, &map, peer, 1).await
        }))
    }

    pub async fn stop(self) -> anyhow::Result<()> {
        let _ = self.shutdown.send(());
        self.task.await?
    }
}

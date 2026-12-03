use futures::Future;
use smol::channel::{self, Receiver, Sender};
use std::path::PathBuf;
use std::sync::OnceLock;
use zeroview_workspace::{WatchMode, WatchSignal, WorkspaceWatcher};

type BlockingJob = Box<dyn FnOnce() + Send + 'static>;

/// 全局专用阻塞 I/O 线程池（固定 4 线程），与 GPUI 计算线程池隔离，
/// 确保网络盘（Samba/NFS/WebDAV）阻塞 syscall 绝不拖慢 UI 主线程或语法高亮/图表渲染。
fn io_sender() -> &'static Sender<BlockingJob> {
    static POOL: OnceLock<Sender<BlockingJob>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = channel::unbounded::<BlockingJob>();
        for ix in 0..4 {
            let worker_rx = rx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("zv-io-{ix}"))
                .spawn(move || {
                    while let Ok(job) = worker_rx.recv_blocking() {
                        job();
                    }
                });
        }
        tx
    })
}

/// 在专用阻塞 I/O 线程池中异步执行磁盘/网络文件系统操作，并将结果通过单次通道返回。
pub fn run_blocking_io<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> + Send + 'static {
    dispatch_to_pool(io_sender(), f)
}

/// 全局专用 CPU 计算线程池（根据核数自适应 2~6 线程），与阻塞 I/O 池彻底隔离，
/// 用于语法高亮、Mermaid SVG 栅格化、超大文档正则检索与字数统计等 CPU 密集型任务，
/// 避免与网络盘阻塞或 UI 主线程争抢调度资源。
fn compute_sender() -> &'static Sender<BlockingJob> {
    static COMPUTE_POOL: OnceLock<Sender<BlockingJob>> = OnceLock::new();
    COMPUTE_POOL.get_or_init(|| {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 6);
        let (tx, rx) = channel::unbounded::<BlockingJob>();
        for ix in 0..workers {
            let worker_rx = rx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("zv-cpu-{ix}"))
                .spawn(move || {
                    while let Ok(job) = worker_rx.recv_blocking() {
                        job();
                    }
                });
        }
        tx
    })
}

/// 在专用 CPU 计算线程池中异步执行计算密集任务，并将结果通过单次通道返回。
pub fn run_compute<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> + Send + 'static {
    dispatch_to_pool(compute_sender(), f)
}

fn dispatch_to_pool<T: Send + 'static>(
    tx: &Sender<BlockingJob>,
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> + Send + 'static {
    let (res_tx, res_rx) = channel::bounded::<T>(1);
    let sent = tx.try_send(Box::new(move || {
        let val = f();
        let _ = res_tx.try_send(val);
    }));
    if let Err(err) = sent {
        // 极端兜底：通过独立线程执行，避免丢失任务结果。
        let job = err.into_inner();
        std::thread::spawn(job);
    }
    async move {
        res_rx
            .recv()
            .await
            .expect("worker pool dropped before returning result")
    }
}

/// 发往后台文件系统监听线程的控制指令。
#[derive(Debug, Clone)]
pub enum WatcherCmd {
    /// 切换工作区根目录或无工作区单文件监听目标；`root` 为 `None` 时关闭监听。
    SetRoot {
        generation: u64,
        root: Option<PathBuf>,
        is_remote: bool,
        watch_dirs: Vec<PathBuf>,
    },
    /// 更新按需非递归监听的可见目录集合（展开目录 + 当前激活文档父目录）。
    SyncDirs {
        generation: u64,
        watch_dirs: Vec<PathBuf>,
    },
}

/// 后台文件系统监听线程发回 UI 主线程的事件。
#[derive(Debug, Clone)]
pub enum WatcherEvent {
    ModeUpdated { generation: u64, mode: WatchMode },
    Signal(WatchSignal),
}

/// 启动常驻后台文件监听服务：
/// `WorkspaceWatcher` 的初始化、`canonicalize` 以及 `watch`/`unwatch` 全部在此线程完成，
/// UI 主线程只做无阻塞 `try_send` 与消费防抖后的信号。
pub fn spawn_watcher_service() -> (Sender<WatcherCmd>, Receiver<WatcherEvent>) {
    let (cmd_tx, cmd_rx) = channel::unbounded::<WatcherCmd>();
    let (ev_tx, ev_rx) = channel::unbounded::<WatcherEvent>();

    let _ = std::thread::Builder::new()
        .name("zv-watcher-ctl".to_string())
        .spawn(move || {
            let mut active_watcher: Option<WorkspaceWatcher> = None;
            let mut active_gen: u64 = 0;

            while let Ok(first_cmd) = cmd_rx.recv_blocking() {
                // 合并队列中连续堆积的指令：新 SetRoot 覆盖旧状态，SyncDirs 只保留最后一份目录列表。
                let mut latest_cmd = first_cmd;
                while let Ok(next_cmd) = cmd_rx.try_recv() {
                    match (&latest_cmd, &next_cmd) {
                        (_, WatcherCmd::SetRoot { .. }) => latest_cmd = next_cmd,
                        (WatcherCmd::SetRoot { generation, root, is_remote, .. }, WatcherCmd::SyncDirs { generation: sg, watch_dirs })
                            if sg == generation =>
                        {
                            latest_cmd = WatcherCmd::SetRoot {
                                generation: *generation,
                                root: root.clone(),
                                is_remote: *is_remote,
                                watch_dirs: watch_dirs.clone(),
                            };
                        }
                        (WatcherCmd::SyncDirs { .. }, WatcherCmd::SyncDirs { .. }) => {
                            latest_cmd = next_cmd;
                        }
                        _ => {
                            latest_cmd = next_cmd;
                        }
                    }
                }

                match latest_cmd {
                    WatcherCmd::SetRoot {
                        generation,
                        root,
                        is_remote,
                        watch_dirs,
                    } => {
                        // 先释放旧 watcher，触发旧信号转发线程自然退出。
                        active_watcher = None;
                        active_gen = generation;

                        let Some(root_path) = root else {
                            let _ = ev_tx.try_send(WatcherEvent::ModeUpdated {
                                generation,
                                mode: WatchMode::PollingOnly,
                            });
                            continue;
                        };

                        let mut watcher =
                            WorkspaceWatcher::watch_with_remote_flag(&root_path, is_remote);
                        let mode = watcher.mode();
                        if mode != WatchMode::PollingOnly {
                            watcher.sync_watched_dirs(&watch_dirs);
                            let sig_rx = watcher.receiver();
                            let fwd_tx = ev_tx.clone();
                            let _ = std::thread::Builder::new()
                                .name("zv-watcher-fwd".to_string())
                                .spawn(move || {
                                    while let Ok(sig) = sig_rx.recv_blocking() {
                                        if fwd_tx.try_send(WatcherEvent::Signal(sig)).is_err()
                                            && fwd_tx.is_closed()
                                        {
                                            break;
                                        }
                                    }
                                });
                        }
                        active_watcher = Some(watcher);
                        let _ = ev_tx.try_send(WatcherEvent::ModeUpdated { generation, mode });
                    }
                    WatcherCmd::SyncDirs {
                        generation,
                        watch_dirs,
                    } => {
                        if generation == active_gen
                            && let Some(watcher) = active_watcher.as_mut()
                        {
                            watcher.sync_watched_dirs(&watch_dirs);
                        }
                    }
                }
            }
        });

    (cmd_tx, ev_rx)
}

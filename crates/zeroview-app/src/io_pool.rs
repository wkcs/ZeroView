use futures::Future;
use smol::channel::{self, Receiver, Sender};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use zeroview_workspace::{WatchMode, WatchSignal, WorkspaceWatcher};

type BlockingJob = Box<dyn FnOnce() + Send + 'static>;

/// 单个后台任务耗时超过该阈值时记录 WARN 日志，便于定位拖慢 UI 的慢任务/网络盘卡顿。
const SLOW_JOB_WARN_THRESHOLD: Duration = Duration::from_millis(1000);

/// 轻量级无锁协作取消令牌：用于关闭 Quick Open、切换工作区或提前关闭预览标签页时
/// 立即中止后台 I/O 扫描与大文件预解析，避免白占 Samba 带宽与线程池槽位。
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    #[inline]
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn flag(&self) -> &Arc<AtomicBool> {
        &self.flag
    }
}

/// 高优先级交互阻塞 I/O 池（固定 4 线程 `zv-io-hi-0..3`）：
/// 专供打开文件、保存文档、展开目录、点击链接、粘贴/拖拽图片、导出等用户直接等待的交互操作，
/// 彻底避免被 Quick Open 扫描、定时巡检或后台预读任务饿死。
fn interactive_io_sender() -> &'static Sender<BlockingJob> {
    static POOL: OnceLock<Sender<BlockingJob>> = OnceLock::new();
    POOL.get_or_init(|| spawn_pool("zv-io-hi", 4))
}

/// 低优先级后台阻塞 I/O 池（固定 2 线程 `zv-io-bg-0..1`）：
/// 专供 Quick Open 索引、周期目录巡检、外部变更探测、防抖配置落盘与后台大文件续读，
/// 有界并发既不阻塞高优交互通道，也避免把 Samba/NAS 服务端连接打满。
fn background_io_sender() -> &'static Sender<BlockingJob> {
    static POOL: OnceLock<Sender<BlockingJob>> = OnceLock::new();
    POOL.get_or_init(|| spawn_pool("zv-io-bg", 2))
}

/// 高优先级交互 I/O 调度入口（供打开/保存/用户交互使用）。
pub fn run_interactive_io<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> + Send + 'static {
    dispatch_to_pool(interactive_io_sender(), f)
}

/// 兼容默认阻塞 I/O 调度入口，默认路由至高优交互 I/O 池。
pub fn run_blocking_io<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> + Send + 'static {
    run_interactive_io(f)
}

/// 低优先级后台 I/O 调度入口（供巡检、Quick Open 索引、非紧急探针与配置持久化使用）。
pub fn run_background_io<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> + Send + 'static {
    dispatch_to_pool(background_io_sender(), f)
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
        spawn_pool("zv-cpu", workers)
    })
}

fn spawn_pool(prefix: &str, workers: usize) -> Sender<BlockingJob> {
    let (tx, rx) = channel::unbounded::<BlockingJob>();
    for ix in 0..workers {
        let worker_rx = rx.clone();
        let worker_name = format!("{prefix}-{ix}");
        let _ = std::thread::Builder::new()
            .name(worker_name.clone())
            .spawn(move || {
                while let Ok(job) = worker_rx.recv_blocking() {
                    let started = Instant::now();
                    // 捕获单个任务 panic，保证常驻工作线程存活且线程池容量不衰减。
                    if let Err(payload) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                    {
                        let detail = crate::crash_log::panic_payload_message(payload.as_ref());
                        log::error!(
                            target: "io_pool",
                            "后台任务发生 panic（线程继续运行）: {detail}"
                        );
                    }
                    let elapsed = started.elapsed();
                    if elapsed >= SLOW_JOB_WARN_THRESHOLD {
                        log::warn!(
                            target: "io_pool",
                            "{worker_name} 后台任务耗时 {}ms",
                            elapsed.as_millis()
                        );
                    }
                }
            });
    }
    tx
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
        match res_rx.recv().await {
            Ok(val) => val,
            Err(_) => {
                // 任务 panic 后结果发送端被提前析构：记录日志并保持挂起，
                // 避免在 UI 异步任务内二次 panic 导致整个应用闪退。
                log::error!(target: "io_pool", "后台任务异常终止，结果不可用");
                std::future::pending::<T>().await
            }
        }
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
                        (
                            WatcherCmd::SetRoot {
                                generation,
                                root,
                                is_remote,
                                ..
                            },
                            WatcherCmd::SyncDirs {
                                generation: sg,
                                watch_dirs,
                            },
                        ) if sg == generation => {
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

#[cfg(test)]
mod tests {
    use super::{CancelToken, run_background_io, run_compute, run_interactive_io, spawn_pool};
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, Instant};

    #[test]
    fn panicking_job_does_not_kill_worker_thread() {
        let tx = spawn_pool("zv-test-panic", 1);
        let (res_tx, res_rx) = std::sync::mpsc::channel::<u32>();
        tx.try_send(Box::new(|| panic!("intentional worker panic")))
            .expect("send panicking job");
        tx.try_send(Box::new(move || {
            let _ = res_tx.send(7);
        }))
        .expect("send follow-up job");
        assert_eq!(
            res_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("worker thread should survive job panic"),
            7
        );
    }

    #[test]
    fn interactive_pool_is_isolated_from_saturated_background_pool_and_cancel_token_works() {
        let token = CancelToken::new();
        let clone = token.clone();
        assert!(!token.is_cancelled());
        clone.cancel();
        assert!(token.is_cancelled());
        assert!(token.flag().load(std::sync::atomic::Ordering::Relaxed));

        // 占满全部 2 条低优后台 I/O 线程，验证高优交互池与 CPU 池仍可毫秒级完成不被队头阻塞
        let release = Arc::new(Barrier::new(3));
        let b1 = Arc::clone(&release);
        let b2 = Arc::clone(&release);
        let bg1 = run_background_io(move || {
            let name = std::thread::current().name().unwrap_or("").to_string();
            b1.wait();
            name
        });
        let bg2 = run_background_io(move || {
            let name = std::thread::current().name().unwrap_or("").to_string();
            b2.wait();
            name
        });

        let t0 = Instant::now();
        let (hi_name, cpu_name) = smol::block_on(async {
            let hi = run_interactive_io(|| std::thread::current().name().unwrap_or("").to_string())
                .await;
            let cpu = run_compute(|| std::thread::current().name().unwrap_or("").to_string()).await;
            (hi, cpu)
        });
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "低优后台池满载时高优交互池与计算池不得发生阻塞"
        );
        assert!(hi_name.starts_with("zv-io-hi-"), "实际线程名: {hi_name}");
        assert!(cpu_name.starts_with("zv-cpu-"), "实际线程名: {cpu_name}");

        // 放行低优后台任务并校验线程归属
        release.wait();
        let (n1, n2) = smol::block_on(async { (bg1.await, bg2.await) });
        assert!(n1.starts_with("zv-io-bg-"), "实际线程名: {n1}");
        assert!(n2.starts_with("zv-io-bg-"), "实际线程名: {n2}");
    }
}

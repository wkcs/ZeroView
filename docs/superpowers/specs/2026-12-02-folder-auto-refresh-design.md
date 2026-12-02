# ZeroView 文件夹列表自动刷新优化设计规格

**日期**：2026-12-02  
**目标**：解决并全面提升 ZeroView 打开文件夹后侧边栏目录树的自动刷新可靠性与响应速度，覆盖本地文件变动、网络/云同步盘、软链接子目录、窗口切换同步，以及已打开文档在磁盘被外部删改时的标签页联动提示。

---

## 1. 背景与现状问题

结合当前代码排查，原有实现存在以下短板：

1. **事件捕获不完整且错误静默**：
   - `crates/zeroview-workspace/src/watcher.rs` 中的 `WorkspaceWatcher` 仅转发 `EventKind::Create` / `Modify` / `Remove`，丢弃了 `EventKind::Other`（含 macOS FSEvents 的 `Flag::Rescan` 与 Linux inotify 的 `Q_OVERFLOW`）以及 `EventKind::Any`。
   - `crates/zeroview-app/src/app_state.rs` 使用 `WorkspaceWatcher::watch(&root).ok()` 静默丢弃监听创建失败（例如 Linux 下 `RecursiveMode::Recursive` 扫入 `.git`/`target`/`node_modules` 触发 `MaxFilesWatch`），导致后续完全失去自动刷新能力。
2. **固定轮询延迟与无兜底机制**：
   - `ZeroViewApp::background_tick` 仅每 `1200ms` 轮询一次 `w.events.try_recv()`，本地修改反馈延迟高。
   - 缺少窗口切回激活态（`observe_window_activation`）的即时刷新。
   - 遇到 SMB/NAS 网络盘、部分云盘同步目录或工作区内软链接子目录时，原生 OS 监听不产生事件，列表永远不会自动更新。
3. **无效刷新与状态缺失**：
   - 未过滤 `.git`、`target`、`node_modules` 等忽略目录及纯文件内容修改引发的冗余树重建与 `cx.notify()`。
   - `set_workspace_root` 未规范化相对路径（如 `zeroview .`），影响标题显示与前缀判断。
   - 外部删除/移动已打开的磁盘文件时，`Document::reload_if_changed` 静默返回 `ReloadOutcome::Unchanged`，缺少对用户的缺失告警与未保存保护。

---

## 2. 总体架构与模块划分

保持 ZeroView 无头内核与 UI 分离的分层结构：

- **`zeroview-workspace`**：
  - `watcher.rs`：增强 `WorkspaceWatcher`，提供异步可读通道、精准事件分类、忽略路径过滤、软链接/降级目录动态同步与三级监听模式（`FullRecursive` → `DegradedVisibleOnly` → `PollingOnly`）。
  - `file_tree.rs`：增强 `WorkspaceTree`，提供路径规范化、带结构比对的 `refresh_if_changed()`、软链接与可见监听目标导出、展开目录失效宽限清理。
- **`zeroview-core`**：
  - `document.rs`：扩展 `Document` 与 `ReloadOutcome`，识别外部删除（`Missing`）与磁盘文件重现后的恢复/重载/冲突逻辑。
- **`zeroview-app`**：
  - `app_state.rs`：建立「事件防抖协程 + 窗口激活核对 + 可见目录轻量兜底巡检」三通道协调机制，维护侧边栏选中/悬停/内联编辑状态清理，并防止 `auto_save` 覆写外部刚删除的文件。
  - `panels.rs`：在标签栏中为磁盘缺失的标签展示警示圆点与路径提示。

---

## 3. 详细组件设计

### 3.1 `WorkspaceWatcher` 监听增强（`crates/zeroview-workspace/src/watcher.rs`）

1. **监听模式（`WatchMode`）**：
   - `FullRecursive`：对规范化后的 `root` 启动 `RecursiveMode::Recursive`，并维护额外的**展开软链接子目录**监听列表。
   - `DegradedVisibleOnly`：当 `root` 的递归监听初始化失败（如 watch 上限或子目录权限报错）时自动降级，改为仅对 `root` 与当前已展开的可见目录逐个启用 `RecursiveMode::NonRecursive` 监听。
   - `PollingOnly`：当原生监听均不可用时进入纯巡检兜底模式（`WorkspaceWatcher` 仍可成功构建并暴露状态，不再以 `Option::None` 静默失灵）。

2. **异步唤醒与事件信号（`WatchSignal`）**：
   - 使用 `smol::channel::unbounded()`（复用工作区已有依赖 `smol`）替代 `std::sync::mpsc`，同时支持阻塞/异步 `recv().await` 与同步 `try_recv()`。
   - 定义事件信号：
     ```rust
     pub enum WatchSignal {
         /// 文件或目录结构可能发生增删、改名、元数据/属性变化
         TreeChanged,
         /// 仅文件内容发生修改（不必然改变目录结构）
         ContentChanged(PathBuf),
         /// 底层发生队列溢出或需要全量核对（含空路径事件）
         Rescan,
     }
     ```
   - 映射规则：
     - `EventKind::Create(_)`、`EventKind::Remove(_)`、`EventKind::Modify(ModifyKind::Name(_))`、`EventKind::Modify(ModifyKind::Metadata(_))` → `WatchSignal::TreeChanged`（需先通过相对路径过滤）。
     - `EventKind::Modify(ModifyKind::Data(_))`、`EventKind::Modify(ModifyKind::Any)` → `WatchSignal::ContentChanged(path)`（同样过滤忽略路径）。
     - `EventKind::Other`、`EventKind::Any` → `WatchSignal::Rescan`（无论 `event.paths` 是否为空均放行，不触发相对路径过滤丢弃）。

3. **相对工作区根目录的噪音过滤**：
   - 检查事件路径相对于 `root` 的相对路径分量（支持对符号链接或大小写/前缀进行规范化匹配），若任一相对分量命中 `should_ignore_entry`（`.` 开头、`target`、`node_modules`、`__pycache__`、`dist`、`build`），直接忽略该事件。
   - 不检查 `root` 之上的祖先路径，避免工作区位于隐藏目录（如 `~/.notes`）下时所有事件被误过滤。

4. **动态同步可见目录（`sync_visible_dirs`）**：
   - 在 `FullRecursive` 模式下：对比当前展开目录列表中的**软链接目录**（`symlink_metadata().is_symlink()` 且目标为目录，或其祖先链路含软链接），按需增删独立监听。
   - 在 `DegradedVisibleOnly` 模式下：根据可见展开目录集合动态增删 `NonRecursive` 监听。
   - 任一目录 `watch` 失败时跳过该节点而不影响其他目录。

---

### 3.2 `WorkspaceTree` 目录树刷新与状态同步（`crates/zeroview-workspace/src/file_tree.rs`）

1. **路径规范化**：
   - 新增辅助函数 `normalize_workspace_root(root: PathBuf) -> PathBuf`：若传入相对路径（例如命令行 `zeroview .`），基于 `std::env::current_dir()` 补全为绝对路径并清理 `.`/`..` 冗余分量（保留末尾真实目录名，不强行破坏用户通过软链接打开根目录时的显示名称）。
   - `set_root` 内部完成规范化，保证 `sidebar.rs` 底栏显示真实目录名且前缀判断一致。

2. **结构比对去重（`refresh_if_changed`）**：
   - 为 `FileTreeNode` 派生 `PartialEq, Eq`。
   - `refresh_if_changed(&mut self) -> bool` 先将本次扫描结果收集到临时 `Vec<FileTreeNode>`，与现有 `self.visible_nodes` 逐项比对；仅当发生变化时替换 `self.visible_nodes` 并返回 `true`。
   - 保留现有 `refresh(&mut self)` 供强制刷新调用（内部可直接复用收集逻辑）。

3. **展开目录宽限清理与监听目标导出**：
   - 新增仅内存状态字段 `missing_expanded_since: HashMap<PathBuf, Instant>`：
     - 每次刷新时，对于 `expanded_dirs` 中当前不再存在的路径（`!dir.is_dir()`）记录首次消失时间；若在 `1.5s` 内恢复（如外部原子替换文件夹），则清除记录并保持展开；若持续缺失超过 `1.5s`（且不等于 `root`），从 `expanded_dirs` 中清理。
   - 提供 `visible_watch_dirs(&self) -> Vec<PathBuf>`：返回当前真正可达的 `root` 与所有已展开子目录路径，供 `WorkspaceWatcher::sync_visible_dirs` 使用。

---

### 3.3 刷新调度与 UI 状态维护（`crates/zeroview-app/src/app_state.rs`）

1. **三通道协同调度**：
   - **通道 1：事件驱动防抖任务**
     - 在 `set_workspace_root` 与启动恢复工作区时启动独立的监听接收任务（切换工作区时取消/替换旧任务句柄）。
     - 任务挂起在 `rx.recv().await`；收到首条 `WatchSignal` 后进入 **150ms 防抖窗口**持续聚合后续到达的事件，最长等待 **400ms** 强制结算一次。
     - 结算动作：
       - 若包含 `TreeChanged` 或 `Rescan`：执行 `refresh_workspace_from_fs(cx)`（内部先做 `refresh_if_changed()`，若变化再清理无效树状态并 `cx.notify()`），随后执行 `sync_external_changes(cx)`；
       - 若仅包含 `ContentChanged`：执行 `sync_external_changes(cx)`（使外部改写打开的文档也能在 ~150ms 内同步）。
   - **通道 2：窗口激活即时核对**
     - 在 `ZeroViewApp::new` 中注册 `window.observe_window_activation`，当窗口从失焦切换为激活态时，立即调用 `refresh_workspace_from_fs(cx)` 与 `sync_external_changes(cx)`。
   - **通道 3：可见目录轻量兜底巡检**
     - 在 `background_tick`（每 `1200ms` 执行一次，处理 Toast 过期、`auto_save` 与打开文档状态检查）中记录 `last_tree_reconcile_at: Instant`：
       - 当 `watcher.mode()` 为 `FullRecursive` 时，距上次目录树对账满 **4000ms** 触发一次 `refresh_workspace_from_fs(cx)`，兜底 SMB/NAS、云同步盘、软链接嵌套或 FSEvents 偶发丢事件；
       - 当处于 `DegradedVisibleOnly` 或 `PollingOnly` 时，每次 `background_tick`（即每 **1200ms**）均执行一次 `refresh_workspace_from_fs(cx)`。
     - 因为仅遍历用户当前实际展开的少数目录且有 `refresh_if_changed()` 去重，无变化时不会触发 `cx.notify()` 重绘。

2. **树交互状态同步**：
   - 每次 `refresh_workspace_from_fs` 发现节点变化后：
     - 同步更新 `watcher.sync_visible_dirs(&self.workspace_tree.visible_watch_dirs())`；在用户手动点击 `toggle_dir` 后同样同步。
     - 若 `selected_tree_dir` 已不存在于磁盘（`!p.is_dir()`），回退为 `self.workspace_tree.root.clone()`。
     - 若 `hovered_tree_path` 已不存在于可见节点中，置为 `None`。
     - 若正在进行 `sidebar_inline_edit`：
       - 新建文档/文件夹时若 `parent_dir` 不再存在，取消内联编辑并提示「目标文件夹已不存在」；
       - 重命名时若 `target` 不再存在，取消内联编辑并提示「目标项目已不存在」；
       - 其余兄弟节点变动不影响用户正在输入的内联框。

---

### 3.4 已打开文档外部删改联动（`crates/zeroview-core/src/document.rs` & `zeroview-app`）

1. **`Document` 缺失状态与 `ReloadOutcome` 扩展**：
   - 在 `Document` 新增公开字段 `pub disk_missing: bool` 与内部字段 `local_dirty: bool`（两者默认均为 `false`；`open_file`、`save`、`save_as` 成功时均清零）。
   - 统一未保存语义：`self.dirty = self.local_dirty || self.disk_missing`。在 `mark_modified()` 中仅更新 `local_dirty`（沿用原有 `saved_len` / `saved_hash` 回退检测），再由 `local_dirty || disk_missing` 推导 `dirty`；这样即便磁盘缺失期间用户撤销本地修改回到原点，`dirty` 依然保持为 `true` 直到磁盘文件恢复或手动保存写回。
   - 将 `ReloadOutcome` 明确为以下 6 个变体：
     - `NoFile`：未命名文档。
     - `Unchanged`：磁盘状态无新变化（含持续缺失未恢复的情况）。
     - `Reloaded`：无本地未保存编辑时，用磁盘新内容重载（若此前处于 `disk_missing`，同时清除 `disk_missing`）。
     - `Conflict`：存在本地未保存编辑，且磁盘上出现了与当前缓冲不同的新版本，保留本地内容并提示冲突。
     - `Missing`：当 `disk_stamp(&path)` 返回 `None` 且此前 `disk_missing == false` 时，置 `self.disk_missing = true`、`self.dirty = true`，并**仅在此次状态切换时**返回 `Missing`；后续轮询仍缺失则返回 `Unchanged`。
     - `Restored`：当此前 `self.disk_missing == true` 而磁盘文件重新出现，且 `!self.local_dirty` 且磁盘内容与当前内存一致时，调用 `mark_saved()` 清除 `disk_missing` 与 `dirty` 并刷新 `disk_stamp`，返回 `Restored`。若文件重新出现时 `self.local_dirty == true`，清除 `disk_missing` 后继续沿用 `disk_stamp` 与内容比对规则（若磁盘版本未变则静默返回 `Unchanged`，若磁盘版本不同于缓冲则返回 `Conflict`）。

2. **自动保存与标签栏反馈**：
   - **禁止幽灵写回**：`background_tick` 执行 `auto_save` 时增加过滤条件 `!ed.doc.disk_missing`，防止外部删除磁盘文件后被自动保存立即重建；用户手动 `Ctrl/Cmd+S` 或关闭确认弹窗点「保存」时仍调用 `doc.save()` 重建文件并复位 `disk_missing`。
   - **Toast 提示**：`sync_external_changes` 收集 `ReloadOutcome::Missing` 文档标题，首次弹出错误/警告 Toast：`「xxx.md」已在磁盘上被删除或移走，已保留当前内容并标为未保存`；收集 `ReloadOutcome::Restored` 弹出温和 Toast：`「xxx.md」已在磁盘恢复`。
   - **标签栏视觉反馈（`crates/zeroview-app/src/panels.rs`）**：
     - 在 `tabs_meta` 中一并读取 `ed.doc.disk_missing`。
     - 当 `disk_missing` 为 `true` 时，标签页上的未保存圆点采用主题 `c.danger.gpui()`（普通未保存仍为 `c.accent.gpui()`），并在悬停 tooltip 末尾追加 `（磁盘文件已删除或移动）`。

---

## 4. 边界情况与错误处理

- **外部编辑器的原子保存（先写临时文件再删除/重命名覆盖）**：事件通道的 150ms 防抖可吸收绝大多数原子替换的瞬时窗口；即使撞上巡检间隙，文件在下一轮重现即自动复位 `disk_missing` 并同步内容。
- **工作区根目录自身被删除或卸载**：`collect_dir_nodes` 安全退出并使 `visible_nodes` 清空（不崩溃），等目录或挂载点恢复后兜底巡检自动重建节点树。
- **子目录权限受限或悬空软链接**：单节点 `fs::read_dir` 或局部 `watch` 失败仅跳过该子目录，不影响同级及其他分支的展示与刷新。
- **并发与可重入性**：所有刷新与同步动作均在 GPUI UI 主线程上下文串行执行（通过异步 `cx.update` 投递），不引入跨线程共享可变状态竞争。

---

## 5. 测试与验证计划

1. **`zeroview-workspace` 单元测试**：
   - `WorkspaceTree::refresh_if_changed`：验证内容无变更时返回 `false`、文件/子目录新增/删除/重命名时返回 `true`、展开状态在有效目录上保持、缺失目录在宽限后清理、相对路径 `root` 规范化、软链接子目录可被遍历与刷新。
   - `WorkspaceWatcher`：验证文件创建/重命名/删除触发 `TreeChanged`、纯写入触发 `ContentChanged`、`.git` 与 `target` 等忽略目录事件被过滤（且祖先目录含 `.` 时不过滤）、模拟/验证 `Rescan` 信号放行与 `sync_visible_dirs`。
2. **`zeroview-core` 单元测试**：
   - `Document::reload_if_changed`：验证磁盘文件被删除后首次返回 `ReloadOutcome::Missing` 且 `disk_missing == true`、`dirty == true`；重复检测返回 `Unchanged` 不刷屏；磁盘文件以相同内容恢复后清除 `disk_missing` 与 `dirty`；以新内容恢复时在无本地修改下重载、有本地修改下报告 `Conflict`；手动 `save()` 可重建文件并清除 `disk_missing`。
3. **全工作区验证**：
   - 运行 `cargo test --workspace` 与 `cargo check --workspace`，确保所有新增与既有测试全部通过且无新增编译警告。

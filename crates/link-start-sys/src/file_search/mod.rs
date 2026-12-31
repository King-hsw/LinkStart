pub mod arena;
pub mod content;
pub mod indexer;

pub use arena::CompactFileIndex;

use crate::storage::{AppConfig, FileSearchConfig};
use link_start_core::{FileQuery, FileQueryMode, SearchItem};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock, mpsc};
use std::time::{Duration, Instant};

const MAX_L1_RESULTS: usize = 35;
const MAX_L2_RESULTS: usize = 30;
const MAX_L2_CANDIDATES: usize = 4_000;

/// L1 内存文件索引当前生命周期状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileIndexStatus {
    Disabled,
    LoadingSnapshot,
    Indexing,
    Ready { count: usize },
}

/// 异步文件检索服务回传给 UI 的事件。
#[derive(Debug, Clone)]
pub enum FileSearchEvent {
    Status(FileIndexStatus),
    Results {
        seq: u64,
        items: Vec<SearchItem>,
        is_content: bool,
        elapsed_ms: u64,
    },
}

enum IndexControl {
    Rebuild,
    Reload(Box<AppConfig>),
    Shutdown,
}

#[derive(Default)]
struct QuerySlot {
    pending: Option<PendingQuery>,
    shutdown: bool,
}

struct PendingQuery {
    seq: u64,
    raw_query: String,
    allow_unprefixed: bool,
    content_max_file_size_bytes: u64,
    submitted_at: Instant,
}

/// 跨平台异步文件检索服务（L1 紧凑内存索引 + L2 实时内容搜索 + 防抖与即时取消）。
///
/// 架构特性：
/// - 查询完全脱离 UI 主线程，防抖合并快速打字，输入变更时通过 `AtomicBool` 秒停旧 L2 扫描；
/// - 启动时先加载 `file_index.bin` 二进制快照立即可用，再后台增量校验并开启 `notify` 实时监听；
/// - 支持热重载配置与手动重建索引，析构时优雅回收全部后台线程。
pub struct FileSearchService {
    query_state: Arc<(Mutex<QuerySlot>, Condvar)>,
    active_query_cancel: Arc<Mutex<Arc<AtomicBool>>>,
    index_tx: mpsc::Sender<IndexControl>,
    runtime_cfg: Arc<RwLock<FileSearchConfig>>,
}

impl FileSearchService {
    pub fn start(
        config: &AppConfig,
        snapshot_path: Option<PathBuf>,
    ) -> (Self, async_channel::Receiver<FileSearchEvent>) {
        let (event_tx, event_rx) = async_channel::unbounded::<FileSearchEvent>();
        let shared_index = Arc::new(RwLock::new(Arc::new(CompactFileIndex::default())));
        let runtime_cfg = Arc::new(RwLock::new(config.file_search.clone()));
        let query_state = Arc::new((Mutex::new(QuerySlot::default()), Condvar::new()));
        let active_query_cancel = Arc::new(Mutex::new(Arc::new(AtomicBool::new(false))));
        let (index_tx, index_rx) = mpsc::channel::<IndexControl>();

        // 1. 后台索引构建与 notify 增量监听管理线程
        {
            let initial_config = config.clone();
            let shared_index = shared_index.clone();
            let event_tx = event_tx.clone();
            std::thread::Builder::new()
                .name("link-start-file-indexer".into())
                .spawn(move || {
                    run_index_manager(initial_config, snapshot_path, shared_index, event_tx, index_rx);
                })
                .ok();
        }

        // 2. 后台查询防抖与执行线程
        {
            let query_state = query_state.clone();
            let active_query_cancel = active_query_cancel.clone();
            let shared_index = shared_index.clone();
            std::thread::Builder::new()
                .name("link-start-file-querier".into())
                .spawn(move || {
                    run_query_worker(query_state, active_query_cancel, shared_index, event_tx);
                })
                .ok();
        }

        (
            Self {
                query_state,
                active_query_cancel,
                index_tx,
                runtime_cfg,
            },
            event_rx,
        )
    }

    /// 提交最新异步检索请求：立即取消正在执行的旧查询，并在后台线程防抖后执行最新请求。
    pub fn submit_query(&self, seq: u64, raw_query: String) {
        let cfg = self
            .runtime_cfg
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        if !cfg.enabled {
            return;
        }

        self.cancel_active_query();

        let (lock, cvar) = &*self.query_state;
        if let Ok(mut slot) = lock.lock() {
            slot.pending = Some(PendingQuery {
                seq,
                raw_query,
                allow_unprefixed: cfg.mix_without_prefix,
                content_max_file_size_bytes: (cfg.content_max_file_size_kb.max(64) as u64) * 1024,
                submitted_at: Instant::now(),
            });
            cvar.notify_one();
        }
    }

    /// 取消当前待执行与正在执行中的文件/内容查询（例如清空输入框或切换至非文件查询时）。
    pub fn cancel_pending(&self) {
        self.cancel_active_query();
        let (lock, _) = &*self.query_state;
        if let Ok(mut slot) = lock.lock() {
            slot.pending = None;
        }
    }

    /// 手动触发后台全量重建索引并刷新快照。
    pub fn rebuild_index(&self) {
        let _ = self.index_tx.send(IndexControl::Rebuild);
    }

    /// 热重载配置（自动同步混搜开关、单文件大小上限，并在索引范围变化时重建索引与重启 watcher）。
    pub fn reload_config(&self, config: &AppConfig) {
        if let Ok(mut guard) = self.runtime_cfg.write() {
            *guard = config.file_search.clone();
        }
        let _ = self.index_tx.send(IndexControl::Reload(Box::new(config.clone())));
    }

    fn cancel_active_query(&self) {
        if let Ok(guard) = self.active_query_cancel.lock() {
            guard.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for FileSearchService {
    fn drop(&mut self) {
        self.cancel_active_query();
        let (lock, cvar) = &*self.query_state;
        if let Ok(mut slot) = lock.lock() {
            slot.shutdown = true;
            slot.pending = None;
            cvar.notify_all();
        }
        let _ = self.index_tx.send(IndexControl::Shutdown);
    }
}

fn run_index_manager(
    mut config: AppConfig,
    snapshot_path: Option<PathBuf>,
    shared_index: Arc<RwLock<Arc<CompactFileIndex>>>,
    event_tx: async_channel::Sender<FileSearchEvent>,
    index_rx: mpsc::Receiver<IndexControl>,
) {
    let mut watcher_stop: Option<Arc<AtomicBool>> = None;
    let mut build_cancel: Option<Arc<AtomicBool>> = None;

    let start_pipeline = |cfg: &AppConfig,
                          use_snapshot: bool,
                          watcher_stop: &mut Option<Arc<AtomicBool>>,
                          build_cancel: &mut Option<Arc<AtomicBool>>| {
        if let Some(stop) = watcher_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(cancel) = build_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }

        if !cfg.file_search.enabled {
            if let Ok(mut guard) = shared_index.write() {
                *guard = Arc::new(CompactFileIndex::default());
            }
            let _ = event_tx.send_blocking(FileSearchEvent::Status(FileIndexStatus::Disabled));
            return;
        }

        let roots = indexer::resolve_roots(cfg);
        let exclude_dirs = cfg.file_search.exclude_dirs.clone();
        let max_entries = cfg.file_search.max_indexed_entries.max(1_000);
        let roots_hash = indexer::compute_roots_hash(&roots, &exclude_dirs, max_entries);

        // 1. 尝试瞬时加载磁盘快照，让启动后几十毫秒内即可开搜
        let mut loaded_snapshot = false;
        if use_snapshot {
            if let Some(ref snap_path) = snapshot_path {
                let _ = event_tx
                    .send_blocking(FileSearchEvent::Status(FileIndexStatus::LoadingSnapshot));
                match CompactFileIndex::load_snapshot(snap_path, roots_hash) {
                    Ok(Some(idx)) => {
                        let count = idx.live_count();
                        if let Ok(mut guard) = shared_index.write() {
                            *guard = Arc::new(idx);
                        }
                        let _ = event_tx.send_blocking(FileSearchEvent::Status(
                            FileIndexStatus::Ready { count },
                        ));
                        loaded_snapshot = true;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!("读取文件索引快照失败，将执行全量构建: {err:#}");
                    }
                }
            }
        }

        if !loaded_snapshot {
            let _ = event_tx.send_blocking(FileSearchEvent::Status(FileIndexStatus::Indexing));
        }

        // 2. 启动后台全量校对构建 + 完成后开启 notify 增量监听
        let cancel_flag = Arc::new(AtomicBool::new(false));
        *build_cancel = Some(cancel_flag.clone());

        let stop_watch = Arc::new(AtomicBool::new(false));
        *watcher_stop = Some(stop_watch.clone());

        let shared_for_build = shared_index.clone();
        let event_for_build = event_tx.clone();
        let snap_for_build = snapshot_path.clone();

        std::thread::Builder::new()
            .name("link-start-file-builder".into())
            .spawn(move || {
                let built =
                    indexer::build_full_index(&roots, &exclude_dirs, max_entries, &cancel_flag);
                if cancel_flag.load(Ordering::Relaxed) {
                    return;
                }

                let count = built.live_count();
                let built_arc = Arc::new(built);
                if let Ok(mut guard) = shared_for_build.write() {
                    *guard = built_arc.clone();
                }

                let _ = event_for_build
                    .send_blocking(FileSearchEvent::Status(FileIndexStatus::Ready { count }));

                if let Some(ref snap_path) = snap_for_build {
                    if let Err(err) = built_arc.save_snapshot(snap_path, roots_hash) {
                        tracing::warn!("持久化文件索引快照失败: {err:#}");
                    }
                }

                if stop_watch.load(Ordering::Relaxed) {
                    return;
                }

                let event_for_watch = event_for_build.clone();
                let inner_stop = indexer::spawn_index_watcher(
                    roots,
                    exclude_dirs,
                    max_entries,
                    roots_hash,
                    snap_for_build,
                    shared_for_build,
                    Arc::new(move |new_count| {
                        let _ = event_for_watch.send_blocking(FileSearchEvent::Status(
                            FileIndexStatus::Ready { count: new_count },
                        ));
                    }),
                );

                // 桥接外部停止信号到实际 watcher 线程
                while !stop_watch.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(250));
                }
                inner_stop.store(true, Ordering::Relaxed);
            })
            .ok();
    };

    start_pipeline(&config, true, &mut watcher_stop, &mut build_cancel);

    while let Ok(cmd) = index_rx.recv() {
        match cmd {
            IndexControl::Rebuild => {
                start_pipeline(&config, false, &mut watcher_stop, &mut build_cancel);
            }
            IndexControl::Reload(new_cfg) => {
                let new_cfg = *new_cfg;
                let prev_roots = indexer::resolve_roots(&config);
                let next_roots = indexer::resolve_roots(&new_cfg);
                let needs_restart = config.file_search.enabled != new_cfg.file_search.enabled
                    || prev_roots != next_roots
                    || config.file_search.exclude_dirs != new_cfg.file_search.exclude_dirs
                    || config.file_search.max_indexed_entries
                        != new_cfg.file_search.max_indexed_entries;
                config = new_cfg;
                if needs_restart {
                    start_pipeline(&config, false, &mut watcher_stop, &mut build_cancel);
                }
            }
            IndexControl::Shutdown => break,
        }
    }

    if let Some(stop) = watcher_stop {
        stop.store(true, Ordering::Relaxed);
    }
    if let Some(cancel) = build_cancel {
        cancel.store(true, Ordering::Relaxed);
    }
}

fn run_query_worker(
    query_state: Arc<(Mutex<QuerySlot>, Condvar)>,
    active_query_cancel: Arc<Mutex<Arc<AtomicBool>>>,
    shared_index: Arc<RwLock<Arc<CompactFileIndex>>>,
    event_tx: async_channel::Sender<FileSearchEvent>,
) {
    let (lock, cvar) = &*query_state;

    loop {
        let pending = {
            let Ok(mut slot) = lock.lock() else {
                break;
            };
            while slot.pending.is_none() && !slot.shutdown {
                slot = match cvar.wait(slot) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if slot.shutdown {
                break;
            }

            // 每次循环按最新 pending 请求动态计算防抖时长：
            // L1 显式前缀 20ms、无前缀混搜 45ms、L2 内容检索 80ms
            loop {
                if slot.shutdown {
                    return;
                }
                let Some(ref cur) = slot.pending else {
                    break;
                };
                let debounce = debounce_for_query(&cur.raw_query, cur.allow_unprefixed);
                let elapsed = cur.submitted_at.elapsed();
                if elapsed >= debounce {
                    break;
                }
                let wait_left = debounce - elapsed;
                slot = match cvar.wait_timeout(slot, wait_left) {
                    Ok((g, _)) => g,
                    Err(_) => return,
                };
            }

            slot.pending.take()
        };

        let Some(req) = pending else {
            continue;
        };

        let Some(parsed) = FileQuery::parse(&req.raw_query, req.allow_unprefixed) else {
            let _ = event_tx.send_blocking(FileSearchEvent::Results {
                seq: req.seq,
                items: Vec::new(),
                is_content: false,
                elapsed_ms: 0,
            });
            continue;
        };

        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = active_query_cancel.lock() {
            *guard = cancel.clone();
        }

        let index_snapshot = match shared_index.read() {
            Ok(guard) => Arc::clone(&guard),
            Err(_) => continue,
        };

        let t0 = Instant::now();
        let (items, is_content) = match parsed.mode {
            FileQueryMode::FileName => (index_snapshot.search_files(&parsed, MAX_L1_RESULTS), false),
            FileQueryMode::Content => {
                let candidates =
                    index_snapshot.collect_content_candidates(&parsed, MAX_L2_CANDIDATES);
                let hits = content::search_content(
                    &candidates,
                    &parsed,
                    req.content_max_file_size_bytes,
                    MAX_L2_RESULTS,
                    &cancel,
                );
                (hits, true)
            }
        };

        if cancel.load(Ordering::Relaxed) {
            continue;
        }

        let elapsed_ms = t0.elapsed().as_millis() as u64;
        let _ = event_tx.send_blocking(FileSearchEvent::Results {
            seq: req.seq,
            items,
            is_content,
            elapsed_ms,
        });
    }
}

fn debounce_for_query(raw: &str, allow_unprefixed: bool) -> Duration {
    match FileQuery::parse(raw, allow_unprefixed) {
        Some(q) if q.mode == FileQueryMode::Content => Duration::from_millis(80),
        Some(q) if !q.explicit_prefix => Duration::from_millis(45),
        _ => Duration::from_millis(20),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::AppConfig;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn service_indexes_snapshots_and_serves_async_l1_and_l2_queries() {
        let root = std::env::temp_dir().join(format!(
            "linkstart_service_e2e_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("notes")).unwrap();
        let note_path = root.join("notes/产品规划_2026.md");
        fs::write(&note_path, "# LinkStart\n本季度目标：打造极速文件与内容检索引擎。\n").unwrap();
        let snap_path = root.join(".snapshot_test.bin");

        let mut cfg = AppConfig::default();
        cfg.file_search.include_default_dirs = false;
        cfg.file_search.index_dirs = vec![root.clone()];

        let (service, rx) = FileSearchService::start(&cfg, Some(snap_path.clone()));

        // 等待索引就绪
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(FileSearchEvent::Status(FileIndexStatus::Ready { count })) = rx.try_recv() {
                if count > 0 {
                    ready = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(ready, "后台索引应在超时前进入 Ready 状态");

        // 1. 测试防抖与序列号覆盖：连续发送 seq=1 和 seq=2，最终只应返回 seq=2（拼音首字母搜）
        service.submit_query(1, "f nonexistent_xyz".to_string());
        service.submit_query(2, "f cpgh ext:md".to_string());

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_l1 = None;
        while Instant::now() < deadline {
            if let Ok(FileSearchEvent::Results { seq, items, is_content, .. }) = rx.try_recv() {
                if seq == 2 {
                    got_l1 = Some((items, is_content));
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let (l1_items, l1_is_content) = got_l1.expect("应收到 seq=2 的 L1 结果");
        assert!(!l1_is_content);
        assert!(l1_items.iter().any(|i| i.title == "产品规划_2026.md"));

        // 2. 测试 L2 实时内容搜索
        service.submit_query(3, "g 极速文件 ext:md".to_string());
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_l2 = None;
        while Instant::now() < deadline {
            if let Ok(FileSearchEvent::Results { seq, items, is_content, .. }) = rx.try_recv() {
                if seq == 3 {
                    got_l2 = Some((items, is_content));
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let (l2_items, l2_is_content) = got_l2.expect("应收到 seq=3 的 L2 内容结果");
        assert!(l2_is_content);
        assert!(l2_items.iter().any(|i| i.title == "产品规划_2026.md"));

        drop(service);
        let _ = fs::remove_dir_all(&root);
    }
}

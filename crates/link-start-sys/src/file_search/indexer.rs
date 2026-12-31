use crate::file_search::arena::{CompactFileIndex, fnv1a_bytes, normalize_path_str};
use crate::storage::AppConfig;
use ignore::WalkBuilder;
use notify::{Event, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const DEFAULT_IGNORED_DIRS: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "__pycache__",
    ".venv",
    "venv",
    ".idea",
    ".vscode",
    ".cache",
    "Caches",
    "Cache",
    "Library",
    "$RECYCLE.BIN",
    "System Volume Information",
    "AppData",
];

/// 解析需要建索引的根目录，自动去重并剔除被祖先目录覆盖的子目录。
pub fn resolve_roots(config: &AppConfig) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();

    let mut push_if_dir = |p: PathBuf| {
        if p.is_dir() {
            let norm = normalize_path_str(&p);
            if seen.insert(norm) {
                candidates.push(p);
            }
        }
    };

    for dir in config.effective_file_search_dirs() {
        push_if_dir(dir);
    }
    if config.file_search.include_default_dirs {
        if let Some(p) = dirs::desktop_dir() {
            push_if_dir(p);
        }
        if let Some(p) = dirs::document_dir() {
            push_if_dir(p);
        }
        if let Some(p) = dirs::download_dir() {
            push_if_dir(p);
        }
    }

    // 短路径在前，便于剔除父子重叠（例如同时配了 `~` 和 `~/Documents`）
    candidates.sort_by_key(|p| p.as_os_str().len());
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in candidates {
        if roots.iter().any(|ancestor| path.starts_with(ancestor)) {
            continue;
        }
        roots.push(path);
    }
    roots
}

/// 组合索引根目录、排除目录和上限生成配置指纹，变更时自动失效旧快照。
pub fn compute_roots_hash(
    roots: &[PathBuf],
    exclude_dirs: &[String],
    max_entries: usize,
) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for r in roots {
        hash = fnv1a_bytes(hash, normalize_path_str(r).as_bytes());
        hash = fnv1a_bytes(hash, &[0]);
    }
    hash = fnv1a_bytes(hash, &[0xff]);
    let mut sorted_excl: Vec<&str> = exclude_dirs.iter().map(String::as_str).collect();
    sorted_excl.sort_unstable();
    for ex in sorted_excl {
        hash = fnv1a_bytes(hash, ex.as_bytes());
        hash = fnv1a_bytes(hash, &[0]);
    }
    fnv1a_bytes(hash, &(max_entries as u64).to_le_bytes())
}

pub fn build_exclude_set(extra: &[String]) -> HashSet<String> {
    let mut set: HashSet<String> = DEFAULT_IGNORED_DIRS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    for dir in extra {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            set.insert(trimmed.to_string());
        }
    }
    set
}

fn should_skip_path_component(name: &str, is_dir: bool, excluded: &HashSet<String>) -> bool {
    if name.starts_with('.') {
        return true;
    }
    if is_dir && excluded.contains(name) {
        return true;
    }
    false
}

fn is_app_bundle(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

fn path_has_ignored_ancestor(path: &Path, roots: &[PathBuf], excluded: &HashSet<String>) -> bool {
    let Some(root) = roots.iter().find(|r| path.starts_with(r)) else {
        return true;
    };
    let Ok(rel) = path.strip_prefix(root) else {
        return true;
    };

    let comps: Vec<_> = rel.components().collect();
    for (idx, comp) in comps.iter().enumerate() {
        let name = comp.as_os_str().to_string_lossy();
        let is_intermediate_dir = idx + 1 < comps.len();
        if name.starts_with('.') {
            return true;
        }
        if is_intermediate_dir && excluded.contains(name.as_ref()) {
            return true;
        }
        // macOS `.app` 包内部子路径一律跳过
        if is_intermediate_dir && name.to_ascii_lowercase().ends_with(".app") {
            return true;
        }
    }
    false
}

fn metadata_mtime_secs(meta: &fs::Metadata) -> u32 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().min(u64::from(u32::MAX)) as u32)
        .unwrap_or(0)
}

/// 使用 `ignore::WalkBuilder` 多线程并行扫描根目录，构建紧凑内存索引。
pub fn build_full_index(
    roots: &[PathBuf],
    exclude_dirs: &[String],
    max_entries: usize,
    cancel: &AtomicBool,
) -> CompactFileIndex {
    if roots.is_empty() || max_entries == 0 {
        return CompactFileIndex::default();
    }

    let excluded = Arc::new(build_exclude_set(exclude_dirs));
    let collected: Arc<Mutex<Vec<(PathBuf, bool, u32)>>> =
        Arc::new(Mutex::new(Vec::with_capacity(max_entries.min(65_536))));
    let count = Arc::new(AtomicUsize::new(0));
    let roots_set: Arc<HashSet<PathBuf>> = Arc::new(roots.iter().cloned().collect());

    let mut builder = WalkBuilder::new(&roots[0]);
    for extra_root in &roots[1..] {
        builder.add(extra_root);
    }

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 6))
        .unwrap_or(4);

    builder
        .hidden(true)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false)
        .parents(false)
        .follow_links(false)
        .threads(threads);

    let excl_filter = excluded.clone();
    let roots_filter = roots_set.clone();
    builder.filter_entry(move |entry| {
        let path = entry.path();
        if roots_filter.contains(path) {
            return true;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let name = entry.file_name().to_string_lossy();
        if should_skip_path_component(&name, is_dir, &excl_filter) {
            return false;
        }
        // 遇到 `.app` 包：如果父目录已是 `.app` 则阻断递归
        if let Some(parent) = path.parent() {
            if is_app_bundle(parent) {
                return false;
            }
        }
        true
    });

    let walker = builder.build_parallel();
    walker.run(|| {
        let collected = collected.clone();
        let count = count.clone();
        let roots_local = roots_set.clone();

        Box::new(move |entry_res| {
            if cancel.load(Ordering::Relaxed) {
                return ignore::WalkState::Quit;
            }
            let Ok(entry) = entry_res else {
                return ignore::WalkState::Continue;
            };
            let path = entry.path();
            if roots_local.contains(path) {
                return ignore::WalkState::Continue;
            }

            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let prev = count.fetch_add(1, Ordering::Relaxed);
            if prev >= max_entries {
                return ignore::WalkState::Quit;
            }

            let mtime = entry
                .metadata()
                .ok()
                .map(|m| metadata_mtime_secs(&m))
                .unwrap_or(0);

            if let Ok(mut guard) = collected.lock() {
                guard.push((path.to_path_buf(), is_dir, mtime));
            }

            if is_dir && is_app_bundle(path) {
                return ignore::WalkState::Skip;
            }
            ignore::WalkState::Continue
        })
    });

    let mut items = match Arc::try_unwrap(collected) {
        Ok(mutex) => mutex.into_inner().unwrap_or_default(),
        Err(arc) => arc.lock().map(|g| g.clone()).unwrap_or_default(),
    };

    // 按路径深度（组件数量）升序，确保父目录优先插入
    items.sort_unstable_by(|a, b| {
        a.0.components()
            .count()
            .cmp(&b.0.components().count())
            .then_with(|| a.0.as_os_str().cmp(b.0.as_os_str()))
    });

    let mut index = CompactFileIndex::with_capacity(items.len() + roots.len());
    for root in roots {
        index.add_root(root);
    }
    for (path, is_dir, mtime) in items {
        index.upsert_path(&path, is_dir, mtime);
    }

    index
}

/// 启动后台 `notify` 增量监听线程：收集变化路径并在 300ms 防抖窗口内批量更新内存索引。
/// 返回用于通知监听线程退出的 `stop_flag`。
pub fn spawn_index_watcher(
    roots: Vec<PathBuf>,
    exclude_dirs: Vec<String>,
    max_entries: usize,
    roots_hash: u64,
    snapshot_path: Option<PathBuf>,
    shared_index: Arc<RwLock<Arc<CompactFileIndex>>>,
    on_count_changed: Arc<dyn Fn(usize) + Send + Sync>,
) -> Arc<AtomicBool> {
    let stop_flag = Arc::new(AtomicBool::new(false));
    if roots.is_empty() {
        return stop_flag;
    }

    let stop_worker = stop_flag.clone();
    std::thread::Builder::new()
        .name("link-start-fs-watcher".into())
        .spawn(move || {
            let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
            let Ok(mut watcher) = notify::recommended_watcher(tx) else {
                tracing::warn!("初始化文件增量监听器失败，索引将仅依赖手动重建");
                return;
            };

            for root in &roots {
                if let Err(err) = watcher.watch(root, RecursiveMode::Recursive) {
                    tracing::warn!("监听目录失败 ({}): {err}", root.display());
                }
            }

            let excluded = build_exclude_set(&exclude_dirs);
            let mut pending: HashSet<PathBuf> = HashSet::new();
            let mut last_snapshot = Instant::now();
            let mut dirty_since_snapshot = false;

            while !stop_worker.load(Ordering::Relaxed) {
                match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(Ok(event)) => {
                        for path in event.paths {
                            if !path_has_ignored_ancestor(&path, &roots, &excluded) {
                                pending.insert(path);
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::debug!("notify 事件错误: {err}");
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !pending.is_empty() {
                            let batch: Vec<PathBuf> = pending.drain().collect();
                            let changed = apply_incremental_batch(
                                &shared_index,
                                &batch,
                                &roots,
                                &excluded,
                                max_entries,
                            );
                            if let Some(new_count) = changed {
                                dirty_since_snapshot = true;
                                on_count_changed(new_count);
                            }
                        }

                        // 增量变更后最多每 15 秒静默落盘一次快照，避免频繁写盘
                        if dirty_since_snapshot
                            && last_snapshot.elapsed() >= Duration::from_secs(15)
                        {
                            if let Some(ref snap_path) = snapshot_path {
                                let snapshot_ref =
                                    shared_index.read().ok().map(|guard| Arc::clone(&guard));
                                if let Some(idx) = snapshot_ref {
                                    if let Err(err) = idx.save_snapshot(snap_path, roots_hash) {
                                        tracing::warn!("保存增量文件索引快照失败: {err:#}");
                                    }
                                }
                            }
                            dirty_since_snapshot = false;
                            last_snapshot = Instant::now();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }

            drop(watcher);
        })
        .ok();

    stop_flag
}

fn apply_incremental_batch(
    shared_index: &Arc<RwLock<Arc<CompactFileIndex>>>,
    batch: &[PathBuf],
    roots: &[PathBuf],
    excluded: &HashSet<String>,
    max_entries: usize,
) -> Option<usize> {
    // 拷贝写时复制（仅在检测到真实磁盘变更时），避免长持写锁阻塞查询线程
    let current = shared_index.read().ok()?.clone();
    let mut updated = (*current).clone();
    let mut touched = false;

    for path in batch {
        if path_has_ignored_ancestor(path, roots, excluded) {
            continue;
        }
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                let is_dir = meta.is_dir();
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if should_skip_path_component(&name, is_dir, excluded) {
                    continue;
                }
                if updated.live_count() >= max_entries {
                    continue;
                }
                let mtime = metadata_mtime_secs(&meta);
                if updated.upsert_path(path, is_dir, mtime).is_some() {
                    touched = true;
                }
                // 新移入或复制进来的目录顺手补扫其子项，避免漏索引
                if is_dir && !is_app_bundle(path) {
                    scan_added_subtree(path, &mut updated, excluded, max_entries);
                }
            }
            Err(_) => {
                if updated.mark_deleted_subtree(path) > 0 {
                    touched = true;
                }
            }
        }
    }

    if !touched {
        return None;
    }

    if updated.needs_compaction() {
        updated = updated.compact();
    }

    let new_count = updated.live_count();
    if let Ok(mut guard) = shared_index.write() {
        *guard = Arc::new(updated);
    }
    Some(new_count)
}

fn scan_added_subtree(
    dir: &Path,
    index: &mut CompactFileIndex,
    excluded: &HashSet<String>,
    max_entries: usize,
) {
    let mut stack = vec![dir.to_path_buf()];
    let mut visited = 0usize;
    const MAX_SUBTREE_SCAN: usize = 5_000;

    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            if visited >= MAX_SUBTREE_SCAN || index.live_count() >= max_entries {
                return;
            }
            visited += 1;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let is_dir = meta.is_dir();
            if should_skip_path_component(&name, is_dir, excluded) {
                continue;
            }
            let mtime = metadata_mtime_secs(&meta);
            index.upsert_path(&path, is_dir, mtime);
            if is_dir && !is_app_bundle(&path) {
                stack.push(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn builds_full_index_respecting_excludes_and_limit() {
        let base = std::env::temp_dir().join(format!(
            "linkstart_indexer_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::create_dir_all(base.join("notes"));
        let _ = fs::create_dir_all(base.join("node_modules/pkg"));
        let _ = fs::create_dir_all(base.join(".hidden_dir"));
        let _ = fs::write(base.join("notes/计划.md"), "hello");
        let _ = fs::write(base.join("node_modules/pkg/index.js"), "ignored");
        let _ = fs::write(base.join(".hidden_dir/secret.txt"), "ignored");

        let cancel = AtomicBool::new(false);
        let idx = build_full_index(std::slice::from_ref(&base), &[], 1_000, &cancel);

        let q_ok = link_start_core::FileQuery::parse("f jihua", false).unwrap();
        let res_ok = idx.search_files(&q_ok, 10);
        assert_eq!(res_ok.len(), 1);
        assert_eq!(res_ok[0].title, "计划.md");

        let q_ign = link_start_core::FileQuery::parse("f index.js", false).unwrap();
        assert!(idx.search_files(&q_ign, 10).is_empty());

        let q_hid = link_start_core::FileQuery::parse("f secret", false).unwrap();
        assert!(idx.search_files(&q_hid, 10).is_empty());

        let _ = fs::remove_dir_all(&base);
    }
}

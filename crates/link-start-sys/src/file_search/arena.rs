use anyhow::{Context, Result};
use link_start_core::{
    Action, FileQuery, FileTypeFilter, IconSource, SearchItem, build_pinyin_keywords,
};
use memchr::{memmem, memrchr};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const NO_PARENT: u32 = u32::MAX;
pub const FLAG_IS_DIR: u16 = 1 << 0;
pub const FLAG_DELETED: u16 = 1 << 1;
pub const FLAG_HAS_HAN: u16 = 1 << 2;

const SNAPSHOT_MAGIC: &[u8; 4] = b"LSFX";
const SNAPSHOT_VERSION: u32 = 1;
const SNAPSHOT_HEADER_BYTES: usize = 4 + 4 + 8 + 4 * 5; // 36 bytes
const FILE_NODE_DISK_BYTES: usize = 22; // u32*3 + u16*3 + u32
const PINYIN_ENTRY_DISK_BYTES: usize = 16; // u32*3 + u16*2

const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

const PARALLEL_THRESHOLD: usize = 24_000;

/// 紧凑文件节点：固定尺寸连续存储于 `Vec<FileNode>`，避免为每个文件单独分配 `PathBuf` / `String`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileNode {
    pub parent: u32,
    pub name_offset: u32,
    pub lower_offset: u32,
    pub name_len: u16,
    pub lower_len: u16,
    pub flags: u16,
    pub mtime_secs: u32,
}

impl FileNode {
    #[inline]
    pub fn is_dir(&self) -> bool {
        self.flags & FLAG_IS_DIR != 0
    }

    #[inline]
    pub fn is_deleted(&self) -> bool {
        self.flags & FLAG_DELETED != 0
    }

    #[inline]
    pub fn has_han(&self) -> bool {
        self.flags & FLAG_HAS_HAN != 0
    }
}

/// 稀疏拼音索引项：仅包含中文字符的文件名才会写入，纯英文/代码文件零拼音内存开销。
/// 按 `node_id` 严格单调递增排列，支持 O(log K) 二分查找。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinyinEntry {
    pub node_id: u32,
    pub full_offset: u32,
    pub init_offset: u32,
    pub full_len: u16,
    pub init_len: u16,
}

/// L1 紧凑内存文件索引（Arena 布局 + 稀疏中文拼音表 + 二进制快照持久化）。
#[derive(Debug, Clone, Default)]
pub struct CompactFileIndex {
    pub(crate) nodes: Vec<FileNode>,
    pub(crate) name_arena: Vec<u8>,
    pub(crate) lower_arena: Vec<u8>,
    pub(crate) pinyin_entries: Vec<PinyinEntry>,
    pub(crate) pinyin_arena: Vec<u8>,
    /// 路径 FNV-1a 64 位哈希 -> 节点 ID（用于 O(1) 增量更新与建树去重）
    path_index: HashMap<u64, u32>,
    /// 已注册根目录节点列表（`parent == NO_PARENT`）
    roots: Vec<u32>,
    live_count: usize,
    tombstone_count: usize,
}

impl CompactFileIndex {
    pub fn with_capacity(estimated_nodes: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(estimated_nodes),
            name_arena: Vec::with_capacity(estimated_nodes.saturating_mul(24)),
            lower_arena: Vec::with_capacity(estimated_nodes.saturating_mul(24)),
            pinyin_entries: Vec::new(),
            pinyin_arena: Vec::new(),
            path_index: HashMap::with_capacity(estimated_nodes),
            roots: Vec::new(),
            live_count: 0,
            tombstone_count: 0,
        }
    }

    #[inline]
    pub fn live_count(&self) -> usize {
        self.live_count
    }

    #[inline]
    pub fn total_nodes(&self) -> usize {
        self.nodes.len()
    }

    #[inline]
    pub fn tombstone_count(&self) -> usize {
        self.tombstone_count
    }

    /// 估算内存占用（字节），便于观测与单测校验。
    pub fn approx_memory_bytes(&self) -> usize {
        self.nodes.len() * std::mem::size_of::<FileNode>()
            + self.name_arena.len()
            + self.lower_arena.len()
            + self.pinyin_entries.len() * std::mem::size_of::<PinyinEntry>()
            + self.pinyin_arena.len()
    }

    /// 当 tombstone 占比超过约 16% 且绝对数量 > 1024 时触发无磁盘扫盘的内存压缩。
    pub fn needs_compaction(&self) -> bool {
        self.tombstone_count > 1_024 && self.tombstone_count * 6 > self.nodes.len()
    }

    /// 注册一个根目录节点（`parent == NO_PARENT`）；若已存在直接返回其 ID。
    pub fn add_root(&mut self, root: &Path) -> u32 {
        let norm = normalize_path_str(root);
        let hash = fnv1a_bytes(FNV_OFFSET_BASIS, norm.as_bytes());
        if let Some(&existing) = self.path_index.get(&hash) {
            if !self.nodes[existing as usize].is_deleted()
                && self.nodes[existing as usize].parent == NO_PARENT
            {
                return existing;
            }
        }

        let id = self.push_raw_node(NO_PARENT, &norm, true, 0, false);
        self.path_index.insert(hash, id);
        self.roots.push(id);
        id
    }

    /// 插入或更新单个路径（自动补齐位于已注册根目录下的祖先目录节点）。
    pub fn upsert_path(&mut self, path: &Path, is_dir: bool, mtime_secs: u32) -> Option<u32> {
        let norm = normalize_path_str(path);
        let hash = fnv1a_bytes(FNV_OFFSET_BASIS, norm.as_bytes());

        if let Some(&existing) = self.path_index.get(&hash) {
            let existing_node = self.nodes[existing as usize];
            if !existing_node.is_deleted() && self.reconstruct_path_matches(existing, &norm) {
                if existing_node.is_dir() == is_dir {
                    self.nodes[existing as usize].mtime_secs = mtime_secs;
                    return Some(existing);
                }
                // 同路径从文件变为目录或反之：先删旧节点再重建
                self.mark_deleted_by_id(existing);
            }
        }

        let parent_path = path.parent()?;
        let parent_id = self.ensure_parent_dir(parent_path)?;
        let file_name = path.file_name()?.to_string_lossy();
        if file_name.is_empty() {
            return None;
        }

        let id = self.push_raw_node(parent_id, &file_name, is_dir, mtime_secs, true);
        self.path_index.insert(hash, id);
        self.live_count += 1;
        Some(id)
    }

    fn ensure_parent_dir(&mut self, dir: &Path) -> Option<u32> {
        let norm = normalize_path_str(dir);
        let hash = fnv1a_bytes(FNV_OFFSET_BASIS, norm.as_bytes());
        if let Some(&existing) = self.path_index.get(&hash) {
            if !self.nodes[existing as usize].is_deleted()
                && self.reconstruct_path_matches(existing, &norm)
            {
                return Some(existing);
            }
        }

        // 不在任何已注册根目录下时停止递归，防止越界录入
        if !self.is_under_any_root(&norm) {
            return None;
        }

        let grand_parent = dir.parent()?;
        let grand_parent_id = self.ensure_parent_dir(grand_parent)?;
        let name = dir.file_name()?.to_string_lossy();
        if name.is_empty() {
            return None;
        }

        let id = self.push_raw_node(grand_parent_id, &name, true, 0, true);
        self.path_index.insert(hash, id);
        self.live_count += 1;
        Some(id)
    }

    fn is_under_any_root(&self, norm_path: &str) -> bool {
        for &root_id in &self.roots {
            let root_str = self.node_name(root_id as usize);
            if norm_path == root_str {
                return true;
            }
            if let Some(rest) = norm_path.strip_prefix(root_str) {
                if root_str.ends_with(std::path::MAIN_SEPARATOR)
                    || rest.starts_with(std::path::MAIN_SEPARATOR)
                {
                    return true;
                }
            }
        }
        false
    }

    fn push_raw_node(
        &mut self,
        parent: u32,
        name: &str,
        is_dir: bool,
        mtime_secs: u32,
        index_pinyin: bool,
    ) -> u32 {
        let id = self.nodes.len() as u32;
        let truncated_name = truncate_utf8_to_u16(name);
        let lower = truncated_name.to_lowercase();
        let truncated_lower = truncate_utf8_to_u16(&lower);

        let name_offset = self.name_arena.len() as u32;
        self.name_arena.extend_from_slice(truncated_name.as_bytes());
        let lower_offset = self.lower_arena.len() as u32;
        self.lower_arena
            .extend_from_slice(truncated_lower.as_bytes());

        let mut flags: u16 = if is_dir { FLAG_IS_DIR } else { 0 };

        if index_pinyin && !truncated_name.is_ascii() {
            let py_list = build_pinyin_keywords(truncated_name);
            if !py_list.is_empty() {
                flags |= FLAG_HAS_HAN;
                let full_str = truncate_utf8_to_u16(&py_list[0]);
                let init_str = py_list
                    .get(1)
                    .map(|s| truncate_utf8_to_u16(s))
                    .unwrap_or(full_str);

                let full_offset = self.pinyin_arena.len() as u32;
                self.pinyin_arena.extend_from_slice(full_str.as_bytes());
                let init_offset = self.pinyin_arena.len() as u32;
                self.pinyin_arena.extend_from_slice(init_str.as_bytes());

                self.pinyin_entries.push(PinyinEntry {
                    node_id: id,
                    full_offset,
                    init_offset,
                    full_len: full_str.len() as u16,
                    init_len: init_str.len() as u16,
                });
            }
        }

        self.nodes.push(FileNode {
            parent,
            name_offset,
            lower_offset,
            name_len: truncated_name.len() as u16,
            lower_len: truncated_lower.len() as u16,
            flags,
            mtime_secs,
        });

        id
    }

    /// 标记指定路径（及若是目录则其全部后代）为已删除 tombstone，返回本次移除条目数。
    pub fn mark_deleted_subtree(&mut self, path: &Path) -> usize {
        let norm = normalize_path_str(path);
        let hash = fnv1a_bytes(FNV_OFFSET_BASIS, norm.as_bytes());
        let Some(&target_id) = self.path_index.get(&hash) else {
            return 0;
        };
        if self.nodes[target_id as usize].is_deleted()
            || !self.reconstruct_path_matches(target_id, &norm)
        {
            return 0;
        }
        self.mark_deleted_by_id(target_id)
    }

    fn mark_deleted_by_id(&mut self, target_id: u32) -> usize {
        let idx = target_id as usize;
        if idx >= self.nodes.len() || self.nodes[idx].is_deleted() {
            return 0;
        }

        // 非目录节点 O(1) 删除
        if !self.nodes[idx].is_dir() {
            let norm = self.reconstruct_path_string(target_id);
            let hash = fnv1a_bytes(FNV_OFFSET_BASIS, norm.as_bytes());
            self.path_index.remove(&hash);
            self.nodes[idx].flags |= FLAG_DELETED;
            if self.nodes[idx].parent != NO_PARENT {
                self.live_count = self.live_count.saturating_sub(1);
            }
            self.tombstone_count += 1;
            return 1;
        }

        // 目录节点：因父节点 ID 恒小于子节点 ID，单遍线性标记整棵子树（O(N) 且无递归栈溢出风险）
        let mut in_subtree = vec![false; self.nodes.len()];
        in_subtree[idx] = true;
        let mut removed = 0usize;

        for i in idx..self.nodes.len() {
            let node = self.nodes[i];
            if node.is_deleted() {
                continue;
            }
            let is_hit = in_subtree[i]
                || (node.parent != NO_PARENT
                    && (node.parent as usize) < i
                    && in_subtree[node.parent as usize]);
            if is_hit {
                in_subtree[i] = true;
                let norm = self.reconstruct_path_string(i as u32);
                let hash = fnv1a_bytes(FNV_OFFSET_BASIS, norm.as_bytes());
                self.path_index.remove(&hash);
                self.nodes[i].flags |= FLAG_DELETED;
                if node.parent != NO_PARENT {
                    self.live_count = self.live_count.saturating_sub(1);
                }
                self.tombstone_count += 1;
                removed += 1;
            }
        }

        removed
    }

    /// 内存级 O(N) 压缩：清理所有 tombstone 碎片，无需重新扫盘。
    pub fn compact(&self) -> Self {
        let mut next = CompactFileIndex::with_capacity(self.live_count + self.roots.len());
        let mut old_to_new: Vec<u32> = vec![NO_PARENT; self.nodes.len()];
        let mut new_hashes: Vec<u64> = Vec::with_capacity(self.live_count + self.roots.len());
        let mut new_ends_with_sep: Vec<bool> = Vec::with_capacity(self.live_count + self.roots.len());

        for (old_idx, node) in self.nodes.iter().enumerate() {
            if node.is_deleted() {
                continue;
            }
            let new_parent = if node.parent == NO_PARENT {
                NO_PARENT
            } else {
                let mapped = old_to_new[node.parent as usize];
                if mapped == NO_PARENT {
                    continue;
                }
                mapped
            };

            let raw_name = self.node_name(old_idx);
            let lower_name = self.node_lower(old_idx);

            let new_id = next.nodes.len() as u32;
            let name_offset = next.name_arena.len() as u32;
            next.name_arena.extend_from_slice(raw_name.as_bytes());
            let lower_offset = next.lower_arena.len() as u32;
            next.lower_arena.extend_from_slice(lower_name.as_bytes());

            if node.has_han() {
                if let Some((full, init)) = self.node_pinyin(old_idx as u32) {
                    let full_offset = next.pinyin_arena.len() as u32;
                    next.pinyin_arena.extend_from_slice(full.as_bytes());
                    let init_offset = next.pinyin_arena.len() as u32;
                    next.pinyin_arena.extend_from_slice(init.as_bytes());
                    next.pinyin_entries.push(PinyinEntry {
                        node_id: new_id,
                        full_offset,
                        init_offset,
                        full_len: full.len() as u16,
                        init_len: init.len() as u16,
                    });
                }
            }

            next.nodes.push(FileNode {
                parent: new_parent,
                name_offset,
                lower_offset,
                name_len: raw_name.len() as u16,
                lower_len: lower_name.len() as u16,
                flags: node.flags & !FLAG_DELETED,
                mtime_secs: node.mtime_secs,
            });

            let hash = if new_parent == NO_PARENT {
                next.roots.push(new_id);
                new_ends_with_sep.push(raw_name.ends_with(std::path::MAIN_SEPARATOR));
                fnv1a_bytes(FNV_OFFSET_BASIS, raw_name.as_bytes())
            } else {
                next.live_count += 1;
                new_ends_with_sep.push(false);
                combine_path_hash(
                    new_hashes[new_parent as usize],
                    new_ends_with_sep[new_parent as usize],
                    raw_name.as_bytes(),
                )
            };

            new_hashes.push(hash);
            next.path_index.insert(hash, new_id);
            old_to_new[old_idx] = new_id;
        }

        next
    }

    #[inline]
    pub fn node_name(&self, idx: usize) -> &str {
        let n = self.nodes[idx];
        let start = n.name_offset as usize;
        let end = start + n.name_len as usize;
        // 写入时均源自合法 `&str`，快照加载时已校验边界与 UTF-8 合法性
        std::str::from_utf8(&self.name_arena[start..end]).unwrap_or("")
    }

    #[inline]
    pub fn node_lower(&self, idx: usize) -> &str {
        let n = self.nodes[idx];
        let start = n.lower_offset as usize;
        let end = start + n.lower_len as usize;
        std::str::from_utf8(&self.lower_arena[start..end]).unwrap_or("")
    }

    #[inline]
    fn node_pinyin(&self, node_id: u32) -> Option<(&str, &str)> {
        let pos = self
            .pinyin_entries
            .binary_search_by_key(&node_id, |e| e.node_id)
            .ok()?;
        let entry = self.pinyin_entries[pos];
        let full = std::str::from_utf8(
            &self.pinyin_arena[entry.full_offset as usize
                ..entry.full_offset as usize + entry.full_len as usize],
        )
        .ok()?;
        let init = std::str::from_utf8(
            &self.pinyin_arena[entry.init_offset as usize
                ..entry.init_offset as usize + entry.init_len as usize],
        )
        .ok()?;
        Some((full, init))
    }

    /// 沿父链还原单个节点的完整 `PathBuf`（仅对最终 Top-K 结果调用）。
    pub fn reconstruct_path(&self, id: u32) -> PathBuf {
        PathBuf::from(self.reconstruct_path_string(id))
    }

    pub fn reconstruct_path_string(&self, id: u32) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(8);
        let mut cur = id;
        let mut hops = 0usize;
        while cur != NO_PARENT && (cur as usize) < self.nodes.len() && hops < 256 {
            parts.push(self.node_name(cur as usize));
            cur = self.nodes[cur as usize].parent;
            hops += 1;
        }
        parts.reverse();

        let total_len: usize = parts.iter().map(|s| s.len() + 1).sum();
        let mut out = String::with_capacity(total_len);
        for (i, part) in parts.into_iter().enumerate() {
            if i == 0 {
                out.push_str(part);
            } else {
                if !out.ends_with(std::path::MAIN_SEPARATOR) {
                    out.push(std::path::MAIN_SEPARATOR);
                }
                out.push_str(part);
            }
        }
        out
    }

    fn reconstruct_path_matches(&self, id: u32, expected_norm: &str) -> bool {
        self.reconstruct_path_string(id) == expected_norm
    }

    /// 执行 L1 毫秒级文件名与路径检索。
    pub fn search_files(&self, query: &FileQuery, limit: usize) -> Vec<SearchItem> {
        if limit == 0 || self.nodes.is_empty() {
            return Vec::new();
        }

        let compiled = CompiledQuery::from_file_query(query);
        let now_secs = current_unix_secs();

        let mut scored: Vec<(u32, i64)> = if self.nodes.len() >= PARALLEL_THRESHOLD {
            self.nodes
                .par_chunks(8_192)
                .enumerate()
                .map(|(chunk_idx, chunk)| {
                    let base_id = (chunk_idx * 8_192) as u32;
                    let mut matcher = Matcher::new(Config::DEFAULT);
                    let mut buf = Vec::with_capacity(64);
                    let mut local: Vec<(u32, i64)> = Vec::new();

                    for (offset, node) in chunk.iter().enumerate() {
                        let id = base_id + offset as u32;
                        if let Some(score) = self.score_node(
                            id,
                            *node,
                            &compiled,
                            now_secs,
                            &mut matcher,
                            &mut buf,
                        ) {
                            local.push((id, score));
                        }
                    }

                    if local.len() > limit * 2 {
                        local.sort_unstable_by(|a, b| b.1.cmp(&a.1));
                        local.truncate(limit);
                    }
                    local
                })
                .reduce(Vec::new, |mut acc, mut part| {
                    acc.append(&mut part);
                    acc
                })
        } else {
            let mut matcher = Matcher::new(Config::DEFAULT);
            let mut buf = Vec::with_capacity(64);
            let mut local = Vec::new();
            for (idx, node) in self.nodes.iter().enumerate() {
                if let Some(score) = self.score_node(
                    idx as u32,
                    *node,
                    &compiled,
                    now_secs,
                    &mut matcher,
                    &mut buf,
                ) {
                    local.push((idx as u32, score));
                }
            }
            local
        };

        scored.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| {
                    self.nodes[a.0 as usize]
                        .name_len
                        .cmp(&self.nodes[b.0 as usize].name_len)
                })
                .then_with(|| {
                    self.node_lower(a.0 as usize)
                        .cmp(self.node_lower(b.0 as usize))
                })
        });
        scored.truncate(limit);

        scored
            .into_iter()
            .map(|(id, score)| self.build_search_item(id, score))
            .collect()
    }

    /// 为 L2 实时内容搜索从 L1 内存索引中毫秒级圈定候选文本文件，按修改时间倒序返回。
    pub fn collect_content_candidates(
        &self,
        query: &FileQuery,
        max_candidates: usize,
    ) -> Vec<PathBuf> {
        if max_candidates == 0 || self.nodes.is_empty() {
            return Vec::new();
        }

        let compiled = CompiledQuery::from_file_query(query);
        let has_explicit_ext = !compiled.extensions.is_empty();
        let now_secs = current_unix_secs();
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut buf = Vec::with_capacity(64);

        let mut hits: Vec<(u32, u32)> = Vec::new();
        for (idx, node) in self.nodes.iter().enumerate() {
            if node.is_deleted() || node.is_dir() || node.parent == NO_PARENT {
                continue;
            }
            let lower_name = self.node_lower(idx);
            if !has_explicit_ext && is_likely_binary_name(lower_name) {
                continue;
            }
            // 复用名称/扩展名/路径/排除词过滤规则
            if self
                .score_node(idx as u32, *node, &compiled, now_secs, &mut matcher, &mut buf)
                .is_some()
            {
                hits.push((idx as u32, node.mtime_secs));
            }
        }

        // 最近修改的文件优先扫描，大幅提升日常代码与文档搜索体感
        hits.sort_unstable_by(|a, b| b.1.cmp(&a.1));
        hits.truncate(max_candidates);

        hits.into_iter()
            .map(|(id, _)| self.reconstruct_path(id))
            .collect()
    }

    fn score_node(
        &self,
        id: u32,
        node: FileNode,
        compiled: &CompiledQuery,
        now_secs: u32,
        matcher: &mut Matcher,
        buf: &mut Vec<char>,
    ) -> Option<i64> {
        if node.is_deleted() || node.parent == NO_PARENT {
            return None;
        }

        let is_dir = node.is_dir();
        match compiled.type_filter {
            FileTypeFilter::Any => {}
            FileTypeFilter::FileOnly if is_dir => return None,
            FileTypeFilter::DirOnly if !is_dir => return None,
            _ => {}
        }

        let lower_name = self.node_lower(id as usize);
        let lower_bytes = lower_name.as_bytes();

        // 1. 扩展名过滤（零分配切片比对）
        if !compiled.extensions.is_empty() {
            if is_dir {
                return None;
            }
            let dot_pos = memrchr(b'.', lower_bytes)?;
            let ext = &lower_name[dot_pos + 1..];
            if !compiled.extensions.iter().any(|wanted| wanted == ext) {
                return None;
            }
        }

        // 2. 文件名排除词快筛
        for excl in &compiled.exclude_finders {
            if excl.find(lower_bytes).is_some() {
                return None;
            }
        }

        // 3. 正向关键词匹配（子串 -> 稀疏中文拼音 -> 子序列预筛 + nucleo 模糊打分）
        let mut raw_score: i64 = 0;

        if compiled.name_terms.is_empty() {
            // 仅过滤条件（如 `f ext:pdf` / `f in:docs`）
            raw_score = 400;
        } else {
            let mut pinyin_cache: Option<Option<(&str, &str)>> = None;
            let raw_name = self.node_name(id as usize);

            for term in &compiled.name_terms {
                let mut term_best: Option<i64> = None;

                // 3a. 极速 SIMD 小写子串匹配
                if let Some(pos) = term.finder.find(lower_bytes) {
                    let mut s = 500_i64;
                    if lower_bytes.len() == term.lower.len() {
                        s += 450;
                    } else if pos == 0 {
                        s += 240;
                    } else {
                        // 单词边界命中（如 `_` / `-` / `.` / 空格之后）加分
                        let prev = lower_bytes[pos - 1];
                        if matches!(prev, b'_' | b'-' | b'.' | b' ') {
                            s += 120;
                        } else {
                            s -= (pos as i64).min(80);
                        }
                    }
                    term_best = Some(s);
                }

                // 3b. 中文稀疏拼音匹配（仅 has_han && 查询词含 ASCII 字母时触发）
                if term_best.is_none() && node.has_han() && term.is_ascii {
                    let py_opt = *pinyin_cache.get_or_insert_with(|| self.node_pinyin(id));
                    if let Some((full, init)) = py_opt {
                        if let Some(pos) = term.finder.find(init.as_bytes()) {
                            let bonus = if init.len() == term.lower.len() {
                                360
                            } else if pos == 0 {
                                200
                            } else {
                                90
                            };
                            term_best = Some(350 + bonus);
                        } else if let Some(pos) = term.finder.find(full.as_bytes()) {
                            let bonus = if full.len() == term.lower.len() {
                                320
                            } else if pos == 0 {
                                180
                            } else {
                                70
                            };
                            term_best = Some(320 + bonus);
                        }
                    }
                }

                // 3c. 模糊回退（先极快子序列字节预筛，过滤 98% 无关项后再走 nucleo-matcher）
                if term_best.is_none() && term.lower.len() >= 2 {
                    if is_subsequence(term.lower.as_bytes(), lower_bytes) {
                        if let Some(fuzzy) =
                            term.pattern.score(Utf32Str::new(raw_name, buf), matcher)
                        {
                            term_best = Some(140 + (i64::from(fuzzy) / 2).min(280));
                        }
                    } else if node.has_han() && term.is_ascii {
                        let py_opt = *pinyin_cache.get_or_insert_with(|| self.node_pinyin(id));
                        if let Some((full, _)) = py_opt {
                            if is_subsequence(term.lower.as_bytes(), full.as_bytes()) {
                                if let Some(fuzzy) =
                                    term.pattern.score(Utf32Str::new(full, buf), matcher)
                                {
                                    term_best = Some(120 + (i64::from(fuzzy) / 3).min(220));
                                }
                            }
                        }
                    }
                }

                // AND 语义：任意一个词不命中即淘汰
                raw_score += term_best?;
            }

            raw_score /= compiled.name_terms.len() as i64;
        }

        // 4. 延迟路径校验（仅当需要 `in:` 路径过滤或有排除词时，才拼装路径并校验）
        if !compiled.path_finders.is_empty() || !compiled.exclude_finders.is_empty() {
            let full_lower = self.reconstruct_path_string(id).to_lowercase();
            let full_bytes = full_lower.as_bytes();
            for pf in &compiled.path_finders {
                if pf.find(full_bytes).is_none() {
                    return None;
                }
            }
            for excl in &compiled.exclude_finders {
                if excl.find(full_bytes).is_some() {
                    return None;
                }
            }
        }

        // 5. 新鲜度、目录微调与长度惩罚
        if is_dir {
            raw_score += 25;
        }
        if node.mtime_secs > 0 && now_secs >= node.mtime_secs {
            let age = now_secs - node.mtime_secs;
            if age <= 7 * 86_400 {
                raw_score += 45;
            } else if age <= 30 * 86_400 {
                raw_score += 20;
            }
        }
        raw_score -= (lower_name.len() as i64).min(60) / 2;

        // 6. 显式 `f ` 模式给高分置顶；无前缀混搜把分值控制在 180..=660，避免压过应用和计算器
        let final_score = if compiled.explicit_prefix {
            1_400 + raw_score.max(0)
        } else {
            180 + (raw_score.clamp(0, 1_000) * 480) / 1_000
        };

        Some(final_score)
    }

    fn build_search_item(&self, id: u32, score: i64) -> SearchItem {
        let node = self.nodes[id as usize];
        let name = self.node_name(id as usize).to_string();
        let path = self.reconstruct_path(id);
        let subtitle = path.to_string_lossy().into_owned();
        let item_id = format!("file:{subtitle}");
        let is_dir = node.is_dir();

        let (icon, badge) = if is_dir {
            (IconSource::Builtin("folder".into()), "目录")
        } else {
            (IconSource::Builtin("file".into()), "文件")
        };

        SearchItem::new(item_id, name, Action::OpenPath(path.clone()))
            .with_subtitle(subtitle)
            .with_icon(icon)
            .with_secondary_action(Action::RevealInFileManager(path))
            .with_badge(badge)
            .with_score(score)
    }

    /// 原子持久化紧凑二进制快照到磁盘（写入前自动剔除 tombstones）。
    pub fn save_snapshot(&self, path: &Path, roots_hash: u64) -> Result<()> {
        let owned_clean;
        let index = if self.tombstone_count > 0 {
            owned_clean = self.compact();
            &owned_clean
        } else {
            self
        };

        let total_size = SNAPSHOT_HEADER_BYTES
            + index.nodes.len() * FILE_NODE_DISK_BYTES
            + index.pinyin_entries.len() * PINYIN_ENTRY_DISK_BYTES
            + index.name_arena.len()
            + index.lower_arena.len()
            + index.pinyin_arena.len();

        let mut buf = Vec::with_capacity(total_size);
        buf.extend_from_slice(SNAPSHOT_MAGIC);
        buf.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
        buf.extend_from_slice(&roots_hash.to_le_bytes());
        buf.extend_from_slice(&(index.nodes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(index.name_arena.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(index.lower_arena.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(index.pinyin_entries.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(index.pinyin_arena.len() as u32).to_le_bytes());

        for n in &index.nodes {
            buf.extend_from_slice(&n.parent.to_le_bytes());
            buf.extend_from_slice(&n.name_offset.to_le_bytes());
            buf.extend_from_slice(&n.lower_offset.to_le_bytes());
            buf.extend_from_slice(&n.name_len.to_le_bytes());
            buf.extend_from_slice(&n.lower_len.to_le_bytes());
            buf.extend_from_slice(&n.flags.to_le_bytes());
            buf.extend_from_slice(&n.mtime_secs.to_le_bytes());
        }

        for p in &index.pinyin_entries {
            buf.extend_from_slice(&p.node_id.to_le_bytes());
            buf.extend_from_slice(&p.full_offset.to_le_bytes());
            buf.extend_from_slice(&p.init_offset.to_le_bytes());
            buf.extend_from_slice(&p.full_len.to_le_bytes());
            buf.extend_from_slice(&p.init_len.to_le_bytes());
        }

        buf.extend_from_slice(&index.name_arena);
        buf.extend_from_slice(&index.lower_arena);
        buf.extend_from_slice(&index.pinyin_arena);

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建索引快照目录失败: {}", parent.display()))?;
        }
        let tmp = path.with_extension("bin.tmp");
        fs::write(&tmp, &buf)
            .with_context(|| format!("写入文件索引临时快照失败: {}", tmp.display()))?;
        fs::rename(&tmp, path)
            .with_context(|| format!("原子替换文件索引快照失败: {}", path.display()))?;
        Ok(())
    }

    /// 从磁盘加载并校验二进制快照；若文件不存在、配置已变更或数据损坏则返回 `Ok(None)`。
    pub fn load_snapshot(path: &Path, expected_roots_hash: u64) -> Result<Option<Self>> {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).context("读取文件索引快照失败"),
        };

        if bytes.len() < SNAPSHOT_HEADER_BYTES || &bytes[0..4] != SNAPSHOT_MAGIC {
            return Ok(None);
        }

        let mut cursor = 4usize;
        let version = read_u32_le(&bytes, &mut cursor)?;
        if version != SNAPSHOT_VERSION {
            return Ok(None);
        }
        let roots_hash = read_u64_le(&bytes, &mut cursor)?;
        if roots_hash != expected_roots_hash {
            return Ok(None);
        }

        let nodes_len = read_u32_le(&bytes, &mut cursor)? as usize;
        let name_arena_len = read_u32_le(&bytes, &mut cursor)? as usize;
        let lower_arena_len = read_u32_le(&bytes, &mut cursor)? as usize;
        let pinyin_entries_len = read_u32_le(&bytes, &mut cursor)? as usize;
        let pinyin_arena_len = read_u32_le(&bytes, &mut cursor)? as usize;

        let expected_total = SNAPSHOT_HEADER_BYTES
            .checked_add(nodes_len.checked_mul(FILE_NODE_DISK_BYTES).unwrap_or(usize::MAX))
            .and_then(|v| {
                v.checked_add(
                    pinyin_entries_len
                        .checked_mul(PINYIN_ENTRY_DISK_BYTES)
                        .unwrap_or(usize::MAX),
                )
            })
            .and_then(|v| v.checked_add(name_arena_len))
            .and_then(|v| v.checked_add(lower_arena_len))
            .and_then(|v| v.checked_add(pinyin_arena_len));

        if expected_total != Some(bytes.len()) {
            return Ok(None);
        }

        let mut nodes = Vec::with_capacity(nodes_len);
        for i in 0..nodes_len {
            let parent = read_u32_le(&bytes, &mut cursor)?;
            let name_offset = read_u32_le(&bytes, &mut cursor)?;
            let lower_offset = read_u32_le(&bytes, &mut cursor)?;
            let name_len = read_u16_le(&bytes, &mut cursor)?;
            let lower_len = read_u16_le(&bytes, &mut cursor)?;
            let flags = read_u16_le(&bytes, &mut cursor)?;
            let mtime_secs = read_u32_le(&bytes, &mut cursor)?;

            if parent != NO_PARENT && (parent as usize) >= i {
                return Ok(None);
            }
            if (name_offset as usize)
                .checked_add(name_len as usize)
                .is_none_or(|end| end > name_arena_len)
            {
                return Ok(None);
            }
            if (lower_offset as usize)
                .checked_add(lower_len as usize)
                .is_none_or(|end| end > lower_arena_len)
            {
                return Ok(None);
            }

            nodes.push(FileNode {
                parent,
                name_offset,
                lower_offset,
                name_len,
                lower_len,
                flags,
                mtime_secs,
            });
        }

        let mut pinyin_entries = Vec::with_capacity(pinyin_entries_len);
        let mut prev_node_id: Option<u32> = None;
        for _ in 0..pinyin_entries_len {
            let node_id = read_u32_le(&bytes, &mut cursor)?;
            let full_offset = read_u32_le(&bytes, &mut cursor)?;
            let init_offset = read_u32_le(&bytes, &mut cursor)?;
            let full_len = read_u16_le(&bytes, &mut cursor)?;
            let init_len = read_u16_le(&bytes, &mut cursor)?;

            if (node_id as usize) >= nodes_len
                || prev_node_id.is_some_and(|prev| node_id <= prev)
                || (full_offset as usize)
                    .checked_add(full_len as usize)
                    .is_none_or(|end| end > pinyin_arena_len)
                || (init_offset as usize)
                    .checked_add(init_len as usize)
                    .is_none_or(|end| end > pinyin_arena_len)
            {
                return Ok(None);
            }
            prev_node_id = Some(node_id);

            pinyin_entries.push(PinyinEntry {
                node_id,
                full_offset,
                init_offset,
                full_len,
                init_len,
            });
        }

        let name_arena = bytes[cursor..cursor + name_arena_len].to_vec();
        cursor += name_arena_len;
        let lower_arena = bytes[cursor..cursor + lower_arena_len].to_vec();
        cursor += lower_arena_len;
        let pinyin_arena = bytes[cursor..cursor + pinyin_arena_len].to_vec();

        if std::str::from_utf8(&name_arena).is_err()
            || std::str::from_utf8(&lower_arena).is_err()
            || std::str::from_utf8(&pinyin_arena).is_err()
        {
            return Ok(None);
        }

        // O(N) 递推重建 path_index，无需为每个节点重新分配 PathBuf
        let mut path_index = HashMap::with_capacity(nodes_len);
        let mut roots = Vec::new();
        let mut live_count = 0usize;
        let mut node_hashes: Vec<u64> = Vec::with_capacity(nodes_len);
        let mut ends_with_sep: Vec<bool> = Vec::with_capacity(nodes_len);

        for (i, node) in nodes.iter().enumerate() {
            let start = node.name_offset as usize;
            let end = start + node.name_len as usize;
            let name_bytes = &name_arena[start..end];
            let hash = if node.parent == NO_PARENT {
                roots.push(i as u32);
                ends_with_sep.push(
                    name_bytes.last().copied() == Some(std::path::MAIN_SEPARATOR as u8),
                );
                fnv1a_bytes(FNV_OFFSET_BASIS, name_bytes)
            } else {
                live_count += 1;
                ends_with_sep.push(false);
                combine_path_hash(
                    node_hashes[node.parent as usize],
                    ends_with_sep[node.parent as usize],
                    name_bytes,
                )
            };
            node_hashes.push(hash);
            if !node.is_deleted() {
                path_index.insert(hash, i as u32);
            }
        }

        Ok(Some(Self {
            nodes,
            name_arena,
            lower_arena,
            pinyin_entries,
            pinyin_arena,
            path_index,
            roots,
            live_count,
            tombstone_count: 0,
        }))
    }
}

struct CompiledNameTerm {
    lower: String,
    finder: memmem::Finder<'static>,
    is_ascii: bool,
    pattern: Pattern,
}

struct CompiledQuery {
    explicit_prefix: bool,
    type_filter: FileTypeFilter,
    extensions: Vec<String>,
    name_terms: Vec<CompiledNameTerm>,
    exclude_finders: Vec<memmem::Finder<'static>>,
    path_finders: Vec<memmem::Finder<'static>>,
}

impl CompiledQuery {
    fn from_file_query(query: &FileQuery) -> Self {
        let name_terms = query
            .name_terms
            .iter()
            .map(|raw| {
                let lower = raw.to_lowercase();
                let finder = memmem::Finder::new(lower.as_bytes()).into_owned();
                let is_ascii = lower.is_ascii();
                let pattern = Pattern::parse(raw, CaseMatching::Smart, Normalization::Smart);
                CompiledNameTerm {
                    lower,
                    finder,
                    is_ascii,
                    pattern,
                }
            })
            .collect();

        let exclude_finders = query
            .exclude_terms
            .iter()
            .map(|t| memmem::Finder::new(t.as_bytes()).into_owned())
            .collect();

        let path_finders = query
            .path_filters
            .iter()
            .map(|t| memmem::Finder::new(t.as_bytes()).into_owned())
            .collect();

        Self {
            explicit_prefix: query.explicit_prefix,
            type_filter: query.type_filter,
            extensions: query.extensions.clone(),
            name_terms,
            exclude_finders,
            path_finders,
        }
    }
}

/// 极快子序列预筛（用于模糊匹配前过滤绝大多数无关文件名）。
#[inline]
fn is_subsequence(needle: &[u8], haystack: &[u8]) -> bool {
    if needle.len() > haystack.len() {
        return false;
    }
    let mut hi = 0usize;
    for &b in needle {
        let Some(offset) = memchr::memchr(b, &haystack[hi..]) else {
            return false;
        };
        hi += offset + 1;
    }
    true
}

/// L2 内容搜索默认跳过的常见二进制/媒体/归档/富文档后缀（用户显式指定 `ext:` 时不受此限）。
pub(crate) fn is_likely_binary_name(lower_name: &str) -> bool {
    let Some(dot) = memrchr(b'.', lower_name.as_bytes()) else {
        return false;
    };
    let ext = &lower_name[dot + 1..];
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "ico"
            | "icns"
            | "tif"
            | "tiff"
            | "heic"
            | "psd"
            | "mp3"
            | "wav"
            | "flac"
            | "aac"
            | "ogg"
            | "m4a"
            | "mp4"
            | "mov"
            | "mkv"
            | "avi"
            | "webm"
            | "zip"
            | "tar"
            | "gz"
            | "tgz"
            | "bz2"
            | "xz"
            | "7z"
            | "rar"
            | "dmg"
            | "pkg"
            | "iso"
            | "exe"
            | "dll"
            | "so"
            | "dylib"
            | "o"
            | "a"
            | "lib"
            | "rlib"
            | "rmeta"
            | "pdb"
            | "wasm"
            | "class"
            | "jar"
            | "pyc"
            | "pyo"
            | "ttf"
            | "otf"
            | "woff"
            | "woff2"
            | "pdf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "db"
            | "sqlite"
            | "sqlite3"
            | "bin"
            | "dat"
            | "lockb"
            | "car"
    )
}

pub(crate) fn normalize_path_str(path: &Path) -> String {
    let s = path.to_string_lossy();
    let sep = std::path::MAIN_SEPARATOR;
    let trimmed = s.trim_end_matches(sep);
    if trimmed.is_empty() {
        return sep.to_string();
    }
    // Windows 盘符根如 `C:\` 保留末尾分隔符
    #[cfg(target_os = "windows")]
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return format!("{trimmed}{sep}");
    }
    trimmed.to_string()
}

#[inline]
pub(crate) fn fnv1a_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

#[inline]
fn combine_path_hash(parent_hash: u64, parent_ends_with_sep: bool, name_bytes: &[u8]) -> u64 {
    let mut h = parent_hash;
    if !parent_ends_with_sep {
        h ^= u64::from(std::path::MAIN_SEPARATOR as u8);
        h = h.wrapping_mul(FNV_PRIME);
    }
    fnv1a_bytes(h, name_bytes)
}

fn truncate_utf8_to_u16(s: &str) -> &str {
    if s.len() <= u16::MAX as usize {
        return s;
    }
    let mut end = u16::MAX as usize;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn current_unix_secs() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs().min(u64::from(u32::MAX)) as u32)
        .unwrap_or(0)
}

fn read_u16_le(bytes: &[u8], cursor: &mut usize) -> Result<u16> {
    let slice: [u8; 2] = bytes[*cursor..*cursor + 2].try_into()?;
    *cursor += 2;
    Ok(u16::from_le_bytes(slice))
}

fn read_u32_le(bytes: &[u8], cursor: &mut usize) -> Result<u32> {
    let slice: [u8; 4] = bytes[*cursor..*cursor + 4].try_into()?;
    *cursor += 4;
    Ok(u32::from_le_bytes(slice))
}

fn read_u64_le(bytes: &[u8], cursor: &mut usize) -> Result<u64> {
    let slice: [u8; 8] = bytes[*cursor..*cursor + 8].try_into()?;
    *cursor += 8;
    Ok(u64::from_le_bytes(slice))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sample_root() -> PathBuf {
        std::env::temp_dir().join("linkstart_arena_unit_root")
    }

    #[test]
    fn supports_pinyin_fuzzy_modifiers_and_incremental_updates() {
        let root = sample_root();
        let mut idx = CompactFileIndex::with_capacity(16);
        idx.add_root(&root);

        let docs = root.join("docs");
        let src = root.join("src");
        idx.upsert_path(&docs, true, 100);
        idx.upsert_path(&src, true, 100);
        idx.upsert_path(&docs.join("2026季度汇报.pdf"), false, 200);
        idx.upsert_path(&docs.join("草稿_draft.pdf"), false, 150);
        idx.upsert_path(&src.join("link_start_ui.rs"), false, 300);

        // 1. 中文拼音首字母 + 扩展名过滤
        let q_py = FileQuery::parse("f jdhb ext:pdf", false).unwrap();
        let res_py = idx.search_files(&q_py, 10);
        assert_eq!(res_py.len(), 1);
        assert_eq!(res_py[0].title, "2026季度汇报.pdf");
        assert!(matches!(
            res_py[0].secondary_action,
            Some(Action::RevealInFileManager(_))
        ));
        assert_eq!(res_py[0].badge.as_deref(), Some("文件"));

        // 2. 模糊子序列匹配（lsui -> link_start_ui.rs）
        let q_fuzzy = FileQuery::parse("f lsui ext:rs", false).unwrap();
        let res_fuzzy = idx.search_files(&q_fuzzy, 10);
        assert_eq!(res_fuzzy.len(), 1);
        assert_eq!(res_fuzzy[0].title, "link_start_ui.rs");

        // 3. 排除词 + 路径限定
        let q_excl = FileQuery::parse("f ext:pdf in:docs !draft", false).unwrap();
        let res_excl = idx.search_files(&q_excl, 10);
        assert_eq!(res_excl.len(), 1);
        assert_eq!(res_excl[0].title, "2026季度汇报.pdf");

        // 4. 增量删除目录子树 + 压缩
        let removed = idx.mark_deleted_subtree(&docs);
        assert_eq!(removed, 3);
        assert_eq!(idx.live_count(), 2);
        let q_after = FileQuery::parse("f ext:pdf", false).unwrap();
        assert!(idx.search_files(&q_after, 10).is_empty());

        let compacted = idx.compact();
        assert_eq!(compacted.live_count(), 2);
        assert_eq!(compacted.tombstone_count(), 0);
        let res_after_compact = compacted.search_files(&q_fuzzy, 10);
        assert_eq!(res_after_compact.len(), 1);
        assert_eq!(res_after_compact[0].title, "link_start_ui.rs");
    }

    #[test]
    fn roundtrips_binary_snapshot_and_rebuilds_exact_path_hashes() {
        let root = sample_root().join("snap_case");
        let mut idx = CompactFileIndex::with_capacity(16);
        idx.add_root(&root);
        let target = root.join("sub").join("中文测试文件.md");
        idx.upsert_path(&target, false, 12345);

        let snap_file = std::env::temp_dir().join(format!(
            "linkstart_snapshot_test_{}.bin",
            std::process::id()
        ));
        let roots_hash = 0x1234_5678_9abc_def0;
        idx.save_snapshot(&snap_file, roots_hash).unwrap();

        // roots_hash 不一致时应自动失效
        assert!(
            CompactFileIndex::load_snapshot(&snap_file, roots_hash ^ 1)
                .unwrap()
                .is_none()
        );

        let mut loaded = CompactFileIndex::load_snapshot(&snap_file, roots_hash)
            .unwrap()
            .expect("快照应正常加载");
        let _ = fs::remove_file(&snap_file);

        assert_eq!(loaded.live_count(), 2);
        let q = FileQuery::parse("f zwcswj", false).unwrap();
        let res = loaded.search_files(&q, 10);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].title, "中文测试文件.md");

        // 验证递推重建出的 path_index 哈希与实时路径哈希完全一致，能准确执行增量删除
        assert_eq!(loaded.mark_deleted_subtree(&target), 1);
        assert!(loaded.search_files(&q, 10).is_empty());
    }

    #[test]
    fn handles_100k_entries_compactly_and_fast() {
        let root = sample_root().join("bench_100k");
        let mut idx = CompactFileIndex::with_capacity(100_500);
        let root_id = idx.add_root(&root);

        for dir_i in 0..200u32 {
            let dir_name = format!("module_{dir_i:03}");
            let dir_id = idx.push_raw_node(root_id, &dir_name, true, 1_700_000_000, false);
            idx.live_count += 1;
            for file_i in 0..500u32 {
                let name = if dir_i == 123 && file_i == 456 {
                    "everything_killer_engine.rs".to_string()
                } else {
                    format!("component_{dir_i:03}_{file_i:04}.rs")
                };
                idx.push_raw_node(dir_id, &name, false, 1_700_000_000 + file_i, false);
                idx.live_count += 1;
            }
        }

        assert!(idx.live_count() >= 100_000);
        // 10 万条节点 + 双 Arena 总内存应远低于 15MB
        let mem_mb = idx.approx_memory_bytes() as f64 / (1024.0 * 1024.0);
        assert!(mem_mb < 15.0, "内存占用超出预算: {mem_mb:.2} MB");

        let q = FileQuery::parse("f everything_killer ext:rs", false).unwrap();
        let t0 = Instant::now();
        let res = idx.search_files(&q, 30);
        let elapsed = t0.elapsed();

        assert_eq!(res.len(), 1);
        assert_eq!(res[0].title, "everything_killer_engine.rs");
        // debug 模式下也保持高速（release 下通常 < 2ms）
        assert!(
            elapsed.as_millis() < 250,
            "10 万条目查询过慢: {}ms",
            elapsed.as_millis()
        );
    }
}

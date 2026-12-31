use aho_corasick::AhoCorasickBuilder;
use link_start_core::{Action, FileQuery, IconSource, SearchItem};
use memchr::{memchr, memchr_iter, memrchr};
use rayon::prelude::*;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const BINARY_PROBE_BYTES: usize = 8 * 1024;
const MAX_MATCHES_PER_FILE: usize = 2;
const SNIPPET_MAX_CHARS: usize = 92;

/// L2 实时内容检索引擎：基于 `aho-corasick` + `memchr` SIMD 在候选文本文件中并行检索正文，
/// 支持 `AtomicBool` 即时中断、自动跳过二进制与超大文件，并输出行号与上下文摘要。
pub fn search_content(
    candidates: &[PathBuf],
    query: &FileQuery,
    max_file_size_bytes: u64,
    max_results: usize,
    cancel: &AtomicBool,
) -> Vec<SearchItem> {
    if candidates.is_empty() || query.content_terms.is_empty() || max_results == 0 {
        return Vec::new();
    }

    // 智能大小写：全部关键词都不含大写字母时忽略 ASCII 大小写，否则精确匹配（对标 ripgrep --smart-case）
    let smart_ignore_case = !query
        .content_terms
        .iter()
        .any(|t| t.chars().any(|c| c.is_uppercase()));

    let patterns: Vec<String> = if smart_ignore_case {
        query
            .content_terms
            .iter()
            .map(|t| t.to_lowercase())
            .collect()
    } else {
        query.content_terms.clone()
    };

    let Ok(ac) = AhoCorasickBuilder::new()
        .ascii_case_insensitive(smart_ignore_case)
        .build(&patterns)
    else {
        return Vec::new();
    };

    let term_count = patterns.len();
    let collected_count = AtomicUsize::new(0);

    let mut matches: Vec<(usize, SearchItem)> = candidates
        .par_iter()
        .enumerate()
        .map_init(
            || Vec::<u8>::with_capacity(64 * 1024),
            |buf, (cand_rank, path)| {
                if cancel.load(Ordering::Relaxed)
                    || collected_count.load(Ordering::Relaxed) >= max_results
                {
                    return Vec::new();
                }

                let hits = scan_single_file(
                    path,
                    &ac,
                    term_count,
                    max_file_size_bytes,
                    cancel,
                    buf,
                );
                if hits.is_empty() {
                    return Vec::new();
                }

                let prev = collected_count.fetch_add(hits.len(), Ordering::Relaxed);
                if prev >= max_results {
                    return Vec::new();
                }

                hits.into_iter()
                    .map(|mut item| {
                        // 越靠前的候选（最近修改）给轻微加分，保持稳定排序
                        item.score += (200_i64 - (cand_rank as i64).min(200)) / 2;
                        (cand_rank, item)
                    })
                    .collect()
            },
        )
        .reduce(Vec::new, |mut acc, mut part| {
            acc.append(&mut part);
            acc
        });

    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }

    matches.sort_by(|a, b| {
        b.1.score
            .cmp(&a.1.score)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.title.cmp(&b.1.title))
    });
    matches.truncate(max_results);
    matches.into_iter().map(|(_, item)| item).collect()
}

fn scan_single_file(
    path: &Path,
    ac: &aho_corasick::AhoCorasick,
    term_count: usize,
    max_file_size_bytes: u64,
    cancel: &AtomicBool,
    buf: &mut Vec<u8>,
) -> Vec<SearchItem> {
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }

    let Ok(meta) = fs::metadata(path) else {
        return Vec::new();
    };
    let len = meta.len();
    if !meta.is_file() || len == 0 || len > max_file_size_bytes {
        return Vec::new();
    }

    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };

    buf.clear();
    if buf.capacity() < len as usize {
        buf.reserve(len as usize - buf.capacity());
    }
    if file.read_to_end(buf).is_err() || buf.is_empty() {
        return Vec::new();
    }

    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }

    // 快速二进制文件检测：前 8KB 包含 NUL 字节直接判定为二进制跳过
    let probe_end = buf.len().min(BINARY_PROBE_BYTES);
    if memchr(0, &buf[..probe_end]).is_some() {
        return Vec::new();
    }

    if term_count == 1 {
        return collect_single_term_hits(path, buf, ac);
    }

    collect_multi_term_hits(path, buf, ac, term_count)
}

fn collect_single_term_hits(
    path: &Path,
    buf: &[u8],
    ac: &aho_corasick::AhoCorasick,
) -> Vec<SearchItem> {
    let mut results = Vec::new();
    let mut last_line_end = 0usize;

    for m in ac.find_iter(buf) {
        if m.start() < last_line_end {
            continue;
        }
        let (line_start, line_end) = line_bounds(buf, m.start(), m.end());
        last_line_end = line_end + 1;

        let line_no = memchr_iter(b'\n', &buf[..line_start]).count() + 1;
        let snippet = extract_snippet(&buf[line_start..line_end], m.start() - line_start);
        results.push(build_content_item(path, line_no, &snippet, 1_550));

        if results.len() >= MAX_MATCHES_PER_FILE {
            break;
        }
    }

    results
}

fn collect_multi_term_hits(
    path: &Path,
    buf: &[u8],
    ac: &aho_corasick::AhoCorasick,
    term_count: usize,
) -> Vec<SearchItem> {
    let mut file_seen = vec![false; term_count];
    let mut file_seen_count = 0usize;

    let mut cur_line_start = usize::MAX;
    let mut cur_line_end = 0usize;
    let mut cur_line_match_offset = 0usize;
    let mut cur_line_seen = vec![false; term_count];
    let mut cur_line_unique = 0usize;

    // 记录同一行命中多个词的最佳行，以及保底首个命中行
    let mut same_line_hits: Vec<(usize, usize, usize, usize)> = Vec::new(); // (unique_terms, line_start, line_end, rel_off)
    let mut fallback_hit: Option<(usize, usize, usize)> = None;

    let flush_line = |line_start: usize,
                      line_end: usize,
                      rel_off: usize,
                      unique: usize,
                      same_line_hits: &mut Vec<(usize, usize, usize, usize)>| {
        if line_start != usize::MAX && unique >= 2 {
            same_line_hits.push((unique, line_start, line_end, rel_off));
        }
    };

    for m in ac.find_iter(buf) {
        let pat_idx = m.pattern().as_usize();
        if !file_seen[pat_idx] {
            file_seen[pat_idx] = true;
            file_seen_count += 1;
        }

        let (ls, le) = line_bounds(buf, m.start(), m.end());
        let rel = m.start() - ls;
        if fallback_hit.is_none() {
            fallback_hit = Some((ls, le, rel));
        }

        if ls != cur_line_start {
            flush_line(
                cur_line_start,
                cur_line_end,
                cur_line_match_offset,
                cur_line_unique,
                &mut same_line_hits,
            );
            cur_line_start = ls;
            cur_line_end = le;
            cur_line_match_offset = rel;
            cur_line_seen.fill(false);
            cur_line_unique = 0;
        }

        if !cur_line_seen[pat_idx] {
            cur_line_seen[pat_idx] = true;
            cur_line_unique += 1;
        }

        // 若全文件关键词均已覆盖且已经攒够满分同行命中，即可提前结束该文件扫描
        if file_seen_count == term_count
            && same_line_hits.len() >= MAX_MATCHES_PER_FILE
            && same_line_hits.iter().all(|h| h.0 == term_count)
        {
            break;
        }
    }

    flush_line(
        cur_line_start,
        cur_line_end,
        cur_line_match_offset,
        cur_line_unique,
        &mut same_line_hits,
    );

    // 严格 AND 语义：文件必须包含全部 content_terms
    if file_seen_count < term_count {
        return Vec::new();
    }

    same_line_hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut results = Vec::new();
    if !same_line_hits.is_empty() {
        for (unique, ls, le, rel) in same_line_hits.into_iter().take(MAX_MATCHES_PER_FILE) {
            let line_no = memchr_iter(b'\n', &buf[..ls]).count() + 1;
            let snippet = extract_snippet(&buf[ls..le], rel);
            let bonus = if unique == term_count { 220 } else { 100 };
            results.push(build_content_item(path, line_no, &snippet, 1_550 + bonus));
        }
    } else if let Some((ls, le, rel)) = fallback_hit {
        let line_no = memchr_iter(b'\n', &buf[..ls]).count() + 1;
        let snippet = extract_snippet(&buf[ls..le], rel);
        results.push(build_content_item(path, line_no, &snippet, 1_450));
    }

    results
}

fn line_bounds(buf: &[u8], match_start: usize, match_end: usize) -> (usize, usize) {
    let start = memrchr(b'\n', &buf[..match_start]).map_or(0, |p| p + 1);
    let mut end = memchr(b'\n', &buf[match_end..]).map_or(buf.len(), |off| match_end + off);
    if end > start && buf[end - 1] == b'\r' {
        end -= 1;
    }
    (start, end)
}

fn extract_snippet(line_bytes: &[u8], match_byte_offset: usize) -> String {
    let raw = String::from_utf8_lossy(line_bytes);
    let trimmed_start_bytes = raw.len() - raw.trim_start().len();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= SNIPPET_MAX_CHARS {
        return trimmed.replace('\t', " ");
    }

    let rel_byte = match_byte_offset.saturating_sub(trimmed_start_bytes);
    let focus_char = trimmed
        .char_indices()
        .take_while(|(byte_idx, _)| *byte_idx < rel_byte)
        .count();

    let half = SNIPPET_MAX_CHARS / 2;
    let start = focus_char.saturating_sub(half);
    let end = (start + SNIPPET_MAX_CHARS).min(chars.len());
    let start = end.saturating_sub(SNIPPET_MAX_CHARS);

    let mut out = String::with_capacity(SNIPPET_MAX_CHARS + 6);
    if start > 0 {
        out.push('…');
    }
    for &c in &chars[start..end] {
        out.push(if c == '\t' { ' ' } else { c });
    }
    if end < chars.len() {
        out.push('…');
    }
    out
}

fn build_content_item(path: &Path, line_no: usize, snippet: &str, score: i64) -> SearchItem {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let path_str = path.to_string_lossy().into_owned();
    let id = format!("content:{path_str}:{line_no}");
    let subtitle = if snippet.is_empty() {
        path_str
    } else {
        format!("{snippet}  ·  {path_str}")
    };

    SearchItem::new(id, file_name, Action::OpenPath(path.to_path_buf()))
        .with_subtitle(subtitle)
        .with_icon(IconSource::Builtin("file".into()))
        .with_secondary_action(Action::RevealInFileManager(path.to_path_buf()))
        .with_badge(format!("行 {line_no}"))
        .with_score(score)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "linkstart_content_{tag}_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn searches_multi_term_content_and_skips_binary_files() {
        let dir = make_temp_dir("multi");
        let rust_file = dir.join("engine.rs");
        let md_file = dir.join("note.md");
        let bin_file = dir.join("blob.dat");

        fs::write(
            &rust_file,
            "fn init() {}\n// LinkStart async debounce pipeline\nlet x = 1;\n",
        )
        .unwrap();
        fs::write(&md_file, "# 架构文档\n支持中文全文内容检索与行号定位。\n").unwrap();
        fs::write(&bin_file, b"\x00\x01\x02async debounce binary\x00").unwrap();

        let candidates = vec![rust_file.clone(), md_file.clone(), bin_file];
        let cancel = AtomicBool::new(false);

        // 1. 多关键词智能忽略大小写 + 跳过二进制文件
        let q1 = FileQuery::parse("g async debounce", false).unwrap();
        let res1 = search_content(&candidates, &q1, 1024 * 1024, 10, &cancel);
        assert_eq!(res1.len(), 1);
        assert_eq!(res1[0].title, "engine.rs");
        assert_eq!(res1[0].badge.as_deref(), Some("行 2"));
        assert!(res1[0].subtitle.as_deref().unwrap().contains("debounce"));

        // 2. 中文内容搜索
        let q2 = FileQuery::parse("内容 行号定位", false).unwrap();
        let res2 = search_content(&candidates, &q2, 1024 * 1024, 10, &cancel);
        assert_eq!(res2.len(), 1);
        assert_eq!(res2[0].title, "note.md");
        assert_eq!(res2[0].badge.as_deref(), Some("行 2"));

        // 3. 取消标志置位后立即返回空结果
        cancel.store(true, Ordering::Relaxed);
        let res3 = search_content(&candidates, &q1, 1024 * 1024, 10, &cancel);
        assert!(res3.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_FRECENCY_BONUS: i64 = 350;

/// 单条目的历史使用统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub launch_count: u64,
    pub last_used_epoch_secs: u64,
}

/// 基于 Frecency（使用频次 + 时间衰减）的排序加权器。
///
/// 保持零文件 IO 依赖，仅提供纯 JSON 序列化/反序列化，由 `link-start-sys` 负责落盘。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageTracker {
    records: HashMap<String, UsageRecord>,
}

impl UsageTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// 记录一次启动/使用行为（使用当前系统时间）。
    pub fn record_launch(&mut self, item_id: &str) {
        self.record_launch_at(item_id, current_epoch_secs());
    }

    /// 在指定时间戳记录一次启动（便于单元测试做确定性验证）。
    pub fn record_launch_at(&mut self, item_id: &str, now_epoch_secs: u64) {
        let entry = self
            .records
            .entry(item_id.to_string())
            .or_insert(UsageRecord {
                launch_count: 0,
                last_used_epoch_secs: now_epoch_secs,
            });
        entry.launch_count = entry.launch_count.saturating_add(1);
        entry.last_used_epoch_secs = now_epoch_secs;
    }

    pub fn get(&self, item_id: &str) -> Option<&UsageRecord> {
        self.records.get(item_id)
    }

    /// 计算用于排序的 Frecency 加权分（有封顶，避免盖过精确标题匹配）。
    pub fn bonus(&self, item_id: &str) -> i64 {
        self.bonus_at(item_id, current_epoch_secs())
    }

    pub fn bonus_at(&self, item_id: &str, now_epoch_secs: u64) -> i64 {
        let Some(rec) = self.records.get(item_id) else {
            return 0;
        };

        let elapsed = now_epoch_secs.saturating_sub(rec.last_used_epoch_secs);
        let recency_weight: f64 = match elapsed {
            0..=3_600 => 4.0,          // 1 小时内
            3_601..=86_400 => 2.5,     // 24 小时内
            86_401..=604_800 => 1.5,   // 7 天内
            604_801..=2_592_000 => 1.0, // 30 天内
            _ => 0.5,
        };

        let freq_factor = (rec.launch_count as f64).ln_1p() * 45.0;
        let raw = (freq_factor * recency_weight).round() as i64;
        raw.clamp(0, MAX_FRECENCY_BONUS)
    }
}

pub fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

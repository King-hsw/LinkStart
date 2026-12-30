use crate::model::SearchItem;

/// 统一命令提供者抽象。
///
/// 支持两种数据模式：
/// 1. 静态/缓存型：通过 `items()` 返回可预建索引的条目（如本机应用），后台扫描完成后
///    调用 `SearchEngine::update_provider_items` 原子替换索引。
/// 2. 动态查询型：通过 `dynamic_query()` 按当前输入实时生成结果（如计算器、单位换算、
///    剪贴板或外部插件命令），默认返回空列表。
pub trait CommandProvider: Send + Sync {
    /// 全局唯一的 Provider 标识（如 `"builtin.apps"`、`"builtin.calculator"`）。
    fn id(&self) -> &str;

    /// 返回静态可缓存条目，用于预建拼音与模糊匹配索引。
    fn items(&self) -> Vec<SearchItem> {
        Vec::new()
    }

    /// 按当前用户输入实时计算候选条目，默认为空实现。
    fn dynamic_query(&self, _query: &str) -> Vec<SearchItem> {
        Vec::new()
    }
}

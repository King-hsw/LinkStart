use crate::model::SearchItem;
use serde::{Deserialize, Serialize};

/// 外部插件运行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PluginMode {
    /// 静态索引模式：启动或刷新时拉取一次条目，交由 `SearchEngine` 建索引并支持拼音/模糊匹配。
    #[default]
    Static,
    /// 动态查询模式：用户输入匹配 `keyword` 前缀时实时调用插件进程返回结果。
    Dynamic,
}

/// 外部插件清单（位于 `<data_dir>/plugins/<plugin_dir>/manifest.json`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    /// 动态模式下的触发前缀（例如 `"tr"`，输入 `tr hello` 时触发）。
    #[serde(default)]
    pub keyword: Option<String>,
    /// 可执行程序（相对于插件目录的脚本/二进制，或 PATH 中的解释器如 `python3` / `node`）。
    pub command: String,
    /// 传递给 `command` 的固定参数（如 `["run.py"]`）。
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub mode: PluginMode,
    /// 单次调用超时时间（毫秒），防止异常插件拖慢启动器。
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_version() -> String {
    "0.1.0".to_string()
}

fn default_timeout_ms() -> u64 {
    800
}

/// 宿主通过 stdin 发送给外部插件的标准 JSON 请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginRequest {
    ListItems,
    Query { input: String },
}

/// 外部插件通过 stdout 返回的标准 JSON 响应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PluginResponse {
    #[serde(default)]
    pub items: Vec<SearchItem>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Action;

    #[test]
    fn roundtrips_manifest_and_protocol_messages() {
        let raw_manifest = r#"{
            "id": "demo.hello",
            "name": "Hello Plugin",
            "keyword": "hi",
            "command": "python3",
            "args": ["run.py"],
            "mode": "dynamic"
        }"#;
        let manifest: PluginManifest = serde_json::from_str(raw_manifest).expect("valid manifest");
        assert_eq!(manifest.id, "demo.hello");
        assert_eq!(manifest.mode, PluginMode::Dynamic);
        assert_eq!(manifest.timeout_ms, 800);

        let req = PluginRequest::Query {
            input: "world".to_string(),
        };
        let req_json = serde_json::to_string(&req).expect("serialize req");
        assert!(req_json.contains("\"type\":\"query\""));

        let resp = PluginResponse {
            items: vec![SearchItem::new(
                "demo:1",
                "Hello world",
                Action::CopyToClipboard("Hello world".to_string()),
            )],
        };
        let resp_json = serde_json::to_string(&resp).expect("serialize resp");
        let parsed: PluginResponse = serde_json::from_str(&resp_json).expect("deserialize resp");
        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.items[0].title, "Hello world");
    }
}

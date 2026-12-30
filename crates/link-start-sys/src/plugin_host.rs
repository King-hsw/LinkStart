use anyhow::{Context, Result};
use link_start_core::{
    CommandProvider, PluginManifest, PluginMode, PluginRequest, PluginResponse, SearchItem,
};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 基于声明式 JSON 协议的外部进程插件适配器。
///
/// 通过实现 `CommandProvider`，任何语言（Python / Node / Go / Rust / Shell）
/// 只要按 `PluginRequest` / `PluginResponse` 读写 stdin/stdout，即可零侵入接入 Link Start。
pub struct ExternalPluginProvider {
    plugin_dir: PathBuf,
    manifest: PluginManifest,
}

impl ExternalPluginProvider {
    pub fn new(plugin_dir: PathBuf, manifest: PluginManifest) -> Self {
        Self {
            plugin_dir,
            manifest,
        }
    }

    pub fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn invoke(&self, request: &PluginRequest) -> Result<Vec<SearchItem>> {
        let req_bytes = serde_json::to_vec(request).context("序列化插件请求失败")?;

        let mut child = Command::new(&self.manifest.command)
            .args(&self.manifest.args)
            .current_dir(&self.plugin_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| {
                format!(
                    "启动外部插件进程失败 ({}: {})",
                    self.manifest.id, self.manifest.command
                )
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&req_bytes);
        }

        let deadline = Instant::now() + Duration::from_millis(self.manifest.timeout_ms.max(100));
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        anyhow::bail!("外部插件异常退出 ({}): {status}", self.manifest.id);
                    }
                    let mut out = String::new();
                    if let Some(mut stdout) = child.stdout.take() {
                        stdout.read_to_string(&mut out)?;
                    }
                    let parsed: PluginResponse =
                        serde_json::from_str(&out).context("解析插件响应 JSON 失败")?;
                    return Ok(parsed.items);
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        anyhow::bail!(
                            "外部插件执行超时 ({} > {}ms)",
                            self.manifest.id,
                            self.manifest.timeout_ms
                        );
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    let _ = child.kill();
                    return Err(err).context("等待外部插件进程失败");
                }
            }
        }
    }
}

impl CommandProvider for ExternalPluginProvider {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    fn items(&self) -> Vec<SearchItem> {
        if self.manifest.mode != PluginMode::Static {
            return Vec::new();
        }
        match self.invoke(&PluginRequest::ListItems) {
            Ok(items) => items,
            Err(err) => {
                tracing::warn!("加载静态插件失败 ({}): {err:#}", self.manifest.id);
                Vec::new()
            }
        }
    }

    fn dynamic_query(&self, query: &str) -> Vec<SearchItem> {
        if self.manifest.mode != PluginMode::Dynamic {
            return Vec::new();
        }

        let trimmed = query.trim();
        let input = match self.manifest.keyword.as_deref() {
            Some(kw) if !kw.is_empty() => {
                let Some((prefix, rest)) = trimmed.split_once(' ') else {
                    return Vec::new();
                };
                if !prefix.eq_ignore_ascii_case(kw) {
                    return Vec::new();
                }
                rest.trim().to_string()
            }
            _ => trimmed.to_string(),
        };

        if input.is_empty() {
            return Vec::new();
        }

        match self.invoke(&PluginRequest::Query { input }) {
            Ok(items) => items,
            Err(err) => {
                tracing::warn!("调用动态插件失败 ({}): {err:#}", self.manifest.id);
                Vec::new()
            }
        }
    }
}

/// 扫描 `<plugins_dir>/*/manifest.json` 并加载所有合法的外部插件。
pub fn discover_plugins(plugins_dir: &Path) -> Vec<ExternalPluginProvider> {
    let Ok(entries) = fs::read_dir(plugins_dir) else {
        return Vec::new();
    };

    let mut providers = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("manifest.json");
        if !manifest_path.is_file() {
            continue;
        }
        match fs::read_to_string(&manifest_path)
            .with_context(|| format!("读取插件清单失败: {}", manifest_path.display()))
            .and_then(|raw| {
                serde_json::from_str::<PluginManifest>(&raw)
                    .with_context(|| format!("解析插件清单失败: {}", manifest_path.display()))
            }) {
            Ok(manifest) => {
                providers.push(ExternalPluginProvider::new(dir, manifest));
            }
            Err(err) => {
                tracing::warn!("{err:#}");
            }
        }
    }

    providers
}

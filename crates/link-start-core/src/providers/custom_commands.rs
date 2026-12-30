use crate::model::{Action, IconSource, SearchItem};
use crate::provider::CommandProvider;
use serde::{Deserialize, Serialize};

/// 用户在 `config.json` 中自定义的静态快捷命令 / 书签 / 脚本条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomCommand {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub action: Action,
}

/// 将用户自定义的快捷命令列表暴露为标准静态 `CommandProvider`，自动参与拼音与模糊搜索。
pub struct CustomCommandsProvider {
    commands: Vec<CustomCommand>,
}

impl CustomCommandsProvider {
    pub fn new(commands: Vec<CustomCommand>) -> Self {
        Self { commands }
    }
}

impl CommandProvider for CustomCommandsProvider {
    fn id(&self) -> &str {
        "user.custom_commands"
    }

    fn items(&self) -> Vec<SearchItem> {
        self.commands
            .iter()
            .map(|cmd| {
                let icon = match &cmd.action {
                    Action::OpenUrl(_) => IconSource::Builtin("globe".into()),
                    Action::CopyToClipboard(_) => IconSource::Builtin("calculator".into()),
                    _ => IconSource::Builtin("settings".into()),
                };
                let mut item = SearchItem::new(
                    format!("custom:{}", cmd.id),
                    cmd.title.clone(),
                    cmd.action.clone(),
                )
                .with_keywords(cmd.keywords.clone())
                .with_icon(icon);

                if let Some(ref sub) = cmd.subtitle {
                    item = item.with_subtitle(sub.clone());
                }
                item
            })
            .collect()
    }
}

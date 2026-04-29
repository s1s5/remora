use anyhow::Result;
use serde::Deserialize;
use std::path::PathBuf;

/// プロジェクト設定 — チャンネルごとのマッピング
#[derive(Debug, Clone, Deserialize)]
pub struct ProjectConfig {
    /// DiscordチャンネルID (文字列として扱う)
    pub channel: String,
    /// プロジェクト名（表示用）
    pub name: String,
    /// SSHホスト
    pub ssh_host: String,
    /// SSHユーザー
    pub ssh_user: String,
    /// SSH秘密鍵パス
    pub ssh_key: PathBuf,
    /// SSHポート (デフォルト22)
    #[serde(default = "default_port")]
    pub ssh_port: u16,
    /// リモートの作業ディレクトリ
    pub workdir: String,
    /// 使用するエージェント (codex / claude / opencode)
    #[serde(default = "default_agent")]
    pub agent: String,
}

fn default_port() -> u16 {
    22
}

fn default_agent() -> String {
    "codex".to_string()
}

/// Discord設定
#[derive(Debug, Clone, Deserialize)]
pub struct DiscordConfig {
    pub token: String,
}

/// ルート設定
#[derive(Debug, Clone, Deserialize)]
pub struct RootConfig {
    pub discord: DiscordConfig,
    pub project: Vec<ProjectConfig>,
}

impl RootConfig {
    /// 設定ファイルを読み込む
    pub fn load(path: &str) -> Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let config: RootConfig = toml::from_str(&content)?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_toml() {
        let toml = r#"
[discord]
token = "test-token"

[[project]]
channel = "1234567890"
name = "project-a"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/project-a"
agent = "codex"

[[project]]
channel = "9876543210"
name = "project-b"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/project-b"
"#;

        let config: RootConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.project.len(), 2);
        assert_eq!(config.project[0].agent, "codex");
        assert_eq!(config.project[1].agent, "codex"); // default
        assert_eq!(config.project[0].ssh_port, 22); // default
    }
}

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
    /// エージェント起動オプション（例: codex: "--yolo --model gpt-4", claude: "--model claude-sonnet-4-6"）
    #[serde(default)]
    pub agent_opts: String,
    /// マージ先ブランチ (デフォルトmain)
    #[serde(default = "default_branch")]
    pub main_branch: String,
}

fn default_port() -> u16 {
    22
}

fn default_agent() -> String {
    "codex".to_string()
}

fn default_branch() -> String {
    "main".to_string()
}

/// Discord設定
#[derive(Debug, Clone, Deserialize)]
pub struct DiscordConfig {
    pub token: String,
}

/// ワーカープールの制限設定
#[derive(Debug, Clone, Deserialize)]
pub struct WorkerPoolLimits {
    #[serde(default = "default_max_workers")]
    pub max_workers: usize,
    #[serde(default = "default_codex_max")]
    pub codex_max: usize,
    #[serde(default = "default_claude_max")]
    pub claude_max: usize,
}

fn default_max_workers() -> usize { 3 }
fn default_codex_max() -> usize { 2 }
fn default_claude_max() -> usize { 3 }

/// 時間帯制限
#[derive(Debug, Clone, Deserialize)]
pub struct TimeRestrictions {
    #[serde(default = "default_night_start")]
    pub night_start: String,
    #[serde(default = "default_night_end")]
    pub night_end: String,
    #[serde(default = "default_night_max")]
    pub night_max_workers: usize,
}

fn default_night_start() -> String { "22:00".to_string() }
fn default_night_end() -> String { "07:00".to_string() }
fn default_night_max() -> usize { 3 }

/// ルート設定
#[derive(Debug, Clone, Deserialize)]
pub struct RootConfig {
    pub discord: DiscordConfig,
    #[serde(default)]
    pub project: Vec<ProjectConfig>,
    #[serde(default)]
    pub worker_pool: Option<WorkerPoolLimits>,
    #[serde(default)]
    pub time_restrictions: Option<TimeRestrictions>,
}

impl RootConfig {
    pub fn load(path: &str) -> Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let config: RootConfig = toml::from_str(&content)?;
        Ok(config)
    }

    pub fn worker_pool_limits(&self) -> WorkerPoolLimits {
        self.worker_pool.clone().unwrap_or(WorkerPoolLimits {
            max_workers: 3,
            codex_max: 2,
            claude_max: 3,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_toml_with_worker_pool() {
        let toml = r#"
[discord]
token = "test-token"

[worker_pool]
max_workers = 5
codex_max = 3
claude_max = 4

[[project]]
channel = "1234567890"
name = "project-a"
ssh_host = "vps.example.com"
ssh_user = "root"
ssh_key = "~/.ssh/id_ed25519"
workdir = "/home/user/project-a"
agent = "codex"
main_branch = "develop"
"#;

        let config: RootConfig = toml::from_str(toml).unwrap();
        let limits = config.worker_pool_limits();
        assert_eq!(limits.max_workers, 5);
        assert_eq!(limits.codex_max, 3);
        assert_eq!(config.project[0].main_branch, "develop");
    }
}

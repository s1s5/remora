use anyhow::{Context, Result};
use async_trait::async_trait;
use tokio::time::{sleep, Duration};

use crate::agent::Agent;
use crate::node::Node;

/// Codex CLIエージェント実装
pub struct CodexAgent;

impl CodexAgent {
    pub fn new() -> Self {
        Self
    }

    fn clean_output(&self, current: &str) -> String {
        let lines: Vec<&str> = current
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.contains("\x1b[") && !t.contains("❯")
            })
            .collect();
        if lines.len() > 30 {
            let last: Vec<&str> = lines[lines.len().saturating_sub(30)..].to_vec();
            last.join("\n")
        } else {
            lines.join("\n")
        }
    }
}

#[async_trait]
impl Agent for CodexAgent {
    fn name(&self) -> &str {
        "codex"
    }

    async fn start(&self, node: &dyn Node, session: &str, workdir: &str, opts: &str) -> Result<()> {
        let opts = if opts.is_empty() { String::new() } else { format!(" {}", opts) };
        let init_cmd = format!("cd {} && codex{}", workdir, opts);
        node.tmux_create(session, &init_cmd)
            .await
            .context("Codexのtmuxセッション起動に失敗")?;

        // 起動完了を待つ（最大15秒）
        for _ in 0..30 {
            let output = node.tmux_capture(session).await?;
            if output.contains("❯") || output.contains("> ") || output.contains("Codex") {
                return Ok(());
            }
            sleep(Duration::from_millis(500)).await;
        }
        Ok(())
    }

    async fn execute(&self, node: &dyn Node, session: &str, prompt: &str) -> Result<String> {
        // プロンプト送信前の出力を記録
        let before = node.tmux_capture(session).await.unwrap_or_default();

        node.tmux_send_keys(session, prompt).await?;

        // 出力を待つ（最大60秒）
        for _ in 0..120 {
            sleep(Duration::from_millis(500)).await;
            let current = node.tmux_capture(session).await?;

            // Codexのプロンプトが表示されたら完了とみなす
            if (current.contains("❯") || current.contains("> ")) && current != before {
                // 差分を抽出
                if current.len() > before.len() {
                    let diff = &current[before.len()..];
                    let cleaned = self.clean_output(diff);
                    if !cleaned.is_empty() {
                        return Ok(cleaned);
                    }
                }
                return Ok(self.clean_output(&current));
            }
        }

        let current = node.tmux_capture(session).await?;
        Ok(format!(
            "[タイムアウト: 処理が60秒を超えました]\n{}",
            self.clean_output(&current)
        ))
    }
}

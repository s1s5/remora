use anyhow::Result;
use async_trait::async_trait;
use tokio::time::{sleep, Duration};

use crate::agent::Agent;
use crate::node::Node;

/// Claude Code CLIエージェント実装
pub struct ClaudeAgent;

impl ClaudeAgent {
    pub fn new() -> Self {
        Self
    }

    fn clean_output(&self, current: &str) -> String {
        let lines: Vec<&str> = current
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.contains("\x1b[")
            })
            .collect();
        if lines.len() > 30 {
            let start = lines.len() - 30;
            lines[start..].join("\n")
        } else {
            lines.join("\n")
        }
    }
}

#[async_trait]
impl Agent for ClaudeAgent {
    fn name(&self) -> &str {
        "claude"
    }

    async fn start(&self, node: &dyn Node, session: &str, workdir: &str, opts: &str) -> Result<()> {
        let opts_part = if opts.is_empty() { String::new() } else { format!(" {}", opts) };
        let init_cmd =
            format!("cd {} && claude --permission-mode bypassPermissions --print{}", workdir, opts_part);
        node.tmux_create(session, &init_cmd).await?;

        for _ in 0..30 {
            let output = node.tmux_capture(session).await?;
            if output.contains(">") || output.contains("Claude") {
                return Ok(());
            }
            sleep(Duration::from_millis(500)).await;
        }
        Ok(())
    }

    async fn execute(&self, node: &dyn Node, session: &str, prompt: &str) -> Result<String> {
        let before = node.tmux_capture(session).await.unwrap_or_default();
        node.tmux_send_keys(session, prompt).await?;

        for _ in 0..120 {
            sleep(Duration::from_millis(500)).await;
            let current = node.tmux_capture(session).await?;
            if current == before {
                continue;
            }
            // 出力が2回連続で変わらなければ完了
            let next_check = node.tmux_capture(session).await?;
            if current == next_check || next_check.contains(">") {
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

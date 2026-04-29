use anyhow::{Context, Result};
use async_trait::async_trait;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;

use crate::config::ProjectConfig;
use crate::node::Node;

/// SSH経由でコマンドを実行するNode実装
pub struct SshNode {
    host: String,
    user: String,
    port: u16,
    key_path: String,
    control_path: PathBuf,
}

impl SshNode {
    pub fn new(project: &ProjectConfig) -> Self {
        let expanded_key = Self::expand_tilde(&project.ssh_key.to_string_lossy());
        let control_dir = dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("remora-ssh");
        let _ = std::fs::create_dir_all(&control_dir);

        Self {
            host: project.ssh_host.clone(),
            user: project.ssh_user.clone(),
            port: project.ssh_port,
            key_path: expanded_key,
            control_path: control_dir.join(format!("{}-{}", project.ssh_host, project.ssh_user)),
        }
    }

    fn expand_tilde(path: &str) -> String {
        if path.starts_with("~/") {
            if let Ok(home) = std::env::var("HOME") {
                return path.replacen("~", &home, 1);
            }
        }
        path.to_string()
    }

    fn ssh_args(&self, remote_cmd: &str) -> Vec<String> {
        vec![
            "-o".to_string(),
            "StrictHostKeyChecking=accept-new".to_string(),
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-p".to_string(),
            self.port.to_string(),
            "-i".to_string(),
            self.key_path.clone(),
            format!("{}@{}", self.user, self.host),
            remote_cmd.to_string(),
        ]
    }

    fn ssh_exec(&self, remote_cmd: &str) -> Result<String> {
        let args = self.ssh_args(remote_cmd);
        let output = std::process::Command::new("ssh")
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .context("SSHコマンドの実行に失敗")?;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            if remote_cmd.starts_with("tmux has-session") {
                return Ok(stdout);
            }
            anyhow::bail!(
                "SSHコマンド失敗 (exit: {}):\nstdout: {}\nstderr: {}",
                output.status,
                stdout.trim(),
                stderr.trim()
            );
        }

        Ok(stdout)
    }

    fn clone_ssh(&self) -> SshNodeCopy {
        SshNodeCopy {
            host: self.host.clone(),
            user: self.user.clone(),
            port: self.port,
            key_path: self.key_path.clone(),
        }
    }
}

struct SshNodeCopy {
    host: String,
    user: String,
    port: u16,
    key_path: String,
}

impl SshNodeCopy {
    fn ssh_args(&self, remote_cmd: &str) -> Vec<String> {
        vec![
            "-o".to_string(),
            "StrictHostKeyChecking=accept-new".to_string(),
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-p".to_string(),
            self.port.to_string(),
            "-i".to_string(),
            self.key_path.clone(),
            format!("{}@{}", self.user, self.host),
            remote_cmd.to_string(),
        ]
    }

    fn ssh_exec(&self, remote_cmd: &str) -> Result<String> {
        let args = self.ssh_args(remote_cmd);
        let output = std::process::Command::new("ssh")
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .context("SSHコマンドの実行に失敗")?;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        if !output.status.success() {
            if remote_cmd.starts_with("tmux has-session") {
                return Ok(stdout);
            }
            anyhow::bail!(
                "SSHコマンド失敗 (exit: {}):\nstdout: {}\nstderr: {}",
                output.status,
                stdout.trim(),
                stderr.trim()
            );
        }
        Ok(stdout)
    }
}

#[async_trait]
impl Node for SshNode {
    async fn exec(&self, cmd: &str) -> Result<String> {
        let this = self.clone_ssh();
        let cmd = cmd.to_string();
        tokio::task::spawn_blocking(move || this.ssh_exec(&cmd))
            .await
            .context("SSH実行タスクがクラッシュ")?
    }

    async fn exec_stream(&self, _cmd: &str) -> Result<Pin<Box<dyn crate::node::OutputStream>>> {
        anyhow::bail!("exec_stream is not yet implemented for SSH");
    }

    async fn tmux_create(&self, session: &str, init_cmd: &str) -> Result<()> {
        let escaped_init = init_cmd.replace('\'', "'\\''");
        let cmd = format!("tmux new-session -d -s {} '{}'", session, escaped_init);
        self.exec(&cmd).await?;
        Ok(())
    }

    async fn tmux_send_keys(&self, session: &str, text: &str) -> Result<()> {
        let escaped = text.replace('\'', "'\\''");
        let cmd = format!("tmux send-keys -t {} '{}' Enter", session, escaped);
        self.exec(&cmd).await?;
        Ok(())
    }

    async fn tmux_capture(&self, session: &str) -> Result<String> {
        let cmd = format!("tmux capture-pane -t {} -p -S -", session);
        self.exec(&cmd).await
    }

    async fn tmux_kill(&self, session: &str) -> Result<()> {
        let cmd = format!("tmux kill-session -t {}", session);
        self.exec(&cmd).await?;
        Ok(())
    }

    async fn tmux_has_session(&self, session: &str) -> Result<bool> {
        let cmd = format!("tmux has-session -t {} 2>/dev/null; echo $?", session);
        let result = self.exec(&cmd).await?;
        Ok(result.trim() == "0")
    }
}

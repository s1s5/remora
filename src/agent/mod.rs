pub mod claude;
pub mod codex;

use crate::node::Node;
use anyhow::Result;
use async_trait::async_trait;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};

/// コマンド出力のストリーム
pub trait OutputStream: Send + Unpin {
    /// 次の行を読み取る。None = 終了
    fn poll_next_line(self: Pin<&mut Self>, cx: &mut TaskContext<'_>)
        -> Poll<Option<String>>;
}

#[async_trait]
pub trait Agent: Send + Sync {
    fn name(&self) -> &str;

    async fn start(&self, node: &dyn Node, session: &str, workdir: &str, opts: &str) -> Result<()>;

    async fn execute(&self, node: &dyn Node, session: &str, prompt: &str) -> Result<String>;

    async fn reset(&self, node: &dyn Node, session: &str, workdir: &str, opts: &str) -> Result<()> {
        let _ = node.tmux_kill(session).await;
        self.start(node, session, workdir, opts).await
    }
}

pub mod ssh;

use anyhow::Result;
use async_trait::async_trait;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};


/// コマンド出力のストリーム
pub trait OutputStream: Send + Unpin {
    fn poll_next_line(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<String>>;
}

/// Node — コマンドを実行する環境の抽象化
///
/// SSH / Docker / Local などをシームレスに入れ替えられる。
#[async_trait]
pub trait Node: Send + Sync {
    /// コマンドを1回実行し、終了を待って全出力を返す
    async fn exec(&self, cmd: &str) -> Result<String>;

    /// コマンドを実行し、stdoutを行ごとにStreamとして返す（長時間タスク用）
    async fn exec_stream(
        &self,
        cmd: &str,
    ) -> Result<Pin<Box<dyn OutputStream>>>;

    /// tmuxセッションを作成し、初期コマンドを実行する
    async fn tmux_create(&self, session: &str, init_cmd: &str) -> Result<()>;

    /// tmuxセッションにキー/テキストを送信
    async fn tmux_send_keys(&self, session: &str, text: &str) -> Result<()>;

    /// tmuxペインの出力を取得
    async fn tmux_capture(&self, session: &str) -> Result<String>;

    /// tmuxセッションを強制終了
    async fn tmux_kill(&self, session: &str) -> Result<()>;

    /// tmuxセッションが存在するか確認
    async fn tmux_has_session(&self, session: &str) -> Result<bool>;
}

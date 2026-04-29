use crate::config::ProjectConfig;
use crate::node::Node;

/// チャンネルごとのアクティブセッションを管理
pub struct Session {
    /// このセッションのtmuxセッション名
    pub tmux_name: String,
    /// 紐づくプロジェクト設定
    pub project: ProjectConfig,
    /// プロジェクト用のNode
    pub node: Box<dyn Node>,
    /// エージェント名
    pub agent_name: String,
    /// アクティブかどうか
    pub active: bool,
}

impl Session {
    pub fn new(
        tmux_name: String,
        project: ProjectConfig,
        node: Box<dyn Node>,
        agent_name: String,
    ) -> Self {
        Self {
            tmux_name,
            project,
            node,
            agent_name,
            active: false,
        }
    }
}

mod agent;
mod config;
mod node;
mod session;

use agent::{codex::CodexAgent, claude::ClaudeAgent, Agent};
use config::RootConfig;
use node::{ssh::SshNode, Node};
use session::Session;
use std::collections::HashMap;
use tokio::sync::Mutex;

use serenity::all::GatewayIntents;
use serenity::async_trait;
use serenity::client::{Client, Context, EventHandler};
use serenity::model::channel::Message;
use serenity::model::gateway::Ready;
use serenity::prelude::TypeMapKey;

struct RemoraData {
    config: RootConfig,
    sessions: Mutex<HashMap<String, Session>>,
}

struct RemoraKey;

impl TypeMapKey for RemoraKey {
    type Value = RemoraData;
}

struct RemoraHandler;

#[async_trait]
impl EventHandler for RemoraHandler {
    async fn ready(&self, _ctx: Context, _ready: Ready) {
        tracing::info!("Remora Discord bot 起動完了");
    }

    async fn message(&self, ctx: Context, msg: Message) {
        if msg.author.bot {
            return;
        }

        let data = ctx.data.read().await;
        let remora = data.get::<RemoraKey>().unwrap();
        let config = &remora.config;

        let channel_id = msg.channel_id.to_string();
        let project = match config.project.iter().find(|p| p.channel == channel_id) {
            Some(p) => p,
            None => return,
        };

        let content = msg.content.trim().to_string();

        // ヘルプ
        if content == "/help" || content == "help" {
            let help_text = "\
**Remora コマンド一覧**
`/help` - このヘルプ
`/new` または `/reset` - セッションをリセット
`/status` - 現在のセッション状態を表示

通常のメッセージはそのままCodexに送信されます。
チャンネルごとに別のプロジェクトが割り当てられています。";
            let _ = msg.channel_id.say(&ctx.http, help_text).await;
            return;
        }

        // セッション管理
        let agent_name = project.agent.clone();
        let tmux_name = format!("remora-{}", project.name);

        {
            let mut sessions = remora.sessions.lock().await;
            if !sessions.contains_key(&channel_id) {
                tracing::info!(
                    "新しいセッション作成: channel={}, project={}, agent={}",
                    channel_id,
                    project.name,
                    agent_name
                );
                let node: Box<dyn Node> = Box::new(SshNode::new(project));
                let session = Session::new(
                    tmux_name.clone(),
                    project.clone(),
                    node,
                    agent_name.clone(),
                );
                sessions.insert(channel_id.clone(), session);
            }
        }

        // /new または /reset
        if content == "/new" || content == "/reset" {
            let mut sessions = remora.sessions.lock().await;
            if let Some(session) = sessions.get_mut(&channel_id) {
                let _ = msg
                    .channel_id
                    .say(&ctx.http, "セッションをリセットします...")
                    .await;
                let agent: Box<dyn Agent> = create_agent(&session.agent_name);
                match agent
                    .reset(
                        session.node.as_ref(),
                        &session.tmux_name,
                        &session.project.workdir,
                    )
                    .await
                {
                    Ok(()) => {
                        let _ = msg
                            .channel_id
                            .say(&ctx.http, "✅ セッションをリセットしました")
                            .await;
                    }
                    Err(e) => {
                        tracing::error!("Reset failed: {:?}", e);
                        let _ = msg
                            .channel_id
                            .say(&ctx.http, format!("❌ リセット失敗: {}", e))
                            .await;
                    }
                }
            }
            return;
        }

        // /status
        if content == "/status" {
            let sessions = remora.sessions.lock().await;
            if let Some(session) = sessions.get(&channel_id) {
                let mut status = format!(
                    "**プロジェクト**: {}\n**ノード**: SSH ({}@{})\n**エージェント**: {}\n**作業ディレクトリ**: {}\n**tmuxセッション**: {}",
                    session.project.name,
                    session.project.ssh_user,
                    session.project.ssh_host,
                    session.agent_name,
                    session.project.workdir,
                    session.tmux_name,
                );

                match session
                    .node
                    .tmux_has_session(&session.tmux_name)
                    .await
                {
                    Ok(true) => status.push_str("\n**状態**: 🟢 起動中"),
                    Ok(false) => status.push_str("\n**状態**: 🔴 停止中"),
                    Err(_) => status.push_str("\n**状態**: ⚠️ 確認不可"),
                }

                let _ = msg.channel_id.say(&ctx.http, status).await;
            }
            return;
        }

        // 通常のプロンプト送信
        let _ = msg
            .channel_id
            .say(&ctx.http, "🔄 Codexで処理中...（少々お待ちください）")
            .await;

        tracing::info!("Executing: channel={}, prompt={:.50}", channel_id, content);

        let mut sessions = remora.sessions.lock().await;
        if let Some(session) = sessions.get_mut(&channel_id) {
            // tmuxセッションがなければ起動
            let has_session = session
                .node
                .tmux_has_session(&session.tmux_name)
                .await
                .unwrap_or(false);
            if !has_session {
                let agent: Box<dyn Agent> = create_agent(&session.agent_name);
                if let Err(e) = agent
                    .start(
                        session.node.as_ref(),
                        &session.tmux_name,
                        &session.project.workdir,
                    )
                    .await
                {
                    tracing::error!("Start failed: {:?}", e);
                    let _ = msg
                        .channel_id
                        .say(&ctx.http, format!("❌ Codexの起動に失敗: {}", e))
                        .await;
                    return;
                }
            }

            let agent: Box<dyn Agent> = create_agent(&session.agent_name);
            match agent
                .execute(session.node.as_ref(), &session.tmux_name, &content)
                .await
            {
                Ok(output) => {
                    let _ = msg
                        .channel_id
                        .say(
                            &ctx.http,
                            format_code_block(&output),
                        )
                        .await;
                }
                Err(e) => {
                    tracing::error!("Execute failed: {:?}", e);
                    let _ = msg
                        .channel_id
                        .say(&ctx.http, format!("❌ 実行エラー: {}", e))
                        .await;
                }
            }
        }
    }
}

fn create_agent(name: &str) -> Box<dyn Agent> {
    match name {
        "claude" => Box::new(ClaudeAgent::new()),
        "opencode" => {
            tracing::warn!("OpenCodeは試験的サポートです");
            Box::new(CodexAgent::new())
        }
        _ => Box::new(CodexAgent::new()),
    }
}

fn format_code_block(output: &str) -> String {
    if output.is_empty() || output.trim().is_empty() {
        return "✅ 処理が完了しましたが、出力が空でした".to_string();
    }

    // Discordの文字数制限(2000)に対応
    let block = format!("```\n{}\n```", output);
    if block.len() > 2000 {
        // 出力を1800文字に切り詰める
        let truncated: String = output.chars().take(1800).collect();
        format!("```\n{}\n...\n[出力が長いため省略]\n```", truncated)
    } else {
        block
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "remora=info,serenity=warn".into()),
        )
        .init();

    let config_path = std::env::var("REMORA_CONFIG").unwrap_or_else(|_| "config.toml".to_string());
    let config = RootConfig::load(&config_path)?;

    tracing::info!(
        "Remora v{} 起動 — {} プロジェクト設定済み",
        env!("CARGO_PKG_VERSION"),
        config.project.len()
    );

    let remora_data = RemoraData {
        config,
        sessions: Mutex::new(HashMap::new()),
    };

    let intents = GatewayIntents::non_privileged() | GatewayIntents::MESSAGE_CONTENT;

    let mut client = Client::builder(&remora_data.config.discord.token, intents)
        .event_handler(RemoraHandler)
        .await?;

    {
        let mut data = client.data.write().await;
        data.insert::<RemoraKey>(remora_data);
    }

    client.start().await?;

    Ok(())
}

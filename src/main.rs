mod agent;
mod config;
mod job_queue;
mod node;
mod scheduler;
mod session;
mod worker_pool;

use crate::agent::{claude::ClaudeAgent, codex::CodexAgent, Agent};
use crate::config::RootConfig;
use crate::job_queue::{JobQueue, Priority as JobPriority};
use crate::node::{ssh::SshNode, Node};
use crate::scheduler::Scheduler;
use crate::session::Session;
use crate::worker_pool::WorkerPool;
use std::collections::HashMap;
use std::sync::Arc;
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
    scheduler: Arc<Scheduler>,
}

struct RemoraKey;
impl TypeMapKey for RemoraKey {
    type Value = RemoraData;
}

struct RemoraHandler;

fn create_agent(name: &str) -> Box<dyn Agent> {
    match name {
        "claude" => Box::new(ClaudeAgent::new()),
        "opencode" => {
            tracing::warn!("OpenCode is experimental");
            Box::new(CodexAgent::new())
        }
        _ => Box::new(CodexAgent::new()),
    }
}

fn format_code_block(output: &str) -> String {
    if output.is_empty() || output.trim().is_empty() {
        return "✅ Done (empty output)".to_string();
    }
    let block = format!("```\n{}\n```", output);
    if block.len() > 2000 {
        let truncated: String = output.chars().take(1800).collect();
        format!("```\n{}\n...\n[truncated]\n```", truncated)
    } else {
        block
    }
}

#[async_trait]
impl EventHandler for RemoraHandler {
    async fn ready(&self, _ctx: Context, _ready: Ready) {
        tracing::info!("Remora Discord bot ready");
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

        // --- Help ---
        if content == "/help" || content == "help" {
            let help = concat!(
                "**Remora v0.2 — Commands**\n\n",
                "**Basic:**\n",
                "`/help` - This help\n",
                "`/plan <task>` - Create plan & enqueue job\n",
                "`/status` - Project status\n",
                "`/new` - Reset session\n\n",
                "**Queue:**\n",
                "`/enqueue <task>` - Add job to queue (runs ASAP)\n",
                "`/schedule <HH:MM> <task>` - Schedule for later\n",
                "`/queue` - List queued jobs\n",
                "`/workers` - List active workers\n",
                "`/cancel <id>` - Cancel a job\n\n",
                "Global max 3 concurrent workers across all projects."
            );
            let _ = msg.channel_id.say(&ctx.http, help).await;
            return;
        }

        // --- Status ---
        if content == "/status" {
            let workers = remora.scheduler.worker_pool.list_workers().await;
            let jobs = remora.scheduler.list_jobs().unwrap_or_default();
            let pool_info = remora.scheduler.worker_pool_limits_info();

            let mut status = format!(
                "**Project**: {}\n**Node**: SSH ({}@{})\n**Agent**: {}\n**Pool limits**:\n{}\n**Queue**: {} jobs\n**Active workers**: {}/{}",
                project.name,
                project.ssh_user, project.ssh_host,
                project.agent,
                pool_info,
                jobs.len(),
                workers.len(),
                remora.scheduler.worker_pool.max_workers(),
            );

            let _ = msg.channel_id.say(&ctx.http, status).await;
            return;
        }

        // --- /new ---
        if content == "/new" || content == "/reset" {
            let mut sessions = remora.sessions.lock().await;
            if let Some(session) = sessions.get_mut(&channel_id) {
                let _ = msg.channel_id.say(&ctx.http, "Resetting session...").await;
                drop(sessions);
                let node: Box<dyn Node> = Box::new(SshNode::new(project));
                let agent: Box<dyn Agent> = create_agent(&project.agent);
                match agent.reset(node.as_ref(), &format!("remora-{}", project.name), &project.workdir).await {
                    Ok(()) => { let _ = msg.channel_id.say(&ctx.http, "✅ Session reset").await; }
                    Err(e) => { let _ = msg.channel_id.say(&ctx.http, format!("❌ Reset failed: {}", e)).await; }
                }
            }
            return;
        }

        // --- /plan ---
        if content.starts_with("/plan ") {
            let task = content.trim_start_matches("/plan ").trim().to_string();
            if task.is_empty() {
                let _ = msg.channel_id.say(&ctx.http, "Usage: `/plan <task description>`").await;
                return;
            }

            let result = remora.scheduler.enqueue(
                &project.name, &channel_id, &task, &project.agent, "normal", None,
            );
            match result {
                Ok(job) => {
                    let _ = msg.channel_id.say(&ctx.http, format!(
                        "📋 Plan queued.\n**ID**: `{}`\n**Project**: {}\n**Agent**: {}\n\n`/queue` to see queue.", 
                        job.id, project.name, project.agent
                    )).await;
                }
                Err(e) => {
                    let _ = msg.channel_id.say(&ctx.http, format!("❌ Failed: {}", e)).await;
                }
            }
            return;
        }

        // --- /enqueue ---
        if content.starts_with("/enqueue ") {
            let task = content.trim_start_matches("/enqueue ").trim().to_string();
            if task.is_empty() {
                let _ = msg.channel_id.say(&ctx.http, "Usage: `/enqueue <task>`").await;
                return;
            }
            match remora.scheduler.enqueue(&project.name, &channel_id, &task, &project.agent, "high", None) {
                Ok(job) => { let _ = msg.channel_id.say(&ctx.http, format!("⚡ Enqueued (high priority). ID: `{}`", job.id)).await; }
                Err(e) => { let _ = msg.channel_id.say(&ctx.http, format!("❌ Failed: {}", e)).await; }
            }
            return;
        }

        // --- /schedule ---
        if content.starts_with("/schedule ") {
            use chrono::Timelike;
            let rest = content.trim_start_matches("/schedule ").trim().to_string();
            let parts: Vec<&str> = rest.splitn(2, ' ').collect();
            if parts.len() < 2 {
                let _ = msg.channel_id.say(&ctx.http, "Usage: `/schedule 22:00 <task>`").await;
                return;
            }
            let time_str = parts[0];
            let task = parts[1].trim().to_string();
            let time_parts: Vec<&str> = time_str.split(':').collect();
            if time_parts.len() != 2 {
                let _ = msg.channel_id.say(&ctx.http, "Invalid time format. Use HH:MM").await;
                return;
            }
            let hour: u32 = match time_parts[0].parse() { Ok(h) if h <= 23 => h, _ => { let _ = msg.channel_id.say(&ctx.http, "Invalid hour").await; return; } };
            let minute: u32 = match time_parts[1].parse() { Ok(m) if m <= 59 => m, _ => { let _ = msg.channel_id.say(&ctx.http, "Invalid minute").await; return; } };

            let now: chrono::DateTime<chrono::Local> = chrono::Local::now();
            let scheduled_local = now
                .with_hour(hour)
                .and_then(|d| d.with_minute(minute))
                .and_then(|d| d.with_second(0))
                .and_then(|d| d.with_nanosecond(0));
            let scheduled_utc = scheduled_local.map(|d| d.to_utc());

            match remora.scheduler.enqueue(&project.name, &channel_id, &task, &project.agent, "normal", scheduled_utc) {
                Ok(job) => { let _ = msg.channel_id.say(&ctx.http, format!("⏰ Scheduled at {}. ID: `{}`", time_str, job.id)).await; }
                Err(e) => { let _ = msg.channel_id.say(&ctx.http, format!("❌ Failed: {}", e)).await; }
            }
            return;
        }

        // --- /queue ---
        if content == "/queue" {
            let jobs = remora.scheduler.list_jobs().unwrap_or_default();
            if jobs.is_empty() {
                let _ = msg.channel_id.say(&ctx.http, "📭 Queue is empty.").await;
                return;
            }
            let mut lines = vec![format!("📋 Queue ({} jobs total)", jobs.len())];
            for job in jobs.iter().take(10) {
                let icon = match job.status.as_str() {
                    "running" => "🟢",
                    "completed" => "✅",
                    "failed" | "cancelled" => "❌",
                    _ => "⏳",
                };
                let plan_short = if job.plan.len() > 50 {
                    format!("{}...", &job.plan[..50])
                } else {
                    job.plan.clone()
                };
                lines.push(format!("{} `{}` [{}] {} — {}", icon, &job.id[..8], job.project, plan_short, job.status));
            }
            if jobs.len() > 10 {
                lines.push(format!("...and {} more", jobs.len() - 10));
            }
            let _ = msg.channel_id.say(&ctx.http, lines.join("\n")).await;
            return;
        }

        // --- /workers ---
        if content == "/workers" {
            let workers = remora.scheduler.worker_pool.list_workers().await;
            if workers.is_empty() {
                let _ = msg.channel_id.say(&ctx.http, "⏳ No active workers.").await;
                return;
            }
            let mut lines = vec![format!("🔧 Active workers ({}/{})", workers.len(), remora.scheduler.worker_pool.max_workers())];
            for w in &workers {
                lines.push(format!("  W{}: {} (agent: {}, job: `{}`)", w.id, w.project_name, w.agent_name, &w.job_id[..8]));
            }
            let _ = msg.channel_id.say(&ctx.http, lines.join("\n")).await;
            return;
        }

        // --- /cancel ---
        if content.starts_with("/cancel ") {
            let job_id = content.trim_start_matches("/cancel ").trim();
            match remora.scheduler.cancel_job(job_id) {
                Ok(true) => { let _ = msg.channel_id.say(&ctx.http, format!("✅ Cancelled `{}`", job_id)).await; }
                Ok(false) => { let _ = msg.channel_id.say(&ctx.http, format!("❌ Job `{}` not found or already running", job_id)).await; }
                Err(e) => { let _ = msg.channel_id.say(&ctx.http, format!("❌ Cancel failed: {}", e)).await; }
            }
            return;
        }

        // --- Default: send prompt to agent (legacy immediate mode) ---
        let _ = msg.channel_id.say(&ctx.http, "🔄 Processing...").await;

        let mut sessions = remora.sessions.lock().await;
        if !sessions.contains_key(&channel_id) {
            let node: Box<dyn Node> = Box::new(SshNode::new(project));
            let session = Session::new(
                format!("remora-{}", project.name),
                project.clone(),
                node,
                project.agent.clone(),
            );
            sessions.insert(channel_id.clone(), session);
        }

        if let Some(session) = sessions.get_mut(&channel_id) {
            let has_session = session.node.tmux_has_session(&session.tmux_name).await.unwrap_or(false);
            if !has_session {
                let agent: Box<dyn Agent> = create_agent(&session.agent_name);
                if let Err(e) = agent.start(session.node.as_ref(), &session.tmux_name, &session.project.workdir).await {
                    let _ = msg.channel_id.say(&ctx.http, format!("❌ Agent start failed: {}", e)).await;
                    return;
                }
            }

            let agent: Box<dyn Agent> = create_agent(&session.agent_name);
            match agent.execute(session.node.as_ref(), &session.tmux_name, &content).await {
                Ok(output) => { let _ = msg.channel_id.say(&ctx.http, format_code_block(&output)).await; }
                Err(e) => { let _ = msg.channel_id.say(&ctx.http, format!("❌ Error: {}", e)).await; }
            }
        }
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
        "Remora v{} — {} projects configured, {} workers max",
        env!("CARGO_PKG_VERSION"),
        config.project.len(),
        config.worker_pool_limits().max_workers,
    );

    // Initialize worker pool
    let limits = config.worker_pool_limits();
    let worker_pool = Arc::new(WorkerPool::new(limits.max_workers, limits.codex_max, limits.claude_max));

    // Initialize job queue (SQLite)
    let data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
        .join("remora");
    std::fs::create_dir_all(&data_dir)?;
    let db_path = data_dir.join("jobs.db");
    let job_queue = Arc::new(JobQueue::open(&db_path)?);
    tracing::info!("Job queue at {:?}", db_path);

    // Init scheduler
    let scheduler = Arc::new(Scheduler::new(
        job_queue.clone(),
        worker_pool.clone(),
        &config.project,
    ));

    // Scheduler tick loop: run on main thread via interval, no cross-thread Arc issues
    let sched = scheduler.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(10));
        loop {
            interval.tick().await;
            if let Err(e) = sched.tick().await {
                tracing::error!("Scheduler tick error: {:?}", e);
            }
        }
    });

    // Discord client
    let remora_data = RemoraData {
        config,
        sessions: Mutex::new(HashMap::new()),
        scheduler: scheduler.clone(),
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

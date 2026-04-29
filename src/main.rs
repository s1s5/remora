mod agent;
mod cli;
mod config;
mod git;
mod job_queue;
mod node;
mod plan;
mod scheduler;
mod session;
mod worker_pool;

use agent::{claude::ClaudeAgent, codex::CodexAgent, Agent};
use config::RootConfig;
use job_queue::JobQueue;
use node::{ssh::SshNode, Node};
use plan::{PlanManager, PlanMeta};
use scheduler::Scheduler;
use session::Session;
use worker_pool::WorkerPool;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

use serenity::all::GatewayIntents;
use serenity::async_trait;
use serenity::client::{Client, Context, EventHandler};
use serenity::model::channel::Message;
use serenity::model::gateway::Ready;
use serenity::model::id::UserId;
use serenity::model::prelude::Reaction;
use serenity::prelude::TypeMapKey;

struct RemoraData {
    config: RootConfig,
    sessions: Mutex<HashMap<String, Session>>,
    scheduler: Arc<Scheduler>,
    plan_manager: Mutex<PlanManager>,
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

/// Generate a branch name from a title and plan ID
fn scheduler_branch_name(title: &str, short_id: &str) -> String {
    let slug: String = title
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join("-");
    format!("remora/{}-{}", slug, short_id)
}

#[async_trait]
impl EventHandler for RemoraHandler {
    async fn ready(&self, _ctx: Context, _ready: Ready) {
        tracing::info!("Remora Discord bot ready");
    }

    async fn reaction_add(&self, ctx: Context, reaction: Reaction) {
        // Extract current user ID immediately to avoid holding cache across await
        let current_user_id = ctx.cache.current_user().id;
        if reaction.user_id.map(|id| id == current_user_id).unwrap_or(false) {
            return;
        }
        if !reaction.emoji.unicode_eq("✅") {
            return;
        }

        // Extract plan ID from the reacted message
        let (channel_id, maybe_plan_id) = {
            let data = ctx.data.read().await;
            let remora = data.get::<RemoraKey>().unwrap();
            let msg = reaction.message(&ctx.http).await.ok();
            match msg {
                Some(m) => {
                    let text = m.content;
                    if let Some(start) = text.find("**ID**: `") {
                        let rest = &text[start + 9..];
                        if let Some(end) = rest.find('`') {
                            let plan_id = rest[..end].to_string();
                            (reaction.channel_id.to_string(), Some(plan_id))
                        } else {
                            (reaction.channel_id.to_string(), None)
                        }
                    } else {
                        (reaction.channel_id.to_string(), None)
                    }
                }
                None => return,
            }
        };

        let plan_id = match maybe_plan_id {
            Some(id) => id,
            None => return,
        };

        // Approve plan (drop lock before async work)
        let should_enqueue = {
            let data = ctx.data.read().await;
            let remora = data.get::<RemoraKey>().unwrap();
            let mut pm = remora.plan_manager.lock().await;
            pm.approve_plan(&plan_id).unwrap_or(false)
        };

        if !should_enqueue {
            return;
        }

        // Enqueue job
        let enqueue_result = {
            let data = ctx.data.read().await;
            let remora = data.get::<RemoraKey>().unwrap();

            let meta = {
                let mut pm = remora.plan_manager.lock().await;
                pm.get_plan(&plan_id).cloned()
            };

            match meta {
                Some(m) => {
                    let result = remora.scheduler.enqueue(
                        &m.project, &m.channel, &m.title,
                        &m.agent, "normal", None,
                    );
                    (result, m)
                }
                None => return,
            }
        };

        let (enqueue_result, meta) = enqueue_result;

        match enqueue_result {
            Ok(job) => {
                let branch = scheduler_branch_name(&meta.title, &plan_id[..8]);
                // Mark running (re-acquire lock)
                {
                    let data = ctx.data.read().await;
                    let remora = data.get::<RemoraKey>().unwrap();
                    let mut pm = remora.plan_manager.lock().await;
                    pm.mark_running(&plan_id, &job.id, &branch).ok();
                }
                let _ = reaction.channel_id.say(&ctx.http,
                    format!("✅ Plan `{}` approved and queued! Job ID: `{}`", plan_id, job.id)
                ).await;
            }
            Err(_) => {}
        }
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
                "**Remora v0.3 — Commands**\n\n",
                "**Planning:**\n",
                "`/plan <task>` - Create a plan (draft)\n",
                "`/plan-auto <task>` - Auto-generate plan with Codex\n",
                "`/view <id>` - View plan details\n",
                "`/approve <id>` - Approve plan → enqueue\n",
                "`/list-plans` - List all plans for this project\n\n",
                "**Queue & Workers:**\n",
                "`/enqueue <task>` - Add job to queue (high priority)\n",
                "`/schedule <HH:MM> <task>` - Schedule for later\n",
                "`/queue` - List queued jobs\n",
                "`/workers` - List active workers\n",
                "`/cancel <id>` - Cancel a job\n",
                "`/result <id>` - View job result\n\n",
                "**Other:**\n",
                "`/status` - Project status\n",
                "`/new` - Reset session\n\n",
                "Also: react with ✅ on a plan message to approve."
            );
            let _ = msg.channel_id.say(&ctx.http, help).await;
            return;
        }

        // --- Status ---
        if content == "/status" {
            let workers = remora.scheduler.worker_pool.list_workers().await;
            let jobs = remora.scheduler.list_jobs().unwrap_or_default();
            let pm = remora.plan_manager.lock().await;
            let plan_count = pm.list_plans(&channel_id).len();

            let status = format!(
                "**Project**: {}\n**Node**: SSH ({}@{})\n**Agent**: {}\n**Pool**: {}/3 workers\n**Queue**: {} jobs\n**Plans**: {} total\n**Pool limits**: {}",
                project.name,
                project.ssh_user, project.ssh_host,
                project.agent,
                workers.len(),
                jobs.len(),
                plan_count,
                remora.scheduler.worker_pool.limits_info(),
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
                match agent.reset(node.as_ref(), &format!("remora-{}", project.name), &project.workdir, &project.agent_opts).await {
                    Ok(()) => { let _ = msg.channel_id.say(&ctx.http, "✅ Session reset").await; }
                    Err(e) => { let _ = msg.channel_id.say(&ctx.http, format!("❌ Reset failed: {}", e)).await; }
                }
            }
            return;
        }

        // --- /plan <task> ---
        if content.starts_with("/plan ") {
            let task = content.trim_start_matches("/plan ").trim().to_string();
            if task.is_empty() {
                let _ = msg.channel_id.say(&ctx.http, "Usage: `/plan <task description>`").await;
                return;
            }

            let mut pm = remora.plan_manager.lock().await;
            match pm.create_plan(&project.name, &channel_id, &task, &project.agent) {
                Ok(meta) => {
                    let _ = msg.channel_id.say(&ctx.http, format!(
                        "📋 Plan created (draft).\n**ID**: `{}`\n**Title**: {}\n**Status**: draft\n\nTo view: `/view {}`\nTo approve: `/approve {}` or react with ✅",
                        meta.id, meta.title, meta.id, meta.id
                    )).await;
                }
                Err(e) => {
                    let _ = msg.channel_id.say(&ctx.http, format!("❌ Failed: {}", e)).await;
                }
            }
            return;
        }

        // --- /plan-auto <task> ---
        if content.starts_with("/plan-auto ") {
            let task = content.trim_start_matches("/plan-auto ").trim().to_string();
            if task.is_empty() {
                let _ = msg.channel_id.say(&ctx.http, "Usage: `/plan-auto <task description>`").await;
                return;
            }

            let _ = msg.channel_id.say(&ctx.http, "🤖 Generating plan with Codex...").await;

            // Create plan
            let mut pm = remora.plan_manager.lock().await;
            let meta = match pm.create_plan(&project.name, &channel_id, &task, &project.agent) {
                Ok(m) => m,
                Err(e) => {
                    let _ = msg.channel_id.say(&ctx.http, format!("❌ Failed: {}", e)).await;
                    return;
                }
            };

            // Use the existing session to ask Codex to generate a plan
            // We reuse the immediate-mode session for this
            let node: Box<dyn Node> = Box::new(SshNode::new(project));
            let agent: Box<dyn Agent> = create_agent(&project.agent);
            let tmux_name = format!("remora-plan-{}", &meta.id[..8]);

            let plan_prompt = format!(
                "Create a detailed execution plan for the following task. \
                 Output ONLY a markdown plan with sections: ## Overview, ## Steps, ## Files to modify, ## Tests. \
                 Do NOT execute anything, just write the plan.\n\nTask: {}",
                task
            );

            let result = agent.start(node.as_ref(), &tmux_name, &project.workdir, &project.agent_opts).await;
            if let Ok(()) = result {
                let plan_content = agent.execute(node.as_ref(), &tmux_name, &plan_prompt).await.unwrap_or_else(|e| format!("Error: {}", e));
                let _ = node.tmux_kill(&tmux_name).await;

                // Save plan content to VPS
                if let Err(e) = pm.save_plan_file(&meta, &plan_content, node.as_ref(), &project.workdir) {
                    tracing::warn!("Failed to save plan file: {:?}", e);
                }

                let _ = msg.channel_id.say(&ctx.http, format!(
                    "📋 Plan generated!\n**ID**: `{}`\n\n```\n{}\n```\n\nTo approve: `/approve {}` or react with ✅",
                    meta.id,
                    if plan_content.len() > 1500 { &plan_content[..1500] } else { &plan_content },
                    meta.id
                )).await;
            } else {
                let _ = msg.channel_id.say(&ctx.http, "❌ Failed to generate plan (agent not available)").await;
            }
            return;
        }

        // --- /view <id> ---
        if content.starts_with("/view ") {
            let plan_id = content.trim_start_matches("/view ").trim().to_string();
            let pm = remora.plan_manager.lock().await;

            match pm.get_plan(&plan_id) {
                Some(meta) => {
                    let status_icon = match meta.status.as_str() {
                        "draft" => "📝",
                        "approved" => "✅",
                        "running" => "🟢",
                        "completed" => "🎉",
                        "failed" => "❌",
                        _ => "❓",
                    };
                    let mut info = format!(
                        "{} Plan `{}`\n**Title**: {}\n**Project**: {}\n**Agent**: {}\n**Status**: {}\n**Created**: {}",
                        status_icon, meta.id, meta.title, meta.project, meta.agent, meta.status, meta.created_at
                    );
                    if let Some(ref job) = meta.job_id {
                        info.push_str(&format!("\n**Job**: `{}`", job));
                    }
                    if let Some(ref branch) = meta.branch {
                        info.push_str(&format!("\n**Branch**: `{}`", branch));
                    }
                    if let Some(ref hash) = meta.commit_hash {
                        info.push_str(&format!("\n**Commit**: `{}`", hash));
                    }

                    // Try to read plan file from VPS
                    if meta.status == "draft" || meta.status == "approved" {
                        // Show the short description only
                        info.push_str(&format!("\n\n**Description**: {}", meta.title));
                    }

                    let _ = msg.channel_id.say(&ctx.http, info).await;
                }
                None => {
                    let _ = msg.channel_id.say(&ctx.http, format!("❌ Plan `{}` not found", plan_id)).await;
                }
            }
            return;
        }

        // --- /approve <id> ---
        if content.starts_with("/approve ") {
            let plan_id = content.trim_start_matches("/approve ").trim().to_string();
            let mut pm = remora.plan_manager.lock().await;

            if !pm.approve_plan(&plan_id).unwrap_or(false) {
                let _ = msg.channel_id.say(&ctx.http, format!("❌ Plan `{}` not found or already approved", plan_id)).await;
                return;
            }

            let meta = pm.get_plan(&plan_id).cloned().unwrap();
            let branch = scheduler_branch_name(&meta.title, &plan_id[..8]);

            match remora.scheduler.enqueue(&meta.project, &meta.channel, &meta.title, &meta.agent, "normal", None) {
                Ok(job) => {
                    pm.mark_running(&plan_id, &job.id, &branch).ok();
                    let _ = msg.channel_id.say(&ctx.http, format!(
                        "✅ Plan `{}` approved!\n**Job**: `{}`\n**Branch**: `{}`\nThe plan will execute when a worker is available.",
                        plan_id, job.id, branch
                    )).await;
                }
                Err(e) => {
                    let _ = msg.channel_id.say(&ctx.http, format!("❌ Enqueue failed: {}", e)).await;
                }
            }
            return;
        }

        // --- /list-plans ---
        if content == "/list-plans" {
            let pm = remora.plan_manager.lock().await;
            let plans = pm.list_plans(&channel_id);
            if plans.is_empty() {
                let _ = msg.channel_id.say(&ctx.http, "📭 No plans for this project.").await;
                return;
            }
            let mut lines = vec![format!("📋 Plans for `{}` ({}):", project.name, plans.len())];
            for p in plans {
                let icon = match p.status.as_str() {
                    "draft" => "📝",
                    "approved" => "✅",
                    "running" => "🟢",
                    "completed" => "🎉",
                    _ => "❌",
                };
                lines.push(format!("{} `{}` {} — {}", icon, &p.id[..8], p.title, p.status));
            }
            let _ = msg.channel_id.say(&ctx.http, lines.join("\n")).await;
            return;
        }

        // --- /result <id> ---
        if content.starts_with("/result ") {
            let job_id = content.trim_start_matches("/result ").trim().to_string();
            let jobs = remora.scheduler.list_jobs().unwrap_or_default();
            if let Some(job) = jobs.iter().find(|j| j.id == job_id) {
                if let Some(ref output) = job.output {
                    let _ = msg.channel_id.say(&ctx.http, format_code_block(output)).await;
                } else {
                    let _ = msg.channel_id.say(&ctx.http, format!("Job `{}` has no output yet. Status: {}", job_id, job.status)).await;
                }
            } else {
                let _ = msg.channel_id.say(&ctx.http, format!("❌ Job `{}` not found", job_id)).await;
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
                if let Err(e) = agent.start(session.node.as_ref(), &session.tmux_name, &session.project.workdir, &session.agent_opts).await {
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
    // CLIモードチェック: 環境変数 REMORA_CLI=true または第一引数が --cli
    let args: Vec<String> = std::env::args().collect();
    let cli_mode = std::env::var("REMORA_CLI").unwrap_or_default() == "true"
        || args.iter().any(|a| a == "--cli");

    if cli_mode {
        let config_path = std::env::var("REMORA_CONFIG").unwrap_or_else(|_| "config.toml".to_string());
        let project_name = if args.len() > 1 && !args[1].starts_with("--") {
            Some(args[1].as_str())
        } else {
            None
        };
        return cli::run_cli(&config_path, project_name).await;
    }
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

    // Worker pool
    let limits = config.worker_pool_limits();
    let worker_pool = Arc::new(WorkerPool::new(limits.max_workers, limits.codex_max, limits.claude_max));

    // Job queue (SQLite)
    let data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
        .join("remora");
    std::fs::create_dir_all(&data_dir)?;
    let db_path = data_dir.join("jobs.db");
    let job_queue = Arc::new(JobQueue::open(&db_path)?);
    tracing::info!("Job queue at {:?}", db_path);

    // Plan manager
    let plan_manager = PlanManager::new(&data_dir);

    // Scheduler
    let scheduler = Arc::new(Scheduler::new(
        job_queue.clone(),
        worker_pool.clone(),
        &config.project,
    ));

    // Scheduler tick loop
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
        sessions: Mutex::new(HashMap::new()),
        scheduler: scheduler.clone(),
        plan_manager: Mutex::new(plan_manager),
        config,
    };

    let intents = GatewayIntents::non_privileged()
        | GatewayIntents::MESSAGE_CONTENT
        | GatewayIntents::GUILD_MESSAGE_REACTIONS;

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

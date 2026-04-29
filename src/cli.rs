use crate::agent::{claude::ClaudeAgent, codex::CodexAgent, Agent};
use crate::config::RootConfig;
use crate::job_queue::JobQueue;
use crate::node::{ssh::SshNode, Node};
use crate::plan::PlanManager;
use crate::scheduler::Scheduler;
use crate::session::Session;
use crate::worker_pool::WorkerPool;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

/// CLIモードでRemoraを実行する（Discord不要で全機能をテスト可能）
pub async fn run_cli(config_path: &str, project_name: Option<&str>) -> anyhow::Result<()> {
    let config = RootConfig::load(config_path)?;

    println!("🐟 Remora CLI モード");
    println!("===================");

    // プロジェクト選択
    let project = if let Some(name) = project_name {
        config.project.iter().find(|p| p.name == name)
    } else if config.project.len() == 1 {
        Some(&config.project[0])
    } else {
        println!("利用可能なプロジェクト:");
        for (i, p) in config.project.iter().enumerate() {
            println!("  {}. {} (channel: {})", i + 1, p.name, p.channel);
        }
        print!("プロジェクト番号を選択: ");
        use std::io::Write;
        std::io::stdout().flush()?;
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        let idx: usize = input.trim().parse::<usize>().unwrap_or(1).saturating_sub(1);
        config.project.get(idx)
    };

    let project = match project {
        Some(p) => p,
        None => {
            eprintln!("❌ プロジェクトが見つかりません");
            return Ok(());
        }
    };

    println!("プロジェクト: {} ({})", project.name, project.workdir);
    println!("エージェント: {}", project.agent);
    println!("SSH: {}@{}", project.ssh_user, project.ssh_host);
    println!("");

    // システム初期化（Discordモードと同じ）
    let limits = config.worker_pool_limits();
    let worker_pool = Arc::new(WorkerPool::new(limits.max_workers, limits.codex_max, limits.claude_max));

    let data_dir = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
        .join("remora");
    std::fs::create_dir_all(&data_dir)?;
    let db_path = data_dir.join("jobs.db");
    let job_queue = Arc::new(JobQueue::open(&db_path)?);

    let scheduler = Arc::new(Scheduler::new(
        job_queue.clone(),
        worker_pool.clone(),
        &config.project,
    ));

    let plan_manager = Arc::new(Mutex::new(PlanManager::new(&data_dir)));

    // スケジューラ起動（バックグラウンド）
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

    // チャンネルIDの代わりに仮想チャンネルIDを使う
    let virtual_channel = "cli-mode".to_string();
    let sessions: Arc<Mutex<HashMap<String, Session>>> = Arc::new(Mutex::new(HashMap::new()));

    // CLI REPL
    println!("コマンドを入力（/help で一覧、Ctrl+C で終了）:");
    loop {
        print!("\n> ");
        use std::io::Write;
        std::io::stdout().flush()?;

        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        let content = input.trim().to_string();

        if content.is_empty() {
            continue;
        }

        if content == "/quit" || content == "/exit" || content == "exit" {
            println!("👋 終了します");
            break;
        }

        // Discordのmessageハンドラを模倣して処理

        // /help
        if content == "/help" || content == "help" {
            println!("Remora CLI コマンド:");
            println!("  /plan <task>         プラン作成");
            println!("  /plan-auto <task>     Codexがプラン自動生成");
            println!("  /view <id>           プラン詳細");
            println!("  /approve <id>        プラン承認→キュー投入");
            println!("  /list-plans          プラン一覧");
            println!("  /enqueue <task>      高優先度でキュー投入");
            println!("  /schedule <HH:MM> <task>  予約実行");
            println!("  /queue               キュー状態");
            println!("  /workers             ワーカー状態");
            println!("  /cancel <id>         ジョブキャンセル");
            println!("  /result <id>         実行結果");
            println!("  /status              状態表示");
            println!("  /new                 セッションリセット");
            println!("  /test-ssh            SSH接続テスト");
            println!("  /quit                終了");
            println!("");
            println!("通常のメッセージはそのままエージェントに送信されます");
            continue;
        }

        // /status
        if content == "/status" {
            let workers = scheduler.worker_pool.list_workers().await;
            let jobs = scheduler.list_jobs().unwrap_or_default();
            println!("プロジェクト: {}", project.name);
            println!("エージェント: {}", project.agent);
            println!("SSH: {}@{}", project.ssh_user, project.ssh_host);
            println!("作業ディレクトリ: {}", project.workdir);
            println!("アクティブワーカー: {}/{}", workers.len(), scheduler.worker_pool.max_workers());
            println!("キュー: {} ジョブ", jobs.len());
            println!("制限: {}", scheduler.worker_pool_limits_info());
            continue;
        }

        // /new
        if content == "/new" || content == "/reset" {
            let mut sess = sessions.lock().await;
            sess.clear();
            println!("✅ セッションリセットしました");
            continue;
        }

        // /plan
        if content.starts_with("/plan ") {
            let task = content.trim_start_matches("/plan ").trim().to_string();
            let mut pm = plan_manager.lock().await;
            match pm.create_plan(&project.name, &virtual_channel, &task, &project.agent) {
                Ok(meta) => {
                    println!("📋 プラン作成 (draft)");
                    println!("  ID: {}", meta.id);
                    println!("  タイトル: {}", meta.title);
                    println!("  ステータス: draft");
                    println!("  確認: /view {}", meta.id);
                    println!("  承認: /approve {}", meta.id);
                }
                Err(e) => println!("❌ 失敗: {}", e),
            }
            continue;
        }

        // /plan-auto
        if content.starts_with("/plan-auto ") {
            let task = content.trim_start_matches("/plan-auto ").trim().to_string();

            let mut pm = plan_manager.lock().await;
            let meta = match pm.create_plan(&project.name, &virtual_channel, &task, &project.agent) {
                Ok(m) => m,
                Err(e) => {
                    println!("❌ プラン作成失敗: {}", e);
                    continue;
                }
            };
            drop(pm); // drop lock before async work

            println!("🤖 Codexでプランを生成中...");

            let node: Box<dyn Node> = Box::new(SshNode::new(project));
            let agent: Box<dyn Agent> = create_agent(&project.agent);
            let tmux = format!("remora-plan-{}", &meta.id[..8]);

            let plan_prompt = format!(
                "Create a detailed execution plan for the following task. \
                 Output ONLY a markdown plan with sections: ## Overview, ## Steps, ## Files to modify, ## Tests. \
                 Do NOT execute anything, just write the plan.\n\nTask: {}",
                task
            );

            match agent.start(node.as_ref(), &tmux, &project.workdir, &project.agent_opts).await {
                Ok(()) => {
                    let plan = agent.execute(node.as_ref(), &tmux, &plan_prompt).await.unwrap_or_else(|e| format!("Error: {}", e));
                    let _ = node.tmux_kill(&tmux).await;

                    // VPSに保存
                    let mut pm = plan_manager.lock().await;
                    let _ = pm.save_plan_file(&meta, &plan, node.as_ref(), &project.workdir);

                    println!("📋 プラン生成完了");
                    println!("  ID: {}", meta.id);
                    println!("  内容:");
                    for line in plan.lines().take(30) {
                        println!("  {}", line);
                    }
                    if plan.lines().count() > 30 {
                        println!("  ... ({}行省略)", plan.lines().count() - 30);
                    }
                    println!("  承認: /approve {}", meta.id);
                }
                Err(e) => {
                    println!("❌ エージェント起動失敗: {}", e);
                }
            }
            continue;
        }

        // /view
        if content.starts_with("/view ") {
            let plan_id = content.trim_start_matches("/view ").trim();
            let pm = plan_manager.lock().await;
            match pm.get_plan(plan_id) {
                Some(meta) => {
                    println!("📋 プラン: {}", meta.id);
                    println!("  タイトル: {}", meta.title);
                    println!("  プロジェクト: {}", meta.project);
                    println!("  エージェント: {}", meta.agent);
                    println!("  ステータス: {}", meta.status);
                    println!("  作成: {}", meta.created_at);
                    if let Some(ref job) = meta.job_id {
                        println!("  ジョブ: {}", job);
                    }
                    if let Some(ref branch) = meta.branch {
                        println!("  ブランチ: {}", branch);
                    }
                    if let Some(ref hash) = meta.commit_hash {
                        println!("  コミット: {}", hash);
                    }
                }
                None => println!("❌ プラン {} が見つかりません", plan_id),
            }
            continue;
        }

        // /approve
        if content.starts_with("/approve ") {
            let plan_id = content.trim_start_matches("/approve ").trim();
            let mut pm = plan_manager.lock().await;

            if !pm.approve_plan(plan_id).unwrap_or(false) {
                println!("❌ プラン {} が見つからないか、すでに承認済みです", plan_id);
                continue;
            }

            let meta = match pm.get_plan(plan_id).cloned() {
                Some(m) => m,
                None => continue,
            };

            let branch = scheduler_branch_name(&meta.title, &plan_id[..8]);

            match scheduler.enqueue(&meta.project, &meta.channel, &meta.title, &meta.agent, "normal", None) {
                Ok(job) => {
                    pm.mark_running(plan_id, &job.id, &branch).ok();
                    drop(pm);
                    println!("✅ プラン承認 + キュー投入完了");
                    println!("  ジョブID: {}", job.id);
                    println!("  ブランチ: {}", branch);
                    println!("  確認: /queue  /workers  /result {}", job.id);
                }
                Err(e) => {
                    drop(pm);
                    println!("❌ キュー投入失敗: {}", e);
                }
            }
            continue;
        }

        // /list-plans
        if content == "/list-plans" {
            let pm = plan_manager.lock().await;
            let plans = pm.list_plans(&virtual_channel);
            if plans.is_empty() {
                println!("📭 プランはありません");
            } else {
                println!("📋 プラン一覧:");
                for p in &plans {
                    let icon = match p.status.as_str() {
                        "draft" => "📝",
                        "approved" => "✅",
                        "running" => "🟢",
                        "completed" => "🎉",
                        _ => "❌",
                    };
                    println!("  {} {:.8} {} — {}", icon, p.id, p.title, p.status);
                }
            }
            continue;
        }

        // /enqueue
        if content.starts_with("/enqueue ") {
            let task = content.trim_start_matches("/enqueue ").trim().to_string();
            match scheduler.enqueue(&project.name, &virtual_channel, &task, &project.agent, "high", None) {
                Ok(job) => println!("⚡ キュー投入 (高優先度). ID: {}", job.id),
                Err(e) => println!("❌ 失敗: {}", e),
            }
            continue;
        }

        // /schedule
        if content.starts_with("/schedule ") {
            use chrono::Timelike;
            let rest = content.trim_start_matches("/schedule ").trim().to_string();
            let parts: Vec<&str> = rest.splitn(2, ' ').collect();
            if parts.len() < 2 {
                println!("形式: /schedule <HH:MM> <タスク>");
                continue;
            }
            let time_parts: Vec<&str> = parts[0].split(':').collect();
            if time_parts.len() != 2 {
                println!("時刻形式: HH:MM");
                continue;
            }
            let hour: u32 = time_parts[0].parse().unwrap_or(99);
            let minute: u32 = time_parts[1].parse().unwrap_or(99);
            if hour > 23 || minute > 59 {
                println!("時刻が不正です");
                continue;
            }
            let task = parts[1].trim().to_string();
            let now = chrono::Local::now();
            let scheduled_utc = now
                .with_hour(hour)
                .and_then(|d| d.with_minute(minute))
                .and_then(|d| d.with_second(0))
                .and_then(|d| d.with_nanosecond(0))
                .map(|d| d.to_utc());

            match scheduler.enqueue(&project.name, &virtual_channel, &task, &project.agent, "normal", scheduled_utc) {
                Ok(job) => println!("⏰ {} に予約しました. ID: {}", parts[0], job.id),
                Err(e) => println!("❌ 失敗: {}", e),
            }
            continue;
        }

        // /queue
        if content == "/queue" {
            let jobs = scheduler.list_jobs().unwrap_or_default();
            if jobs.is_empty() {
                println!("📭 キューは空です");
            } else {
                println!("📋 キュー ({} ジョブ):", jobs.len());
                for job in &jobs {
                    let icon = match job.status.as_str() {
                        "running" => "🟢",
                        "completed" => "✅",
                        "failed" | "cancelled" => "❌",
                        _ => "⏳",
                    };
                    let short = if job.plan.len() > 50 {
                        format!("{}...", &job.plan[..50])
                    } else {
                        job.plan.clone()
                    };
                    println!("  {} {:.8} [{}] {} — {}", icon, job.id, job.project, short, job.status);
                }
            }
            continue;
        }

        // /workers
        if content == "/workers" {
            let workers = scheduler.worker_pool.list_workers().await;
            if workers.is_empty() {
                println!("⏳ アクティブワーカーはいません");
            } else {
                println!("🔧 アクティブワーカー ({}/{}):", workers.len(), scheduler.worker_pool.max_workers());
                for w in &workers {
                    println!("  Worker {}: {} (agent: {}, job: {:.8})", w.id, w.project_name, w.agent_name, w.job_id);
                }
            }
            continue;
        }

        // /cancel
        if content.starts_with("/cancel ") {
            let job_id = content.trim_start_matches("/cancel ").trim();
            match scheduler.cancel_job(job_id) {
                Ok(true) => println!("✅ キャンセルしました: {}", job_id),
                Ok(false) => println!("❌ 見つからないか実行中です: {}", job_id),
                Err(e) => println!("❌ エラー: {}", e),
            }
            continue;
        }

        // /result
        if content.starts_with("/result ") {
            let job_id = content.trim_start_matches("/result ").trim();
            let jobs = scheduler.list_jobs().unwrap_or_default();
            if let Some(job) = jobs.iter().find(|j| j.id == job_id) {
                if let Some(ref output) = job.output {
                    println!("✅ 実行結果 (ID: {}):", job_id);
                    for line in output.lines().take(40) {
                        println!("  {}", line);
                    }
                    if output.lines().count() > 40 {
                        println!("  ... (省略)");
                    }
                } else {
                    println!("ステータス: {} (出力なし)", job.status);
                }
            } else {
                println!("❌ ジョブが見つかりません: {}", job_id);
            }
            continue;
        }

        // /test-ssh
        if content == "/test-ssh" {
            let node: Box<dyn Node> = Box::new(SshNode::new(project));
            println!("🔍 SSH接続テスト...");
            match node.exec("echo 'pong'").await {
                Ok(out) => println!("✅ SSH OK: {}", out.trim()),
                Err(e) => println!("❌ SSH失敗: {}", e),
            }
            println!("🔍 tmuxテスト...");
            let test_session = "remora-cli-test";
            match node.tmux_create(test_session, "echo hello-from-remora").await {
                Ok(()) => {
                    tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
                    match node.tmux_capture(test_session).await {
                        Ok(out) => println!("✅ tmux OK: {}", out.trim()),
                        Err(e) => println!("❌ tmux出力取得失敗: {}", e),
                    }
                    let _ = node.tmux_kill(test_session).await;
                }
                Err(e) => println!("❌ tmux作成失敗: {}", e),
            }
            continue;
        }

        // 通常のメッセージ → エージェントに直接送信（即時実行）
        println!("🔄 エージェント実行中...");

        let mut sess = sessions.lock().await;
        if !sess.contains_key(&virtual_channel) {
            let node: Box<dyn Node> = Box::new(SshNode::new(project));
            let session = Session::new(
                format!("remora-cli-{}", project.name),
                project.clone(),
                node,
                project.agent.clone(),
            );
            sess.insert(virtual_channel.clone(), session);
        }

        if let Some(session) = sess.get_mut(&virtual_channel) {
            let has_session = session
                .node
                .tmux_has_session(&session.tmux_name)
                .await
                .unwrap_or(false);
            if !has_session {
                let agent: Box<dyn Agent> = create_agent(&project.agent);
                if let Err(e) = agent
                    .start(
                        session.node.as_ref(),
                        &session.tmux_name,
                        &session.project.workdir,
                        &project.agent_opts,
                    )
                    .await
                {
                    println!("❌ エージェント起動失敗: {}", e);
                    continue;
                }
            }

            let agent: Box<dyn Agent> = create_agent(&session.agent_name);
            match agent
                .execute(session.node.as_ref(), &session.tmux_name, &content)
                .await
            {
                Ok(output) => {
                    if output.len() > 2000 {
                        println!("```");
                        println!("{}", &output[..2000]);
                        println!("... (省略)");
                        println!("```");
                    } else {
                        println!("```");
                        println!("{}", output);
                        println!("```");
                    }
                }
                Err(e) => println!("❌ エラー: {}", e),
            }
        }
    }

    Ok(())
}

fn create_agent(name: &str) -> Box<dyn Agent> {
    match name {
        "claude" => Box::new(ClaudeAgent::new()),
        _ => Box::new(CodexAgent::new()),
    }
}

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

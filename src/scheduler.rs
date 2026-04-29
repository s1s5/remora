use crate::agent::{claude::ClaudeAgent, codex::CodexAgent, Agent};
use crate::config::ProjectConfig;
use crate::job_queue::JobQueue;
use crate::node::{ssh::SshNode, Node};
use crate::worker_pool::WorkerPool;
use std::collections::HashMap;
use std::sync::Arc;

pub struct Scheduler {
    pub job_queue: Arc<JobQueue>,
    pub worker_pool: Arc<WorkerPool>,
    projects: HashMap<String, ProjectConfig>,
}

impl Scheduler {
    pub fn new(
        job_queue: Arc<JobQueue>,
        worker_pool: Arc<WorkerPool>,
        projects: &[ProjectConfig],
    ) -> Self {
        let mut map = HashMap::new();
        for p in projects {
            map.insert(p.name.clone(), p.clone());
        }
        Self {
            job_queue,
            worker_pool,
            projects: map,
        }
    }

    pub fn find_project_by_channel(&self, channel: &str) -> Option<&ProjectConfig> {
        self.projects.values().find(|p| p.channel == channel)
    }

    /// Single tick: dequeue one job and dispatch to worker pool
    pub async fn tick(&self) -> anyhow::Result<Vec<String>> {
        let mut results = Vec::new();

        if !self.worker_pool.can_add_worker("codex").await {
            return Ok(results);
        }

        let job = match self.job_queue.dequeue()? {
            Some(j) => j,
            None => return Ok(results),
        };

        if !self.worker_pool.can_add_worker(&job.agent).await {
            return Ok(results);
        }

        let project = match self.projects.get(&job.project) {
            Some(p) => p.clone(),
            None => {
                self.job_queue
                    .update_status(&job.id, "failed", None, Some(&format!("Unknown project: {}", job.project)))?;
                return Ok(results);
            }
        };

        let worker = match self
            .worker_pool
            .add_worker(&job.project, &job.channel, &job.agent, &job.id)
            .await
        {
            Some(w) => w,
            None => return Ok(results),
        };

        self.job_queue
            .update_status(&job.id, "running", Some(worker.id as i64), None)?;

        // Spawn the actual work
        let jq = self.job_queue.clone();
        let wp = self.worker_pool.clone();
        let job_id = job.id.clone();
        let plan = job.plan.clone();
        let agent_name = job.agent.clone();
        let tmux_name = worker.tmux_session.clone();
        let workdir = project.workdir.clone();
        let agent_opts = project.agent_opts.clone();
        let project_cfg = project;

        tokio::spawn(async move {
            tracing::info!(
                "Worker {} started: project={}, agent={}, plan={:.50}",
                worker.id, project_cfg.name, agent_name, plan
            );

            let node: Box<dyn Node> = Box::new(SshNode::new(&project_cfg));
            let agent: Box<dyn Agent> = match agent_name.as_str() {
                "claude" => Box::new(ClaudeAgent::new()),
                _ => Box::new(CodexAgent::new()),
            };

            // Start agent (tmux session)
            if let Err(e) = agent.start(node.as_ref(), &tmux_name, &workdir, &agent_opts).await {
                let err = format!("Worker start failed: {}", e);
                tracing::error!("{}", err);
                let _ = jq.update_status(&job_id, "failed", None, Some(&err));
                wp.remove_worker(&job_id).await;
                return;
            }

            // Execute plan
            let result = agent
                .execute(node.as_ref(), &tmux_name, &plan)
                .await
                .unwrap_or_else(|e| format!("[Worker error] {}", e));

            let _ = jq.update_status(&job_id, "completed", None, Some(&result));
            wp.remove_worker(&job_id).await;

            // Cleanup tmux
            let _ = node.tmux_kill(&tmux_name).await;

            tracing::info!("Worker {} done: project={}", worker.id, project_cfg.name);
        });

        results.push(format!("{}: {}", job.project, job.plan));
        Ok(results)
    }

    pub fn enqueue(
        &self,
        project: &str,
        channel: &str,
        plan: &str,
        agent: &str,
        priority: &str,
        scheduled_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> anyhow::Result<crate::job_queue::Job> {
        self.job_queue.enqueue(project, channel, plan, agent, priority, scheduled_at)
    }

    pub fn list_jobs(&self) -> anyhow::Result<Vec<crate::job_queue::Job>> {
        self.job_queue.list()
    }

    pub fn cancel_job(&self, id: &str) -> anyhow::Result<bool> {
        self.job_queue.cancel(id)
    }

    pub fn worker_pool_limits_info(&self) -> String {
        self.worker_pool.limits_info()
    }
}

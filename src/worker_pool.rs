use crate::agent::Agent;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub struct Worker {
    pub id: usize,
    pub project_name: String,
    pub channel: String,
    pub agent_name: String,
    pub job_id: String,
    pub tmux_session: String,
    pub started_at: String,
}

impl Worker {
    fn new(id: usize, project_name: &str, channel: &str, agent_name: &str, job_id: &str) -> Self {
        Self {
            id,
            project_name: project_name.to_string(),
            channel: channel.to_string(),
            agent_name: agent_name.to_string(),
            job_id: job_id.to_string(),
            tmux_session: format!("remora-worker-{}", id),
            started_at: chrono::Utc::now().to_rfc3339(),
        }
    }
}

pub struct WorkerPool {
    max: usize,
    codex_max: usize,
    claude_max: usize,
    workers: Arc<Mutex<Vec<Worker>>>,
}

impl WorkerPool {
    pub fn new(max_workers: usize, codex_max: usize, claude_max: usize) -> Self {
        Self {
            max: max_workers,
            codex_max,
            claude_max,
            workers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn max_workers(&self) -> usize {
        self.max
    }

    fn agent_limit(&self, agent_name: &str) -> usize {
        match agent_name {
            "claude" => self.claude_max,
            _ => self.codex_max,
        }
    }

    pub async fn can_add_worker(&self, agent_name: &str) -> bool {
        let workers = self.workers.lock().await;
        if workers.len() >= self.max {
            return false;
        }
        let limit = self.agent_limit(agent_name);
        let count = workers.iter().filter(|w| w.agent_name == agent_name).count();
        count < limit
    }

    pub async fn add_worker(&self, project_name: &str, channel: &str, agent_name: &str, job_id: &str) -> Option<Worker> {
        let mut workers = self.workers.lock().await;
        if workers.len() >= self.max {
            return None;
        }
        let limit = self.agent_limit(agent_name);
        let count = workers.iter().filter(|w| w.agent_name == agent_name).count();
        if count >= limit {
            return None;
        }
        let id = workers.len() + 1;
        let worker = Worker::new(id, project_name, channel, agent_name, job_id);
        workers.push(worker.clone());
        Some(worker)
    }

    pub async fn remove_worker(&self, job_id: &str) {
        let mut workers = self.workers.lock().await;
        workers.retain(|w| w.job_id != job_id);
    }

    pub async fn list_workers(&self) -> Vec<Worker> {
        self.workers.lock().await.clone()
    }

    pub fn limits_info(&self) -> String {
        format!("Max workers: {}, codex: {}, claude: {}", self.max, self.codex_max, self.claude_max)
    }
}

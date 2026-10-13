//! Persistent task queue: `/tasks add <prompt>` queues work that runs
//! through the normal agent runtime, one turn per task, with statuses
//! (pending / running / done / failed) stored in JSONL under the data dir.
//!
//! Pure persistence + scheduling logic here; the TUI command handler in
//! `app/mod.rs` owns rendering and the background spawn.

use std::fs;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One queued task.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Task {
    /// Monotonic id within the queue file.
    pub id: u64,
    /// The prompt to run.
    pub prompt: String,
    /// pending | running | done | failed
    pub status: String,
    /// Optional cron-like schedule (e.g. "daily", "hourly", "every 30m").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// Task ids this task depends on; runs only after they are done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<u64>,
    /// Unix seconds the task was created.
    pub created_at: u64,
    /// Unix seconds the task last changed status.
    pub updated_at: u64,
    /// Unix seconds the task is next due (for scheduled tasks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run: Option<u64>,
    /// Last assistant result text (done) or error (failed).
    pub result: Option<String>,
    /// The owner's label for a scheduled task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Switched off: kept, not run.
    #[serde(default)]
    pub paused: bool,
}

/// A queue of tasks persisted as JSONL. One file per workspace slug.
#[derive(Debug, Clone, Default)]
pub struct TaskQueue {
    path: PathBuf,
    tasks: Vec<Task>,
}
impl TaskQueue {
    /// Open (creating if needed) the queue for `slug`.
    pub fn open(slug: &str) -> io::Result<Self> {
        let dir = tasks_dir();
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{slug}.jsonl"));
        let mut tasks = Vec::new();
        if path.exists() {
            for line in fs::read_to_string(&path)?.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Ok(t) = serde_json::from_str::<Task>(line) {
                    tasks.push(t);
                }
            }
        }
        Ok(Self { path, tasks })
    }

    /// All tasks, oldest first.
    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    /// Find a task by id.
    pub fn get(&self, id: u64) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// Append a new task. Returns its assigned id.
    pub fn add(&mut self, prompt: String) -> u64 {
        self.add_with(prompt, None, Vec::new())
    }

    /// Append a new task with an optional schedule and dependencies.
    /// Returns its assigned id.
    pub fn add_with(
        &mut self,
        prompt: String,
        schedule: Option<String>,
        depends_on: Vec<u64>,
    ) -> u64 {
        let id = self
            .tasks
            .iter()
            .map(|t| t.id)
            .max()
            .unwrap_or(0)
            .wrapping_add(1);
        let now = now_secs();
        let next_run = schedule.as_ref().and_then(|s| next_run_for(s, now));
        let task = Task {
            id,
            prompt,
            status: "pending".to_string(),
            schedule,
            depends_on,
            created_at: now,
            updated_at: now,
            next_run,
            result: None,
            name: None,
            paused: false,
        };
        self.tasks.push(task.clone());
        let _ = self.persist();
        id
    }

    /// Compute the next due epoch-seconds for a schedule string, relative to `now`.
    /// Supported: "daily", "hourly", "weekly", "every <N>m|<N>h|<N>d".
    pub fn next_run_for(schedule: &str, now: u64) -> Option<u64> {
        next_run_for(schedule, now)
    }

    /// Mark a task running.
    pub fn start(&mut self, id: u64) -> bool {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.status = "running".to_string();
            t.updated_at = now_secs();
            t.result = None;
            return self.persist().is_ok();
        }
        false
    }

    /// Mark a task done with `result`. A scheduled task goes back to waiting
    /// for its next time, under the same id.
    pub fn finish(&mut self, id: u64, result: String) -> bool {
        self.settle(id, "done", result)
    }

    /// Mark a task failed with `error`. A scheduled one still runs next time.
    pub fn fail(&mut self, id: u64, error: String) -> bool {
        self.settle(id, "failed", error)
    }

    fn settle(&mut self, id: u64, status: &str, result: String) -> bool {
        let now = now_secs();
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        t.next_run = t.schedule.as_deref().and_then(|s| next_run_for(s, now));
        // The outcome of a repeating task is read from `result`.
        t.status = if t.next_run.is_some() {
            "pending"
        } else {
            status
        }
        .to_string();
        t.updated_at = now;
        t.result = Some(result);
        self.persist().is_ok()
    }

    /// Adds a named task that repeats. `None` when the schedule is not understood.
    pub fn add_scheduled(&mut self, name: String, prompt: String, schedule: &str) -> Option<u64> {
        next_run_for(schedule, now_secs())?;
        let id = self.add_with(prompt, Some(schedule.to_string()), Vec::new());
        self.tasks.iter_mut().find(|t| t.id == id)?.name = Some(name);
        self.persist().ok()?;
        Some(id)
    }

    /// Switches a task off or on; switching on waits for the next time.
    pub fn set_paused(&mut self, id: u64, paused: bool) -> bool {
        let now = now_secs();
        let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        t.paused = paused;
        if !paused {
            t.next_run = t.schedule.as_deref().and_then(|s| next_run_for(s, now));
        }
        self.persist().is_ok()
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.tasks.len();
        self.tasks.retain(|t| t.id != id);
        self.tasks.len() < before && self.persist().is_ok()
    }

    /// A run cut short by quitting is waiting again.
    pub fn recover(&mut self) {
        for t in &mut self.tasks {
            if t.status == "running" {
                t.status = "pending".to_string();
            }
        }
    }

    /// Add a dependency edge: `task` waits for `dep` to complete.
    pub fn add_dependency(&mut self, task: u64, dep: u64) -> bool {
        if task == dep {
            return false;
        }
        if self.get(task).is_none() || self.get(dep).is_none() {
            return false;
        }
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == task) {
            if !t.depends_on.contains(&dep) {
                t.depends_on.push(dep);
            }
            return self.persist().is_ok();
        }
        false
    }

    /// Set (or clear, with empty string) the schedule for a task and recompute
    /// its next due time.
    pub fn set_schedule(&mut self, id: u64, schedule: &str) -> bool {
        let new_schedule = if schedule.is_empty() {
            None
        } else {
            if next_run_for(schedule, now_secs()).is_none() {
                return false;
            }
            Some(schedule.to_string())
        };
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.schedule = new_schedule.clone();
            t.next_run = new_schedule
                .as_deref()
                .and_then(|s| next_run_for(s, now_secs()));
            return self.persist().is_ok();
        }
        false
    }

    /// Rewrite the whole file atomically-ish (truncate + write).
    fn persist(&self) -> io::Result<()> {
        let mut file = fs::File::create(&self.path)?;
        for t in &self.tasks {
            writeln!(file, "{}", serde_json::to_string(t)?)?;
        }
        Ok(())
    }
}
/// `~/.local/share/nova/tasks` (override: `NOVA_TASKS_DIR`).
pub fn tasks_dir() -> PathBuf {
    let base = std::env::var("NOVA_TASKS_DIR")
        .ok()
        .map(PathBuf::from)
        .or_else(|| dirs::data_dir().or_else(dirs::home_dir))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("nova").join("tasks")
}
/// Compute the next due epoch-seconds for a schedule string, relative to `now`.
/// Supported: "daily", "hourly", "weekly", "every <N> m|h|d", and
/// "at HH:MM [mon,tue,…]" in this computer's time zone.
fn next_run_for(schedule: &str, now: u64) -> Option<u64> {
    if let Some(when) = schedule.strip_prefix("at ") {
        return next_clock_time(when, now);
    }
    let delta = match schedule {
        "daily" => 24 * 3600,
        "hourly" => 3600,
        "weekly" => 7 * 24 * 3600,
        s if s.starts_with("every ") => {
            let rest = s.trim_start_matches("every ").trim();
            let (num, unit) = rest.split_once(' ')?;
            let n: u64 = num.parse().ok()?;
            let mult = match unit {
                "m" | "min" | "mins" | "minute" | "minutes" => 60,
                "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
                "d" | "day" | "days" => 86400,
                _ => return None,
            };
            n.checked_mul(mult).filter(|d| *d > 0)?
        }
        _ => return None,
    };
    Some(now + delta)
}

fn next_clock_time(when: &str, now: u64) -> Option<u64> {
    use chrono::{Datelike, Local, NaiveTime, TimeZone};
    let (time, days) = when.split_once(' ').unwrap_or((when, ""));
    let time = NaiveTime::parse_from_str(time, "%H:%M").ok()?;
    let days: Vec<chrono::Weekday> = days
        .split(',')
        .filter(|d| !d.is_empty())
        .map(|d| d.parse().ok())
        .collect::<Option<_>>()?;
    let today = Local
        .timestamp_opt(i64::try_from(now).ok()?, 0)
        .single()?
        .date_naive();
    (0..=8)
        .filter_map(|ahead| today.checked_add_days(chrono::Days::new(ahead)))
        .filter(|date| days.is_empty() || days.contains(&date.weekday()))
        .filter_map(|date| Local.from_local_datetime(&date.and_time(time)).earliest())
        .filter_map(|at| u64::try_from(at.timestamp()).ok())
        .find(|at| *at > now)
}

impl TaskQueue {
    /// Tasks due to run now: pending, dependencies satisfied, and (for scheduled
    /// tasks) `next_run` has passed. Non-scheduled tasks with no dependencies are
    /// always due.
    pub fn due_tasks(&self, now: u64) -> Vec<&Task> {
        let done: Vec<u64> = self
            .tasks
            .iter()
            .filter(|t| t.status == "done")
            .map(|t| t.id)
            .collect();
        self.tasks
            .iter()
            .filter(|t| t.status == "pending" && !t.paused)
            .filter(|t| t.depends_on.iter().all(|dep| done.contains(dep)))
            .filter(|t| match t.next_run {
                Some(due) => due <= now,
                None => true,
            })
            .collect()
    }
}

/// Seconds since the epoch.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Read one task line by line; tolerant of corrupt lines.
pub fn load_file(path: &Path) -> io::Result<Vec<Task>> {
    let mut out = Vec::new();
    for line in fs::read_to_string(path)?.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(t) = serde_json::from_str::<Task>(line) {
            out.push(t);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    /// The tests point the queue at a folder through one process-wide
    /// environment variable, so they must not run at the same time.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A fresh, empty folder per test. Naming it by the current second (as
    /// before) let parallel tests and quick reruns share one queue file.
    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("tasks_test_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn add_start_finish_round_trip() {
        let _guard = env_lock();
        let dir = tmp_dir("round_trip");
        fs::create_dir_all(&dir).unwrap();
        env::set_var("NOVA_TASKS_DIR", &dir);
        let path = dir.join("nova").join("tasks").join("ws.jsonl");
        let mut q = TaskQueue::open("ws").unwrap();
        let id = q.add("review main.rs".to_string());
        assert_eq!(id, 1);
        assert_eq!(q.get(id).unwrap().status, "pending");
        assert!(q.start(id));
        assert_eq!(q.get(id).unwrap().status, "running");
        assert!(q.finish(id, "all good".to_string()));
        let t = q.get(id).unwrap();
        assert_eq!(t.status, "done");
        assert_eq!(t.result.as_deref(), Some("all good"));

        // Re-open from disk.
        let q2 = TaskQueue::open("ws").unwrap();
        let t = q2.get(id).unwrap();
        assert_eq!(t.status, "done");
        assert_eq!(t.result.as_deref(), Some("all good"));
        assert_eq!(load_file(&path).unwrap().len(), 1);
    }

    #[test]
    fn missing_dir_is_empty_no_error() {
        let _guard = env_lock();
        let dir = tmp_dir("missing");
        env::set_var("NOVA_TASKS_DIR", &dir);
        let q = TaskQueue::open("ws").unwrap();
        assert!(q.tasks().is_empty());
    }

    #[test]
    fn a_scheduled_task_repeats_under_one_id_and_can_be_paused() {
        let _guard = env_lock();
        let dir = tmp_dir("repeat");
        env::set_var("NOVA_TASKS_DIR", &dir);
        let mut q = TaskQueue::open("ws").unwrap();
        assert!(q
            .add_scheduled("x".into(), "x".into(), "sometimes")
            .is_none());
        let id = q
            .add_scheduled("brief".into(), "brief me".into(), "at 08:00 mon,fri")
            .unwrap();
        let due = q.get(id).unwrap().next_run.unwrap();
        assert!(due > now_secs() && due <= now_secs() + 8 * 86_400);
        assert!(q.due_tasks(now_secs()).is_empty());
        assert_eq!(q.due_tasks(due).len(), 1);
        q.start(id);
        assert!(q.due_tasks(due).is_empty(), "never twice at once");
        q.recover();
        assert_eq!(q.due_tasks(due).len(), 1);
        q.fail(id, "offline".into());
        assert_eq!(q.tasks().len(), 1);
        assert_eq!(q.get(id).unwrap().status, "pending");
        q.set_paused(id, true);
        assert!(q.due_tasks(due + 30 * 86_400).is_empty());
        assert!(q.remove(id) && TaskQueue::open("ws").unwrap().tasks().is_empty());
    }

    #[test]
    fn fail_records_error() {
        let _guard = env_lock();
        let dir = tmp_dir("fail");
        fs::create_dir_all(&dir).unwrap();
        env::set_var("NOVA_TASKS_DIR", &dir);
        let mut q = TaskQueue::open("ws").unwrap();
        let id = q.add("x".to_string());
        assert!(q.fail(id, "boom".to_string()));
        assert_eq!(q.get(id).unwrap().status, "failed");
        assert_eq!(q.get(id).unwrap().result.as_deref(), Some("boom"));
    }
}

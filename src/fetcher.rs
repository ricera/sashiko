// Copyright 2026 The Sashiko Authors
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     https://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use crate::activity::{ActivityKey, ActivityRegistry, Phase};
use crate::db::{Database, FetchQueueRow};
use crate::events::{Event, MessageSource};
use crate::utils::redact_secret;
use anyhow::{Result, anyhow};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Output;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc};
use tokio::time::{Duration, interval};
use tracing::{debug, error, info, warn};

/// How long a fetcher git command may run before it is killed.
///
/// `FetchAgent::run` awaits each batch inline, so one git command that never
/// returns, such as a fetch from a remote that stopped answering, would stop
/// every later fetch and leave its patchsets in Fetching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitOp {
    /// rev-parse, rev-list, remote get-url/set-url/add/remove.
    Local,
    /// One `git fetch` attempt against a remote that existed before this
    /// batch.
    Fetch,
    /// One `git fetch` attempt against a remote `ensure_remote` just added.
    /// It may have to transfer much more, as `refresh_remote` allows for.
    FirstFetch,
}

impl GitOp {
    fn limit(self) -> Duration {
        match self {
            // Local commands never touch the network, so anything this slow
            // is pathological.
            Self::Local => Duration::from_secs(30),
            Self::Fetch => Duration::from_secs(300),
            // The budget `git_ops::refresh_remote` gives the same kind of
            // fetch: a remote it just added.
            Self::FirstFetch => Duration::from_secs(1800),
        }
    }
}

/// What `ensure_remote` found, which sets the budget of the first fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteSetup {
    /// The remote did not exist and was added for this batch.
    Added,
    /// The remote was already configured; its URL now matches the request.
    Existing,
}

impl RemoteSetup {
    /// The budget each fetch attempt from this remote runs under.
    fn fetch_op(self) -> GitOp {
        match self {
            Self::Added => GitOp::FirstFetch,
            Self::Existing => GitOp::Fetch,
        }
    }
}

/// A fetcher git command that ran past its limit and was killed.
///
/// The limit prints as `Duration`'s `Debug`, "300s" for the real limits and
/// "300ms" for a test's, so a sub-second limit does not read as "0s".
#[derive(Debug, thiserror::Error)]
#[error("{what} timed out after {limit:?}")]
struct GitTimedOut {
    what: String,
    limit: Duration,
}

/// Options that make curl end an https transfer moving under 1000 bytes a
/// second for 60 seconds. A stalled transfer then ends in about a minute,
/// in `git` and in its `git-remote-https` child alike, instead of at the
/// wall-clock limit; killing `git` at that limit does not kill the child.
const LOW_SPEED_LIMIT: &[&str] = &[
    "-c",
    "http.lowSpeedLimit=1000",
    "-c",
    "http.lowSpeedTime=60",
];

/// Runs `cmd` and kills it when it runs past `limit`.
///
/// `kill_on_drop` matters as much as the limit: the timeout drops the
/// future, and without it the abandoned `git` would keep running, and keep
/// its repository locks, until it ended on its own. `GIT_TERMINAL_PROMPT=0`
/// makes an https remote that wants credentials fail at once instead of
/// waiting on git's terminal prompt for the whole limit; credential helpers
/// still run. ssh prompts on `/dev/tty` itself and ignores the variable, so
/// an ssh remote that needs a prompt still waits out the limit. stdin needs
/// no setting because `output()` already closes it.
async fn run_git_within(mut cmd: Command, limit: Duration, what: &str) -> Result<Output> {
    cmd.kill_on_drop(true).env("GIT_TERMINAL_PROMPT", "0");
    match tokio::time::timeout(limit, cmd.output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(e)) => Err(anyhow!("Failed to execute {}: {}", what, e)),
        Err(_) => Err(GitTimedOut {
            what: what.to_string(),
            limit,
        }
        .into()),
    }
}

/// The cover letter b4 tracker `message` (its body, without the subject)
/// holds, as it is stored: its prose, capped at the description's cap
/// because a commit message is unbounded, and only when the block that
/// quotes it shows prose by [`crate::cover_letter::shows_b4_prose`], so a
/// tracker whose block would quote only hidden characters, trailers or
/// truncation notices is not stored to hide the pull request description.
fn tracker_cover_letter_of(message: &str) -> Option<String> {
    crate::patch::extract_b4_cover_letter(message)
        .and_then(|prose| crate::forge::bounded_author_text(&prose))
        .filter(|stored| crate::cover_letter::shows_b4_prose(stored))
}

/// The arguments of one `git fetch` with `args`, global options first.
/// Gives `cmd` the header `header` for requests to https://github.com/ only,
/// through git's environment rather than its arguments or the repository's
/// configuration, so the token is neither in a process listing nor written
/// to disk. The git command builder clears any inherited GIT_CONFIG_COUNT.
fn github_authorization_env(cmd: &mut Command, header: &str) {
    cmd.env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "http.https://github.com/.extraheader")
        .env("GIT_CONFIG_VALUE_0", header);
}

fn fetch_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    crate::git_ops::GIT_REMOTE_FETCH_PROTOCOL_RESTRICTIONS
        .iter()
        .chain(LOW_SPEED_LIMIT)
        .copied()
        .chain(std::iter::once("fetch"))
        .chain(args.iter().copied())
        .collect()
}

/// Whether `error` is a git command killed at its limit, as opposed to one
/// that ended on its own. A remote that stopped answering is handled
/// differently from one that answered with a failure.
fn timed_out(error: &anyhow::Error) -> bool {
    error.downcast_ref::<GitTimedOut>().is_some()
}

/// Compute the ingestion `article_id` matching a remote fetch placeholder.
pub fn fetch_article_id(commit_or_range: &str, mr_number: Option<i64>) -> String {
    match mr_number {
        Some(number) => format!("mr-{}-{}", number, commit_or_range),
        None => commit_or_range.to_string(),
    }
}

/// Return true if a repository URL embeds HTTP credentials or secret query tokens
/// that must never be persisted to disk in `fetch_queue`.
pub fn url_has_embedded_credentials(url: Option<&str>) -> bool {
    let Some(u) = url else {
        return false;
    };
    if redact_secret(u) != u {
        return true;
    }
    url::Url::parse(u).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https")
            && (!parsed.username().is_empty() || parsed.password().is_some())
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FetchRequest {
    pub repo_url: Option<String>,
    pub commit_hash: String,
    pub mr_url: Option<String>,
    pub mr_title: Option<String>,
    pub mr_number: Option<i64>,
}

pub struct FetchAgent {
    repo_path: PathBuf,
    rx: Mutex<mpsc::Receiver<FetchRequest>>,
    main_tx: mpsc::Sender<Event>,
    #[allow(clippy::type_complexity)]
    mr_metadata: std::sync::Mutex<HashMap<String, (Option<String>, Option<String>, Option<i64>)>>,
    gitlab_token: Option<String>,
    /// The GitHub App whose installation token authenticates fetches from
    /// github.com, when one is configured; otherwise the host's git
    /// credentials do, as before.
    github_app: Option<Arc<crate::forge::GitHubAppToken>>,
    db: Option<(Arc<Database>, u32)>,
    /// Where each requested commit or range reports the git operation in
    /// flight. A fetch against a slow or unreachable remote otherwise leaves
    /// its patchset sitting in Fetching with nothing to say why.
    activity: Arc<ActivityRegistry>,
    /// How long each kind of git command may run; tests shorten it.
    git_limit: fn(GitOp) -> Duration,
}

/// The fetch activity of one batch of commits or ranges, cleared when the
/// batch is done however it ends: the fetch paths leave early on every
/// failure, and an entry left behind would claim a fetch is still running.
struct BatchMarks<'a> {
    activity: &'a ActivityRegistry,
    commits: Vec<String>,
}

impl BatchMarks<'_> {
    /// Keyed by what was asked for, a commit or a range, because that is all
    /// a fetch knows; the API finds the patchset through its placeholder.
    fn mark(&self, phase: Phase) {
        for commit in &self.commits {
            self.activity
                .update(ActivityKey::Commit(commit.clone()), phase.clone());
        }
    }
}

impl Drop for BatchMarks<'_> {
    fn drop(&mut self) {
        for commit in &self.commits {
            self.activity.clear(&ActivityKey::Commit(commit.clone()));
        }
    }
}

impl FetchAgent {
    pub fn new(
        repo_path: PathBuf,
        main_tx: mpsc::Sender<Event>,
        gitlab_token: Option<String>,
        activity: Arc<ActivityRegistry>,
    ) -> (Self, mpsc::Sender<FetchRequest>) {
        let (tx, rx) = mpsc::channel(100);
        (
            Self {
                repo_path,
                rx: Mutex::new(rx),
                main_tx,
                mr_metadata: std::sync::Mutex::new(HashMap::new()),
                gitlab_token,
                github_app: None,
                db: None,
                activity,
                git_limit: GitOp::limit,
            },
            tx,
        )
    }

    /// Fetches from github.com as the GitHub App `app`.
    pub fn with_github_app(mut self, app: Option<Arc<crate::forge::GitHubAppToken>>) -> Self {
        self.github_app = app;
        self
    }

    pub fn with_db(mut self, db: Arc<Database>, max_retries: u32) -> Self {
        self.db = Some((db, max_retries));
        self
    }

    fn record_in_memory_request(
        &self,
        queue: &mut HashMap<Option<String>, HashSet<String>>,
        req: FetchRequest,
    ) {
        let mut mr_metadata = self.mr_metadata.lock().unwrap_or_else(|e| e.into_inner());
        if req.mr_url.is_some() || req.mr_title.is_some() || req.mr_number.is_some() {
            mr_metadata.insert(
                req.commit_hash.clone(),
                (req.mr_url.clone(), req.mr_title.clone(), req.mr_number),
            );
        } else {
            mr_metadata.remove(&req.commit_hash);
        }
        drop(mr_metadata);
        // Batched on a tick, so a request can wait that long before anything
        // happens to it.
        self.activity
            .update(ActivityKey::Commit(req.commit_hash.clone()), Phase::Queued);
        queue
            .entry(req.repo_url)
            .or_default()
            .insert(req.commit_hash);
    }

    async fn flush_in_memory_channel(
        &self,
        rx: &mut mpsc::Receiver<FetchRequest>,
        queue: &mut HashMap<Option<String>, HashSet<String>>,
    ) {
        while let Ok(next_req) = rx.try_recv() {
            if url_has_embedded_credentials(next_req.repo_url.as_deref()) {
                self.record_in_memory_request(queue, next_req);
            }
        }
        if !queue.is_empty() {
            self.process_queue(queue).await;
            self.mr_metadata
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
    }

    pub async fn run(&self) {
        info!("FetchAgent started");
        let mut rx = self.rx.lock().await;
        let mut queue: HashMap<Option<String>, HashSet<String>> = HashMap::new();

        if let Some((ref db, max_retries)) = self.db {
            self.drain_db_queue_with_channel(db, max_retries, Some((&mut rx, &mut queue)))
                .await;
            let mut ticker = interval(Duration::from_secs(5));

            loop {
                tokio::select! {
                    maybe_req = rx.recv() => {
                        let Some(first_req) = maybe_req else {
                            break;
                        };
                        if url_has_embedded_credentials(first_req.repo_url.as_deref()) {
                            self.record_in_memory_request(&mut queue, first_req);
                        }
                        self.flush_in_memory_channel(&mut rx, &mut queue).await;
                        self.drain_db_queue_with_channel(
                            db,
                            max_retries,
                            Some((&mut rx, &mut queue)),
                        )
                        .await;
                    }
                    _ = ticker.tick() => {
                        self.flush_in_memory_channel(&mut rx, &mut queue).await;
                        self.drain_db_queue_with_channel(
                            db,
                            max_retries,
                            Some((&mut rx, &mut queue)),
                        )
                        .await;
                    }
                }
            }
            return;
        }

        let mut ticker = interval(Duration::from_secs(10));
        loop {
            tokio::select! {
                Some(req) = rx.recv() => {
                    self.record_in_memory_request(&mut queue, req);
                }
                _ = ticker.tick() => {
                    if !queue.is_empty() {
                        self.process_queue(&mut queue).await;
                        self.mr_metadata
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clear();
                    }
                }
            }
        }
    }

    pub async fn drain_db_queue(&self, db: &Database, max_retries: u32) {
        self.drain_db_queue_with_channel(db, max_retries, None)
            .await;
    }

    #[allow(clippy::type_complexity)]
    async fn drain_db_queue_with_channel(
        &self,
        db: &Database,
        max_retries: u32,
        mut in_memory: Option<(
            &mut mpsc::Receiver<FetchRequest>,
            &mut HashMap<Option<String>, HashSet<String>>,
        )>,
    ) {
        if let Err(e) = db.sweep_stale_fetch_queue().await {
            error!("Failed to sweep stale fetch_queue entries: {}", e);
        }

        loop {
            if let Some((ref mut rx, ref mut queue)) = in_memory {
                self.flush_in_memory_channel(rx, queue).await;
            }
            match db.lock_pending_fetch_queue().await {
                Ok(Some(row)) => {
                    self.process_fetch_queue_row(db, row, max_retries).await;
                }
                Ok(None) => break,
                Err(e) => {
                    error!("Failed to lock pending fetch_queue entry: {}", e);
                    break;
                }
            }
        }
    }

    fn backoff_seconds(retry_count: i64) -> i64 {
        match retry_count {
            0 => 5,
            1 => 30,
            _ => 180,
        }
    }

    async fn handle_db_fetch_error(
        &self,
        db: &Database,
        row: &FetchQueueRow,
        max_retries: u32,
        err_msg: &str,
    ) {
        let cap = max_retries.max(1) as i64;
        if row.retry_count + 1 >= cap {
            self.fail_db_fetch_permanently(db, row, err_msg).await;
        } else {
            let delay = Self::backoff_seconds(row.retry_count);
            let retry_at = chrono::Utc::now().timestamp() + delay;
            warn!(
                "Transient fetch failure for {} (attempt {}/{}), retrying in {}s: {}",
                row.article_id,
                row.retry_count + 1,
                cap,
                delay,
                err_msg
            );
            if let Err(e) = db
                .set_fetch_queue_retry_at(row.id, row.locked_at, retry_at, err_msg)
                .await
            {
                error!("Failed to schedule retry for fetch_queue {}: {}", row.id, e);
            }
        }
    }

    async fn fail_db_fetch_permanently(&self, db: &Database, row: &FetchQueueRow, err_msg: &str) {
        let redacted = redact_secret(err_msg);
        match db
            .mark_fetch_queue_failed(row.id, row.locked_at, &redacted)
            .await
        {
            Ok(true) => {
                let _ = self
                    .main_tx
                    .send(Event::IngestionFailed {
                        article_id: row.article_id.clone(),
                        error: redacted,
                        source: MessageSource::GitFetch,
                    })
                    .await;
            }
            Ok(false) => {
                warn!(
                    "Fetch queue entry {} lease was already superseded; suppressing IngestionFailed",
                    row.id
                );
            }
            Err(e) => {
                error!("Failed to mark fetch_queue {} as Failed: {}", row.id, e);
            }
        }
    }

    fn collect_endpoints(commit_or_range: &str) -> Vec<String> {
        let mut endpoints = Vec::new();
        if commit_or_range.contains("..") {
            let parts: Vec<&str> = commit_or_range.split("..").collect();
            if parts.len() == 2 {
                let base = parts[0];
                let head = parts[1].trim_start_matches('.');
                if !base.is_empty() {
                    endpoints.push(base.to_string());
                }
                if !head.is_empty() {
                    endpoints.push(head.to_string());
                }
            }
        } else {
            endpoints.push(commit_or_range.to_string());
        }
        endpoints
    }

    async fn is_local_repo_url(&self, url: &str) -> bool {
        let url_path = PathBuf::from(url);
        let repo_path = self.repo_path.clone();
        tokio::task::spawn_blocking(move || {
            match (
                std::fs::canonicalize(&url_path),
                std::fs::canonicalize(&repo_path),
            ) {
                (Ok(canon_url), Ok(canon_repo)) => canon_url == canon_repo,
                _ => false,
            }
        })
        .await
        .unwrap_or(false)
    }

    async fn process_fetch_queue_row(&self, db: &Database, row: FetchQueueRow, max_retries: u32) {
        let marks = BatchMarks {
            activity: &self.activity,
            commits: vec![row.commit_range.clone()],
        };
        marks.mark(Phase::GitOp {
            op: "git rev-parse (checking commit presence)".to_string(),
        });
        let commits_to_check = Self::collect_endpoints(&row.commit_range);
        let mut missing_commits = Vec::new();
        for commit in &commits_to_check {
            if !self.is_present(commit).await {
                missing_commits.push(commit.clone());
            }
        }

        if !missing_commits.is_empty() {
            if row.repo_url.is_empty() || self.is_local_repo_url(&row.repo_url).await {
                let err_msg = format!(
                    "Local repository missing commits for {}: {:?}",
                    row.article_id, missing_commits
                );
                warn!("{}", err_msg);
                self.fail_db_fetch_permanently(db, &row, &err_msg).await;
                return;
            }

            // Redacted: a forge token can ride in the URL, and this is served
            // to anyone who can read the patchset.
            let url_display = redact_secret(&row.repo_url);
            let remote_name = self.get_remote_name(&row.repo_url);

            marks.mark(Phase::GitOp {
                op: format!("git remote setup for {}", url_display),
            });
            let setup = match self.ensure_remote(&remote_name, &row.repo_url).await {
                Ok(setup) => setup,
                Err(e) => {
                    let err_msg = format!(
                        "Failed to set up remote {}: {}",
                        url_display,
                        redact_secret(&e.to_string())
                    );
                    error!("{}", err_msg);
                    self.handle_db_fetch_error(db, &row, max_retries, &err_msg)
                        .await;
                    return;
                }
            };

            if let Err(e) = self
                .fetch_into(&remote_name, &url_display, setup, &missing_commits, &marks)
                .await
            {
                let err_msg = format!(
                    "Failed to fetch from {}: {}",
                    url_display,
                    redact_secret(&e.to_string())
                );
                error!("{}", err_msg);
                self.handle_db_fetch_error(db, &row, max_retries, &err_msg)
                    .await;
                return;
            }
        }

        match db.has_fetch_queue_lease(row.id, row.locked_at).await {
            Ok(true) => {}
            Ok(false) => {
                warn!(
                    "Fetch queue entry {} lost its lease during git fetch; skipping submission",
                    row.id
                );
                return;
            }
            Err(e) => {
                let err_msg = format!(
                    "Failed to verify fetch_queue lease for {}: {}",
                    row.article_id,
                    redact_secret(&e.to_string())
                );
                error!("{}", err_msg);
                self.handle_db_fetch_error(db, &row, max_retries, &err_msg)
                    .await;
                return;
            }
        }

        marks.mark(Phase::GitOp {
            op: "extracting patch metadata".to_string(),
        });
        let events = if row.commit_range.contains("..") {
            match self
                .extract_range_events(
                    &row.commit_range,
                    &row.article_id,
                    row.mr_url.clone(),
                    row.mr_title.clone(),
                    row.mr_number,
                )
                .await
            {
                Ok(events) => events,
                Err(err_msg) => {
                    self.fail_db_fetch_permanently(db, &row, &err_msg).await;
                    return;
                }
            }
        } else {
            match self
                .extract_single_commit_event(
                    &row.commit_range,
                    &row.article_id,
                    row.mr_url.clone(),
                    row.mr_title.clone(),
                    row.mr_number,
                )
                .await
            {
                Ok(event) => vec![event],
                Err(err_msg) => {
                    self.fail_db_fetch_permanently(db, &row, &err_msg).await;
                    return;
                }
            }
        };

        match db.mark_fetch_queue_done(row.id, row.locked_at).await {
            Ok(true) => {}
            Ok(false) => {
                warn!(
                    "Fetch queue entry {} lost its lease before submission; dropping extracted events",
                    row.id
                );
                return;
            }
            Err(e) => {
                let err_msg = format!(
                    "Failed to mark fetch_queue {} as Done: {}",
                    row.id,
                    redact_secret(&e.to_string())
                );
                error!("{}", err_msg);
                self.handle_db_fetch_error(db, &row, max_retries, &err_msg)
                    .await;
                return;
            }
        }

        for event in events {
            if let Err(e) = self.main_tx.send(event).await {
                error!("Failed to send PatchSubmitted event: {}", e);
                return;
            }
        }

        info!("Successfully submitted fetched request {}", row.article_id);
    }

    pub async fn fetch_and_submit_batch(&mut self, repo_url: Option<String>, commits: Vec<String>) {
        let mut queue: HashMap<Option<String>, HashSet<String>> = HashMap::new();
        queue.entry(repo_url).or_default().extend(commits);
        self.process_queue(&mut queue).await;
    }

    fn article_id_for(&self, commit_or_range: &str) -> String {
        let mr_number = self
            .mr_metadata
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(commit_or_range)
            .and_then(|(_, _, mr_number)| *mr_number);
        fetch_article_id(commit_or_range, mr_number)
    }

    async fn send_ingestion_failed(&self, article_id: String, error: String) {
        let _ = self
            .main_tx
            .send(Event::IngestionFailed {
                article_id,
                error,
                source: MessageSource::GitFetch,
            })
            .await;
    }

    async fn process_queue(&self, queue: &mut HashMap<Option<String>, HashSet<String>>) {
        debug!("Processing fetch queue with {} repos", queue.len());

        for (url_opt, commits) in queue.drain() {
            if commits.is_empty() {
                continue;
            }

            let commit_list: Vec<String> = commits.into_iter().collect();
            let url_display = url_opt
                .as_deref()
                .map(redact_secret)
                .unwrap_or_else(|| "local".to_string());
            let marks = BatchMarks {
                activity: &self.activity,
                commits: commit_list.clone(),
            };
            marks.mark(Phase::GitOp {
                op: "git rev-parse (checking commit presence)".to_string(),
            });

            debug!(
                "Processing {} commits for remote {}",
                commit_list.len(),
                url_display
            );

            // For ranges (base..head), check both endpoints individually while
            // tracking which queued items depend on a remote fetch.
            let mut missing_commits = Vec::new();
            let mut missing_seen = HashSet::new();
            let mut items_needing_fetch = HashSet::new();
            for commit_or_range in &commit_list {
                let mut endpoints = Vec::new();
                if commit_or_range.contains("..") {
                    let parts: Vec<&str> = commit_or_range.split("..").collect();
                    if parts.len() == 2 {
                        let base = parts[0];
                        let head = parts[1].trim_start_matches('.');
                        if !base.is_empty() {
                            endpoints.push(base);
                        }
                        if !head.is_empty() {
                            endpoints.push(head);
                        }
                    }
                } else {
                    endpoints.push(commit_or_range.as_str());
                }

                for endpoint in endpoints {
                    if !self.is_present(endpoint).await {
                        items_needing_fetch.insert(commit_or_range.clone());
                        if missing_seen.insert(endpoint.to_string()) {
                            missing_commits.push(endpoint.to_string());
                        }
                    }
                }
            }

            let mut fetch_failed = false;

            if missing_commits.is_empty() {
                debug!(
                    "All commits present locally, skipping fetch for {}",
                    url_display
                );
            } else if let Some(url) = url_opt {
                // Remote fetch logic
                let remote_name = self.get_remote_name(&url);

                // Check if repo is local (same as self.repo_path)
                let is_local = self.is_local_repo_url(&url).await;
                // Set by the remote setup below, for the fetch's budget.
                let mut remote_setup = None;

                if is_local {
                    warn!(
                        "Repository is local but commits are missing: {:?}. Cannot fetch.",
                        missing_commits
                    );
                    // Do not continue here; let it fall through to Step 3 where it will fail individually
                } else if let Err(e) = {
                    marks.mark(Phase::GitOp {
                        op: format!("git remote setup for {}", url_display),
                    });
                    self.ensure_remote(&remote_name, &url).await.map(|setup| {
                        remote_setup = Some(setup);
                    })
                } {
                    let err_msg = redact_secret(&e.to_string());
                    error!("Failed to ensure remote {}: {}", url_display, err_msg);
                    for item in &commit_list {
                        if items_needing_fetch.contains(item) {
                            self.send_ingestion_failed(
                                self.article_id_for(item),
                                format!("Failed to set up remote {}: {}", url_display, err_msg),
                            )
                            .await;
                        }
                    }
                    fetch_failed = true;
                } else if let Err(e) = self
                    .fetch_into(
                        &remote_name,
                        &url_display,
                        remote_setup.unwrap_or(RemoteSetup::Existing),
                        &missing_commits,
                        &marks,
                    )
                    .await
                {
                    let err_msg = redact_secret(&e.to_string());
                    error!("Fetch failed for {}: {}", url_display, err_msg);
                    for item in &commit_list {
                        if items_needing_fetch.contains(item) {
                            self.send_ingestion_failed(
                                self.article_id_for(item),
                                format!("Failed to fetch from {}: {}", url_display, err_msg),
                            )
                            .await;
                        }
                    }
                    fetch_failed = true;
                }
            } else {
                // Local repo, but commits are missing
                warn!(
                    "Local repository missing commits: {:?}. Cannot fetch.",
                    missing_commits
                );
            }

            // 3. Process each commit or range
            marks.mark(Phase::GitOp {
                op: "extracting patch metadata".to_string(),
            });
            for commit_or_range in commit_list {
                if fetch_failed && items_needing_fetch.contains(&commit_or_range) {
                    continue;
                }
                if commit_or_range.contains("..") {
                    self.process_range_item(&commit_or_range).await;
                } else {
                    self.process_single_commit_item(&commit_or_range).await;
                }
            }
        }
    }

    async fn extract_range_events(
        &self,
        range: &str,
        article_id: &str,
        mr_url: Option<String>,
        mr_title: Option<String>,
        mr_number: Option<i64>,
    ) -> std::result::Result<Vec<Event>, String> {
        let shas = match crate::git_ops::resolve_git_range(&self.repo_path, range).await {
            Ok(shas) => shas,
            Err(e) => {
                return Err(format!(
                    "Failed to resolve git range: {}",
                    redact_secret(&e.to_string())
                ));
            }
        };

        let mut extracted = Vec::with_capacity(shas.len());
        for sha in &shas {
            match crate::git_ops::extract_patch_metadata(&self.repo_path, sha).await {
                Ok(meta) => extracted.push((sha.clone(), meta)),
                Err(e) => {
                    let redacted = redact_secret(&e.to_string());
                    error!(
                        "Failed to extract patch {} from range {}: {}",
                        sha, range, redacted
                    );
                    return Err(format!(
                        "Failed to extract patch {} from range {}: {}",
                        sha, range, redacted
                    ));
                }
            }
        }

        let has_real_commits = extracted.iter().any(|(_, meta)| {
            crate::patch::parse_b4_submit_tracking(&meta.subject, &meta.message, &meta.diff)
                .is_none()
        });

        let mut tracker_change_id: Option<String> = None;
        let mut tracker_cover_letter: Option<String> = None;
        let mut leading_tracker_base: Option<String> = None;
        let mut real_patches = Vec::with_capacity(extracted.len());

        if has_real_commits {
            for (sha, meta) in extracted {
                if let Some(t) =
                    crate::patch::parse_b4_submit_tracking(&meta.subject, &meta.message, &meta.diff)
                {
                    if real_patches.is_empty() && leading_tracker_base.is_none() {
                        leading_tracker_base = meta.base_commit.clone();
                    }
                    if tracker_change_id.is_none() {
                        tracker_change_id = t.change_id;
                    }
                    // The first tracker that holds prose is the series'
                    // cover letter; an unedited template holds none.
                    if tracker_cover_letter.is_none() {
                        tracker_cover_letter = tracker_cover_letter_of(&meta.message);
                    }
                } else {
                    real_patches.push((sha, meta));
                }
            }
            if let Some(ref base) = leading_tracker_base
                && let Some((_, first_meta)) = real_patches.first_mut()
            {
                first_meta.base_commit = Some(base.clone());
            }
        } else {
            real_patches = extracted;
        }

        if real_patches.is_empty() {
            return Err(format!("No commits found in range {}", range));
        }

        let real_count = real_patches.len() as u32;
        let mut events = Vec::with_capacity(real_patches.len());

        if let Some(ref cid) = tracker_change_id
            && let Some((_, first_meta)) = real_patches.first_mut()
            && !first_meta
                .message
                .to_ascii_lowercase()
                .contains("change-id:")
        {
            if !first_meta.message.is_empty() && !first_meta.message.ends_with('\n') {
                first_meta.message.push('\n');
            }
            first_meta
                .message
                .push_str(&format!("\nchange-id: {}", cid));
        }

        for (i, (sha, meta)) in real_patches.into_iter().enumerate() {
            events.push(Event::PatchSubmitted {
                group: "git-fetch".to_string(),
                article_id: article_id.to_string(),
                message_id: sha,
                subject: meta.subject,
                author: meta.author,
                message: meta.message,
                diff: meta.diff,
                base_commit: meta.base_commit,
                timestamp: meta.timestamp,
                index: (i + 1) as u32,
                total: real_count,
                mr_url: mr_url.clone(),
                mr_title: mr_title.clone(),
                mr_number,
                b4_cover_letter: if i == 0 {
                    tracker_cover_letter.clone()
                } else {
                    None
                },
            });
        }

        Ok(events)
    }

    async fn extract_single_commit_event(
        &self,
        commit: &str,
        article_id: &str,
        mr_url: Option<String>,
        mr_title: Option<String>,
        mr_number: Option<i64>,
    ) -> std::result::Result<Event, String> {
        let full_sha = match self.resolve_sha(commit).await {
            Ok(sha) => sha,
            Err(e) => {
                return Err(format!(
                    "Failed to resolve SHA: {}",
                    redact_secret(&e.to_string())
                ));
            }
        };

        match self
            .extract_patch(
                &full_sha,
                article_id,
                1,
                1,
                mr_url.as_ref(),
                mr_title.as_ref(),
                mr_number,
            )
            .await
        {
            Ok(mut event) => {
                if let Event::PatchSubmitted {
                    ref mut message_id, ..
                } = event
                {
                    *message_id = full_sha;
                }
                Ok(event)
            }
            Err(e) => {
                let err_msg = redact_secret(&e.to_string());
                error!("Failed to extract patch {}: {}", commit, err_msg);
                Err(format!("Failed to extract patch: {}", err_msg))
            }
        }
    }

    async fn process_range_item(&self, range: &str) {
        let (mr_url, mr_title, mr_number) = self
            .mr_metadata
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(range)
            .cloned()
            .unwrap_or((None, None, None));
        let article_id = fetch_article_id(range, mr_number);

        match self
            .extract_range_events(range, &article_id, mr_url, mr_title, mr_number)
            .await
        {
            Ok(events) => {
                for event in events {
                    if let Err(e) = self.main_tx.send(event).await {
                        error!("Failed to send PatchSubmitted event: {}", e);
                    }
                }
                info!("Successfully submitted remote range {}", range);
            }
            Err(err_msg) => {
                self.send_ingestion_failed(article_id, err_msg).await;
            }
        }
    }

    async fn process_single_commit_item(&self, commit: &str) {
        let (mr_url, mr_title, mr_number) = self
            .mr_metadata
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(commit)
            .cloned()
            .unwrap_or((None, None, None));
        let article_id = fetch_article_id(commit, mr_number);

        match self
            .extract_single_commit_event(commit, &article_id, mr_url, mr_title, mr_number)
            .await
        {
            Ok(event) => {
                if let Err(e) = self.main_tx.send(event).await {
                    error!("Failed to send PatchSubmitted event: {}", e);
                } else {
                    info!("Successfully submitted remote patch {}", commit);
                }
            }
            Err(err_msg) => {
                self.send_ingestion_failed(article_id, err_msg).await;
            }
        }
    }

    fn get_remote_name(&self, url: &str) -> String {
        // Use a hash of the URL to ensure safe and unique remote names
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut hasher = DefaultHasher::new();
        url.hash(&mut hasher);
        format!("fetcher-{:x}", hasher.finish())
    }

    /// Fetches `missing` from remote `remote_name`, shown as `remote`, which
    /// `ensure_remote` just set up as `setup`: the commits first, then every
    /// head of the remote when that fails other than by timing out. A remote
    /// that did not answer a fetch of a few commits will not answer a fetch
    /// of every head, and that fallback would hold the queue for a second
    /// full limit.
    ///
    /// When the first fetch from a newly added remote fails other than by
    /// timing out, the remote is removed again, so the next request for its
    /// URL adds it again and gets the first-fetch budget, instead of
    /// retrying under the shorter one a transfer that needed more. One whose
    /// first fetch timed out is kept: it had the whole first-fetch budget, a
    /// fetch does not resume, and removing it would hold the queue for that
    /// budget again on every later request.
    async fn fetch_into(
        &self,
        remote_name: &str,
        remote: &str,
        setup: RemoteSetup,
        missing: &[String],
        marks: &BatchMarks<'_>,
    ) -> Result<()> {
        let op = setup.fetch_op();
        marks.mark(Phase::Fetching {
            remote: remote.to_string(),
            commits: missing.len(),
        });
        let fetched = match self.fetch_commits(remote_name, missing, op).await {
            Ok(()) => Ok(()),
            Err(e) if timed_out(&e) => Err(e),
            Err(e) => {
                warn!(
                    "Optimistic fetch failed for {}: {}. Falling back to full fetch.",
                    remote,
                    redact_secret(&e.to_string())
                );
                marks.mark(Phase::Fetching {
                    remote: format!("{} (all heads)", remote),
                    commits: missing.len(),
                });
                self.fetch_all(remote_name, op).await
            }
        };
        if let Err(e) = &fetched
            && setup == RemoteSetup::Added
            && !timed_out(e)
        {
            self.remove_remote(remote_name).await;
        }
        fetched
    }

    /// Runs a fetcher git command under `op`'s limit.
    async fn run_git(&self, cmd: Command, op: GitOp, what: &str) -> Result<Output> {
        run_git_within(cmd, (self.git_limit)(op), what).await
    }

    /// A git command in the fetcher's repository with `args`, which may be
    /// a bare repository.
    fn local_git(&self, args: &[&str]) -> Command {
        let mut cmd = crate::git_cmd::in_dir_async(&self.repo_path);
        cmd.args(["-c", "safe.bareRepository=all"]).args(args);
        cmd
    }

    /// The URL to configure for `url`, with the GitLab token in it when the
    /// remote is on gitlab.com.
    fn authenticated_url(&self, url: &str) -> String {
        // Inject GitLab token via parsed url::Url to prevent parser differentials.
        if let Some(token) = &self.gitlab_token {
            if let Ok(mut parsed) = url::Url::parse(url)
                && parsed.scheme() == "https"
                && parsed
                    .host_str()
                    .is_some_and(|h| h.eq_ignore_ascii_case("gitlab.com"))
            {
                let _ = parsed.set_username("oauth2");
                let _ = parsed.set_password(Some(token));
                parsed.to_string()
            } else {
                url.to_string()
            }
        } else {
            url.to_string()
        }
    }

    /// Points remote `name` at `url`, adding it when it does not exist, and
    /// says which of the two it did.
    async fn ensure_remote(&self, name: &str, url: &str) -> Result<RemoteSetup> {
        let authenticated_url = self.authenticated_url(url);

        // One get-url says both whether the remote exists, by its exit
        // status, and where it points, by its output.
        let existing = self
            .run_git(
                self.local_git(&["remote", "get-url", name]),
                GitOp::Local,
                "git remote get-url",
            )
            .await?;

        if !existing.status.success() {
            info!(
                "Adding remote {} -> {}",
                name,
                redact_secret(&authenticated_url)
            );
            let output = self
                .run_git(
                    self.local_git(&["remote", "add", "--", name, &authenticated_url]),
                    GitOp::Local,
                    "git remote add",
                )
                .await?;
            if !output.status.success() {
                return Err(anyhow!(
                    "Failed to add remote: {}",
                    redact_secret(String::from_utf8_lossy(&output.stderr).trim())
                ));
            }
            return Ok(RemoteSetup::Added);
        }

        let current_url = String::from_utf8_lossy(&existing.stdout).trim().to_string();
        if current_url != authenticated_url {
            info!(
                "Updating remote {} from {} to {}",
                name,
                redact_secret(&current_url),
                redact_secret(&authenticated_url)
            );
            let output = self
                .run_git(
                    self.local_git(&["remote", "set-url", "--", name, &authenticated_url]),
                    GitOp::Local,
                    "git remote set-url",
                )
                .await?;
            // Checked because a remote left at its old URL would fetch the
            // wrong repository and report the requested commits missing.
            if !output.status.success() {
                return Err(anyhow!(
                    "Failed to update remote URL: {}",
                    redact_secret(String::from_utf8_lossy(&output.stderr).trim())
                ));
            }
        }
        Ok(RemoteSetup::Existing)
    }

    /// Removes remote `name`. A failure is only logged: the remote then
    /// stays, and the next request for its URL fetches from it as an
    /// existing remote.
    async fn remove_remote(&self, name: &str) {
        let removed = self
            .run_git(
                self.local_git(&["remote", "remove", name]),
                GitOp::Local,
                "git remote remove",
            )
            .await;
        match removed {
            Ok(output) if output.status.success() => {
                info!("Removed remote {} after its first fetch failed", name);
            }
            Ok(output) => warn!(
                "Failed to remove remote {}: {}",
                name,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            Err(e) => warn!("Failed to remove remote {}: {}", name, e),
        }
    }

    /// Runs one `git fetch`, dropping a stale commit-graph and trying
    /// again when that is what turned the fetch away.  Fetch-pack
    /// rejects the graph before it opens a connection, so that retry
    /// repeats no transfer; the wording the commit parse emits can
    /// come after one, and then the retry pays for it again.  Returns
    /// git's own output either way; the caller words the failure.
    ///
    /// Each attempt runs under `op`'s limit. A timeout returns `Err`, and
    /// so never reaches the commit-graph retry.
    /// The `Authorization` header for fetches from github.com as the GitHub
    /// App, or `None` without an App or when no token could be had, in which
    /// case the host's git credentials are used, as without an App.
    async fn github_authorization(&self) -> Option<String> {
        let app = self.github_app.as_ref()?;
        match app.token(&reqwest::Client::new()).await {
            Ok(token) => Some(crate::forge::github_git_authorization(&token)),
            Err(e) => {
                warn!(
                    "Fetching without the GitHub App's token, which could not be had: {}",
                    redact_secret(&e)
                );
                None
            }
        }
    }

    async fn fetch_with_graph_retry(&self, args: &[&str], op: GitOp) -> Result<Output> {
        let mut dropped_graph = false;
        let authorization = self.github_authorization().await;

        loop {
            let mut cmd = crate::git_cmd::in_dir_async(&self.repo_path);
            cmd.args(fetch_args(args));
            if let Some(header) = &authorization {
                github_authorization_env(&mut cmd, header);
            }
            let output = self.run_git(cmd, op, "git fetch").await?;

            if output.status.success() || dropped_graph {
                if dropped_graph {
                    crate::git_ops::schedule_commit_graph_rebuild(&self.repo_path);
                }
                return Ok(output);
            }

            let stderr = String::from_utf8_lossy(&output.stderr).to_string();
            if !crate::git_ops::is_stale_commit_graph(&stderr) {
                return Ok(output);
            }

            warn!("Fetch found a stale commit-graph; dropping it");
            if let Err(e) = crate::git_ops::drop_commit_graph(&self.repo_path).await {
                warn!("Failed to drop the commit-graph: {}", e);
                return Ok(output);
            }
            dropped_graph = true;
        }
    }

    async fn fetch_commits(&self, remote: &str, commits: &[String], op: GitOp) -> Result<()> {
        let mut args = vec![remote];
        for commit in commits {
            if commit.is_empty()
                || commit.chars().any(char::is_whitespace)
                || commit.starts_with('-')
                || commit.starts_with('+')
                || commit.contains(':')
            {
                warn!("Skipping invalid commit ref in fetch batch: {}", commit);
                continue;
            }
            args.push(commit.as_str());
        }
        if args.len() == 1 {
            return Err(anyhow!("No valid commit refs to fetch"));
        }

        let output = self.fetch_with_graph_retry(&args, op).await?;
        if !output.status.success() {
            return Err(anyhow!(
                "Fetch failed: {}",
                redact_secret(String::from_utf8_lossy(&output.stderr).trim())
            ));
        }
        Ok(())
    }

    async fn fetch_all(&self, remote: &str, op: GitOp) -> Result<()> {
        let output = self.fetch_with_graph_retry(&[remote], op).await?;

        if !output.status.success() {
            return Err(anyhow!(
                "Fetch all failed: {}",
                redact_secret(String::from_utf8_lossy(&output.stderr).trim())
            ));
        }
        Ok(())
    }

    async fn is_present(&self, commit_or_range: &str) -> bool {
        let present = crate::git_ops::git_range_exists(&self.repo_path, commit_or_range).await;
        if present {
            debug!("is_present: {} is present", commit_or_range);
        } else {
            debug!(
                "is_present: {} is missing or not a commit in local repository",
                commit_or_range
            );
        }
        present
    }

    async fn resolve_sha(&self, commit: &str) -> Result<String> {
        let output = self
            .run_git(
                self.local_git(&["rev-parse", "--verify", commit]),
                GitOp::Local,
                "git rev-parse",
            )
            .await?;

        if !output.status.success() {
            return Err(anyhow!(
                "Failed to resolve SHA for {}: {}",
                commit,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    #[allow(clippy::too_many_arguments)]
    async fn extract_patch(
        &self,
        commit: &str,
        article_id: &str,
        index: u32,
        total: u32,
        mr_url: Option<&String>,
        mr_title: Option<&String>,
        mr_number: Option<i64>,
    ) -> Result<Event> {
        let meta = crate::git_ops::extract_patch_metadata(&self.repo_path, commit).await?;

        Ok(Event::PatchSubmitted {
            group: "git-fetch".to_string(),
            article_id: article_id.to_string(),
            message_id: String::new(), // Set by caller
            subject: meta.subject,
            author: meta.author,
            message: meta.message,
            diff: meta.diff,
            base_commit: meta.base_commit,
            timestamp: meta.timestamp,
            index,
            total,
            mr_url: mr_url.cloned(),
            mr_title: mr_title.cloned(),
            mr_number,
            // A single commit has no series to carry a tracker for.
            b4_cover_letter: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;

    /// git run with the header's environment reads it for github.com only,
    /// and nothing of it is written to the repository's configuration.
    #[tokio::test]
    async fn the_github_header_reaches_git_through_its_environment_only() -> Result<()> {
        let repo = tempfile::tempdir()?;
        crate::git_cmd::in_dir_async(repo.path())
            .args(["init", "-q"])
            .output()
            .await?;
        let header = crate::forge::github_git_authorization("ghs_test");
        let read = |key: &'static str| {
            let mut cmd = crate::git_cmd::in_dir_async(repo.path());
            cmd.args(["config", "--get-urlmatch", "http.extraheader", key]);
            github_authorization_env(&mut cmd, &header);
            async move { cmd.output().await }
        };
        let github = read("https://github.com/example-org/driver-a.git").await?;
        assert_eq!(String::from_utf8_lossy(&github.stdout).trim(), header);
        let elsewhere = read("https://gitlab.com/group/repo.git").await?;
        assert!(String::from_utf8_lossy(&elsewhere.stdout).trim().is_empty());
        let config = std::fs::read_to_string(repo.path().join(".git/config"))?;
        assert!(!config.contains("ghs_test") && !config.contains("extraheader"));
        Ok(())
    }

    /// Without a GitHub App the fetcher sends no header and the host's
    /// credentials are used; with one it sends the App's token, and falls
    /// back to none when the token cannot be had.
    #[tokio::test]
    async fn the_fetcher_authenticates_as_the_github_app_when_one_is_configured() -> Result<()> {
        use axum::{Router, routing::post};
        let app = Router::new().route(
            "/app/installations/42/access_tokens",
            post(|| async { axum::Json(serde_json::json!({ "token": "ghs_fetch" })) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let agent = |github_app| {
            let (tx, _rx) = mpsc::channel(1);
            FetchAgent::new(
                PathBuf::from("."),
                tx,
                None,
                crate::activity::ActivityRegistry::new(),
            )
            .0
            .with_github_app(github_app)
        };
        assert_eq!(agent(None).github_authorization().await, None);

        let mut settings: crate::settings::ForgeSettings = toml::from_str("")?;
        settings.app_id = Some(7);
        settings.installation_id = Some(42);
        settings.app_private_key_path = Some("/nonexistent/key.pem".to_string());
        let broken = crate::forge::GitHubAppToken::from_settings(&settings)
            .map(|t| Arc::new(t.with_api_base(format!("http://{addr}"))));
        assert_eq!(agent(broken).github_authorization().await, None);

        settings.app_private_key = Some(crate::forge::tests::TEST_APP_PEM.to_string());
        let working = crate::forge::GitHubAppToken::from_settings(&settings)
            .map(|t| Arc::new(t.with_api_base(format!("http://{addr}"))));
        assert_eq!(
            agent(working).github_authorization().await,
            Some(crate::forge::github_git_authorization("ghs_fetch"))
        );
        Ok(())
    }

    /// A tracker whose prose the block would not quote is not read: prose
    /// behind characters the cleaning removes, which fill the cap so that
    /// only its marker would reach the model, or behind trailers that fill
    /// the token budget. Prose that runs up to the cap is still read.
    #[test]
    fn a_tracker_is_read_only_when_its_block_quotes_prose() {
        let tracker =
            |cover: String| format!("{cover}\n\n{}\n{{}}", crate::patch::B4_TRACKING_MARKER);
        for prefix in [
            "\u{200B}".repeat(22_000),
            "\u{FEFF}".repeat(22_000),
            "\u{E0041}".repeat(17_000),
            "Cc: x@y\n".repeat(1000),
        ] {
            let message = tracker(format!("{prefix}\nReal prose."));
            assert!(
                tracker_cover_letter_of(&message).is_none(),
                "{:?}",
                &prefix[..12]
            );
        }

        let message = tracker("Real prose.\n".repeat(6000));
        let Some(cover) = tracker_cover_letter_of(&message) else {
            panic!("prose up to the cap is read");
        };
        assert!(cover.starts_with("Real prose.\n"));
        assert!(cover.ends_with("\n[truncated]"));
        assert!(cover.len() <= crate::forge::MAX_DESCRIPTION_BYTES);
    }

    #[tokio::test]
    async fn test_fetch_agent_lifecycle() {
        let (tx, _rx) = mpsc::channel(1);
        let repo_path = PathBuf::from("/tmp");
        let (_agent, _sender) = FetchAgent::new(
            repo_path,
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );
    }

    #[tokio::test]
    async fn test_extract_patch_parsing() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let repo_path = temp_dir.path().to_path_buf();

        // Setup dummy repo
        crate::git_cmd::in_dir_async(&repo_path)
            .arg("init")
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.name", "Test User"])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.email", "test@example.com"])
            .output()
            .await?;

        let file_path = repo_path.join("file.txt");
        let mut file = File::create(&file_path)?;
        writeln!(file, "content")?;

        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "Subject Line\n\nBody Line"])
            .output()
            .await?;

        let (tx, _rx) = mpsc::channel(1);
        let (agent, _) = FetchAgent::new(
            repo_path.clone(),
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );

        let output = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let head = String::from_utf8(output.stdout)?.trim().to_string();

        let event = agent
            .extract_patch(&head, &head, 1, 1, None, None, None)
            .await?;

        match event {
            Event::PatchSubmitted {
                subject,
                author,
                message,
                diff,
                article_id,
                ..
            } => {
                assert_eq!(subject, "Subject Line");
                assert_eq!(author, "Test User <test@example.com>");
                assert!(message.contains("Body Line"));
                assert!(diff.contains("diff --git"));
                assert_eq!(article_id, head);
            }
            _ => panic!("Wrong event type"),
        }

        Ok(())
    }

    #[tokio::test]
    async fn test_is_present_with_tree_sha() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let repo_path = temp_dir.path().to_path_buf();

        // Setup dummy repo
        crate::git_cmd::in_dir_async(&repo_path)
            .arg("init")
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.name", "Test User"])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.email", "test@example.com"])
            .output()
            .await?;

        let file_path = repo_path.join("file.txt");
        let mut file = File::create(&file_path)?;
        writeln!(file, "content")?;

        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "Subject Line"])
            .output()
            .await?;

        let (tx, _rx) = mpsc::channel(1);
        let (agent, _) = FetchAgent::new(
            repo_path.clone(),
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );

        let output = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD^{tree}"])
            .output()
            .await?;
        let tree_sha = String::from_utf8(output.stdout)?.trim().to_string();

        assert!(
            !agent.is_present(&tree_sha).await,
            "Tree SHA should not be considered a present commit"
        );

        let output = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let commit_sha = String::from_utf8(output.stdout)?.trim().to_string();

        assert!(
            agent.is_present(&commit_sha).await,
            "Commit SHA should be considered present"
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_process_queue_redacts_credentials_on_failure() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let repo_path = temp_dir.path().to_path_buf();

        crate::git_cmd::in_dir_async(&repo_path)
            .arg("init")
            .output()
            .await?;

        let (tx, mut rx) = mpsc::channel(10);
        let (agent, _) = FetchAgent::new(
            repo_path,
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );

        let req = FetchRequest {
            repo_url: Some("https://oauth2:glpat_secret123@127.0.0.1:0/group/repo.git".to_string()),
            commit_hash: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_string(),
            mr_url: None,
            mr_title: None,
            mr_number: None,
        };

        let mut queue: HashMap<Option<String>, HashSet<String>> = HashMap::new();
        queue
            .entry(req.repo_url)
            .or_default()
            .insert(req.commit_hash.clone());

        agent.process_queue(&mut queue).await;

        let event = rx
            .try_recv()
            .expect("Expected IngestionFailed event to be emitted");
        match event {
            Event::IngestionFailed {
                article_id,
                error,
                source,
            } => {
                assert_eq!(article_id, req.commit_hash);
                assert_eq!(source, MessageSource::GitFetch);
                assert!(
                    error.contains("[REDACTED]"),
                    "Expected error to contain [REDACTED], got: {}",
                    error
                );
                assert!(
                    !error.contains("glpat_secret123"),
                    "Error leaked credential: {}",
                    error
                );
            }
            other => panic!("Expected IngestionFailed, got {:?}", other),
        }

        Ok(())
    }

    #[tokio::test]
    async fn test_process_queue_filters_b4_tracker_commit() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let repo_path = temp_dir.path().to_path_buf();

        crate::git_cmd::in_dir_async(&repo_path)
            .arg("init")
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.name", "Test User"])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.email", "test@example.com"])
            .output()
            .await?;

        std::fs::write(repo_path.join("file.txt"), "base\n")?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "base commit"])
            .output()
            .await?;
        let base_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let base_sha = String::from_utf8(base_out.stdout)?.trim().to_string();

        let tracker_msg = "Series cover title\n\n\
            Cover body paragraph.\n\n\
            --- b4-submit-tracking ---\n\
            # This section is used internally by b4 prep for tracking purposes.\n\
            {\n  \
              \"series\": {\n    \
                \"revision\": 1,\n    \
                \"change-id\": \"20260401-b4-range-112233445566\",\n    \
                \"prefixes\": []\n  \
              }\n\
            }";
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "--allow-empty", "-m", tracker_msg])
            .output()
            .await?;

        std::fs::write(repo_path.join("file.txt"), "base\nchange1\n")?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "subsys: real patch"])
            .output()
            .await?;
        let head_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let head_sha = String::from_utf8(head_out.stdout)?.trim().to_string();

        let range = format!("{}..{}", base_sha, head_sha);
        let (tx, mut rx) = mpsc::channel(10);
        let (agent, _) = FetchAgent::new(
            repo_path,
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );

        let mut queue: HashMap<Option<String>, HashSet<String>> = HashMap::new();
        queue.entry(None).or_default().insert(range.clone());
        agent.process_queue(&mut queue).await;

        let ev1 = rx.try_recv().expect("Expected index 1 patch event");
        match ev1 {
            Event::PatchSubmitted {
                index,
                total,
                subject,
                message_id,
                message,
                base_commit,
                b4_cover_letter,
                ..
            } => {
                assert_eq!(index, 1);
                assert_eq!(total, 1);
                assert_eq!(subject, "subsys: real patch");
                assert_eq!(message_id, head_sha);
                assert!(message.contains("change-id: 20260401-b4-range-112233445566"));
                assert_eq!(base_commit.as_deref(), Some(base_sha.as_str()));
                assert_eq!(
                    b4_cover_letter.as_deref(),
                    Some("Cover body paragraph."),
                    "part 1 carries the tracker's prose, without its bookkeeping"
                );
            }
            other => panic!("Expected PatchSubmitted, got {:?}", other),
        }
        assert!(rx.try_recv().is_err());

        Ok(())
    }

    async fn remove_loose_object(repo_path: &std::path::Path, rev: &str) -> Result<String> {
        let out = crate::git_cmd::in_dir_async(repo_path)
            .args(["rev-parse", rev])
            .output()
            .await?;
        assert!(out.status.success(), "rev-parse {} failed", rev);
        let oid = String::from_utf8(out.stdout)?.trim().to_string();
        let obj_path = repo_path
            .join(".git/objects")
            .join(&oid[..2])
            .join(&oid[2..]);
        let mut perms = std::fs::metadata(&obj_path)?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&obj_path, perms)?;
        std::fs::remove_file(&obj_path)?;
        Ok(oid)
    }

    #[tokio::test]
    async fn test_process_queue_range_partial_extract_failure_emits_mr_ingestion_failed()
    -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let repo_path = temp_dir.path().to_path_buf();

        crate::git_cmd::in_dir_async(&repo_path)
            .arg("init")
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.name", "Test User"])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.email", "test@example.com"])
            .output()
            .await?;

        std::fs::write(repo_path.join("file.txt"), "base\n")?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "base commit"])
            .output()
            .await?;
        let base_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let base_sha = String::from_utf8(base_out.stdout)?.trim().to_string();

        std::fs::write(repo_path.join("file1.txt"), "first commit content\n")?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "subsys: first patch"])
            .output()
            .await?;

        std::fs::write(repo_path.join("file2.txt"), "second commit missing blob\n")?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "subsys: second patch"])
            .output()
            .await?;
        let head_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let head_sha = String::from_utf8(head_out.stdout)?.trim().to_string();

        // Corrupt only the second commit's blob so resolve_git_range and commit 1
        // extraction succeed while commit 2 extraction fails.
        remove_loose_object(&repo_path, "HEAD:file2.txt").await?;

        let range = format!("{}..{}", base_sha, head_sha);
        let (tx, mut rx) = mpsc::channel(10);
        let (agent, _) = FetchAgent::new(
            repo_path,
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );
        agent.mr_metadata.lock().unwrap().insert(
            range.clone(),
            (
                Some("https://github.com/org/repo/pull/42".to_string()),
                Some("PR title".to_string()),
                Some(42),
            ),
        );

        let mut queue: HashMap<Option<String>, HashSet<String>> = HashMap::new();
        queue.entry(None).or_default().insert(range.clone());
        agent.process_queue(&mut queue).await;

        let ev = rx
            .try_recv()
            .expect("Expected IngestionFailed event when subset of range fails extraction");
        match ev {
            Event::IngestionFailed {
                article_id,
                error,
                source,
            } => {
                assert_eq!(article_id, format!("mr-42-{}", range));
                assert_eq!(source, MessageSource::GitFetch);
                assert!(
                    error.contains(&head_sha),
                    "Expected failed commit SHA in error, got: {}",
                    error
                );
            }
            other => panic!(
                "Expected IngestionFailed without partial PatchSubmitted, got {:?}",
                other
            ),
        }
        assert!(
            rx.try_recv().is_err(),
            "No partial PatchSubmitted events should be emitted"
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_process_queue_mr_range_all_fail_and_remote_fail_use_mr_article_id() -> Result<()>
    {
        let temp_dir = tempfile::tempdir()?;
        let repo_path = temp_dir.path().to_path_buf();

        crate::git_cmd::in_dir_async(&repo_path)
            .arg("init")
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.name", "Test User"])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.email", "test@example.com"])
            .output()
            .await?;

        std::fs::write(repo_path.join("file.txt"), "base\n")?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "base commit"])
            .output()
            .await?;
        let base_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let base_sha = String::from_utf8(base_out.stdout)?.trim().to_string();

        std::fs::write(repo_path.join("only.txt"), "sole commit missing blob\n")?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "subsys: sole patch"])
            .output()
            .await?;
        let head_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let head_sha = String::from_utf8(head_out.stdout)?.trim().to_string();

        remove_loose_object(&repo_path, "HEAD:only.txt").await?;

        let local_range = format!("{}..{}", base_sha, head_sha);
        let remote_range = format!("{}..deadbeefdeadbeefdeadbeefdeadbeefdeadbeef", base_sha);

        let (tx, mut rx) = mpsc::channel(10);
        let (agent, _) = FetchAgent::new(
            repo_path,
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );
        agent.mr_metadata.lock().unwrap().insert(
            local_range.clone(),
            (
                Some("https://github.com/org/repo/pull/99".to_string()),
                Some("PR 99".to_string()),
                Some(99),
            ),
        );
        agent.mr_metadata.lock().unwrap().insert(
            remote_range.clone(),
            (
                Some("https://gitlab.com/group/repo/-/merge_requests/77".to_string()),
                Some("MR 77".to_string()),
                Some(77),
            ),
        );

        let mut queue: HashMap<Option<String>, HashSet<String>> = HashMap::new();
        queue.entry(None).or_default().insert(local_range.clone());
        agent.process_queue(&mut queue).await;

        match rx
            .try_recv()
            .expect("Expected IngestionFailed for local MR range")
        {
            Event::IngestionFailed {
                article_id, source, ..
            } => {
                assert_eq!(article_id, format!("mr-99-{}", local_range));
                assert_eq!(source, MessageSource::GitFetch);
            }
            other => panic!("Expected IngestionFailed, got {:?}", other),
        }
        assert!(rx.try_recv().is_err());

        queue
            .entry(Some(
                "https://oauth2:glpat_secret123@127.0.0.1:0/group/repo.git".to_string(),
            ))
            .or_default()
            .insert(remote_range.clone());
        agent.process_queue(&mut queue).await;

        match rx
            .try_recv()
            .expect("Expected IngestionFailed for remote MR range")
        {
            Event::IngestionFailed {
                article_id,
                error,
                source,
            } => {
                assert_eq!(article_id, format!("mr-77-{}", remote_range));
                assert_eq!(source, MessageSource::GitFetch);
                assert!(error.contains("[REDACTED]"));
                assert!(!error.contains("glpat_secret123"));
            }
            other => panic!("Expected IngestionFailed, got {:?}", other),
        }
        assert!(rx.try_recv().is_err());

        Ok(())
    }

    #[tokio::test]
    async fn test_drain_db_queue_submits_range_and_retries_transient_failures() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let repo_path = temp_dir.path().to_path_buf();

        crate::git_cmd::in_dir_async(&repo_path)
            .arg("init")
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.name", "Test User"])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["config", "user.email", "test@example.com"])
            .output()
            .await?;

        let file_path = repo_path.join("file.txt");
        {
            let mut file = File::create(&file_path)?;
            writeln!(file, "base")?;
        }
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "Base commit"])
            .output()
            .await?;
        let base_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let base_sha = String::from_utf8(base_out.stdout)?.trim().to_string();

        {
            let mut file = File::create(&file_path)?;
            writeln!(file, "head")?;
        }
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(&repo_path)
            .args(["commit", "-m", "PR commit"])
            .output()
            .await?;
        let head_out = crate::git_cmd::in_dir_async(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        let head_sha = String::from_utf8(head_out.stdout)?.trim().to_string();

        let db = Arc::new(
            Database::new(&crate::settings::DatabaseSettings {
                url: ":memory:".to_string(),
                token: String::new(),
            })
            .await?,
        );
        db.migrate().await?;

        let range = format!("{base_sha}..{head_sha}");
        db.enqueue_fetch_request(
            Some("https://github.com/sashiko-dev/sashiko.git"),
            &range,
            Some("https://github.com/sashiko-dev/sashiko/pull/738"),
            Some("Durable fetch queue"),
            Some(738),
        )
        .await?;

        let (tx, mut rx) = mpsc::channel(10);
        let (agent, _) = FetchAgent::new(
            repo_path,
            tx,
            None,
            crate::activity::ActivityRegistry::new(),
        );
        let agent = agent.with_db(db.clone(), 2);

        agent.drain_db_queue(&db, 2).await;

        let submitted = rx.try_recv().expect("expected PatchSubmitted event");
        match submitted {
            Event::PatchSubmitted {
                article_id,
                message_id,
                mr_number,
                index,
                total,
                ..
            } => {
                assert_eq!(article_id, format!("mr-738-{range}"));
                assert_eq!(message_id, head_sha);
                assert_eq!(mr_number, Some(738));
                assert_eq!(index, 1);
                assert_eq!(total, 1);
            }
            other => panic!("expected PatchSubmitted, got {other:?}"),
        }
        assert!(db.lock_pending_fetch_queue().await?.is_none());

        // Now enqueue an unreachable remote range with max_retries = 2:
        // attempt 1 schedules a retry without emitting IngestionFailed;
        // attempt 2 exhausts retries and emits IngestionFailed with the exact
        // mr-739-<range> article_id (not individual commit SHAs).
        let missing_range =
            "1111111111111111111111111111111111111111..2222222222222222222222222222222222222222";
        db.enqueue_fetch_request(
            Some("https://127.0.0.1:0/sashiko-dev/sashiko.git"),
            missing_range,
            Some("https://github.com/sashiko-dev/sashiko/pull/739"),
            Some("Unreachable PR"),
            Some(739),
        )
        .await?;

        agent.drain_db_queue(&db, 2).await;
        assert!(
            rx.try_recv().is_err(),
            "first transient failure must schedule backoff rather than failing immediately"
        );

        // Clear backoff via immediate re-enqueue and run attempt 2 (exhaustion).
        db.enqueue_fetch_request(
            Some("https://127.0.0.1:0/sashiko-dev/sashiko.git"),
            missing_range,
            Some("https://github.com/sashiko-dev/sashiko/pull/739"),
            Some("Unreachable PR"),
            Some(739),
        )
        .await?;
        agent.drain_db_queue(&db, 2).await;

        let failed = rx
            .try_recv()
            .expect("exhausted retry budget must emit IngestionFailed");
        match failed {
            Event::IngestionFailed {
                article_id, source, ..
            } => {
                assert_eq!(article_id, format!("mr-739-{missing_range}"));
                assert_eq!(source, MessageSource::GitFetch);
            }
            other => panic!("expected IngestionFailed, got {other:?}"),
        }
        assert!(
            rx.try_recv().is_err(),
            "must emit exactly one IngestionFailed per failed range, not one per missing SHA"
        );

        Ok(())
    }

    /// Creates a repository with one commit and returns that commit's SHA.
    async fn init_repo_with_commit(repo_path: &std::path::Path) -> Result<String> {
        for args in [
            &["init"][..],
            &["config", "user.name", "Test User"],
            &["config", "user.email", "test@example.com"],
        ] {
            crate::git_cmd::in_dir_async(repo_path)
                .args(args)
                .output()
                .await?;
        }

        let mut file = File::create(repo_path.join("file.txt"))?;
        writeln!(file, "content")?;

        crate::git_cmd::in_dir_async(repo_path)
            .args(["add", "."])
            .output()
            .await?;
        crate::git_cmd::in_dir_async(repo_path)
            .args(["commit", "-m", "Subject Line\n\nBody Line"])
            .output()
            .await?;

        let output = crate::git_cmd::in_dir_async(repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .await?;
        Ok(String::from_utf8(output.stdout)?.trim().to_string())
    }

    /// A remote that refuses every connection at once, so a fetch from it
    /// fails without waiting on the network.
    const REFUSING_REMOTE: &str = "http://127.0.0.1:1/nonexistent.git";
    const MISSING_HEAD: &str = "2222222222222222222222222222222222222222";

    /// Runs one batch of `requests` against the refusing remote and returns
    /// every event the agent sent for it.
    async fn run_refused_batch(
        agent: &FetchAgent,
        rx: &mut mpsc::Receiver<Event>,
        requests: &[&str],
    ) -> Vec<Event> {
        run_batch(agent, rx, REFUSING_REMOTE, requests).await
    }

    /// The article ids of the `IngestionFailed` events among `events`.
    fn failed_ids(events: &[Event]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::IngestionFailed { article_id, .. } => Some(article_id.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Runs one batch of `requests` against `url` and returns every event
    /// the agent sent for it.
    async fn run_batch(
        agent: &FetchAgent,
        rx: &mut mpsc::Receiver<Event>,
        url: &str,
        requests: &[&str],
    ) -> Vec<Event> {
        let mut queue = HashMap::new();
        queue.insert(
            Some(url.to_string()),
            requests.iter().map(|r| r.to_string()).collect(),
        );
        agent.process_queue(&mut queue).await;

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    /// The reasons of the `IngestionFailed` events among `events`.
    fn failure_reasons(events: &[Event]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::IngestionFailed { error, .. } => Some(error.as_str()),
                _ => None,
            })
            .collect()
    }

    /// A fetcher agent over a fresh repository with one commit.
    async fn agent_with_repo(dir: &std::path::Path) -> Result<FetchAgent> {
        init_repo_with_commit(dir).await?;
        let (tx, _rx) = mpsc::channel(16);
        let (agent, _) = FetchAgent::new(dir.to_path_buf(), tx, None, ActivityRegistry::new());
        Ok(agent)
    }

    /// The URL remote `name` points at, or `None` when it does not exist.
    async fn remote_url(repo: &std::path::Path, name: &str) -> Result<Option<String>> {
        let output = crate::git_cmd::in_dir_async(repo)
            .args(["remote", "get-url", name])
            .output()
            .await?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    /// Whether process `pid` is still running. A zombie has ended and only
    /// waits to be reaped, so it does not count.
    fn is_running(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{}/stat", pid))
            .ok()
            .and_then(|stat| {
                stat.rsplit_once(") ")
                    .map(|(_, rest)| !rest.starts_with('Z'))
            })
            .unwrap_or(false)
    }

    /// `sleep` stands in for a `git fetch` against a remote that stopped
    /// answering: it never returns on its own, so only the limit can end
    /// it. Before the limit, such a command wedged the whole agent. The
    /// command must also be killed, not merely abandoned, or it would keep
    /// running and keep its repository locks.
    #[tokio::test]
    async fn run_git_gives_up_on_a_hung_command() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let pid_file = temp_dir.path().join("pid");
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo $$ > \"$1\"; exec sleep 60", "sh"])
            .arg(&pid_file);

        let started = std::time::Instant::now();
        let result = run_git_within(cmd, Duration::from_millis(500), "sleep").await;
        let elapsed = started.elapsed();

        let Err(err) = result else {
            panic!("a hung command must return an error");
        };
        assert!(
            err.downcast_ref::<GitTimedOut>().is_some(),
            "expected a GitTimedOut, got: {}",
            err
        );
        assert!(err.to_string().contains("timed out"), "got: {}", err);
        assert!(
            elapsed < Duration::from_secs(5),
            "run_git waited {:?}; it should have given up at the limit",
            elapsed
        );

        // SIGKILL is delivered asynchronously, so allow it a moment.
        let pid = std::fs::read_to_string(&pid_file)?.trim().to_string();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while is_running(&pid) && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            !is_running(&pid),
            "the timed-out command {} still runs",
            pid
        );
        Ok(())
    }

    #[tokio::test]
    async fn run_git_returns_output_on_success() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let (tx, _rx) = mpsc::channel(16);
        let (agent, _) = FetchAgent::new(
            temp_dir.path().to_path_buf(),
            tx,
            None,
            ActivityRegistry::new(),
        );
        let mut cmd = crate::git_cmd::detached_async();
        cmd.arg("--version");

        let output = agent.run_git(cmd, GitOp::Local, "git --version").await?;

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("git version"));
        Ok(())
    }

    /// A refused fetch is an ordinary failure, not a timeout, so the
    /// fallback rule would still allow `fetch_all` after it.
    #[tokio::test]
    async fn fetch_all_reports_unreachable_remote_as_error() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let agent = agent_with_repo(temp_dir.path()).await?;
        agent.ensure_remote("broken", REFUSING_REMOTE).await?;

        let Err(err) = agent.fetch_all("broken", GitOp::Fetch).await else {
            panic!("a fetch from an unreachable remote must fail");
        };
        assert!(!timed_out(&err), "got: {}", err);
        Ok(())
    }

    /// The first call adds the remote; a later call with another URL finds
    /// it and points it there, through the single get-url and the checked
    /// set-url.
    #[tokio::test]
    async fn ensure_remote_adds_then_updates_url() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let agent = agent_with_repo(temp_dir.path()).await?;
        let first = "https://example.com/first.git";
        let second = "https://example.com/second.git";

        assert_eq!(
            agent.ensure_remote("origin", first).await?,
            RemoteSetup::Added
        );
        assert_eq!(
            remote_url(temp_dir.path(), "origin").await?.as_deref(),
            Some(first)
        );

        assert_eq!(
            agent.ensure_remote("origin", second).await?,
            RemoteSetup::Existing
        );
        assert_eq!(
            remote_url(temp_dir.path(), "origin").await?.as_deref(),
            Some(second)
        );

        assert_eq!(
            agent.ensure_remote("origin", second).await?,
            RemoteSetup::Existing
        );
        Ok(())
    }

    /// A remote added for a batch whose fetch failed is removed again, so
    /// the next request for its URL is a first fetch with the longer limit.
    #[tokio::test]
    async fn failed_first_fetch_removes_the_remote() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        init_repo_with_commit(temp_dir.path()).await?;
        let (tx, mut rx) = mpsc::channel(16);
        let (agent, _) = FetchAgent::new(
            temp_dir.path().to_path_buf(),
            tx,
            None,
            ActivityRegistry::new(),
        );
        let name = agent.get_remote_name(REFUSING_REMOTE);

        let events = run_refused_batch(&agent, &mut rx, &[MISSING_HEAD]).await;

        assert_eq!(failed_ids(&events), [MISSING_HEAD]);
        assert_eq!(remote_url(temp_dir.path(), &name).await?, None);
        Ok(())
    }

    /// A remote that existed before the batch is kept when its fetch fails;
    /// only one the batch added is taken back.
    #[tokio::test]
    async fn failed_fetch_keeps_an_existing_remote() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        init_repo_with_commit(temp_dir.path()).await?;
        let (tx, mut rx) = mpsc::channel(16);
        let (agent, _) = FetchAgent::new(
            temp_dir.path().to_path_buf(),
            tx,
            None,
            ActivityRegistry::new(),
        );
        let name = agent.get_remote_name(REFUSING_REMOTE);
        agent.ensure_remote(&name, REFUSING_REMOTE).await?;

        let events = run_refused_batch(&agent, &mut rx, &[MISSING_HEAD]).await;

        assert_eq!(failed_ids(&events), [MISSING_HEAD]);
        assert_eq!(
            remote_url(temp_dir.path(), &name).await?.as_deref(),
            Some(REFUSING_REMOTE)
        );
        Ok(())
    }

    #[test]
    fn timed_out_tells_a_timeout_from_a_failure() {
        let timeout = anyhow::Error::from(GitTimedOut {
            what: "git fetch".to_string(),
            limit: GitOp::Fetch.limit(),
        });
        assert!(timed_out(&timeout));
        assert_eq!(timeout.to_string(), "git fetch timed out after 300s");
        assert!(!timed_out(&anyhow!("Fetch failed: refused")));
    }

    /// An http remote that accepts connections and never answers, as a
    /// server that stopped responding does, counting the connections.
    struct HungRemote {
        url: String,
        connections: Arc<std::sync::atomic::AtomicUsize>,
        server: tokio::task::JoinHandle<()>,
    }

    impl HungRemote {
        async fn start() -> Result<Self> {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let url = format!("http://{}/hung.git", listener.local_addr()?);
            let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counter = Arc::clone(&connections);
            let server = tokio::spawn(async move {
                // Held and never read, so each client waits for a response
                // that never comes.
                let mut held = Vec::new();
                while let Ok((stream, _)) = listener.accept().await {
                    held.push(stream);
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
            Ok(Self {
                url,
                connections,
                server,
            })
        }

        /// The connections taken so far, once any still queued are taken.
        async fn connections(&self) -> usize {
            tokio::time::sleep(Duration::from_millis(200)).await;
            self.connections.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drop for HungRemote {
        /// Closes the held connections, so the transport children that
        /// outlived their killed `git` exit too.
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    /// Limits short enough for a hung fetch to time out within a test, and
    /// distinct, so a timeout's message names the budget it ran under.
    fn short_limits(op: GitOp) -> Duration {
        match op {
            GitOp::Local => GitOp::Local.limit(),
            GitOp::Fetch => Duration::from_millis(700),
            GitOp::FirstFetch => Duration::from_millis(400),
        }
    }

    /// An agent over a fresh repository whose fetches time out quickly.
    async fn agent_with_short_limits(
        dir: &std::path::Path,
    ) -> Result<(FetchAgent, mpsc::Receiver<Event>)> {
        init_repo_with_commit(dir).await?;
        let (tx, rx) = mpsc::channel(16);
        let (mut agent, _) = FetchAgent::new(dir.to_path_buf(), tx, None, ActivityRegistry::new());
        agent.git_limit = short_limits;
        Ok((agent, rx))
    }

    /// A fetch of the commits that timed out is not followed by a fetch of
    /// every head: each fetch attempt opens one connection, and the remote
    /// sees only the first.
    #[tokio::test]
    async fn timeout_skips_the_full_fetch() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let (agent, mut rx) = agent_with_short_limits(temp_dir.path()).await?;
        let remote = HungRemote::start().await?;

        let events = run_batch(&agent, &mut rx, &remote.url, &[MISSING_HEAD]).await;

        assert_eq!(failed_ids(&events), [MISSING_HEAD]);
        let reasons = failure_reasons(&events);
        assert!(reasons[0].contains("timed out"), "got: {:?}", reasons);
        assert_eq!(remote.connections().await, 1);
        Ok(())
    }

    /// The durable queue's fetches take the same rule as the in-memory
    /// batch's: a commit fetch that timed out is not followed by a fetch of
    /// every head, and the request is scheduled for another try instead.
    #[tokio::test]
    async fn queued_fetch_that_timed_out_skips_the_full_fetch() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let (agent, mut rx) = agent_with_short_limits(temp_dir.path()).await?;
        let remote = HungRemote::start().await?;
        let db = Arc::new(
            Database::new(&crate::settings::DatabaseSettings {
                url: ":memory:".to_string(),
                token: String::new(),
            })
            .await?,
        );
        db.migrate().await?;
        db.enqueue_fetch_request(Some(&remote.url), MISSING_HEAD, None, None, None)
            .await?;

        agent.drain_db_queue(&db, 2).await;

        assert_eq!(remote.connections().await, 1);
        assert!(
            rx.try_recv().is_err(),
            "a first failure is retried later, not failed at once"
        );
        Ok(())
    }

    /// A new remote whose first fetch timed out is kept, so the next request
    /// for it runs under the routine budget instead of the first-fetch one
    /// again; otherwise a remote that never answers would hold the queue for
    /// the longest budget on every request.
    #[tokio::test]
    async fn timed_out_first_fetch_keeps_the_remote() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let (agent, mut rx) = agent_with_short_limits(temp_dir.path()).await?;
        let remote = HungRemote::start().await?;
        let name = agent.get_remote_name(&remote.url);
        let after = |op| format!("timed out after {:?}", short_limits(op));

        let first = run_batch(&agent, &mut rx, &remote.url, &[MISSING_HEAD]).await;
        let reasons = failure_reasons(&first);
        assert_eq!(reasons.len(), 1, "got: {:?}", reasons);
        assert!(
            reasons[0].ends_with(&after(GitOp::FirstFetch)),
            "{:?}",
            reasons
        );
        assert_eq!(
            remote_url(temp_dir.path(), &name).await?.as_deref(),
            Some(remote.url.as_str())
        );

        let second = run_batch(&agent, &mut rx, &remote.url, &[MISSING_HEAD]).await;
        let reasons = failure_reasons(&second);
        assert_eq!(reasons.len(), 1, "got: {:?}", reasons);
        assert!(reasons[0].ends_with(&after(GitOp::Fetch)), "{:?}", reasons);
        Ok(())
    }

    /// The low-speed options are global options, so they must come before
    /// the `fetch` subcommand, and the requested arguments after it.
    #[test]
    fn fetch_carries_the_low_speed_limit() {
        let args = fetch_args(&["origin", "abc"]);
        let fetch = args.iter().position(|a| *a == "fetch");
        let Some(fetch) = fetch else {
            panic!("no fetch subcommand in {:?}", args);
        };
        for option in ["http.lowSpeedLimit=1000", "http.lowSpeedTime=60"] {
            let Some(at) = args.iter().position(|a| *a == option) else {
                panic!("{} missing from {:?}", option, args);
            };
            assert!(at > 0 && args[at - 1] == "-c", "{:?}", args);
            assert!(at < fetch, "{:?}", args);
        }
        assert!(args.starts_with(crate::git_ops::GIT_REMOTE_FETCH_PROTOCOL_RESTRICTIONS));
        assert_eq!(args[fetch + 1..], ["origin", "abc"]);
    }

    #[test]
    fn git_op_limits_are_the_documented_values() {
        assert_eq!(GitOp::Local.limit(), Duration::from_secs(30));
        assert_eq!(GitOp::Fetch.limit(), Duration::from_secs(300));
        assert_eq!(GitOp::FirstFetch.limit(), Duration::from_secs(1800));
        assert_eq!(RemoteSetup::Added.fetch_op(), GitOp::FirstFetch);
        assert_eq!(RemoteSetup::Existing.fetch_op(), GitOp::Fetch);
    }
}

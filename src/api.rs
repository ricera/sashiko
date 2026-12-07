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

use serde::{Deserialize, Deserializer, Serialize};

/// The most patches one page of a patchset carries, the bound the list
/// endpoints put on their pages too.
pub const MAX_PATCHSET_PAGE_SIZE: u32 = 100;

#[derive(Deserialize)]
pub struct Pagination {
    pub page: Option<usize>,
    pub per_page: Option<usize>,
    pub q: Option<String>,
    pub mailing_list: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct PatchsetsResponse {
    pub items: Vec<crate::db::PatchsetRow>,
    pub total: usize,
    pub page: usize,
    pub per_page: usize,
}

#[derive(Serialize, Deserialize)]
pub struct MessagesResponse {
    pub items: Vec<crate::db::MessageRow>,
    pub total: usize,
    pub page: usize,
    pub per_page: usize,
}

#[derive(Deserialize)]
pub struct PatchQuery {
    pub id: String,
    pub page: Option<u32>,
    /// How many patches a page carries, by the API's own name. Read it
    /// through [`PatchQuery::page_size`], which also takes the web page's
    /// name for it.
    #[serde(default, deserialize_with = "page_size")]
    pub per_page: Option<u32>,
    /// The same size by the name the web page sends, `limit`. A field of its
    /// own rather than a serde alias: an alias makes a request naming both
    /// fail as a duplicate field, where before it was answered. A request
    /// that repeats `limit` itself is refused, as one repeating `per_page`,
    /// `page` or `id` always was.
    #[serde(default, deserialize_with = "page_size")]
    pub limit: Option<u32>,
}

impl PatchQuery {
    /// The page size the request asked for, `per_page` before `limit`. Both
    /// come from an address anyone can edit, so both are read leniently and
    /// bounded ([`page_size`]) rather than handed to the query as written.
    pub fn page_size(&self) -> Option<u32> {
        self.per_page.or(self.limit)
    }
}

/// A requested page size, clamped to 1..=[`MAX_PATCHSET_PAGE_SIZE`] as the
/// list endpoints clamp theirs. A value that is not an integer reads as no
/// request, so the default applies, as it did before the page's `limit` was
/// read at all: an edited value shows a page, not an error.
fn page_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    let requested = Option::<String>::deserialize(deserializer)?;
    Ok(requested.as_deref().and_then(clamp_page_size))
}

/// The page size `raw` asks for, clamped, or `None` when it is not an
/// integer. Read from its digits rather than parsed into a fixed width, so
/// an integer too large for any width still clamps to the maximum instead
/// of reading as no request.
fn clamp_page_size(raw: &str) -> Option<u32> {
    let raw = raw.trim();
    let (negative, digits) = match raw.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, raw.strip_prefix('+').unwrap_or(raw)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if negative {
        return Some(1);
    }
    // Only overflow can fail here: the digits were checked above.
    let size = digits.parse::<u64>().unwrap_or(u64::MAX);
    u32::try_from(size.clamp(1, u64::from(MAX_PATCHSET_PAGE_SIZE))).ok()
}

#[derive(Deserialize)]
pub struct ReviewQuery {
    pub id: Option<i64>,
    pub patchset_id: Option<i64>,
    /// Only return live log entries after this sequence number, so a poll on
    /// a long review does not refetch the whole conversation.
    pub after_seq: Option<i64>,
}

/// One message of a review's conversation log, with the stage it belongs
/// to: the shape of every entry of a stored `reviews.logs`, whichever path
/// wrote it, and of the worker output's `history`.
///
/// A review's log has two writers. A worker that returns a review sends its
/// history, and the daemon keeps the conversation it streamed for an attempt
/// that ended without one. Both store this shape, so a reader of the column
/// meets one kind of entry. Only the message and its stage are kept: the
/// stream's own bookkeeping (a live entry's `seq` and `created_at`) says where
/// an entry sat in a poll, which means nothing once the log is final.
///
/// Rows written before every entry carried its stage are plain messages, and
/// read as entries with no stage, because both stage fields are optional and
/// left out of the JSON when absent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReviewLogEntry {
    /// The stage the message belongs to, by name; `None` for a message that
    /// belongs to no stage, such as the system prompt or the header of a log
    /// kept from a review that did not finish. Stages run concurrently, so a
    /// streamed conversation interleaves them, and the page marks each entry
    /// with its stage so a reader can tell the conversations apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The project's short label for `stage`, set by the daemon as it is for
    /// activity entries; `None` for an unknown stage or no stage. The page
    /// shows it in place of the name when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_label: Option<String>,
    #[serde(flatten)]
    pub message: crate::ai::AiMessage,
}

impl ReviewLogEntry {
    /// An entry for `message`, belonging to `stage`, not yet labelled.
    pub fn new(stage: Option<&str>, message: crate::ai::AiMessage) -> Self {
        Self {
            stage: stage.map(str::to_string),
            stage_label: None,
            message,
        }
    }

    /// Sets `stage_label` to the project's short label for `stage`.
    ///
    /// Done by the daemon, as it is for activity entries, because the labels
    /// are the project's and the page keeps no table of them.
    pub fn label_stage(&mut self, project: crate::project::ProjectId) {
        self.stage_label = self
            .stage
            .as_deref()
            .and_then(|s| crate::workflows::stage_short_label(project, s))
            .map(str::to_string);
    }
}

/// One message of a running review's conversation, as `live_log` serves it.
///
/// A stored log entry plus where it sits in the stream. One renderer
/// therefore draws both logs, and fields it does not know about are ignored.
/// A review that did not finish keeps the `entry` part of each, under a
/// header saying so, as its final log, because its worker returned no history
/// of its own.
///
/// An entry of no stage leaves `stage` and `stage_label` out of the JSON, as
/// a stored entry does, where builds before the one-shape change sent them as
/// `null`; a client treats a missing key as no stage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiveLogEntry {
    /// Position in the review's conversation. It only grows for one review
    /// row: a rerun of the row continues past the last run's seqs, so a page
    /// holding a cursor from one run cannot mistake another run's entries
    /// for what follows it.
    pub seq: i64,
    /// Unix time the daemon stored it.
    pub created_at: i64,
    #[serde(flatten)]
    pub entry: ReviewLogEntry,
}

impl LiveLogEntry {
    /// Sets the entry's `stage_label`; see [`ReviewLogEntry::label_stage`].
    pub fn label_stage(&mut self, project: crate::project::ProjectId) {
        self.entry.label_stage(project);
    }
}

/// What one earlier attempt at a review did, kept on the review row because
/// a retry reuses the row and clears what the last attempt recorded on it
/// (`reviews.earlier_attempts`, oldest first).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EarlierAttempt {
    /// Which attempt it was, 1-based.
    pub attempt: u32,
    /// Why it ended: the reason its row would have kept, had it been the
    /// patch's last attempt.
    pub reason: String,
    /// How long it ran, in seconds.
    pub seconds: u64,
    /// The stages it left unfinished, and what stopped each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopped: Vec<StoppedStage>,
}

/// A stage an attempt left unfinished, and what stopped it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoppedStage {
    pub stage: String,
    pub cause: crate::workflow::StageStopCause,
}

#[derive(Deserialize)]
pub struct BugQuery {
    pub id: Option<i64>,
    pub bugid: Option<String>,
    pub slug: Option<String>,
}

impl BugQuery {
    /// Returns the trimmed `bugid` or `slug` parameter when the lookup is not
    /// keyed on a sequential numeric `id`.
    pub fn effective_bugid(&self) -> Option<&str> {
        if self.id.is_some() {
            return None;
        }
        self.bugid
            .as_deref()
            .or(self.slug.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Whether this query addresses a bug by its `bugid` / `slug` rather than
    /// its sequential integer `id`.
    pub fn by_bugid(&self) -> bool {
        self.effective_bugid().is_some()
    }
}

#[derive(Deserialize)]
pub struct BugListQuery {
    pub page: Option<usize>,
    pub per_page: Option<usize>,
    pub q: Option<String>,
    pub subsystem: Option<String>,
    pub subsystems: Option<String>,
    pub min_severity: Option<String>,
    pub severity: Option<String>,
    pub min_security_score: Option<String>,
    pub security_class: Option<String>,
    /// Triage state. Also accepts the historical `status` spelling.
    #[serde(alias = "status")]
    pub lifecycle_status: Option<String>,
    /// Analysis execution state.
    pub pipeline_state: Option<String>,
    /// Filters by assignee. `none` selects unassigned bugs; `me` selects bugs
    /// assigned to the authenticated caller.
    pub assignee: Option<String>,
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
}

#[derive(Deserialize)]
pub struct BugSubsystemsQuery {
    #[serde(alias = "status")]
    pub lifecycle_status: Option<String>,
}

#[derive(Deserialize)]
pub struct RerunPatchQuery {
    pub patchset_id: i64,
    pub patch_id: i64,
}

#[derive(Deserialize)]
pub struct SubsystemQuery {
    pub subsystem_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct CancelQuery {
    pub id: i64,
    #[serde(default)]
    pub force: bool,
}

#[derive(Deserialize)]
pub struct InjectRequest {
    pub raw: String,
    pub group: Option<String>,
    pub baseline: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SubmitRequest {
    Inject {
        raw: String,
        base_commit: Option<String>,
        skip_subjects: Option<Vec<String>>,
        only_subjects: Option<Vec<String>>,
    },
    Remote {
        sha: String,
        repo: Option<String>,
        skip_subjects: Option<Vec<String>>,
        only_subjects: Option<Vec<String>>,
    },
    #[serde(rename = "remote-range")]
    RemoteRange {
        sha: String,
        repo: Option<String>,
        skip_subjects: Option<Vec<String>>,
        only_subjects: Option<Vec<String>>,
    },
    Thread {
        msgid: String,
    },
}

#[derive(Serialize, Deserialize)]
pub struct SubmitResponse {
    pub status: String,
    pub id: String,
}

/// A request to review a pull request by its number (`POST /api/pr/review`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrReviewRequest {
    pub number: i64,
    /// The repository the number belongs to, as `owner/name` on github.com.
    /// It must be one of the repositories the daemon serves (`forge.repos`);
    /// it may be left out when the daemon serves exactly one.
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub mode: PrReviewMode,
}

/// What a request to review a pull request by number asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrReviewMode {
    /// Review the pull request's current head, unless that revision is
    /// already queued, running or finished.
    #[default]
    ReviewHead,
    /// As ReviewHead, and review the head revision again if it already
    /// finished. A rerun is what /api/patchset/rerun does, so it needs the
    /// Review permission as well as Ingest.
    RerunHead,
}

/// What a request to review a pull request by number did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrReviewOutcome {
    /// The head revision is new, or its last attempt ended without a
    /// review, and its fetch was queued.
    Queued,
    /// The head revision is already being fetched, waiting for review or
    /// under review.
    AlreadyInProgress,
    /// The head revision was already reviewed or skipped; nothing was
    /// queued.
    AlreadyFinished,
    /// The head revision had finished and was queued for review again.
    RerunQueued,
}

/// The reply to a request to review a pull request by number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrReviewResponse {
    pub outcome: PrReviewOutcome,
    /// The patchset of the pull request's head revision.
    pub patchset_id: i64,
    /// The repository, as `owner/name`.
    pub repo: String,
    pub number: i64,
    /// The head commit GitHub reported, in full.
    pub head: String,
    /// One line for the operator, saying what happened.
    pub message: String,
}

/// Input payload representing a candidate Linux kernel defect.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BugInput {
    pub problem: String,
    pub reasoning: String,
    pub locations: Option<serde_json::Value>,
    #[serde(default)]
    pub subsystems: Vec<crate::db::AttributedSubsystem>,
    pub source_files: Vec<String>,
    pub commit_sha: Option<String>,
    pub patchset_id: Option<i64>,
    pub patch_id: Option<i64>,
    pub baseline_sha: Option<String>,
    #[serde(default)]
    pub review_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_severity: Option<crate::db::SeverityFloor>,
}

/// The result of processing a candidate Linux kernel bug through the pipeline.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BugOutcome {
    /// The candidate bug was discarded (invalid, false positive, or Low/Medium severity).
    Discarded {
        reason: String,
        logs: Option<String>,
    },
    /// The bug was confirmed as an identical duplicate of a known Linux kernel bug.
    Duplicate {
        existing_bug: crate::db::Bug,
        reasoning: String,
        logs: Option<String>,
    },
    /// The bug was confirmed as a newly discovered Linux kernel bug.
    NewlyDiscovered { bug: crate::db::Bug },
}

impl std::fmt::Display for BugOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BugOutcome::NewlyDiscovered { bug } => {
                write!(
                    f,
                    "newly discovered bug {} ({}) [severity: {}]",
                    bug.id,
                    bug.bugid,
                    bug.severity()
                )
            }
            BugOutcome::Duplicate {
                existing_bug,
                reasoning,
                ..
            } => {
                write!(
                    f,
                    "duplicate of bug {} ({}) - {}",
                    existing_bug.id, existing_bug.bugid, reasoning
                )
            }
            BugOutcome::Discarded { reason, .. } => {
                write!(f, "discarded - {}", reason)
            }
        }
    }
}

impl std::fmt::Debug for BugOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BugOutcome::Discarded { reason, logs } => f
                .debug_struct("Discarded")
                .field("reason", reason)
                .field(
                    "logs",
                    &logs.as_ref().map(|l| format!("<{} bytes>", l.len())),
                )
                .finish(),
            BugOutcome::Duplicate {
                existing_bug,
                reasoning,
                logs,
            } => f
                .debug_struct("Duplicate")
                .field("existing_bug_id", &existing_bug.id)
                .field("existing_bug_bugid", &existing_bug.bugid)
                .field("reasoning", reasoning)
                .field(
                    "logs",
                    &logs.as_ref().map(|l| format!("<{} bytes>", l.len())),
                )
                .finish(),
            BugOutcome::NewlyDiscovered { bug } => f
                .debug_struct("NewlyDiscovered")
                .field("id", &bug.id)
                .field("bugid", &bug.bugid)
                .field("lifecycle_status", &bug.lifecycle_status)
                .field("pipeline_state", &bug.pipeline_state)
                .field("problem", &bug.problem())
                .field("severity", &bug.severity())
                .finish(),
        }
    }
}

#[derive(Deserialize)]
pub struct AnalyzeBugPayload {
    #[serde(flatten)]
    pub input: BugInput,
    pub tool: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BugActionPayload {
    /// Client-declared provenance. Author always comes from authentication.
    pub tool: Option<String>,
    pub model: Option<String>,
    #[serde(flatten)]
    pub action: BugAction,
}

/// Allowed comment types attached to a bug via `BugAction::Comment`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BugCommentKind {
    #[default]
    Comment,
    ProposedFix,
    Reproducer,
}

impl BugCommentKind {
    /// Returns the canonical `bug_enrichments.kind` string for this comment type.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::ProposedFix => "proposed_fix",
            Self::Reproducer => "reproducer",
        }
    }

    /// Parses a comment kind string from CLI or HTTP inputs.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "comment" => Some(Self::Comment),
            "proposed_fix" => Some(Self::ProposedFix),
            "reproducer" => Some(Self::Reproducer),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BugAction {
    Comment {
        content: String,
        #[serde(default)]
        kind: BugCommentKind,
    },
    Close {
        reason: Option<String>,
    },
    Dismiss {
        reason: Option<String>,
    },
    MarkDuplicate {
        duplicate_of_id: Option<i64>,
        duplicate_of_bugid: Option<String>,
        reasoning: Option<String>,
    },
    /// Hands a bug to someone, or drops the assignment when the assignee is
    /// absent, empty, or null.
    Assign {
        assignee: Option<String>,
        reason: Option<String>,
    },
    /// Queues a canonical verified bug for security evaluation or re-evaluation.
    EvaluateSecurity {
        reason: Option<String>,
    },
}

#[derive(Deserialize)]
pub struct RequestLinkRequest {
    #[serde(default)]
    pub email: String,
}

#[derive(Deserialize)]
pub struct VerifyLinkQuery {
    pub token: String,
}

#[derive(Deserialize)]
pub struct CreateApiTokenRequest {
    pub email: Option<String>,
    pub max_bug_access: Option<String>,
    pub expires_in_days: Option<u64>,
}

/// One entry of live or last-known activity, as served by `/api/activity` and
/// `/api/patchset/activity` and read back by `sashiko-cli`.
///
/// One shape for both sources, so a reader never has to tell them apart by
/// which fields happen to be present: live entries carry `age_seconds` and
/// `idle_seconds`, persisted ones carry `updated_at` instead.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActivityEntry {
    /// The rendered `ActivityKey`. An identifier, not something to parse: the
    /// patch and stage it names are given below.
    pub key: String,
    /// What the work is doing. `None` for a phase this build cannot read --
    /// a persisted row from another build, or a newer daemon answering an
    /// older client -- in which case `description` still says it. Read
    /// leniently for the same reason: one unfamiliar entry must not make the
    /// whole response unreadable.
    #[serde(default, deserialize_with = "lenient_phase")]
    pub phase: Option<crate::activity::Phase>,
    pub description: String,
    pub patch_id: Option<i64>,
    /// The stage's name, for stage-level entries.
    pub stage: Option<String>,
    /// The stage's short label in the daemon's project.
    pub stage_label: Option<String>,
    /// The stage's rank in the daemon's pipeline; `None` for entries that are
    /// not stages and for names the pipeline does not know. Sort `None` last.
    pub order: Option<u32>,
    /// Seconds since this activity began. Live entries only.
    pub age_seconds: Option<u64>,
    /// Seconds since it last advanced. Live entries only.
    pub idle_seconds: Option<u64>,
    /// Unix time the row was last written. Persisted entries only.
    pub updated_at: Option<i64>,
    /// For a patch that is reviewing, the stages its plan holds, labelled and
    /// ranked like stage entries, so stages not started yet can be shown as
    /// pending. Empty for anything else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planned: Vec<PlannedStage>,
}

/// A stage a patch's review plan holds, with the same label and rank the
/// stage's own entry carries once it starts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlannedStage {
    pub stage: String,
    pub stage_label: Option<String>,
    pub order: Option<u32>,
}

fn lenient_phase<'de, D>(deserializer: D) -> Result<Option<crate::activity::Phase>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

/// Everything in flight across the daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityResponse {
    pub count: usize,
    pub entries: Vec<ActivityEntry>,
}

/// What one patchset is doing, or was doing when the daemon last stopped.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchsetActivityResponse {
    /// False when the entries are the last known state persisted before a
    /// restart, rather than work running now.
    pub live: bool,
    pub entries: Vec<ActivityEntry>,
    /// True once the patchset has reached a state it will not leave by
    /// itself, so there is nothing left to poll for. Decided by the daemon,
    /// which knows the full set of statuses, so a client keeps no list of its
    /// own. Defaulted so a client can still read an older daemon's answer.
    #[serde(default)]
    pub finished: bool,
    /// Tool calls of each patch named by `entries`, from its latest review
    /// row. A patch that has no review row yet has no entry. Defaulted so a
    /// client can still read an older daemon's answer.
    #[serde(default)]
    pub tool_calls: Vec<PatchToolCalls>,
}

/// One patch's tool calls on the activity poll.
///
/// They are the calls of the attempt the patch's review row is on. A retry
/// reuses the row and clears the calls of the attempt it replaces, so the
/// counts restart with each attempt, and `attempt` says which one they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchToolCalls {
    pub patch_id: i64,
    /// The attempt the counts are for, or `None` before the row is stamped
    /// with one, or for a row that is no attempt of the retry loop.
    pub attempt: Option<u32>,
    #[serde(flatten)]
    pub counts: ToolCallCounts,
}

/// Query for `/api/patchset/activity`.
#[derive(Debug, Deserialize)]
pub struct PatchsetActivityQuery {
    /// The patchset as `/api/patch` takes it: a slug, a message-id, or, for
    /// an authenticated reader, its number.
    pub id: String,
}

/// Tool calls recorded for one review attempt, or summed over one run.
///
/// Served as `tool_calls` on every review of the review payloads. Counted
/// from `tool_usages`, so it covers the calls the model made as the daemon
/// recorded them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCallCounts {
    /// Every call the model made that the daemon recorded, of every tool, to
    /// every repository, including calls to unattached repositories and the
    /// few the session declined to run.
    pub total: u64,
    /// The calls split by reference, or `None` when it is not known which
    /// references the review had: no reference record (none configured, a
    /// row from before fork migration 001, a lost hand-off).
    #[serde(default)]
    pub by_reference: Option<ReferenceSplit>,
}

/// How a review's calls fell across the references it had.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReferenceSplit {
    /// One entry per reference attached to the review, in configured order,
    /// zero counts included. Empty when every reference was dormant.
    pub references: Vec<ReferenceCalls>,
    /// Calls naming a repository the review did not have attached. The
    /// toolbox refused them; they read nothing.
    pub unattached: u64,
}

/// The calls one attached reference received.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferenceCalls {
    pub name: String,
    /// Calls aimed at this reference: cache hits and calls git rejected
    /// included.
    pub calls: u64,
}

impl ToolCallCounts {
    /// The plain-text clause that says where the calls went, such as
    /// "(72 to kernel, 0 to rdma-core)".
    ///
    /// Empty when there is nothing a reader could rely on: no calls (a zero
    /// for a reference only means "never looked there" once the review was
    /// looking somewhere), an unknown split, or a split with no attached
    /// reference and no call to an unattached repository.
    pub fn breakdown(&self) -> String {
        let Some(split) = self.by_reference.as_ref().filter(|_| self.total > 0) else {
            return String::new();
        };
        let references = split
            .references
            .iter()
            .map(|r| format!("{} to {}", r.calls, r.name))
            .collect::<Vec<_>>()
            .join(", ");
        let unattached = match split.unattached {
            0 => String::new(),
            1 => "1 to an unattached repository".to_string(),
            n => format!("{n} to unattached repositories"),
        };
        match (references.is_empty(), unattached.is_empty()) {
            (true, true) => String::new(),
            (false, true) => format!("({references})"),
            (true, false) => format!("({unattached})"),
            (false, false) => format!("({references}; {unattached})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A newer daemon may report a phase this client has never heard of; the
    /// entry still reads, by its description, and so does the rest.
    /// A request to review a pull request by number needs only the number;
    /// the mode defaults to reviewing the head and is spelt in snake case,
    /// and a key the server does not know is refused rather than ignored.
    #[test]
    fn pr_review_request_wire_format() {
        let parse = |value: serde_json::Value| serde_json::from_value::<PrReviewRequest>(value);
        assert_eq!(
            parse(serde_json::json!({ "number": 7 })).unwrap(),
            PrReviewRequest {
                number: 7,
                repo: None,
                mode: PrReviewMode::ReviewHead,
            }
        );
        assert_eq!(
            parse(serde_json::json!({ "number": 7, "repo": "acme/frob", "mode": "rerun_head" }))
                .unwrap()
                .mode,
            PrReviewMode::RerunHead
        );
        assert!(parse(serde_json::json!({ "number": 7, "baseline": "x" })).is_err());
        assert_eq!(
            serde_json::to_value(PrReviewOutcome::AlreadyInProgress).unwrap(),
            "already_in_progress"
        );
    }

    #[test]
    fn test_an_unknown_phase_does_not_spoil_the_response() {
        let body = serde_json::json!({
            "live": true,
            "entries": [
                {"key": "patchset:1", "phase": {"kind": "from_the_future"},
                 "description": "doing something new", "patch_id": null, "stage": null,
                 "stage_label": null, "order": null, "age_seconds": 3, "idle_seconds": 1,
                 "updated_at": null},
                {"key": "patchset:1/patch:2", "phase": {"kind": "queued"},
                 "description": "queued", "patch_id": 2, "stage": null,
                 "stage_label": null, "order": null, "age_seconds": 3, "idle_seconds": 1,
                 "updated_at": null},
            ],
        });
        let resp: PatchsetActivityResponse = serde_json::from_value(body).unwrap();
        assert_eq!(resp.entries[0].phase, None);
        assert_eq!(resp.entries[0].description, "doing something new");
        assert_eq!(resp.entries[1].phase, Some(crate::activity::Phase::Queued));
        // An older daemon sends no `finished`; it reads as still running.
        assert!(!resp.finished);
    }

    fn tool_message() -> crate::ai::AiMessage {
        crate::ai::AiMessage {
            role: crate::ai::AiRole::Tool,
            content: Some("out".to_string()),
            thought: None,
            thought_signature: None,
            tool_calls: None,
            tool_call_id: Some("c0".to_string()),
        }
    }

    /// The live log entry is the stored-log entry with its position added,
    /// so the page renders both with the same code.
    #[test]
    fn test_a_live_log_entry_is_a_message_with_its_position() {
        let mut stored = ReviewLogEntry::new(Some("goal"), tool_message());
        stored.stage_label = Some("Goal".to_string());
        let entry = LiveLogEntry {
            seq: 3,
            created_at: 100,
            entry: stored.clone(),
        };
        let value = serde_json::to_value(&entry).unwrap();
        assert_eq!(value["role"], "tool");
        assert_eq!(value["content"], "out");
        assert_eq!(value["tool_call_id"], "c0");
        assert_eq!(value["seq"], 3);
        assert_eq!(value["stage"], "goal");
        let back: LiveLogEntry = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(back, entry);

        // The stored part is the live entry without its place in the stream.
        let mut without_position = value;
        if let Some(fields) = without_position.as_object_mut() {
            fields.remove("seq");
            fields.remove("created_at");
        }
        assert_eq!(serde_json::to_value(&stored).unwrap(), without_position);
    }

    /// A stored log entry holds the message and its stage, and nothing of the
    /// stream it may have come from; one with no stage is the bare message.
    #[test]
    fn test_a_stored_log_entry_is_a_message_with_its_stage() {
        let mut staged = ReviewLogEntry::new(Some("goal"), tool_message());
        staged.label_stage(crate::project::ProjectId::Linux);
        let value = serde_json::to_value(&staged).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .map(|o| o.keys().map(String::as_str).collect())
            .unwrap_or_default();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["content", "role", "stage", "stage_label", "tool_call_id"]
        );
        assert_eq!(
            serde_json::to_value(ReviewLogEntry::new(None, tool_message())).unwrap(),
            serde_json::to_value(tool_message()).unwrap(),
            "a message of no stage is stored as the message alone"
        );
    }

    /// Rows written by older builds read as entries: a worker's history held
    /// bare messages, and a promoted live log held live entries, whose stream
    /// fields are ignored.
    #[test]
    fn test_a_stored_log_entry_reads_rows_of_older_builds() {
        let bare: ReviewLogEntry =
            serde_json::from_value(serde_json::to_value(tool_message()).unwrap()).unwrap();
        assert_eq!(bare, ReviewLogEntry::new(None, tool_message()));

        let promoted: ReviewLogEntry = serde_json::from_value(serde_json::json!({
            "seq": 4, "stage": "goal", "stage_label": "Goal", "created_at": 100,
            "role": "tool", "content": "out", "tool_call_id": "c0",
        }))
        .unwrap();
        let mut expected = ReviewLogEntry::new(Some("goal"), tool_message());
        expected.stage_label = Some("Goal".to_string());
        assert_eq!(promoted, expected);
    }

    fn counts(total: u64, references: &[(&str, u64)], unattached: u64) -> ToolCallCounts {
        ToolCallCounts {
            total,
            by_reference: Some(ReferenceSplit {
                references: references
                    .iter()
                    .map(|(name, calls)| ReferenceCalls {
                        name: (*name).to_string(),
                        calls: *calls,
                    })
                    .collect(),
                unattached,
            }),
        }
    }

    /// The clause names every attached reference, zeros included, and adds
    /// calls to unattached repositories only when there are some.
    #[test]
    fn tool_call_breakdown_names_every_attached_reference() {
        assert_eq!(
            counts(350, &[("kernel", 72), ("rdma-core", 0)], 0).breakdown(),
            "(72 to kernel, 0 to rdma-core)"
        );
        assert_eq!(
            counts(350, &[("kernel", 72)], 3).breakdown(),
            "(72 to kernel; 3 to unattached repositories)"
        );
        assert_eq!(
            counts(5, &[], 1).breakdown(),
            "(1 to an unattached repository)"
        );
        assert_eq!(
            counts(5, &[], 3).breakdown(),
            "(3 to unattached repositories)"
        );
    }

    /// No clause where it would mislead: a review that made no call, an
    /// unknown split, or a split with nothing in it.
    #[test]
    fn tool_call_breakdown_is_empty_without_a_known_split_or_calls() {
        assert_eq!(counts(0, &[("kernel", 0)], 0).breakdown(), "");
        let unknown = ToolCallCounts {
            total: 12,
            by_reference: None,
        };
        assert_eq!(unknown.breakdown(), "");
        assert_eq!(counts(12, &[], 0).breakdown(), "");
    }

    /// A review served by a daemon that knows no split, or written before
    /// one existed, reads as an unknown split rather than failing.
    #[test]
    fn tool_call_counts_without_a_split_read_as_unknown() {
        let read: ToolCallCounts = serde_json::from_value(serde_json::json!({"total": 4})).unwrap();
        assert_eq!(
            read,
            ToolCallCounts {
                total: 4,
                by_reference: None
            }
        );
        let wire = counts(9, &[("kernel", 2)], 1);
        let back: ToolCallCounts =
            serde_json::from_value(serde_json::to_value(&wire).unwrap()).unwrap();
        assert_eq!(back, wire);
    }
}

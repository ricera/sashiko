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

use crate::ai::{AiErrorClass, AiMessage, AiProvider, ClassifyAiError};
use crate::api::ReviewLogEntry;
use crate::settings::CodeNotesScope;
use crate::toolbox::ToolBox;
use anyhow::Result;

/// Typed errors that must not be silently retried.
#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    /// The AI exceeded its per-review turn limit.  Retrying with the same
    /// limit will just hit the cap again — fail fast.
    #[error("Max interactions exceeded")]
    LimitExceeded,
    /// A token budget was exceeded.  Retrying wastes tokens for no gain.
    #[error("Token budget exceeded: {0}")]
    BudgetExceeded(String),
    /// The AI produced output that failed format validation.  The retry
    /// should use an augmented prompt that reminds the model of the
    /// violated constraint rather than repeating the identical request.
    #[error("Format validation failed: {0}")]
    FormatRejection(String),
    /// The review was cancelled (e.g., superseded by a newer patchset version).
    #[error("Review cancelled")]
    Cancelled,
}

impl ClassifyAiError for ReviewError {
    fn ai_error_class(&self) -> AiErrorClass {
        match self {
            ReviewError::LimitExceeded => AiErrorClass::Fatal,
            ReviewError::BudgetExceeded(_) => AiErrorClass::Fatal,
            ReviewError::FormatRejection(_) => AiErrorClass::Fatal,
            ReviewError::Cancelled => AiErrorClass::Fatal,
        }
    }
}

use crate::activity::StageFailureRecord;
use crate::project::ProjectId;
use crate::workflow::{StageFailure, StageStopCause, WorkflowEngine, WorkflowEnv, WorkflowEvent};
use crate::workflows::binutils_gdb_patch_review::{
    binutils_gdb_system_prompt, build_binutils_gdb_patch_review_workflow_with_effort,
};
use crate::workflows::e2fsprogs_patch_review::{
    build_e2fsprogs_patch_review_workflow_with_effort, e2fsprogs_system_prompt,
};
use crate::workflows::gcc_patch_review::{
    build_gcc_patch_review_workflow_with_effort, gcc_system_prompt,
};
use crate::workflows::linux_patch_review::{
    LinuxPatchReviewState, build_linux_patch_review_workflow_with_effort, linux_system_prompt_with,
};
use crate::workflows::llvm_patch_review::{
    build_llvm_patch_review_workflow_with_effort, llvm_system_prompt,
};
use crate::workflows::qemu_patch_review::{
    build_qemu_patch_review_workflow_with_effort, qemu_system_prompt,
};
use crate::workflows::sashiko_patch_review::{
    build_sashiko_patch_review_workflow_with_effort, sashiko_system_prompt_with,
};
use crate::workflows::zephyr_patch_review::{
    build_zephyr_patch_review_workflow_with_effort, zephyr_system_prompt,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
pub struct PatchInput {
    pub index: i64,
    pub diff: String,
    pub subject: Option<String>,
    pub author: Option<String>,
    pub date: Option<i64>,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub commit_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_version_context: Option<crate::prior_context::PriorVersionContext>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct ReviewInput {
    pub id: i64,
    pub subject: String,
    pub patches: Vec<PatchInput>,
    /// Related pre-existing bugs already reported in the files this series
    /// touches, so the review does not pick them again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_disclosures: Vec<crate::related_preexisting::BugKey>,
    /// Verified open canonical bugs from the database in the files this
    /// series touches, eligible for related pre-existing bug selection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_bugs: Vec<Value>,
    /// The series cover letter, sent by the daemon only when the series has
    /// one ([`crate::reviewer`]). A local review of git commits has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_letter: Option<crate::cover_letter::CoverLetter>,
    /// The findings of the earlier revisions of the series' pull request,
    /// newest revision first, sent by the daemon only when one has some. A
    /// local review of git commits has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_revisions: Vec<crate::prior_revisions::PriorRevision>,
}

/// The kernel tree a review's code notes and threat model are read from.
///
/// An in-tree review's kernel is the repository under review at the patch's
/// baseline. An out-of-tree review's is its kind "kernel" reference at that
/// reference's pin: the repository under review is a driver, with neither the
/// kernel history code notes are chosen by nor the Documentation/ that holds
/// the threat model, so reading it would quietly find nothing.
#[derive(Debug)]
struct KernelTree<'a> {
    repo: &'a std::path::Path,
    /// The commit code notes are chosen by.
    commit: &'a str,
    /// The kind "kernel" reference this tree is, for an out-of-tree review.
    reference: Option<&'a crate::toolbox::ReferenceRepo>,
}

impl<'a> KernelTree<'a> {
    fn for_review(
        worktree: &'a std::path::Path,
        baseline: &'a str,
        references: &'a [crate::toolbox::ReferenceRepo],
    ) -> Self {
        match references
            .iter()
            .find(|r| r.kind == crate::settings::ReferenceKind::Kernel)
        {
            Some(kernel) => Self {
                repo: &kernel.path,
                commit: &kernel.commit,
                reference: Some(kernel),
            },
            None => Self {
                repo: worktree,
                commit: baseline,
                reference: None,
            },
        }
    }

    /// Whether the patch's paths are this kernel's own. A driver's are not,
    /// so its notes are chosen by the symbols it uses, not by file.
    fn is_reviewed_tree(&self) -> bool {
        self.reference.is_none()
    }

    /// Loads the kernel threat model: from an out-of-tree review's reference
    /// at its pin, or from the repository under review's mainline ref.
    async fn threat_model(&self) -> Option<crate::threat_model::KernelThreatModel> {
        match self.reference {
            Some(kernel) => {
                crate::threat_model::KernelThreatModel::load_from_ref(
                    &kernel.path,
                    &crate::threat_model::MainlineRef {
                        git_ref: kernel.revision.clone(),
                        commit: kernel.commit.clone(),
                    },
                )
                .await
            }
            None => crate::threat_model::KernelThreatModel::load(self.repo).await,
        }
    }
}

/// Selects the code notes for a review and renders their prompt block.
/// Notes are an aid, not a requirement: any failure is logged and the
/// review proceeds without them.
async fn select_code_notes(
    kernel: &KernelTree<'_>,
    layout: crate::kernel_paths::TreeLayout<'_>,
    prompts_dir: &std::path::Path,
    diff: &str,
    scope: CodeNotesScope,
) -> String {
    let (repo, baseline) = (kernel.repo, kernel.commit);
    let sets = crate::notes::select::load_sets(prompts_dir);
    if sets.is_empty() {
        return String::new();
    }
    // A driver builds against its kernel reference; facts from a set newer
    // than that kernel may not hold for it, so it gets none (D5 of
    // designs/DESIGN_KERNEL_PATH_MAP.md). An in-tree kernel keeps upstream's
    // fallback to the oldest set.
    let when_newer = if layout.is_out_of_tree() {
        crate::notes::select::WhenEverySetIsNewer::NoNotes
    } else {
        crate::notes::select::WhenEverySetIsNewer::Oldest
    };
    let set = match crate::notes::select::choose_set(repo, &sets, baseline, when_newer).await {
        Ok(Some(set)) => set,
        Ok(None) => {
            if layout.is_out_of_tree() {
                tracing::warn!(
                    "code notes off: no code-notes set is an ancestor of the kernel reference \
                     at {baseline}; every set describes a newer kernel"
                );
            }
            return String::new();
        }
        Err(err) => {
            tracing::warn!("code notes skipped: {err:#}");
            return String::new();
        }
    };
    let files = crate::baseline::extract_files_from_diff(diff);
    let specific = crate::notes::select::diff_identifiers(diff);
    let identifiers = match scope {
        CodeNotesScope::Unit => None,
        CodeNotesScope::Touched => Some(&specific),
    };
    // File notes are keyed by the kernel's paths, which a driver's patch
    // does not touch, so an out-of-tree review takes symbol notes alone. A
    // path map does not change that: a file unit's facts are about the
    // kernel's own copy of the file, which the driver's copy is not.
    let mut notes = if !layout.is_out_of_tree() {
        crate::notes::select::select_notes(set, &files, identifiers)
    } else {
        Vec::new()
    };
    let symbol_notes = crate::notes::select::select_symbol_notes(set, &specific, &notes);
    notes.extend(symbol_notes);
    tracing::debug!(
        "code notes: set {} for {} touched file(s): {:?}",
        set.manifest.set,
        files.len(),
        notes
            .iter()
            .map(|n| format!("{} ({:?})", n.unit, n.reason))
            .collect::<Vec<_>>()
    );
    crate::notes::select::render_block(set, &notes)
}

/// Selects the maintainer notes that apply to a patch, by the files and
/// identifiers its diff touches, and renders their prompt block. Path
/// patterns see the paths `layout` gives: a kernel's own, or a driver's
/// translated to mainline's, and none for a driver without a map. Notes
/// for every patch (`*`) and symbol patterns are unaffected.
fn select_maintainer_notes(
    prompts_dir: &std::path::Path,
    diff: &str,
    layout: crate::kernel_paths::TreeLayout<'_>,
) -> (String, Vec<crate::notes::maintainer_notes::AppliedNote>) {
    use crate::notes::maintainer_notes::{
        AppliedNote, diff_identifiers_all, load_maintainer_notes, render_maintainer_notes,
    };
    let notes = load_maintainer_notes(prompts_dir);
    if notes.is_empty() {
        return (String::new(), Vec::new());
    }
    let origins = layout.note_path_origins(&crate::baseline::extract_files_from_diff(diff));
    let files: Vec<String> = origins.iter().map(|(path, _)| path.clone()).collect();
    let origin_of = |path: &str| {
        origins
            .iter()
            .find(|(seen, _)| seen == path)
            .map(|(_, origin)| origin.clone())
    };
    let identifiers = diff_identifiers_all(diff);
    let (selected, applied): (Vec<_>, Vec<_>) = notes
        .iter()
        .filter_map(|note| {
            let why = note.match_reason(&files, &identifiers)?;
            Some((note, AppliedNote::new(note, &why, origin_of)))
        })
        .unzip();
    tracing::debug!(
        "maintainer notes: {} of {} apply: {:?}",
        selected.len(),
        notes.len(),
        applied
    );
    (render_maintainer_notes(&selected), applied)
}

#[derive(Clone, Debug)]
pub struct WorkerConfig {
    pub project: ProjectId,
    pub max_input_tokens: usize,
    pub max_interactions: usize,
    pub temperature: f32,
    pub custom_prompt: Option<String>,
    pub series_range: Option<String>,
    pub baseline_sha: Option<String>,
    pub stages: Option<Vec<String>>,
    pub cheap: bool,
    pub skip_report: bool,
    pub report_preexisting: bool,
    /// Whether to look for related pre-existing bugs to report.
    pub related_preexisting: crate::related_preexisting::RelatedPreexistingMode,
    pub effort: Option<crate::ai::EffortMode>,
    /// Whether to load code notes into the review.
    pub use_code_notes: bool,
    /// How much of each selected unit note the review gets.
    pub code_notes_scope: CodeNotesScope,
    /// Where an out-of-tree driver's paths live in mainline, for picking
    /// maintainer notes (`[git.kernel_paths]`).
    pub kernel_paths: crate::kernel_paths::KernelPathMap,
    /// Whether the review reports a bug fix's missing `Fixes:` trailer.
    pub missing_fixes_trailer: crate::settings::MissingFixesTrailer,
}

#[derive(Debug, Clone)]
pub enum WorkerProgressEvent {
    PreScreenStarted,
    PlanningStarted,
    ReviewStarted {
        planned_stages: Vec<String>,
    },
    StageStarted {
        stage: String,
    },
    /// A stage finished. `cut_short` is set when the review ran out of time
    /// while it gathered evidence, so its output covers less than a full run.
    StageFinished {
        stage: String,
        cut_short: bool,
    },
    StageTurn {
        stage: String,
        turn: usize,
        max_turns: usize,
    },
    /// A stage started running tools, or finished (empty `tools`).
    ///
    /// Splits a turn's elapsed time into waiting on the model versus running
    /// git, which are indistinguishable from outside without this.
    StageTools {
        stage: String,
        tools: Vec<String>,
        turn: usize,
        max_turns: usize,
    },
    /// A stage is backing off after the provider asked us to slow down.
    /// `retry_in_seconds` is `None` once the wait is over.
    StageBackoff {
        stage: String,
        retry_in_seconds: Option<u64>,
        turn: usize,
        max_turns: usize,
    },
    /// A stage stopped without finishing.
    ///
    /// The counterpart to [`WorkerProgressEvent::StageFinished`], which is only
    /// reached on the success path. Without this, a stage that failed kept its
    /// last reported turn on display -- claiming to still be running -- for as
    /// long as the rest of the review took.
    StageFailed {
        stage: String,
        reason: String,
        cause: StageStopCause,
    },
    /// One message joining the conversation log, streamed so a running review
    /// can be read before it finishes. `stage` is `None` only for the system
    /// message the log opens with, which belongs to no stage.
    ///
    /// Carries the message itself rather than a flattened rendering of it. The
    /// finished log stores `AiMessage`s, so sharing the type is what keeps the
    /// live view and the finished view from drifting apart -- they drifted
    /// before precisely because nothing tied the two shapes together.
    LogEntry {
        stage: Option<String>,
        message: AiMessage,
    },
}

/// The copy of a message that is streamed to the live log.
///
/// The message the finished log will hold, changed only as the finished log
/// changes it: thought signatures are dropped, as
/// [`crate::ai::scrub_thought_signatures`] drops them from the stored history,
/// because they are opaque provider state, not conversation. Nothing else is
/// reshaped for a reader. The page redraws a running review's log as the
/// finished one when the review ends, and any difference between the two
/// copies would show as every changed block changing shape under the reader;
/// a display transform belongs in the page's one renderer, where both logs get
/// it. Content is carried whole for the same reason, and costs little: the
/// daemon proxies every request, so the same tool result already crosses the
/// pipe as part of the history.
pub(crate) fn live_log_message(msg: &AiMessage) -> AiMessage {
    AiMessage {
        role: msg.role.clone(),
        content: msg.content.clone(),
        thought: msg.thought.clone(),
        thought_signature: None,
        tool_calls: msg.tool_calls.as_ref().map(|calls| {
            calls
                .iter()
                .map(|c| {
                    // Scrubbed through the arguments too, as the finished log's
                    // scrub walks the whole history.
                    let mut arguments = c.arguments.clone();
                    crate::ai::scrub_thought_signatures(&mut arguments);
                    crate::ai::ToolCall {
                        id: c.id.clone(),
                        function_name: c.function_name.clone(),
                        arguments,
                        thought_signature: None,
                        unparsed_arguments: None,
                    }
                })
                .collect()
        }),
        tool_call_id: msg.tool_call_id.clone(),
    }
}

/// The progress event the worker reports for a workflow event, if any.
///
/// Kept apart from the callback so the mapping can be tested on its own: it is
/// the hop that carries a stopped stage's cause from the engine to the worker's
/// caller, and an engine test can only drive it with the causes the engine
/// produces today.
fn worker_progress_event(
    project: ProjectId,
    skip_report: bool,
    planned: &std::sync::Mutex<Option<Vec<String>>>,
    event: WorkflowEvent,
) -> Option<WorkerProgressEvent> {
    let counted = |stage_name: &str| crate::workflows::is_counted_stage(project, stage_name);
    match event {
        WorkflowEvent::StageStarted { stage_name } => match stage_name {
            "pre-screen" => Some(WorkerProgressEvent::PreScreenStarted),
            "planning" => Some(WorkerProgressEvent::PlanningStarted),
            _ if counted(stage_name) => Some(WorkerProgressEvent::StageStarted {
                stage: stage_name.to_string(),
            }),
            _ => None,
        },
        WorkflowEvent::ParallelResolved { stage_names } => {
            let mut guard = planned.lock().ok()?;
            if let Some(ref mut existing) = *guard {
                let next = crate::workflows::refine_planned_stages_with_post_verification(
                    existing,
                    &stage_names,
                );
                let changed = next != *existing;
                *existing = next.clone();
                changed.then_some(WorkerProgressEvent::ReviewStarted {
                    planned_stages: next,
                })
            } else {
                let mut initial = crate::workflows::planned_stages_from(project, &stage_names);
                if initial.is_empty() && matches!(project, ProjectId::Sashiko) && !skip_report {
                    initial.push("summary".to_string());
                }
                if skip_report {
                    initial.retain(|s| s != "report" && s != "summary");
                }
                *guard = Some(initial.clone());
                // Downstream handlers (AiReviewPlanReady in main.rs,
                // ReviewStarted in local_review.rs) only update planned_stages
                // (the progress bar denominator) without resetting
                // completed_stages or active_stages.
                (!initial.is_empty()).then_some(WorkerProgressEvent::ReviewStarted {
                    planned_stages: initial,
                })
            }
        }
        WorkflowEvent::StageFinished {
            stage_name,
            cut_short,
            ..
        } if counted(stage_name) => Some(WorkerProgressEvent::StageFinished {
            stage: stage_name.to_string(),
            cut_short,
        }),
        WorkflowEvent::StageSkipped { stage_name } => {
            // Remove skipped consolidation/summary stages from planned_stages
            // so the progress bar denominator matches the stages that run.
            let mut guard = planned.lock().ok()?;
            let existing = guard.as_mut()?;
            let len_before = existing.len();
            existing.retain(|s| s != stage_name);
            (existing.len() != len_before).then(|| WorkerProgressEvent::ReviewStarted {
                planned_stages: existing.clone(),
            })
        }
        WorkflowEvent::StageTurn {
            stage_name,
            turn,
            max_turns,
        } if counted(stage_name) => Some(WorkerProgressEvent::StageTurn {
            stage: stage_name.to_string(),
            turn,
            max_turns,
        }),
        WorkflowEvent::StageTools {
            stage_name,
            tools,
            turn,
            max_turns,
        } if counted(stage_name) => Some(WorkerProgressEvent::StageTools {
            stage: stage_name.to_string(),
            tools,
            turn,
            max_turns,
        }),
        WorkflowEvent::StageBackoff {
            stage_name,
            retry_in_seconds,
            turn,
            max_turns,
        } if counted(stage_name) => Some(WorkerProgressEvent::StageBackoff {
            stage: stage_name.to_string(),
            retry_in_seconds,
            turn,
            max_turns,
        }),
        WorkflowEvent::StageFailed {
            stage_name,
            reason,
            cause,
        } if counted(stage_name) => Some(WorkerProgressEvent::StageFailed {
            stage: stage_name.to_string(),
            reason,
            cause,
        }),
        // Every stage, not only the counted ones. The finished log holds the
        // pre-screen, planning and consolidation conversations too; the
        // counted-stage gate above is about which stages count on the progress
        // bar, and applying it here would make the live log a subset of the
        // finished one.
        WorkflowEvent::StageMessage {
            stage_name,
            message,
        } => Some(WorkerProgressEvent::LogEntry {
            stage: Some(stage_name.to_string()),
            message: live_log_message(&message),
        }),
        _ => None,
    }
}

/// The `stage_failures` array of the worker's output, which the caller stores
/// as `reviews.stage_failures`.
///
/// Built from [`StageFailureRecord`], the shape the daemon writes for an
/// attempt that ended without a review, so both writers agree. The patch is
/// left unset: one workflow run reviews one patch, and the caller that
/// gathers the runs of a series marks each entry with its patch.
fn stage_failures_json(failures: &[StageFailure]) -> Vec<StageFailureRecord> {
    failures
        .iter()
        .map(|f| StageFailureRecord {
            stage: f.stage_name.to_string(),
            reason: f.reason.clone(),
            cause: f.cause,
            patch_index: None,
        })
        .collect()
}

pub struct WorkerResult {
    pub output: Option<Value>,
    pub error: Option<String>,
    pub input_context: String,
    /// The review's conversation in the shape a stored log keeps: the
    /// system prompt, which belongs to no stage, then each stage's messages
    /// marked with their stage.
    pub history: Vec<ReviewLogEntry>,
    pub history_before_pruning: Vec<ReviewLogEntry>,
    pub history_after_pruning: Vec<ReviewLogEntry>,
    pub tokens_in: u32,
    pub tokens_out: u32,
    pub tokens_cached: u32,
}

pub struct PromptRegistry {
    pub base_dir: PathBuf,
}

impl PromptRegistry {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }
}

pub struct Worker {
    project: ProjectId,
    provider: Arc<dyn AiProvider>,
    tools: Arc<ToolBox>,
    prompts: PromptRegistry,
    global_history: Vec<ReviewLogEntry>,
    max_interactions: usize,
    temperature: f32,
    series_range: Option<String>,
    baseline_sha: Option<String>,
    context_tag: Option<String>,
    stages: Option<Vec<String>>,
    cheap: bool,
    custom_prompt: Option<String>,
    skip_report: bool,
    report_preexisting: bool,
    related_preexisting: crate::related_preexisting::RelatedPreexistingMode,
    effort: Option<crate::ai::EffortMode>,
    use_code_notes: bool,
    code_notes_scope: CodeNotesScope,
    kernel_paths: crate::kernel_paths::KernelPathMap,
    missing_fixes_trailer: crate::settings::MissingFixesTrailer,
    /// Set when the daemon says the review reached its deadline. `None`
    /// unless the daemon spawned this worker.
    wind_down: Option<Arc<crate::ai::WindDownSignal>>,
}

impl Worker {
    pub fn new(
        provider: Arc<dyn AiProvider>,
        tools: Arc<ToolBox>,
        prompts: PromptRegistry,
        config: WorkerConfig,
    ) -> Self {
        Self {
            project: config.project,
            provider,
            tools,
            prompts,
            global_history: Vec::new(),
            max_interactions: config.max_interactions,
            temperature: config.temperature,
            series_range: config.series_range,
            baseline_sha: config.baseline_sha,
            context_tag: None,
            stages: config.stages,
            cheap: config.cheap,
            custom_prompt: config.custom_prompt,
            skip_report: config.skip_report,
            report_preexisting: config.report_preexisting,
            related_preexisting: config.related_preexisting,
            effort: config.effort,
            use_code_notes: config.use_code_notes,
            code_notes_scope: config.code_notes_scope,
            kernel_paths: config.kernel_paths,
            missing_fixes_trailer: config.missing_fixes_trailer,
            wind_down: None,
        }
    }

    /// Lets the review's deadline wind this worker's review down.
    ///
    /// Only a daemon-spawned worker has a daemon on stdin to send the
    /// wind-down, so only it passes the signal its stdin reader sets.
    pub fn with_wind_down(mut self, signal: Arc<crate::ai::WindDownSignal>) -> Self {
        self.wind_down = Some(signal);
        self
    }

    pub async fn run(
        &mut self,
        patchset: Value,
        progress: Option<&(dyn Fn(WorkerProgressEvent) + Send + Sync)>,
    ) -> Result<WorkerResult> {
        let mut target_commit_diff = String::new();
        let mut target_commit_diff_only = String::new();

        let ps_id = patchset["id"]
            .as_i64()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let p_id = patchset["patch_index"]
            .as_i64()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "multi".to_string());
        self.context_tag = Some(format!("[ps:{} p:{}] ", ps_id, p_id));

        let baseline_sha = self
            .baseline_sha
            .clone()
            .or_else(|| {
                patchset
                    .get("baseline")
                    .and_then(|b| b.as_str())
                    .map(|s| s.to_string())
            })
            .or_else(|| {
                self.series_range.as_ref().and_then(|range| {
                    let parts: Vec<&str> = range.split("..").collect();
                    if !parts.is_empty() && !parts[0].is_empty() {
                        Some(parts[0].to_string())
                    } else {
                        None
                    }
                })
            })
            .unwrap_or_else(|| "unknown".to_string());

        let mut target_commit_sha = "unknown".to_string();
        if let Some(patches) = patchset["patches"].as_array() {
            if let Some(idx) = patchset["patch_index"].as_i64()
                && let Some(p) = patches.iter().find(|p| p["index"].as_i64() == Some(idx))
                && let Some(sha) = p["commit_id"].as_str()
            {
                target_commit_sha = sha.to_string();
            }
            if target_commit_sha == "unknown"
                && !patches.is_empty()
                && let Some(sha) = patches[0]["commit_id"].as_str()
            {
                target_commit_sha = sha.to_string();
            }
        }
        if target_commit_sha == "unknown"
            && let Some(vhead) = self.tools.get_virtual_head()
        {
            target_commit_sha = vhead;
        }

        let mut prior_version_context: Option<crate::prior_context::PriorVersionContext> = None;

        if let Some(patches) = patchset["patches"].as_array() {
            let target_patches: Vec<&Value> = if let Some(idx) = patchset["patch_index"].as_i64() {
                let filtered: Vec<&Value> = patches
                    .iter()
                    .filter(|p| p["index"].as_i64() == Some(idx))
                    .collect();
                if filtered.is_empty() {
                    patches.iter().collect()
                } else {
                    filtered
                }
            } else {
                patches.iter().collect()
            };

            if let Some(first) = target_patches.first()
                && let Some(raw_ctx) = first.get("prior_version_context")
                && !raw_ctx.is_null()
            {
                match serde_json::from_value(raw_ctx.clone()) {
                    Ok(parsed) => prior_version_context = Some(parsed),
                    Err(err) => {
                        tracing::warn!("Failed to deserialize prior_version_context: {err}");
                    }
                }
            }

            for p in target_patches {
                let diff_body = p["diff"].as_str().unwrap_or("");
                let changelog_opt = crate::patch::extract_changelog_from_body(diff_body);

                if let Some(show) = p["git_show"].as_str() {
                    if let Some(ref changelog) = changelog_opt {
                        let enriched_show =
                            crate::patch::inject_changelog_into_git_show(show, changelog);
                        target_commit_diff.push_str(&enriched_show);
                    } else {
                        target_commit_diff.push_str(show);
                    }
                    target_commit_diff.push('\n');
                } else {
                    target_commit_diff.push_str(diff_body);
                    target_commit_diff.push('\n');
                }

                if let Some(diff) = p["diff"].as_str() {
                    target_commit_diff_only.push_str(diff);
                    target_commit_diff_only.push('\n');
                }
            }
        }

        let worktree_path = self.tools.get_worktree_path();
        let (prefetched_context, prefetch_failed) = match crate::worker::prefetch::prefetch_context(
            worktree_path,
            &target_commit_sha,
            &target_commit_diff,
        )
        .await
        {
            Ok(context) => (context, false),
            Err(error) => {
                tracing::warn!(
                    target_commit = %target_commit_sha,
                    %error,
                    "Source prefetch failed; review must retrieve context with Git tools"
                );
                (String::new(), true)
            }
        };

        let follow_up_series_context = match self.project {
            ProjectId::Linux
            | ProjectId::Gcc
            | ProjectId::Qemu
            | ProjectId::Zephyr
            | ProjectId::E2fsprogs
            | ProjectId::Llvm
            | ProjectId::BinutilsGdb => build_follow_up_series_context(
                self.series_range.as_deref(),
                &patchset,
                &target_commit_sha,
            ),
            ProjectId::Sashiko => build_sashiko_series_context(
                self.series_range.as_deref(),
                &patchset,
                &target_commit_sha,
            ),
        };

        let kernel_tree =
            KernelTree::for_review(worktree_path, &baseline_sha, self.tools.references());
        let layout = crate::kernel_paths::TreeLayout::of(
            &self.kernel_paths,
            !kernel_tree.is_reviewed_tree(),
        );
        let code_notes = if self.use_code_notes {
            select_code_notes(
                &kernel_tree,
                layout,
                &self.prompts.base_dir,
                &target_commit_diff_only,
                self.code_notes_scope,
            )
            .await
        } else {
            String::new()
        };
        let (maintainer_notes, maintainer_note_reasons) =
            select_maintainer_notes(&self.prompts.base_dir, &target_commit_diff_only, layout);
        let kernel_threat_model = if self.project == ProjectId::Linux {
            kernel_tree.threat_model().await
        } else {
            None
        };
        let fixes_analysis = crate::worker::fixes_check::analyze_fixes_for_commit(
            self.project,
            worktree_path,
            &baseline_sha,
            &target_commit_sha,
            self.series_range.as_deref(),
            &target_commit_diff,
            &target_commit_diff_only,
        )
        .await;

        let references = self.tools.references().to_vec();
        let tree_index = crate::tree_index::TreeIndex::build_for_patch(
            worktree_path.to_path_buf(),
            target_commit_sha.clone(),
            series_tip(self.series_range.as_deref()).map(str::to_string),
            references.clone(),
        )
        .await;

        let mut state = LinuxPatchReviewState {
            ps_id,
            p_id,
            target_commit_sha,
            baseline_sha,
            target_commit_diff,
            target_commit_diff_only,
            prefetched_context,
            prefetch_failed,
            series_range: self.series_range.clone(),
            follow_up_series_context,
            cover_letter: payload_cover_letter(&patchset),
            prior_reviews: payload_prior_review_context(&patchset),
            worktree_path: Some(self.tools.get_worktree_path().to_path_buf()),
            references,
            tree_index,
            selected_guides: Vec::new(),
            manual_stages: self.stages.clone(),
            cheap_mode: self.cheap,
            custom_prompt: self.custom_prompt.clone(),
            code_notes,
            maintainer_notes,
            maintainer_note_reasons,
            kernel_threat_model,
            planned_stages: Vec::new(),
            effort: self.effort,
            planned_efforts: std::collections::BTreeMap::new(),
            skip_report: self.skip_report,
            report_preexisting: self.report_preexisting,
            related_preexisting: self.related_preexisting,
            missing_fixes_trailer: self.missing_fixes_trailer,
            known_disclosures: serde_json::from_value(patchset["known_disclosures"].clone())
                .unwrap_or_default(),
            candidate_bugs: serde_json::from_value(patchset["candidate_bugs"].clone())
                .unwrap_or_default(),
            related_preexisting_selected: Vec::new(),
            related_preexisting_dismissed: Vec::new(),
            related_preexisting_reported: Vec::new(),
            project: self.project.as_str().to_string(),
            prior_version_context,
            prior_resolutions: Vec::new(),
            all_concerns: Vec::new(),
            all_dismissed_concerns: Vec::new(),
            deduplicated_clusters: Vec::new(),
            verification_findings: Vec::new(),
            verification_dismissed: Vec::new(),
            post_verification_findings: Vec::new(),
            post_verification_dismissed: Vec::new(),
            deduplicated_dismissed_concerns: Vec::new(),
            inconclusive_concerns: Vec::new(),
            concerns: Vec::new(),
            findings: Vec::new(),
            summary: String::new(),
            review_inline: String::new(),
            fixes: String::new(),
            fixes_analysis,
        };

        if self.global_history.is_empty() {
            let sys_template = match self.project {
                ProjectId::Linux => linux_system_prompt_with(true, true),
                ProjectId::Sashiko => sashiko_system_prompt_with(true, true),
                ProjectId::Gcc => gcc_system_prompt(true),
                ProjectId::Qemu => qemu_system_prompt(true),
                ProjectId::Zephyr => zephyr_system_prompt(true),
                ProjectId::E2fsprogs => e2fsprogs_system_prompt(true),
                ProjectId::Llvm => llvm_system_prompt(true),
                ProjectId::BinutilsGdb => binutils_gdb_system_prompt(true),
            };
            let rendered_sys = sys_template.render_for_log(&state);
            let system = AiMessage {
                role: crate::ai::AiRole::System,
                content: Some(rendered_sys),
                thought: None,
                thought_signature: None,
                tool_calls: None,
                tool_call_id: None,
            };
            // The finished log opens with this message, so the live one does
            // too. It belongs to no stage.
            if let Some(progress_cb) = progress {
                progress_cb(WorkerProgressEvent::LogEntry {
                    stage: None,
                    message: live_log_message(&system),
                });
            }
            self.global_history.push(ReviewLogEntry::new(None, system));
        }

        let workflow = match self.project {
            ProjectId::Linux => build_linux_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
            ProjectId::Sashiko => build_sashiko_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
            ProjectId::Gcc => build_gcc_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
            ProjectId::Qemu => build_qemu_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
            ProjectId::Zephyr => build_zephyr_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
            ProjectId::E2fsprogs => build_e2fsprogs_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
            ProjectId::Llvm => build_llvm_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
            ProjectId::BinutilsGdb => build_binutils_gdb_patch_review_workflow_with_effort(
                self.max_interactions,
                self.temperature,
                self.effort,
            ),
        };
        let env = WorkflowEnv {
            provider: self.provider.clone(),
            tools: self.tools.clone(),
            base_dir: &self.prompts.base_dir,
            context_tag: self.context_tag.clone(),
            wind_down: self.wind_down.clone(),
        };

        let project = self.project;
        let skip_report = self.skip_report;
        let current_planned = std::sync::Mutex::new(None::<Vec<String>>);
        let event_cb = move |event: WorkflowEvent| {
            if let Some(progress_cb) = progress
                && let Some(event) =
                    worker_progress_event(project, skip_report, &current_planned, event)
            {
                progress_cb(event);
            }
        };

        let history_offset = self.global_history.len();
        let outcome = WorkflowEngine::execute(&workflow, &env, &mut state, Some(&event_cb)).await?;
        self.global_history.extend(outcome.history.clone());

        if state.worktree_path.is_some() {
            state = tokio::task::spawn_blocking(move || {
                state.resolve_locations();
                state
            })
            .await
            .map_err(|e| anyhow::anyhow!("spawn_blocking failed for location resolution: {}", e))?;
        }

        crate::workflows::review_map::enrich_prior_resolutions(&mut state);
        let review_map = crate::workflows::review_map::build_review_map(
            self.project,
            &state,
            &outcome.stage_runs,
            history_offset,
        );

        let concerns_count = state.all_concerns.len();
        let dismissed_concerns = if !state.deduplicated_dismissed_concerns.is_empty() {
            state.deduplicated_dismissed_concerns.clone()
        } else {
            state.all_dismissed_concerns.clone()
        };
        let dismissed_concerns_count = dismissed_concerns.len();
        let review_inline = if state.review_inline.is_empty() && !self.skip_report {
            "No issues found.".to_string()
        } else {
            state.review_inline
        };

        // Stages that did not complete while their siblings did, and stages
        // the deadline cut short, so the caller can report which parts of the
        // review are missing instead of presenting partial coverage as full.
        // A batch where every stage failed never gets here: the engine turns
        // that into an error.
        let stage_failures = stage_failures_json(&outcome.stage_failures);

        if !stage_failures.is_empty() {
            tracing::warn!(
                "{} review stages did not complete: {:?}",
                stage_failures.len(),
                outcome
                    .stage_failures
                    .iter()
                    .map(|f| f.stage_name)
                    .collect::<Vec<_>>()
            );
        }

        let final_output = json!({
            "summary": state.summary,
            "findings": state.findings,
            "dismissed_concerns": dismissed_concerns,
            "concerns": state.concerns,
            "related_preexisting": state.related_preexisting_reported,
            "related_preexisting_dismissed": state.related_preexisting_dismissed,
            "prior_resolutions": state.prior_resolutions,
            "review_inline": review_inline,
            "fixes": state.fixes,
            "concerns_count": concerns_count,
            "stage_failures": stage_failures,
            "dismissed_concerns_count": dismissed_concerns_count,
            "review_map": review_map,
        });

        Ok(WorkerResult {
            output: Some(final_output),
            error: None,
            input_context: "Multi-stage execution completed".to_string(),
            history: self.global_history.clone(),
            history_before_pruning: self.global_history.clone(),
            history_after_pruning: self.global_history.clone(),
            tokens_in: outcome.tokens_in,
            tokens_out: outcome.tokens_out,
            tokens_cached: outcome.tokens_cached,
        })
    }
}

pub fn calculate_series_range(
    patches: &[PatchInput],
    patches_to_review: &[PatchInput],
    patch_shas: &std::collections::HashMap<i64, String>,
    baseline_sha: &str,
) -> Option<String> {
    if patches.is_empty() {
        return None;
    }

    let max_patch_index = patches.iter().map(|p| p.index).max().unwrap_or(0);
    let is_last_patch_review =
        patches_to_review.len() == 1 && patches_to_review[0].index == max_patch_index;

    if is_last_patch_review {
        None
    } else {
        patches
            .iter()
            .map(|p| p.index)
            .max()
            .and_then(|max_idx| {
                patches
                    .iter()
                    .find(|p| p.index == max_idx)
                    .and_then(|p| p.commit_id.clone())
                    .or_else(|| patch_shas.get(&max_idx).cloned())
            })
            .map(|end_sha| format!("{}..{}", baseline_sha, end_sha))
    }
}

/// The last commit of a range [`calculate_series_range`] built; `None`
/// without a range or when its tip is empty. Every reader of the tip goes
/// through here so that they all follow the range's format.
pub fn series_tip(series_range: Option<&str>) -> Option<&str> {
    series_range?
        .split("..")
        .nth(1)
        .filter(|tip| !tip.is_empty())
}

/// Reads the cover letter a review payload carries. A missing or null key is
/// no cover letter. A value that does not parse is logged and dropped, so the
/// review runs as it would have without one rather than failing over context
/// the stages can do without.
pub(crate) fn payload_cover_letter(patchset: &Value) -> Option<crate::cover_letter::CoverLetter> {
    let value = patchset.get("cover_letter").filter(|v| !v.is_null())?;
    serde_json::from_value(value.clone())
        .inspect_err(|e| tracing::warn!("Ignoring a malformed cover letter in the payload: {e}"))
        .ok()
}

/// Reads the earlier revisions' findings a review payload carries. A missing
/// or null key is none. A value that does not parse is logged and dropped,
/// so the review runs as it would have without them rather than failing
/// over context that only the `prior-links` stage reads.
fn payload_prior_revisions(patchset: &Value) -> Vec<crate::prior_revisions::PriorRevision> {
    let Some(value) = patchset.get("prior_revisions").filter(|v| !v.is_null()) else {
        return Vec::new();
    };
    serde_json::from_value(value.clone())
        .inspect_err(|e| {
            tracing::warn!("Ignoring malformed earlier revisions' findings in the payload: {e}")
        })
        .unwrap_or_default()
}

/// The block of earlier findings for the patch a review payload names by
/// `patch_index`, or `None` when the payload has no earlier findings or
/// names no patch it carries: the block is about one patch, so a payload
/// that reviews no single patch has nothing to compare them with.
fn payload_prior_review_context(
    patchset: &Value,
) -> Option<crate::prior_revisions::PriorReviewContext> {
    let revisions = payload_prior_revisions(patchset);
    if revisions.is_empty() {
        return None;
    }
    let index = patchset["patch_index"].as_i64()?;
    let patch = patchset["patches"]
        .as_array()?
        .iter()
        .find(|patch| patch["index"].as_i64() == Some(index))?;
    let target = crate::prior_revisions::PriorReviewTarget {
        index,
        subject: patch["subject"].as_str().unwrap_or_default(),
        diff: patch["diff"].as_str().unwrap_or_default(),
    };
    crate::prior_revisions::build_prior_review_context(&revisions, target)
}

pub fn build_follow_up_series_context(
    series_range: Option<&str>,
    patchset: &Value,
    target_commit_sha: &str,
) -> Option<String> {
    let end_sha = series_tip(series_range)?;

    let current_idx = patchset["patch_index"].as_i64().unwrap_or(1);
    let patches = patchset["patches"].as_array()?;
    let total_patches = patches.len();

    let current_subject = patches
        .iter()
        .find(|p| p["index"].as_i64() == Some(current_idx))
        .and_then(|p| p["subject"].as_str())
        .unwrap_or("unknown");

    let mut follow_ups = Vec::new();
    for p in patches {
        let idx = p["index"].as_i64().unwrap_or(0);
        if idx > current_idx {
            let subj = p["subject"].as_str().unwrap_or("");
            let commit_id = p["commit_id"].as_str();
            follow_ups.push((idx, commit_id, subj));
        }
    }

    if follow_ups.is_empty() {
        return None;
    }

    follow_ups.sort_by_key(|(idx, _, _)| *idx);

    let mut block = String::new();
    block.push_str("\n\n=== Follow-Up Patches in Series ===\n");
    block.push_str(&format!(
        "Current Patch Under Review: [Patch {} of {}] - {}\n",
        current_idx, total_patches, current_subject
    ));
    block.push_str(&format!("Series End Commit (Final State): {}\n\n", end_sha));
    block.push_str("Subsequent patches in this series:\n");

    for (idx, commit_id, subj) in follow_ups {
        if let Some(sha) = commit_id {
            block.push_str(&format!(
                "- [Patch {} of {}] (commit {}): {}\n",
                idx, total_patches, sha, subj
            ));
        } else {
            block.push_str(&format!(
                "- [Patch {} of {}]: {}\n",
                idx, total_patches, subj
            ));
        }
    }

    let diff_directive = if target_commit_sha != "unknown" && !target_commit_sha.is_empty() {
        format!(
            "Use tools (e.g., git_diff with base_revision=\"{}\", target_revision=\"{}\", or git_read_files with revision=\"{}\") to inspect the final code state at the end of the series.",
            target_commit_sha, end_sha, end_sha
        )
    } else {
        format!(
            "Use tools (e.g., git_diff with target_revision=\"{}\", or git_read_files with revision=\"{}\") to inspect the final code state at the end of the series.",
            end_sha, end_sha
        )
    };

    block.push_str("\nSERIES VERIFICATION DIRECTIVE:\n");
    block.push_str(&format!(
        "Verify if any candidate concern raised against this patch is fixed, refactored, or resolved in the subsequent patches listed above. {} If a concern is resolved by follow-up patches in this series, discard it as a false positive.\n",
        diff_directive
    ));
    block.push_str("===================================\n");

    Some(block)
}

pub fn build_sashiko_series_context(
    series_range: Option<&str>,
    patchset: &Value,
    target_commit_sha: &str,
) -> Option<String> {
    let patches = patchset["patches"].as_array()?;
    let total_patches = patches.len();
    if total_patches <= 1 {
        return None;
    }

    let current_idx = patchset["patch_index"].as_i64().unwrap_or(1);
    let current_subject = patches
        .iter()
        .find(|p| p["index"].as_i64() == Some(current_idx))
        .and_then(|p| p["subject"].as_str())
        .unwrap_or("unknown");

    let mut preceding = Vec::new();
    let mut follow_ups = Vec::new();
    for p in patches {
        let idx = p["index"].as_i64().unwrap_or(0);
        let subj = p["subject"].as_str().unwrap_or("");
        let commit_id = p["commit_id"].as_str();
        if idx > 0 && idx < current_idx {
            preceding.push((idx, commit_id, subj));
        } else if idx > current_idx {
            follow_ups.push((idx, commit_id, subj));
        }
    }

    if preceding.is_empty() && follow_ups.is_empty() {
        return None;
    }

    preceding.sort_by_key(|(idx, _, _)| *idx);
    follow_ups.sort_by_key(|(idx, _, _)| *idx);

    let end_sha = series_tip(series_range)
        .or_else(|| {
            patches
                .iter()
                .max_by_key(|p| p["index"].as_i64().unwrap_or(0))
                .and_then(|p| p["commit_id"].as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(target_commit_sha);

    let mut block = String::new();
    block.push_str("\n\n=== Patch Series Context ===\n");
    block.push_str(&format!(
        "Current Patch Under Review: [Patch {} of {}] - {}\n",
        current_idx, total_patches, current_subject
    ));
    if !end_sha.is_empty() && end_sha != "unknown" {
        block.push_str(&format!("Series End Commit (Final State): {}\n", end_sha));
    }

    if !preceding.is_empty() {
        block.push_str(
            "\nPreceding patches in this series (already applied in HEAD / current revision):\n",
        );
        for (idx, commit_id, subj) in &preceding {
            if let Some(sha) = commit_id {
                block.push_str(&format!(
                    "- [Patch {} of {}] (commit {}): {}\n",
                    idx, total_patches, sha, subj
                ));
            } else {
                block.push_str(&format!(
                    "- [Patch {} of {}]: {}\n",
                    idx, total_patches, subj
                ));
            }
        }
    }

    if !follow_ups.is_empty() {
        block.push_str("\nSubsequent patches in this series:\n");
        for (idx, commit_id, subj) in &follow_ups {
            if let Some(sha) = commit_id {
                block.push_str(&format!(
                    "- [Patch {} of {}] (commit {}): {}\n",
                    idx, total_patches, sha, subj
                ));
            } else {
                block.push_str(&format!(
                    "- [Patch {} of {}]: {}\n",
                    idx, total_patches, subj
                ));
            }
        }
    }

    let end_ref = if !end_sha.is_empty() && end_sha != "unknown" {
        end_sha
    } else {
        "HEAD"
    };

    block.push_str("\nSERIES VERIFICATION DIRECTIVE:\n");
    block.push_str(&format!(
        "1. If this patch introduces foundational types, helpers, schema changes, or configuration fields whose callers, endpoints, or CLI flags are wired up in subsequent patches of this series, or if a candidate concern is fixed or refactored by the end of the series, inspect the final code state at revision \"{}\" (e.g., using git_read_files with revision=\"{}\" or git_diff with target_revision=\"{}\") and discard the concern as a false positive.\n",
        end_ref, end_ref, end_ref
    ));
    block.push_str(&format!(
        "2. If this patch adds or updates documentation or a design document (such as designs/*.md) describing changes implemented in other patches of this series, verify any code snippets or architectural claims against the actual Rust implementation in src/ at revision \"{}\" before reporting an issue. If the actual Rust implementation is sound, discard concerns about abbreviated documentation snippets.\n",
        end_ref
    ));
    block.push_str("===================================\n");

    Some(block)
}

#[cfg(test)]
mod prefetch_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zephyr_device_lookup_loads_devicetree_guidance() {
        let prompts =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("projects/zephyr/prompts");
        let marker = "<maintainer_note subsystem=\"Devicetree and Bindings\">";
        for expression in [
            "DEVICE_DT_GET(node)",
            "DEVICE_DT_GET_OR_NULL(node)",
            "DT_GPIO_CTLR(node, gpios)",
        ] {
            let diff = format!(
                "diff --git a/samples/demo/src/main.c b/samples/demo/src/main.c\n@@ -0,0 +1 @@\n+const void *dev = {expression};\n"
            );
            assert!(
                select_maintainer_notes(&prompts, &diff, crate::kernel_paths::TreeLayout::Kernel)
                    .0
                    .contains(marker),
                "{expression}"
            );
        }
        let unrelated = "diff --git a/samples/demo/src/main.c b/samples/demo/src/main.c\n@@ -0,0 +1 @@\n+int answer = 42;\n";
        assert!(
            !select_maintainer_notes(&prompts, unrelated, crate::kernel_paths::TreeLayout::Kernel)
                .0
                .contains(marker)
        );
    }

    /// A driver's maintainer notes are picked by where its files live in
    /// mainline: its RDMA driver gets the RDMA note through the map, its CI
    /// scripts under tools/ no longer get the kernel's Build System note, and
    /// a driver without a map gets only the notes for every patch. The
    /// kernel itself is unchanged.
    #[test]
    fn a_drivers_maintainer_notes_follow_its_kernel_paths() {
        use crate::kernel_paths::{KernelPathMap, TreeLayout};
        let prompts =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("projects/linux/prompts");
        let map: KernelPathMap = serde_json::from_value(serde_json::json!({
            "eth/ionic/": "drivers/net/ethernet/pensando/ionic/",
            "rdma/drv/ionic/": "drivers/infiniband/hw/ionic/",
        }))
        .unwrap();
        let empty = KernelPathMap::default();
        let diff = |path: &str| {
            format!("diff --git a/{path} b/{path}\n@@ -0,0 +1 @@\n+int answer = 42;\n")
        };
        let notes = |path: &str, layout: TreeLayout<'_>| {
            let (block, _) = select_maintainer_notes(&prompts, &diff(path), layout);
            ["General", "RDMA User ABI", "Build System"]
                .into_iter()
                .filter(|name| block.contains(&format!("subsystem=\"{name}\"")))
                .collect::<Vec<_>>()
        };
        let mapped = TreeLayout::of(&map, true);
        let unmapped = TreeLayout::of(&empty, true);
        assert_eq!(
            notes("rdma/drv/ionic/ionic_ibdev.c", mapped),
            ["General", "RDMA User ABI"]
        );
        assert_eq!(notes("tools/package.sh", mapped), ["General"]);
        assert_eq!(notes("rdma/test-res/test_res.cc", mapped), ["General"]);
        assert_eq!(notes("rdma/drv/ionic/ionic_ibdev.c", unmapped), ["General"]);
        assert_eq!(notes("tools/package.sh", unmapped), ["General"]);
        assert_eq!(
            notes("tools/package.sh", TreeLayout::Kernel),
            ["General", "Build System"]
        );
        assert_eq!(
            notes(
                "drivers/infiniband/hw/ionic/ionic_ibdev.c",
                TreeLayout::Kernel
            ),
            ["General", "RDMA User ABI"]
        );
        let (_, applied) =
            select_maintainer_notes(&prompts, &diff("rdma/drv/ionic/ionic_ibdev.c"), mapped);
        let rdma = applied
            .iter()
            .find(|a| a.note == "RDMA User ABI")
            .expect("the RDMA note");
        assert_eq!(
            rdma.reason,
            "path drivers/infiniband/hw/ionic/ionic_ibdev.c, from rdma/drv/ionic/ionic_ibdev.c, \
             matches drivers/infiniband/"
        );
    }

    #[test]
    fn test_planned_stages_follow_the_resolved_fan_out() {
        assert_eq!(
            crate::workflows::planned_stages_from(
                ProjectId::Linux,
                &["goal", "implementation", "locking"]
            ),
            [
                "goal",
                "implementation",
                "locking",
                "deduplication",
                "verification",
                "post-verification",
                "report"
            ]
        );
        assert_eq!(
            crate::workflows::planned_stages_from(
                ProjectId::Sashiko,
                &["goal", "implementation", "concurrency", "llm-pipeline"]
            ),
            [
                "goal",
                "implementation",
                "concurrency",
                "llm-pipeline",
                "deduplication",
                "verification",
                "post-verification",
                "report",
                "summary"
            ]
        );
        assert_eq!(
            crate::workflows::planned_stages_from(ProjectId::Linux, &[]),
            Vec::<String>::new()
        );
        // Only analysis stages come through the initial fan-out.
        assert_eq!(
            crate::workflows::planned_stages_from(ProjectId::Linux, &["planning"]),
            Vec::<String>::new()
        );

        // Once deduplication resolves sharded verification stages (when >10 clusters)
        // and verification resolves concrete post-verification stages (0..=10),
        // each placeholder is replaced without disturbing the others.
        let initial =
            crate::workflows::planned_stages_from(ProjectId::Linux, &["goal", "implementation"]);
        assert_eq!(
            crate::workflows::refine_planned_stages_with_post_verification(&initial, &[]),
            [
                "goal",
                "implementation",
                "deduplication",
                "verification",
                "report"
            ]
        );
        let sharded_ver = crate::workflows::refine_planned_stages_with_post_verification(
            &initial,
            &["verification-1", "verification-2"],
        );
        assert_eq!(
            sharded_ver,
            [
                "goal",
                "implementation",
                "deduplication",
                "verification-1",
                "verification-2",
                "post-verification",
                "report"
            ]
        );
        assert_eq!(
            crate::workflows::refine_planned_stages_with_post_verification(
                &sharded_ver,
                &["post-verification-1", "post-verification-2"]
            ),
            [
                "goal",
                "implementation",
                "deduplication",
                "verification-1",
                "verification-2",
                "post-verification-1",
                "post-verification-2",
                "report"
            ]
        );
    }

    #[test]
    fn test_every_planned_stage_reports_its_progress() {
        for stage in crate::workflows::planned_stages_from(ProjectId::Linux, &["goal", "locking"]) {
            assert!(
                crate::workflows::is_counted_stage(ProjectId::Linux, &stage),
                "{stage} is counted but silent"
            );
        }
        for stage in
            crate::workflows::planned_stages_from(ProjectId::Sashiko, &["goal", "llm-pipeline"])
        {
            assert!(
                crate::workflows::is_counted_stage(ProjectId::Sashiko, &stage),
                "{stage} is counted but silent"
            );
        }

        // The pre-screen and the planner count as well, from the moment they
        // start: each does a model call, and a bar that leaves them out sits at
        // zero while two stages come and go.
        assert!(crate::workflows::is_counted_stage(
            ProjectId::Linux,
            "pre-screen"
        ));
        assert!(crate::workflows::is_counted_stage(
            ProjectId::Sashiko,
            "planning"
        ));
    }

    #[test]
    fn test_calculate_series_range() {
        let make_patch = |index: i64, commit_id: Option<&str>| PatchInput {
            index,
            diff: String::new(),
            subject: None,
            author: None,
            date: None,
            message_id: None,
            commit_id: commit_id.map(str::to_string),
            prior_version_context: None,
        };
        let p1 = make_patch(1, Some("sha1"));
        let p2 = make_patch(2, Some("sha2"));
        let empty_shas = std::collections::HashMap::new();

        // Single patch has no follow-up range.
        assert_eq!(
            calculate_series_range(
                std::slice::from_ref(&p1),
                std::slice::from_ref(&p1),
                &empty_shas,
                "base"
            ),
            None
        );

        // Reviewing the last patch in a multi-patch series has no follow-up range.
        let two_patches = vec![p1.clone(), p2.clone()];
        assert_eq!(
            calculate_series_range(&two_patches, std::slice::from_ref(&p2), &empty_shas, "base"),
            None
        );

        // Reviewing an earlier patch resolves the series end SHA from commit_id or patch_shas.
        assert_eq!(
            calculate_series_range(&two_patches, std::slice::from_ref(&p1), &empty_shas, "base"),
            Some("base..sha2".to_string())
        );

        let unresolved = vec![make_patch(1, None), make_patch(2, None)];
        let mut patch_shas = std::collections::HashMap::new();
        patch_shas.insert(2, "sha2_resolved".to_string());
        assert_eq!(
            calculate_series_range(&unresolved, &unresolved[..1], &patch_shas, "base"),
            Some("base..sha2_resolved".to_string())
        );
    }

    #[test]
    fn test_build_follow_up_series_context_none_when_no_range() {
        let patchset = serde_json::json!({
            "patch_index": 1,
            "patches": [{
                "index": 1,
                "subject": "Single patch",
                "commit_id": "sha1"
            }]
        });
        assert_eq!(
            build_follow_up_series_context(None, &patchset, "sha1"),
            None
        );
    }

    #[test]
    fn test_build_follow_up_series_context_none_when_last_patch() {
        let patchset = serde_json::json!({
            "patch_index": 2,
            "patches": [
                { "index": 1, "subject": "Patch 1", "commit_id": "sha1" },
                { "index": 2, "subject": "Patch 2", "commit_id": "sha2" }
            ]
        });
        assert_eq!(
            build_follow_up_series_context(Some("base..sha2"), &patchset, "sha2"),
            None
        );
    }

    #[test]
    fn test_build_follow_up_series_context_intermediate_patch() {
        let patchset = serde_json::json!({
            "patch_index": 1,
            "patches": [
                { "index": 1, "subject": "net: add foo API", "commit_id": "sha1" },
                { "index": 2, "subject": "net: add caller for foo", "commit_id": "sha2" },
                { "index": 3, "subject": "net: add docs for foo", "commit_id": "sha3" }
            ]
        });
        let ctx = build_follow_up_series_context(Some("base..sha3"), &patchset, "sha1");
        assert!(ctx.is_some());
        let content = ctx.unwrap();
        assert!(content.contains("Current Patch Under Review: [Patch 1 of 3] - net: add foo API"));
        assert!(content.contains("Series End Commit (Final State): sha3"));
        assert!(content.contains("- [Patch 2 of 3] (commit sha2): net: add caller for foo"));
        assert!(content.contains("- [Patch 3 of 3] (commit sha3): net: add docs for foo"));
        assert!(!content.contains("- [Patch 1 of 3]"));
        assert!(content.contains("SERIES VERIFICATION DIRECTIVE:"));
        assert!(content.contains("base_revision=\"sha1\""));
        assert!(content.contains("target_revision=\"sha3\""));
        assert!(content.contains("git_read_files with revision=\"sha3\""));
    }

    #[test]
    fn test_build_follow_up_series_context_unordered_patches() {
        let patchset = serde_json::json!({
            "patch_index": 1,
            "patches": [
                { "index": 3, "subject": "Patch 3", "commit_id": "sha3" },
                { "index": 1, "subject": "Patch 1", "commit_id": "sha1" },
                { "index": 2, "subject": "Patch 2", "commit_id": "sha2" }
            ]
        });
        let ctx = build_follow_up_series_context(Some("base..sha3"), &patchset, "sha1");
        assert!(ctx.is_some());
        let content = ctx.unwrap();
        let p2_pos = content.find("Patch 2 of 3").unwrap();
        let p3_pos = content.find("Patch 3 of 3").unwrap();
        assert!(
            p2_pos < p3_pos,
            "Patch 2 should appear before Patch 3 in follow-up list"
        );
    }

    #[test]
    fn test_build_follow_up_series_context_unknown_target_sha() {
        let patchset = serde_json::json!({
            "patch_index": 1,
            "patches": [
                { "index": 1, "subject": "Patch 1" },
                { "index": 2, "subject": "Patch 2", "commit_id": "sha2" }
            ]
        });
        let ctx = build_follow_up_series_context(Some("base..sha2"), &patchset, "unknown");
        assert!(ctx.is_some());
        let content = ctx.unwrap();
        assert!(!content.contains("base_revision=\"unknown\""));
        assert!(content.contains("target_revision=\"sha2\""));
    }

    struct MockProviderAlwaysFails;
    #[async_trait::async_trait]
    impl crate::ai::AiProvider for MockProviderAlwaysFails {
        async fn generate_content(
            &self,
            _request: crate::ai::AiRequest,
        ) -> anyhow::Result<crate::ai::AiResponse> {
            anyhow::bail!("mock: simulated AI failure")
        }
        fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
            crate::ai::ProviderCapabilities {
                model_name: "mock".to_string(),
                context_window_size: 1000,
            }
        }
    }

    #[tokio::test]
    async fn test_stage_failure_aborts_review() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        let provider = std::sync::Arc::new(MockProviderAlwaysFails);
        let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
        let prompts = PromptRegistry::new(prompts_dir);
        let config = WorkerConfig {
            project: ProjectId::Linux,
            max_input_tokens: 10000,
            max_interactions: 3,
            temperature: 0.0,
            series_range: None,
            baseline_sha: None,
            custom_prompt: None,
            stages: None,
            cheap: false,
            skip_report: false,
            report_preexisting: false,
            related_preexisting: Default::default(),
            effort: None,
            use_code_notes: false,
            code_notes_scope: Default::default(),
            kernel_paths: Default::default(),
            missing_fixes_trailer: Default::default(),
        };
        let mut worker = Worker::new(provider, std::sync::Arc::new(tools), prompts, config);

        let patchset = serde_json::json!({
            "id": 1,
            "patch_index": 1,
            "patches": [{"diff": "diff --git a/foo.c b/foo.c\n+int x;"}]
        });

        match worker.run(patchset, None).await {
            Ok(_) => panic!("Expected stage failure error, got Ok"),
            Err(e) => assert!(
                e.to_string().contains("simulated AI failure"),
                "unexpected error: {e}"
            ),
        }
    }

    /// Fails every request from one named stage and answers the rest with an
    /// empty concern list, so a batch can partly fail. The stage is read from
    /// the `[s:NAME]` context tag, the same place the daemon reads it from.
    struct MockProviderFailsOneStage {
        failing_stage: &'static str,
    }

    #[async_trait::async_trait]
    impl crate::ai::AiProvider for MockProviderFailsOneStage {
        async fn generate_content(
            &self,
            request: crate::ai::AiRequest,
        ) -> anyhow::Result<crate::ai::AiResponse> {
            let stage = request
                .context_tag
                .as_deref()
                .and_then(crate::activity::stage_from_context_tag);
            if stage.as_deref() == Some(self.failing_stage) {
                anyhow::bail!("mock: simulated failure in {}", self.failing_stage)
            }
            Ok(crate::ai::AiResponse {
                content: Some(r#"{"concerns": [], "dismissed_concerns": []}"#.to_string()),
                thought: None,
                thought_signature: None,
                tool_calls: None,
                usage: None,
                truncated: false,
            })
        }

        fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
            crate::ai::ProviderCapabilities {
                model_name: "mock".to_string(),
                context_window_size: 100_000,
            }
        }
    }

    /// The concurrent analysis stages run under `BestEffort`, so one failing
    /// stage does not abort the review while a sibling succeeds. That is only
    /// acceptable because the failure is reported: partial coverage presented
    /// as full coverage would be worse than an outright failure. (A batch where
    /// every stage fails is still an error; see the test above.)
    #[tokio::test]
    async fn test_stage_failure_is_reported_not_swallowed() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        let provider = std::sync::Arc::new(MockProviderFailsOneStage {
            failing_stage: "goal",
        });
        let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
        let prompts = PromptRegistry::new(prompts_dir);
        let config = WorkerConfig {
            project: ProjectId::Linux,
            max_input_tokens: 10000,
            max_interactions: 3,
            temperature: 0.0,
            series_range: None,
            baseline_sha: None,
            custom_prompt: None,
            // Named explicitly so the pre-screen and planning stages skip and
            // the run reaches the concurrent analysis stages, which are the
            // ones the best-effort policy covers.
            stages: Some(vec!["goal".to_string(), "implementation".to_string()]),
            cheap: false,
            skip_report: false,
            report_preexisting: false,
            related_preexisting: Default::default(),
            effort: None,
            use_code_notes: false,
            code_notes_scope: Default::default(),
            kernel_paths: Default::default(),
            missing_fixes_trailer: Default::default(),
        };
        let mut worker = Worker::new(provider, std::sync::Arc::new(tools), prompts, config);

        let patchset = serde_json::json!({
            "id": 1,
            "patch_index": 1,
            "patches": [{"diff": "diff --git a/foo.c b/foo.c\n+int x;"}]
        });

        let failed: std::sync::Mutex<Vec<(String, StageStopCause)>> =
            std::sync::Mutex::new(Vec::new());
        let record = |e: WorkerProgressEvent| {
            if let WorkerProgressEvent::StageFailed { stage, cause, .. } = e {
                failed.lock().unwrap().push((stage, cause));
            }
        };

        let res = worker
            .run(patchset, Some(&record))
            .await
            .expect("a partly failed batch is still a review");
        let output = res.output.expect("output");
        let failures = output["stage_failures"].as_array().expect("array");
        assert_eq!(failures.len(), 1, "{output}");
        assert_eq!(failures[0]["stage"], "goal");
        assert_eq!(failures[0]["cause"], "error", "{output}");
        assert!(failures[0].get("cancelled").is_none(), "{output}");
        assert!(
            failures[0]["reason"]
                .as_str()
                .unwrap()
                .contains("simulated failure in goal"),
            "{output}"
        );
        assert_eq!(
            *failed.lock().unwrap(),
            [("goal".to_string(), StageStopCause::Error)],
            "the failing stage must also report itself live, with its cause"
        );
    }

    /// Every stop cause the engine can name, in one place for the tests that
    /// must carry each of them unchanged.
    const ALL_STOP_CAUSES: [StageStopCause; 5] = [
        StageStopCause::Error,
        StageStopCause::Cancelled,
        StageStopCause::OutOfTime,
        StageStopCause::CutShort,
        StageStopCause::Interrupted,
    ];

    #[test]
    fn worker_progress_event_carries_the_stop_cause() {
        for cause in ALL_STOP_CAUSES {
            let event = worker_progress_event(
                ProjectId::Linux,
                false,
                &std::sync::Mutex::new(None),
                WorkflowEvent::StageFailed {
                    stage_name: "goal",
                    reason: "stopped".to_string(),
                    cause,
                },
            );
            match event {
                Some(WorkerProgressEvent::StageFailed {
                    stage,
                    reason,
                    cause: got,
                }) => {
                    assert_eq!(stage, "goal");
                    assert_eq!(reason, "stopped");
                    assert_eq!(got, cause, "the cause must reach the worker's caller");
                }
                other => panic!("expected StageFailed for {cause:?}, got {other:?}"),
            }
        }
    }

    /// The analysis fan-out sets the plan; the post-verification fan-out that
    /// follows replaces its placeholder with the stages it actually runs, and
    /// the whole refined plan goes out again.
    #[test]
    fn worker_progress_event_refines_the_plan_after_post_verification() {
        let planned = std::sync::Mutex::new(None);
        let plan = |event| match worker_progress_event(ProjectId::Linux, false, &planned, event) {
            Some(WorkerProgressEvent::ReviewStarted { planned_stages }) => planned_stages,
            other => panic!("expected ReviewStarted, got {other:?}"),
        };

        let initial = plan(WorkflowEvent::ParallelResolved {
            stage_names: vec!["goal"],
        });
        assert!(
            initial.iter().any(|s| s == "post-verification"),
            "{initial:?}"
        );

        let refined = plan(WorkflowEvent::ParallelResolved {
            stage_names: vec!["post-verification-1", "post-verification-2"],
        });
        assert!(
            !refined.iter().any(|s| s == "post-verification"),
            "{refined:?}"
        );
        assert!(
            refined.iter().any(|s| s == "post-verification-2"),
            "{refined:?}"
        );
        assert_eq!(refined.len(), initial.len() + 1, "{refined:?}");
    }

    /// Whether a finished stage was cut short reaches the worker's caller as
    /// it was given, for both values.
    #[test]
    fn worker_progress_event_carries_whether_a_stage_was_cut_short() {
        for cut_short in [false, true] {
            let event = worker_progress_event(
                ProjectId::Linux,
                false,
                &std::sync::Mutex::new(None),
                WorkflowEvent::StageFinished {
                    stage_name: "goal",
                    tokens_in: 1,
                    tokens_out: 1,
                    tokens_cached: 0,
                    cut_short,
                },
            );
            match event {
                Some(WorkerProgressEvent::StageFinished {
                    stage,
                    cut_short: got,
                }) => {
                    assert_eq!(stage, "goal");
                    assert_eq!(got, cut_short);
                }
                other => panic!("expected StageFinished, got {other:?}"),
            }
        }
    }

    #[test]
    fn stage_failures_json_writes_the_cause_in_its_stored_spelling() {
        let failures: Vec<StageFailure> = ALL_STOP_CAUSES
            .iter()
            .map(|&cause| StageFailure {
                stage_name: "goal",
                reason: "stopped".to_string(),
                cause,
            })
            .collect();
        let json = serde_json::to_value(stage_failures_json(&failures)).expect("serialises");
        let json = json.as_array().expect("an array");
        let spellings: Vec<&str> = json
            .iter()
            .map(|f| f["cause"].as_str().expect("cause is a string"))
            .collect();
        assert_eq!(
            spellings,
            [
                "error",
                "cancelled",
                "out_of_time",
                "cut_short",
                "interrupted"
            ]
        );
        for f in json {
            assert_eq!(f["stage"], "goal");
            assert_eq!(f["reason"], "stopped");
            assert!(f.get("cancelled").is_none(), "{f}");
        }
    }

    #[test]
    fn test_review_error_classification_and_downcast() {
        for err in [
            ReviewError::LimitExceeded,
            ReviewError::BudgetExceeded("1000 tokens used (limit: 500)".to_string()),
            ReviewError::FormatRejection("contains markdown code blocks".to_string()),
        ] {
            assert_eq!(err.ai_error_class(), AiErrorClass::Fatal);
            let boxed: anyhow::Error = err.into();
            assert!(
                boxed.downcast_ref::<ReviewError>().is_some(),
                "ReviewError variants must downcast so retry loops fail fast"
            );
        }

        let generic: anyhow::Error = anyhow::anyhow!("transient JSON parse failure");
        assert!(
            generic.downcast_ref::<ReviewError>().is_none(),
            "plain anyhow errors must not match ReviewError so they remain retryable"
        );
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockBlockedProvider {
        attempts: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::ai::AiProvider for MockBlockedProvider {
        async fn generate_content(
            &self,
            request: crate::ai::AiRequest,
        ) -> anyhow::Result<crate::ai::AiResponse> {
            let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                anyhow::bail!(
                    "Remote AI Error: Gemini candidate blocked (finish reason: RECITATION)"
                )
            } else {
                let has_filter = request.messages.iter().any(|m| {
                    m.role == crate::ai::AiRole::User
                        && m.content
                            .as_ref()
                            .is_some_and(|c| c.contains("recitation filter"))
                });
                if has_filter {
                    return Ok(crate::ai::AiResponse {
                        content: Some(r#"{"concerns": [], "dismissed_concerns": []}"#.to_string()),
                        thought: None,
                        thought_signature: None,
                        tool_calls: None,
                        usage: None,
                        truncated: false,
                    });
                }
                anyhow::bail!(
                    "Remote AI Error: Gemini candidate blocked again (finish reason: RECITATION)"
                )
            }
        }

        fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
            crate::ai::ProviderCapabilities {
                model_name: "mock".to_string(),
                context_window_size: 1000,
            }
        }
    }

    #[tokio::test]
    async fn test_recitation_error_triggers_prompt_perturbation() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        let provider = std::sync::Arc::new(MockBlockedProvider {
            attempts: AtomicUsize::new(0),
        });
        let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
        let prompts = PromptRegistry::new(prompts_dir);
        let config = WorkerConfig {
            project: ProjectId::Linux,
            max_input_tokens: 10000,
            max_interactions: 3,
            temperature: 0.0,
            series_range: None,
            baseline_sha: None,
            custom_prompt: None,
            stages: Some(vec!["goal".to_string()]),
            cheap: false,
            skip_report: false,
            report_preexisting: false,
            related_preexisting: Default::default(),
            effort: None,
            use_code_notes: false,
            code_notes_scope: Default::default(),
            kernel_paths: Default::default(),
            missing_fixes_trailer: Default::default(),
        };
        let mut worker = Worker::new(provider, std::sync::Arc::new(tools), prompts, config);

        let patchset = serde_json::json!({
            "id": 1,
            "patch_index": 1,
            "patches": [{"diff": "diff --git a/foo.c b/foo.c\n+int x;"}]
        });

        let res = worker.run(patchset, None).await;
        if let Err(e) = &res {
            panic!("Expected run to succeed, got error: {:?}", e);
        }
    }

    /// The earlier revisions a payload carries become the block of earlier
    /// findings for the patch it names. A payload without them, with
    /// malformed ones or naming no patch it carries gives none, and the
    /// review runs as it would have without them.
    #[test]
    fn the_payload_prior_revisions_become_the_block_for_its_patch() {
        use crate::prior_revisions::{PriorFinding, PriorPatch, PriorRevision};
        let revisions = vec![PriorRevision {
            label: "v1".to_string(),
            head: None,
            same_base: None,
            patches: vec![PriorPatch {
                index: 1,
                subject: "frob: fix the ring".to_string(),
                commit: None,
                same_change_as: Some(1),
                diff: None,
                findings: vec![
                    PriorFinding::from_stored(
                        crate::db::Severity::High,
                        "rx page leak",
                        Some("Consequence: a page leaks per refill."),
                        None,
                        None,
                    )
                    .expect("a titled finding"),
                ],
            }],
        }];
        let payload = |prior: Value, patch_index: Value| {
            json!({
                "patch_index": patch_index,
                "patches": [{"index": 1, "subject": "frob: fix the ring", "diff": "+x\n"}],
                "prior_revisions": prior,
            })
        };

        let context = payload_prior_review_context(&payload(json!(revisions), json!(1)))
            .expect("the block of earlier findings");
        assert!(
            context.rendered.contains("rx page leak"),
            "{}",
            context.rendered
        );
        assert_eq!(context.shown.len(), 1);

        assert!(payload_prior_review_context(&payload(Value::Null, json!(1))).is_none());
        assert!(payload_prior_review_context(&payload(json!("v1"), json!(1))).is_none());
        assert!(payload_prior_review_context(&payload(json!(revisions), json!(2))).is_none());
        assert!(payload_prior_review_context(&payload(json!(revisions), Value::Null)).is_none());
    }

    /// The cover letter the daemon puts in the payload reaches the system
    /// prompt the review opens with; a malformed one is dropped and the
    /// review runs as it would without one.
    #[tokio::test]
    async fn the_worker_gives_the_payload_cover_letter_to_the_review() {
        async fn opening_prompt(cover_letter: Value) -> String {
            let temp_dir = tempfile::tempdir().unwrap();
            let prompts_dir = temp_dir.path().join("prompts");
            std::fs::create_dir_all(&prompts_dir).unwrap();
            let config = WorkerConfig {
                project: ProjectId::Linux,
                max_input_tokens: 10000,
                max_interactions: 3,
                temperature: 0.0,
                series_range: None,
                baseline_sha: None,
                custom_prompt: None,
                stages: Some(vec!["goal".to_string()]),
                cheap: false,
                skip_report: false,
                report_preexisting: false,
                related_preexisting: Default::default(),
                effort: None,
                use_code_notes: false,
                code_notes_scope: Default::default(),
                kernel_paths: Default::default(),
                missing_fixes_trailer: Default::default(),
            };
            let mut worker = Worker::new(
                std::sync::Arc::new(MockBlockedProvider {
                    attempts: AtomicUsize::new(0),
                }),
                std::sync::Arc::new(crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf())),
                PromptRegistry::new(prompts_dir),
                config,
            );
            let res = worker
                .run(
                    serde_json::json!({
                        "id": 1,
                        "patch_index": 1,
                        "patches": [{"diff": "diff --git a/x.c b/x.c\n+int x;"}],
                        "cover_letter": cover_letter,
                    }),
                    None,
                )
                .await
                .expect("review runs");
            res.history[0].message.content.clone().unwrap_or_default()
        }

        let with = opening_prompt(serde_json::json!({
            "source": "pull_request_description",
            "text": "Makes x reentrant.",
        }))
        .await;
        assert!(with.contains("=== Series Cover Letter ==="), "{with}");
        assert!(with.contains("\n| Makes x reentrant.\n"), "{with}");

        for absent in [
            Value::Null,
            serde_json::json!({"source": "mailing_list", "text": "Hi"}),
            serde_json::json!("Makes x reentrant."),
        ] {
            let prompt = opening_prompt(absent.clone()).await;
            assert!(
                !prompt.contains("Series Cover Letter"),
                "{absent} is no cover letter: {prompt}"
            );
        }
    }

    /// The reference framing must reach the model, and the out-of-tree caveats
    /// must stay away unless a kernel reference is attached -- telling an
    /// in-tree review that lore threads and mainline paths do not apply would
    /// suppress real findings.
    #[tokio::test]
    async fn oot_context_reaches_the_stage_context_only_when_grounded() {
        use crate::settings::ReferenceKind;
        use crate::toolbox::ReferenceRepo;

        fn reference(name: &str, kind: ReferenceKind, revision: &str) -> ReferenceRepo {
            ReferenceRepo {
                name: name.to_string(),
                kind,
                path: std::path::PathBuf::from(format!("/srv/{name}")),
                revision: revision.to_string(),
                commit: "0".repeat(40),
                description: (kind == ReferenceKind::Source)
                    .then(|| "Userspace RDMA stack.".to_string()),
                applies_to: None,
            }
        }

        async fn system_prompt_for(project: ProjectId, references: Vec<ReferenceRepo>) -> String {
            let temp_dir = tempfile::tempdir().unwrap();
            let prompts_dir = temp_dir.path().join("prompts");
            std::fs::create_dir_all(&prompts_dir).unwrap();

            let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf())
                .with_references(references);

            let mut worker = Worker::new(
                std::sync::Arc::new(MockBlockedProvider {
                    attempts: AtomicUsize::new(0),
                }),
                std::sync::Arc::new(tools),
                PromptRegistry::new(prompts_dir),
                WorkerConfig {
                    project,
                    max_input_tokens: 10000,
                    max_interactions: 3,
                    temperature: 0.0,
                    series_range: None,
                    baseline_sha: None,
                    custom_prompt: None,
                    stages: Some(vec!["goal".to_string()]),
                    cheap: false,
                    skip_report: false,
                    report_preexisting: false,
                    related_preexisting: Default::default(),
                    effort: None,
                    use_code_notes: false,
                    code_notes_scope: Default::default(),
                    kernel_paths: Default::default(),
                    missing_fixes_trailer: Default::default(),
                },
            );

            let res = worker
                .run(
                    serde_json::json!({
                        "id": 1,
                        "patch_index": 1,
                        "patches": [{"diff": "diff --git a/x.c b/x.c\n+int x;"}]
                    }),
                    None,
                )
                .await
                .expect("review runs");
            res.history[0].message.content.clone().unwrap_or_default()
        }

        let grounded = system_prompt_for(
            ProjectId::Linux,
            vec![reference("kernel", ReferenceKind::Kernel, "v6.12")],
        )
        .await;
        for needle in [
            "Read-only Reference Repositories",
            "Out-of-Tree Module",
            "v6.12",
            r#"repo="kernel""#,
            "Fixes:",
        ] {
            assert!(grounded.contains(needle), "missing {needle}: {grounded}");
        }

        let in_tree = system_prompt_for(ProjectId::Linux, vec![]).await;
        assert!(
            !in_tree.contains("Read-only Reference Repositories"),
            "a single-repository review lists no references"
        );
        assert!(
            !in_tree.contains("Out-of-Tree Module"),
            "an in-tree review must not be told to relax in-tree conventions"
        );

        // A userspace tree alone is listed, but does not make the review
        // out-of-tree.
        let rdma_only = system_prompt_for(
            ProjectId::Linux,
            vec![reference(
                "rdma-core",
                ReferenceKind::Source,
                "ionic-rdma-v59",
            )],
        )
        .await;
        assert!(
            rdma_only.contains(r#"repo="rdma-core""#),
            "the reference must be listed: {rdma_only}"
        );
        assert!(
            !rdma_only.contains("Out-of-Tree Module"),
            "only a kernel reference implies an out-of-tree module"
        );

        // The Sashiko prompt has no reference framing. run_worker drops the
        // references for that project before it gets here; even if one slipped
        // through, the Linux-only blocks must not appear. Rendered directly
        // because the Sashiko stages do not survive the blocked mock provider.
        let sashiko = crate::workflows::sashiko_patch_review::sashiko_system_prompt(true)
            .render_for_log(&LinuxPatchReviewState {
                references: vec![reference("kernel", ReferenceKind::Kernel, "v6.12")],
                ..Default::default()
            });
        assert!(
            !sashiko.contains("Out-of-Tree Module"),
            "only the Linux prompt carries the out-of-tree block"
        );
        assert!(
            !sashiko.contains("Read-only Reference Repositories"),
            "only the Linux prompt lists reference repositories"
        );
    }

    #[tokio::test]
    async fn test_baseline_sha_in_worker_context_when_single_patch() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        let provider = std::sync::Arc::new(MockBlockedProvider {
            attempts: AtomicUsize::new(0),
        });
        let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
        let prompts = PromptRegistry::new(prompts_dir);
        let config = WorkerConfig {
            project: ProjectId::Linux,
            max_input_tokens: 10000,
            max_interactions: 3,
            temperature: 0.0,
            series_range: None,
            baseline_sha: Some("explicit_baseline_sha".to_string()),
            custom_prompt: None,
            stages: Some(vec!["goal".to_string()]),
            cheap: false,
            skip_report: false,
            report_preexisting: false,
            related_preexisting: Default::default(),
            effort: None,
            use_code_notes: false,
            code_notes_scope: Default::default(),
            kernel_paths: Default::default(),
            missing_fixes_trailer: Default::default(),
        };
        let mut worker = Worker::new(provider, std::sync::Arc::new(tools), prompts, config);

        let patchset = serde_json::json!({
            "id": 1,
            "patch_index": 1,
            "patches": [{"diff": "diff --git a/foo.c b/foo.c\n+int x;", "commit_id": "target_sha"}]
        });

        let res = worker.run(patchset, None).await;
        assert!(res.is_ok());
        let worker_res = res.unwrap();
        assert!(!worker_res.history.is_empty());
        // System prompt contains the Active Git Metadata:
        let sys_content = worker_res.history[0]
            .message
            .content
            .as_deref()
            .unwrap_or_default();
        assert!(sys_content.contains("Baseline SHA: explicit_baseline_sha"));
        assert!(sys_content.contains("Target Commit SHA: target_sha"));
    }

    #[tokio::test]
    async fn test_multi_patch_worker_context_only_contains_target_patch_diff() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        let provider = std::sync::Arc::new(MockBlockedProvider {
            attempts: AtomicUsize::new(0),
        });
        let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
        let prompts = PromptRegistry::new(prompts_dir);
        let config = WorkerConfig {
            project: ProjectId::Linux,
            max_input_tokens: 10000,
            max_interactions: 3,
            temperature: 0.0,
            series_range: Some("base_sha..sha2".to_string()),
            baseline_sha: Some("base_sha".to_string()),
            custom_prompt: None,
            stages: Some(vec!["goal".to_string()]),
            cheap: false,
            skip_report: false,
            report_preexisting: false,
            related_preexisting: Default::default(),
            effort: None,
            use_code_notes: false,
            code_notes_scope: Default::default(),
            kernel_paths: Default::default(),
            missing_fixes_trailer: Default::default(),
        };
        let mut worker = Worker::new(provider, std::sync::Arc::new(tools), prompts, config);

        let patchset = serde_json::json!({
            "id": 100,
            "patch_index": 1,
            "patches": [
                {
                    "index": 1,
                    "subject": "Patch 1 Subject",
                    "diff": "diff --git a/file1.c b/file1.c\n+int patch1_unique_symbol;",
                    "commit_id": "sha1"
                },
                {
                    "index": 2,
                    "subject": "Patch 2 Subject",
                    "diff": "diff --git a/file2.c b/file2.c\n+int patch2_unique_symbol;",
                    "commit_id": "sha2"
                }
            ]
        });

        let res = worker.run(patchset, None).await;
        assert!(res.is_ok());
        let worker_res = res.unwrap();
        assert!(!worker_res.history.is_empty());
        let sys_content = worker_res.history[0]
            .message
            .content
            .as_deref()
            .unwrap_or_default();
        assert!(sys_content.contains("Target Commit SHA: sha1"));
        assert!(sys_content.contains("patch1_unique_symbol"));
        assert!(!sys_content.contains("patch2_unique_symbol"));
    }

    struct MockMultiStageSeriesProvider;

    #[async_trait::async_trait]
    impl crate::ai::AiProvider for MockMultiStageSeriesProvider {
        async fn generate_content(
            &self,
            request: crate::ai::AiRequest,
        ) -> anyhow::Result<crate::ai::AiResponse> {
            let last_user = request
                .messages
                .iter()
                .rfind(|m| m.role == crate::ai::AiRole::User)
                .and_then(|m| m.content.as_deref())
                .unwrap_or_default();

            // Dispatch on the heading each stage's instruction opens with.
            // Analysis stages return concerns/dismissed_concerns, verification
            // returns findings/inconclusive_concerns/dismissed_concerns, and
            // post-verification returns findings/dismissed_concerns.
            let content = if last_user.contains("# Analyze commit main goal") {
                r#"{"concerns": [{"type": "Bug", "description": "some issue", "reasoning": "reason", "preexisting": false, "locations": []}], "dismissed_concerns": []}"#
            } else if last_user.contains("# Verification and severity estimation")
                || last_user.contains("# Consolidate, classify, and verify concerns")
            {
                r#"{"findings": [], "inconclusive_concerns": [{"source_ids": ["C1"], "type": "Bug", "description": "some issue", "estimated_severity": "High", "signal_reason": "series_interaction", "concern_arguments": "reason", "dismissal_arguments": "", "verification_question": "check series end", "preexisting": false, "locations": []}], "dismissed_concerns": []}"#
            } else if last_user.contains("# Per-finding post-verification and conflict resolution")
            {
                r#"{"findings": [], "dismissed_concerns": [{"source_ids": ["I1"], "description": "some issue", "reasoning": "fixed in patch 2", "locations": [{"file": "file2.c", "function_or_symbol": "patch2", "line": 1, "code_snippet": "int patch2;", "side": "REVISION"}]}]}"#
            } else {
                r#"{"concerns": [], "dismissed_concerns": []}"#
            };

            Ok(crate::ai::AiResponse {
                content: Some(content.to_string()),
                thought: None,
                thought_signature: None,
                tool_calls: None,
                usage: None,
                truncated: false,
            })
        }

        fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
            crate::ai::ProviderCapabilities {
                model_name: "mock".to_string(),
                context_window_size: 1000,
            }
        }
    }

    #[tokio::test]
    async fn test_verification_log_history_contains_follow_up_series_context() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        let provider = std::sync::Arc::new(MockMultiStageSeriesProvider);
        let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
        let prompts = PromptRegistry::new(prompts_dir);
        let config = WorkerConfig {
            project: ProjectId::Linux,
            max_input_tokens: 10000,
            max_interactions: 3,
            temperature: 0.0,
            series_range: Some("base_sha..sha2".to_string()),
            baseline_sha: Some("base_sha".to_string()),
            custom_prompt: None,
            stages: Some(vec!["goal".to_string()]),
            cheap: false,
            skip_report: false,
            report_preexisting: false,
            related_preexisting: Default::default(),
            effort: None,
            use_code_notes: false,
            code_notes_scope: Default::default(),
            kernel_paths: Default::default(),
            missing_fixes_trailer: Default::default(),
        };
        let mut worker = Worker::new(provider, std::sync::Arc::new(tools), prompts, config);

        let patchset = serde_json::json!({
            "id": 200,
            "patch_index": 1,
            "patches": [
                {
                    "index": 1,
                    "subject": "Patch 1 Subject",
                    "diff": "diff --git a/file1.c b/file1.c\n+int patch1;",
                    "commit_id": "sha1"
                },
                {
                    "index": 2,
                    "subject": "Patch 2 Subject",
                    "diff": "diff --git a/file2.c b/file2.c\n+int patch2;",
                    "commit_id": "sha2"
                }
            ]
        });

        let res = worker.run(patchset, None).await;
        assert!(res.is_ok());
        let worker_res = res.unwrap();
        assert!(!worker_res.history.is_empty());

        let verification_user_msg = worker_res
            .history
            .iter()
            .map(|e| &e.message)
            .find(|m| {
                m.role == crate::ai::AiRole::User
                    && m.content
                        .as_deref()
                        .unwrap_or_default()
                        .contains("# Verification and severity estimation")
            })
            .expect("verification user message should be in history");

        let content = verification_user_msg.content.as_deref().unwrap();
        assert!(content.contains("=== Follow-Up Patches in Series ==="));
        assert!(content.contains("Series End Commit (Final State): sha2"));
        assert!(content.contains("- [Patch 2 of 2] (commit sha2): Patch 2 Subject"));
        assert!(content.contains("SERIES VERIFICATION DIRECTIVE:"));

        let post_verification_user_msg = worker_res
            .history
            .iter()
            .map(|e| &e.message)
            .find(|m| {
                m.role == crate::ai::AiRole::User
                    && m.content
                        .as_deref()
                        .unwrap_or_default()
                        .contains("# Per-finding post-verification and conflict resolution")
            })
            .expect("post-verification user message should be in history");

        let post_content = post_verification_user_msg.content.as_deref().unwrap();
        assert!(post_content.contains("=== Follow-Up Patches in Series ==="));
        assert!(post_content.contains("Series End Commit (Final State): sha2"));
        assert!(post_content.contains("- [Patch 2 of 2] (commit sha2): Patch 2 Subject"));
        assert!(post_content.contains("SERIES VERIFICATION DIRECTIVE:"));
    }

    #[test]
    fn test_build_sashiko_series_context_includes_preceding_and_subsequent_patches() {
        let patchset_first = serde_json::json!({
            "id": 300,
            "patch_index": 1,
            "patches": [
                {
                    "index": 1,
                    "subject": "auth: add max_bug_access claim",
                    "commit_id": "sha1"
                },
                {
                    "index": 2,
                    "subject": "api: enforce max_bug_access on token minting",
                    "commit_id": "sha2"
                },
                {
                    "index": 3,
                    "subject": "docs: add design document for agent bug access",
                    "commit_id": "sha3"
                }
            ]
        });

        let ctx_first =
            build_sashiko_series_context(Some("base..sha3"), &patchset_first, "sha1").unwrap();
        assert!(ctx_first.contains("Current Patch Under Review: [Patch 1 of 3]"));
        assert!(ctx_first.contains("Series End Commit (Final State): sha3"));
        assert!(!ctx_first.contains("Preceding patches in this series"));
        assert!(ctx_first.contains("Subsequent patches in this series:"));
        assert!(ctx_first.contains("- [Patch 2 of 3] (commit sha2): api: enforce max_bug_access"));
        assert!(ctx_first.contains("- [Patch 3 of 3] (commit sha3): docs: add design document"));

        let patchset_last = serde_json::json!({
            "id": 300,
            "patch_index": 3,
            "patches": patchset_first["patches"].clone()
        });

        // Even when series_range is None on the final patch, preceding patches and end_sha are provided
        let ctx_last = build_sashiko_series_context(None, &patchset_last, "sha3").unwrap();
        assert!(ctx_last.contains("Current Patch Under Review: [Patch 3 of 3]"));
        assert!(ctx_last.contains("Series End Commit (Final State): sha3"));
        assert!(ctx_last.contains("Preceding patches in this series"));
        assert!(ctx_last.contains("- [Patch 1 of 3] (commit sha1): auth: add max_bug_access"));
        assert!(ctx_last.contains("- [Patch 2 of 3] (commit sha2): api: enforce max_bug_access"));
        assert!(!ctx_last.contains("Subsequent patches in this series:"));
    }

    #[tokio::test]
    async fn test_skip_report_skips_report_and_summary_stages() {
        struct MockFindingWithoutReportProvider;

        #[async_trait::async_trait]
        impl crate::ai::AiProvider for MockFindingWithoutReportProvider {
            async fn generate_content(
                &self,
                request: crate::ai::AiRequest,
            ) -> anyhow::Result<crate::ai::AiResponse> {
                let last_user = request
                    .messages
                    .iter()
                    .rfind(|m| m.role == crate::ai::AiRole::User)
                    .and_then(|m| m.content.as_deref())
                    .unwrap_or_default();

                if last_user.contains("Return raw text output, not JSON.")
                    || last_user.contains("# Generate plain-text inline review report")
                    || last_user.contains("# Summarize the proposed change")
                {
                    anyhow::bail!("report or summary stage should have been skipped");
                }

                let content = if last_user.contains("# Analyze commit main goal") {
                    r#"{"concerns": [{"type": "Bug", "description": "some issue", "reasoning": "reason", "preexisting": false, "locations": []}], "dismissed_concerns": []}"#
                } else if last_user.contains("# Verification and severity estimation")
                    || last_user.contains("# Consolidate, classify, and verify concerns")
                {
                    r#"{"findings": [{"source_ids": ["C1"], "problem": "some issue", "speculative": false, "severity": "High", "severity_explanation": "bad", "preexisting": false, "locations": []}], "inconclusive_concerns": [], "dismissed_concerns": []}"#
                } else {
                    r#"{"concerns": [], "dismissed_concerns": []}"#
                };

                Ok(crate::ai::AiResponse {
                    content: Some(content.to_string()),
                    thought: None,
                    thought_signature: None,
                    tool_calls: None,
                    usage: None,
                    truncated: false,
                })
            }

            fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
                crate::ai::ProviderCapabilities {
                    model_name: "mock".to_string(),
                    context_window_size: 1000,
                }
            }
        }

        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        for project in [ProjectId::Linux, ProjectId::Sashiko] {
            let provider = std::sync::Arc::new(MockFindingWithoutReportProvider);
            let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
            let prompts = PromptRegistry::new(prompts_dir.clone());
            let config = WorkerConfig {
                project,
                max_input_tokens: 10000,
                max_interactions: 3,
                temperature: 0.0,
                series_range: None,
                baseline_sha: Some("base_sha".to_string()),
                custom_prompt: None,
                stages: Some(vec!["goal".to_string()]),
                cheap: false,
                skip_report: true,
                report_preexisting: false,
                related_preexisting: Default::default(),
                effort: None,
                use_code_notes: false,
                code_notes_scope: Default::default(),
                kernel_paths: Default::default(),
                missing_fixes_trailer: Default::default(),
            };
            let mut worker = Worker::new(provider, std::sync::Arc::new(tools), prompts, config);

            let patchset = serde_json::json!({
                "id": 1,
                "patch_index": 1,
                "patches": [{"index": 1, "diff": "diff --git a/foo.c b/foo.c\n+int x;", "commit_id": "sha1"}]
            });

            let res = worker
                .run(patchset, None)
                .await
                .expect("worker should succeed");
            let output = res.output.expect("worker output");
            assert_eq!(output["findings"].as_array().unwrap().len(), 1);
            assert_eq!(output["findings"][0]["id"], "VF1");
            assert_eq!(output["review_map"]["project"], project.as_str());
            assert_eq!(output["review_map"]["threads"].as_array().unwrap().len(), 1);
            assert_eq!(output["review_inline"], "");
            assert_eq!(output["summary"], "");
        }
    }

    #[tokio::test]
    async fn test_report_preexisting_runs_verification_and_report_when_only_preexisting_concerns_exist()
     {
        struct MockPreexistingOnlyProvider;

        #[async_trait::async_trait]
        impl crate::ai::AiProvider for MockPreexistingOnlyProvider {
            async fn generate_content(
                &self,
                request: crate::ai::AiRequest,
            ) -> anyhow::Result<crate::ai::AiResponse> {
                let last_user = request
                    .messages
                    .iter()
                    .rfind(|m| m.role == crate::ai::AiRole::User)
                    .and_then(|m| m.content.as_deref())
                    .unwrap_or_default();

                let content = if last_user.contains("# Analyze commit main goal") {
                    r#"{"concerns": [{"type": "Memory Leak", "description": "Pre-existing leak in foo()", "reasoning": "Missing kfree", "preexisting": true, "locations": [{"file": "foo.c", "function_or_symbol": "foo", "line": 10, "code_snippet": "return -ENOMEM;", "side": "REVISION", "why_this_location_matters": "leaks buf"}]}], "dismissed_concerns": []}"#
                } else if last_user.contains("# Verification and severity estimation")
                    || last_user.contains("# Consolidate, classify, and verify concerns")
                {
                    r#"{"findings": [{"source_ids": ["C1"], "problem": "mm: memory leak in foo()", "speculative": false, "severity": "High", "severity_explanation": "foo() returns -ENOMEM without freeing buf", "preexisting": true, "locations": [{"file": "foo.c", "function_or_symbol": "foo", "line": 10, "code_snippet": "return -ENOMEM;", "side": "REVISION", "why_this_location_matters": "leaks buf"}]}], "inconclusive_concerns": [], "dismissed_concerns": []}"#
                } else if last_user.contains("# LKML-friendly report generation") {
                    "commit sha1\nAuthor: Test <test@example.com>\n\nSubject\n\nSummary.\n\n> +int x;\n\n[Severity: High]\nThis problem wasn't introduced by this patch, but foo() leaks buf on error.\n"
                } else {
                    r#"{"concerns": [], "dismissed_concerns": []}"#
                };

                Ok(crate::ai::AiResponse {
                    content: Some(content.to_string()),
                    thought: None,
                    thought_signature: None,
                    tool_calls: None,
                    usage: None,
                    truncated: false,
                })
            }

            fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
                crate::ai::ProviderCapabilities {
                    model_name: "mock".to_string(),
                    context_window_size: 1000,
                }
            }
        }

        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        let patchset = serde_json::json!({
            "id": 1,
            "patch_index": 1,
            "patches": [{"index": 1, "diff": "diff --git a/foo.c b/foo.c\n+int x;", "commit_id": "sha1"}]
        });

        // With report_preexisting: false, verification routes pre-existing findings only to concerns (0 findings).
        let mut worker_default = Worker::new(
            std::sync::Arc::new(MockPreexistingOnlyProvider),
            std::sync::Arc::new(crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf())),
            PromptRegistry::new(prompts_dir.clone()),
            WorkerConfig {
                project: ProjectId::Linux,
                max_input_tokens: 10000,
                max_interactions: 3,
                temperature: 0.0,
                series_range: None,
                baseline_sha: Some("base_sha".to_string()),
                custom_prompt: None,
                stages: Some(vec!["goal".to_string()]),
                cheap: false,
                skip_report: false,
                report_preexisting: false,
                related_preexisting: Default::default(),
                effort: None,
                use_code_notes: false,
                code_notes_scope: Default::default(),
                kernel_paths: Default::default(),
                missing_fixes_trailer: Default::default(),
            },
        );
        let out_default = worker_default
            .run(patchset.clone(), None)
            .await
            .unwrap()
            .output
            .unwrap();
        assert!(out_default["findings"].as_array().unwrap().is_empty());
        assert_eq!(out_default["concerns"].as_array().unwrap().len(), 1);
        assert_eq!(out_default["review_inline"], "No issues found.");

        // With report_preexisting: true, verification and report stages run and produce findings + inline report.
        let mut worker_preexisting = Worker::new(
            std::sync::Arc::new(MockPreexistingOnlyProvider),
            std::sync::Arc::new(crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf())),
            PromptRegistry::new(prompts_dir),
            WorkerConfig {
                project: ProjectId::Linux,
                max_input_tokens: 10000,
                max_interactions: 3,
                temperature: 0.0,
                series_range: None,
                baseline_sha: Some("base_sha".to_string()),
                custom_prompt: None,
                stages: Some(vec!["goal".to_string()]),
                cheap: false,
                skip_report: false,
                report_preexisting: true,
                related_preexisting: Default::default(),
                effort: None,
                use_code_notes: false,
                code_notes_scope: Default::default(),
                kernel_paths: Default::default(),
                missing_fixes_trailer: Default::default(),
            },
        );
        let out_preexisting = worker_preexisting
            .run(patchset, None)
            .await
            .unwrap()
            .output
            .unwrap();
        let findings = out_preexisting["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["problem"], "mm: memory leak in foo()");
        assert_eq!(findings[0]["preexisting"], true);
        assert!(
            out_preexisting["review_inline"]
                .as_str()
                .unwrap()
                .contains("wasn't introduced by this patch")
        );
    }

    /// Answers the goal, verification and report stages of a review that
    /// finds one bug, and counts how often it was asked. When told to, it
    /// fails the verification requests, as a quota running out there does.
    #[cfg(feature = "cache")]
    struct MockInterruptibleProvider {
        calls: std::sync::Arc<AtomicUsize>,
        stop_at_verification: bool,
    }

    #[cfg(feature = "cache")]
    #[async_trait::async_trait]
    impl crate::ai::AiProvider for MockInterruptibleProvider {
        async fn generate_content(
            &self,
            request: crate::ai::AiRequest,
        ) -> anyhow::Result<crate::ai::AiResponse> {
            let last_user = request
                .messages
                .iter()
                .rfind(|m| m.role == crate::ai::AiRole::User)
                .and_then(|m| m.content.as_deref())
                .unwrap_or_default();
            let verification = last_user.contains("# Verification and severity estimation")
                || last_user.contains("# Consolidate, classify, and verify concerns");
            if self.stop_at_verification && verification {
                anyhow::bail!("mock: quota exhausted");
            }
            self.calls.fetch_add(1, Ordering::SeqCst);

            let content = if last_user.contains("# Analyze commit main goal") {
                r#"{"concerns": [{"type": "Bug", "description": "foo() leaks buf", "reasoning": "Missing kfree", "preexisting": false, "locations": []}], "dismissed_concerns": []}"#
            } else if verification {
                r#"{"findings": [{"source_ids": ["C1"], "problem": "foo() leaks buf", "speculative": false, "severity": "High", "severity_explanation": "bad", "preexisting": false, "locations": []}], "inconclusive_concerns": [], "dismissed_concerns": []}"#
            } else if last_user.contains("# LKML-friendly report generation") {
                "commit sha1\nAuthor: Test <test@example.com>\n\nSubject\n\n> +int x;\n\n[Severity: High]\nfoo() leaks buf.\n"
            } else {
                r#"{"concerns": [], "dismissed_concerns": []}"#
            };
            Ok(crate::ai::AiResponse {
                content: Some(content.to_string()),
                thought: None,
                thought_signature: None,
                tool_calls: None,
                usage: None,
                truncated: false,
            })
        }

        fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
            crate::ai::ProviderCapabilities {
                model_name: "mock".to_string(),
                context_window_size: 1000,
            }
        }
    }

    #[cfg(feature = "cache")]
    #[tokio::test]
    async fn test_an_interrupted_review_resumes_from_its_recorded_answers() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();
        let cache_path = temp_dir.path().join("response_cache.db");
        let cache_path = cache_path.to_str().unwrap();
        let patchset = serde_json::json!({
            "id": 1,
            "patch_index": 1,
            "patches": [{"index": 1, "diff": "diff --git a/foo.c b/foo.c\n+int x;", "commit_id": "sha1"}]
        });

        let review = |provider: std::sync::Arc<dyn crate::ai::AiProvider>| {
            let mut worker = Worker::new(
                provider,
                std::sync::Arc::new(crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf())),
                PromptRegistry::new(prompts_dir.clone()),
                WorkerConfig {
                    project: ProjectId::Linux,
                    max_input_tokens: 10000,
                    max_interactions: 3,
                    temperature: 0.0,
                    series_range: None,
                    baseline_sha: Some("base_sha".to_string()),
                    custom_prompt: None,
                    stages: Some(vec!["goal".to_string()]),
                    cheap: false,
                    skip_report: false,
                    report_preexisting: false,
                    related_preexisting: Default::default(),
                    effort: None,
                    use_code_notes: false,
                    code_notes_scope: Default::default(),
                    kernel_paths: Default::default(),
                    missing_fixes_trailer: Default::default(),
                },
            );
            let patchset = patchset.clone();
            async move { worker.run(patchset, None).await }
        };
        let cached = |calls: &std::sync::Arc<AtomicUsize>, stop_at_verification, replay| {
            let inner = std::sync::Arc::new(MockInterruptibleProvider {
                calls: calls.clone(),
                stop_at_verification,
            });
            async move {
                let cached = crate::ai::cache::CachingAiProvider::new(inner, cache_path, 30)
                    .await
                    .unwrap();
                let cached = if replay { cached } else { cached.record_only() };
                std::sync::Arc::new(cached) as std::sync::Arc<dyn crate::ai::AiProvider>
            }
        };

        // The same review uninterrupted, with nothing recorded.
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let whole = review(std::sync::Arc::new(MockInterruptibleProvider {
            calls: calls.clone(),
            stop_at_verification: false,
        }))
        .await
        .unwrap()
        .output
        .unwrap();
        let whole_calls = calls.load(Ordering::SeqCst);

        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        assert!(
            review(cached(&calls, true, false).await).await.is_err(),
            "verification fails, and the review with it"
        );
        let answered = calls.load(Ordering::SeqCst);
        assert!(answered > 0 && answered < whole_calls);

        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let resumed = review(cached(&calls, false, true).await)
            .await
            .unwrap()
            .output
            .unwrap();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            whole_calls - answered,
            "the resumed review asks only what the interrupted one did not get answered"
        );
        assert_eq!(resumed, whole);
    }

    fn reference(
        name: &str,
        kind: crate::settings::ReferenceKind,
        path: &std::path::Path,
        commit: &str,
    ) -> crate::toolbox::ReferenceRepo {
        crate::toolbox::ReferenceRepo {
            name: name.to_string(),
            kind,
            path: path.to_path_buf(),
            revision: "v6.18".to_string(),
            commit: commit.to_string(),
            description: None,
            applies_to: None,
        }
    }

    /// An out-of-tree review reads its kernel knowledge from its kind "kernel"
    /// reference at the reference's pin, and only by symbol; any other review,
    /// including one with only a source reference, reads it from the
    /// repository under review at the baseline.
    #[test]
    fn kernel_tree_is_the_kernel_reference_when_one_is_attached() {
        use crate::settings::ReferenceKind;
        let worktree = std::path::Path::new("/srv/driver");
        let rdma = reference(
            "rdma-core",
            ReferenceKind::Source,
            std::path::Path::new("/srv/rdma"),
            "b",
        );
        let kernel = reference(
            "kernel",
            ReferenceKind::Kernel,
            std::path::Path::new("/srv/linux"),
            "k",
        );

        let refs = [rdma.clone(), kernel];
        let tree = KernelTree::for_review(worktree, "base", &refs);
        assert_eq!(tree.repo, std::path::Path::new("/srv/linux"));
        assert_eq!(tree.commit, "k");
        assert!(!tree.is_reviewed_tree());

        for refs in [vec![], vec![rdma]] {
            let tree = KernelTree::for_review(worktree, "base", &refs);
            assert_eq!(tree.repo, worktree);
            assert_eq!(tree.commit, "base");
            assert!(tree.is_reviewed_tree());
        }
    }

    /// The threat model of an out-of-tree review comes from the kernel
    /// reference at its pin; the driver tree under review has none.
    #[tokio::test]
    async fn threat_model_is_read_from_the_kernel_reference() {
        let git = |dir: &std::path::Path, args: &[&str]| {
            let out = crate::git_cmd::in_dir(dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let init = |dir: &std::path::Path| {
            git(dir, &["init", "-q"]);
            git(dir, &["config", "user.email", "t@example.com"]);
            git(dir, &["config", "user.name", "T"]);
        };
        let kernel_dir = tempfile::tempdir().unwrap();
        init(kernel_dir.path());
        let doc = kernel_dir.path().join("Documentation/process");
        std::fs::create_dir_all(&doc).unwrap();
        std::fs::write(doc.join("threat-model.rst"), "Kernel threat model\n").unwrap();
        git(kernel_dir.path(), &["add", "."]);
        git(
            kernel_dir.path(),
            &["commit", "-q", "--no-gpg-sign", "-m", "doc"],
        );
        let pin = git(kernel_dir.path(), &["rev-parse", "HEAD"]);

        let driver_dir = tempfile::tempdir().unwrap();
        init(driver_dir.path());

        let refs = [reference(
            "kernel",
            crate::settings::ReferenceKind::Kernel,
            kernel_dir.path(),
            &pin,
        )];
        let tree = KernelTree::for_review(driver_dir.path(), "base", &refs);
        let model = tree
            .threat_model()
            .await
            .expect("the kernel reference holds the threat model");
        assert!(model.text.contains("Kernel threat model"), "{}", model.text);
        assert_eq!(model.commit, pin);
        assert_eq!(model.git_ref, "v6.18");

        let in_tree = KernelTree::for_review(driver_dir.path(), "base", &[]);
        assert!(in_tree.threat_model().await.is_none());
    }

    /// Every message the finished log will hold is streamed, once, starting
    /// with the system message, which belongs to no stage.
    #[tokio::test]
    async fn test_the_live_log_streams_the_whole_finished_log() {
        let temp_dir = tempfile::tempdir().unwrap();
        let prompts_dir = temp_dir.path().join("prompts");
        std::fs::create_dir_all(&prompts_dir).unwrap();

        // No stage fails, so every streamed stage also reaches the history.
        let provider = std::sync::Arc::new(MockProviderFailsOneStage {
            failing_stage: "no-such-stage",
        });
        let tools = crate::toolbox::ToolBox::new(temp_dir.path().to_path_buf());
        let config = WorkerConfig {
            project: ProjectId::Linux,
            max_input_tokens: 10000,
            max_interactions: 3,
            temperature: 0.0,
            series_range: None,
            baseline_sha: None,
            custom_prompt: None,
            stages: Some(vec!["goal".to_string(), "implementation".to_string()]),
            cheap: false,
            skip_report: false,
            report_preexisting: false,
            related_preexisting: Default::default(),
            effort: None,
            use_code_notes: false,
            code_notes_scope: Default::default(),
            kernel_paths: Default::default(),
            missing_fixes_trailer: Default::default(),
        };
        let mut worker = Worker::new(
            provider,
            std::sync::Arc::new(tools),
            PromptRegistry::new(prompts_dir),
            config,
        );
        let patchset = serde_json::json!({
            "id": 1,
            "patch_index": 1,
            "patches": [{"diff": "diff --git a/foo.c b/foo.c\n+int x;"}]
        });

        let streamed: std::sync::Mutex<Vec<(Option<String>, AiMessage)>> =
            std::sync::Mutex::new(Vec::new());
        let record = |e: WorkerProgressEvent| {
            if let WorkerProgressEvent::LogEntry { stage, message } = e {
                streamed.lock().unwrap().push((stage, message));
            }
        };
        let res = worker.run(patchset, Some(&record)).await.unwrap();
        let streamed = streamed.into_inner().unwrap();

        assert_eq!(streamed[0].0, None);
        assert_eq!(streamed[0].1.role, crate::ai::AiRole::System);
        assert_eq!(
            streamed.iter().filter(|(stage, _)| stage.is_none()).count(),
            1,
            "only the system message is outside a stage"
        );
        // Stages run concurrently, so the stream interleaves what the finished
        // log groups by stage. The messages are the same either way, and so is
        // the stage each belongs to: the finished log marks its entries with
        // their stage as the stream does, so the two logs have one shape.
        assert_eq!(streamed.len(), res.history.len());
        for entry in &res.history {
            let live = live_log_message(&entry.message);
            assert!(
                streamed
                    .iter()
                    .any(|(stage, m)| *m == live && *stage == entry.stage),
                "not streamed with its stage: {entry:?}"
            );
        }
        assert_eq!(res.history[0].stage, None, "the system prompt has no stage");
        assert!(
            res.history[1..].iter().all(|e| e.stage.is_some()),
            "every other entry names its stage"
        );
        // The review map's log bounds index this history: each stage's slice
        // holds that stage's messages and nothing else, through the
        // concurrent merge and the system prompt's offset.
        let map_stages = res.output.as_ref().expect("output")["review_map"]["stages"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(!map_stages.is_empty(), "the review map lists its stages");
        for stage in &map_stages {
            let name = stage["name"].as_str().expect("stage name");
            let start = stage["log_start"].as_u64().expect("log_start") as usize;
            let end = stage["log_end"].as_u64().expect("log_end") as usize;
            assert!(start >= 1, "{name}: the system prompt comes first");
            assert!(
                res.history[start..end]
                    .iter()
                    .all(|e| e.stage.as_deref() == Some(name)),
                "{name}: its log slice holds only its own messages"
            );
        }
        // The consolidation stages run outside the concurrent block and are
        // streamed like any other.
        assert!(
            streamed
                .iter()
                .any(|(stage, _)| stage.as_deref() == Some("goal"))
        );
    }

    /// A single tool result can be a whole kernel file. Clipping it bought
    /// little, because the daemon proxies every request and the same result
    /// already crosses the pipe as part of the history. What it cost was a
    /// live view that disagreed with the finished one.
    #[test]
    fn streamed_log_entries_carry_their_content_whole() {
        let huge = "x".repeat(4_000_000);
        let msg = AiMessage {
            role: crate::ai::AiRole::Tool,
            content: Some(huge.clone()),
            thought: None,
            thought_signature: None,
            tool_calls: None,
            tool_call_id: None,
        };
        let message = live_log_message(&msg);
        assert_eq!(message.role, crate::ai::AiRole::Tool);
        assert_eq!(
            message.content.unwrap_or_default().len(),
            huge.len(),
            "the streamed entry must hold what the finished log would hold"
        );
    }

    /// The live log must hold what the finished log will hold, so the page's
    /// redraw at the end changes nothing a reader is looking at. The finished
    /// log is the history serialised and scrubbed of thought signatures; a
    /// streamed message read back from the wire must be that message exactly,
    /// tool-result envelopes and long tool-call arguments included.
    #[test]
    fn streamed_messages_are_the_finished_logs_messages() {
        let call = AiMessage {
            role: crate::ai::AiRole::Assistant,
            content: None,
            thought: Some("thinking".to_string()),
            thought_signature: Some("opaque".to_string()),
            tool_calls: Some(vec![crate::ai::ToolCall {
                id: "c0".to_string(),
                function_name: "git_show".to_string(),
                arguments: json!({
                    "path": "x".repeat(400),
                    "unset": null,
                    "nested": [{"thought_signature": "opaque", "y": "z"}],
                }),
                thought_signature: Some("opaque".to_string()),
                unparsed_arguments: None,
            }]),
            tool_call_id: None,
        };
        let result = AiMessage {
            role: crate::ai::AiRole::Tool,
            content: Some(
                json!({
                    "content": "diff --git a/x.c b/x.c\n+\tstrcpy(buf, \"name\");\n",
                    "truncated": true,
                })
                .to_string(),
            ),
            thought: None,
            thought_signature: None,
            tool_calls: None,
            tool_call_id: Some("c0".to_string()),
        };

        for message in [call, result] {
            let mut finished = serde_json::to_value(&message).unwrap();
            crate::ai::scrub_thought_signatures(&mut finished);
            let finished: AiMessage = serde_json::from_value(finished).unwrap();

            let wire = serde_json::to_string(&live_log_message(&message)).unwrap();
            let live: AiMessage = serde_json::from_str(&wire).unwrap();
            assert_eq!(live, finished, "{wire}");
        }
    }

    /// Thought signatures are opaque provider state, and the finished log has
    /// them scrubbed; the live log must not be the one place they show.
    #[test]
    fn streamed_messages_carry_no_thought_signature() {
        let msg = AiMessage {
            role: crate::ai::AiRole::Assistant,
            content: Some("x".to_string()),
            thought: Some("thinking".to_string()),
            thought_signature: Some("opaque".to_string()),
            tool_calls: Some(vec![crate::ai::ToolCall {
                id: "c0".to_string(),
                function_name: "git_ls".to_string(),
                arguments: json!({ "path": "." }),
                thought_signature: Some("opaque".to_string()),
                unparsed_arguments: None,
            }]),
            tool_call_id: None,
        };
        let live = live_log_message(&msg);
        assert_eq!(live.thought.as_deref(), Some("thinking"));
        assert_eq!(live.thought_signature, None);
        assert_eq!(live.tool_calls.unwrap()[0].thought_signature, None);
        let wire = serde_json::to_string(&live_log_message(&msg)).unwrap();
        assert!(!wire.contains("opaque"), "{wire}");
    }
}

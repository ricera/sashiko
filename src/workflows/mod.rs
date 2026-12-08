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

use crate::project::ProjectId;

pub mod binutils_gdb_patch_review;
pub mod code_notes;
pub mod design_assessment;
pub mod e2fsprogs_patch_review;
pub mod gcc_patch_review;
pub mod guard;
pub mod linux_bug;
pub mod linux_patch_review;
pub mod linux_scan;
pub mod llvm_patch_review;
pub mod notes_agenda;
pub mod notes_corpus;
pub mod prior_attribution;
pub mod prior_feedback;
pub mod prior_links;
pub mod qemu_patch_review;
pub mod related_preexisting;
pub mod review_map;
pub mod sashiko_patch_review;
pub mod verification_shards;
pub mod zephyr_patch_review;

/// Returns the short UI label for a review stage belonging to `project`.
pub fn stage_short_label(project: ProjectId, stage: &str) -> Option<&'static str> {
    match project {
        ProjectId::Linux => linux_patch_review::stage_short_label(stage),
        ProjectId::Sashiko => sashiko_patch_review::stage_short_label(stage),
        ProjectId::Gcc => gcc_patch_review::stage_short_label(stage),
        ProjectId::Qemu => qemu_patch_review::stage_short_label(stage),
        ProjectId::Zephyr => zephyr_patch_review::stage_short_label(stage),
        ProjectId::E2fsprogs => e2fsprogs_patch_review::stage_short_label(stage),
        ProjectId::Llvm => llvm_patch_review::stage_short_label(stage),
        ProjectId::BinutilsGdb => binutils_gdb_patch_review::stage_short_label(stage),
    }
}

/// Rank of a review stage of `project` in pipeline order, or `None` for a
/// name the project's tables do not know (including the pre-screen and the
/// planner, which are not stage rows).
///
/// Ordering lives on the daemon side because only the daemon knows which
/// project it reviews; clients receive the rank rather than deriving one from
/// the name.
pub fn stage_order(project: ProjectId, stage: &str) -> Option<u32> {
    let tables = stage_tables(project);
    let normalized = guard::normalize_stage_name(stage);
    if let Some(i) = tables.analysis.iter().position(|s| s.name == normalized) {
        return Some(i as u32);
    }
    // Through the lookup rather than by exact name, so each parallel
    // post-verification-N stage ranks with the post-verification entry it
    // runs for instead of falling to the end, after report.
    let consolidation = (tables.consolidation_by_name)(stage)?;
    tables
        .consolidation
        .iter()
        .position(|s| s.name == consolidation.name)
        .map(|i| (tables.analysis.len() + i) as u32)
}

/// A project's stage tables: its analysis stages, then the consolidation
/// stages that always follow, and the lookup that maps a parallel
/// consolidation stage's name to its table entry.
struct StageTables {
    analysis: &'static [linux_patch_review::AnalysisStage],
    consolidation: &'static [&'static linux_patch_review::ConsolidationStage],
    consolidation_by_name: fn(&str) -> Option<&'static linux_patch_review::ConsolidationStage>,
}

fn stage_tables(project: ProjectId) -> StageTables {
    macro_rules! tables {
        ($workflow:ident) => {
            StageTables {
                analysis: $workflow::ANALYSIS_STAGES,
                consolidation: $workflow::CONSOLIDATION_STAGES,
                consolidation_by_name: $workflow::consolidation_stage_by_name,
            }
        };
    }
    match project {
        ProjectId::Linux => tables!(linux_patch_review),
        ProjectId::Sashiko => tables!(sashiko_patch_review),
        ProjectId::Gcc => tables!(gcc_patch_review),
        ProjectId::Qemu => tables!(qemu_patch_review),
        ProjectId::Zephyr => tables!(zephyr_patch_review),
        ProjectId::E2fsprogs => tables!(e2fsprogs_patch_review),
        ProjectId::Llvm => tables!(llvm_patch_review),
        ProjectId::BinutilsGdb => tables!(binutils_gdb_patch_review),
    }
}

/// Whether a stage of `project` is shown as its own row of live activity.
///
/// The single predicate shared by the daemon's decoding of worker progress and
/// its model-slot observer. The pre-screen and the planner tag their model calls
/// like every other stage, and the worker reports their turns too (they are
/// counted stages for the terminal progress bar), but their progress is the
/// patch's phase rather than a stage row. A row opened for one of them would
/// have nobody responsible for closing it, and would sit at its first reported
/// wait until the whole patchset ended.
pub fn reports_stage_row(project: ProjectId, stage: &str) -> bool {
    // Both have short labels for the terminal display, so a label alone is
    // not enough.
    !matches!(
        guard::normalize_stage_name(stage).as_str(),
        "pre-screen" | "planning"
    ) && stage_short_label(project, stage).is_some()
}

/// Returns the default total stage count (all analysis + consolidation stages)
/// when dynamic planning has not yet narrowed the fan-out.
pub fn default_stage_count(project: ProjectId) -> usize {
    match project {
        ProjectId::Linux => {
            linux_patch_review::ANALYSIS_STAGES.len()
                + linux_patch_review::CONSOLIDATION_STAGES.len()
        }
        ProjectId::Sashiko => {
            sashiko_patch_review::ANALYSIS_STAGES.len()
                + sashiko_patch_review::CONSOLIDATION_STAGES.len()
        }
        ProjectId::Gcc => {
            gcc_patch_review::ANALYSIS_STAGES.len() + gcc_patch_review::CONSOLIDATION_STAGES.len()
        }
        ProjectId::Qemu => {
            qemu_patch_review::ANALYSIS_STAGES.len() + qemu_patch_review::CONSOLIDATION_STAGES.len()
        }
        ProjectId::Zephyr => {
            zephyr_patch_review::ANALYSIS_STAGES.len()
                + zephyr_patch_review::CONSOLIDATION_STAGES.len()
        }
        ProjectId::E2fsprogs => {
            e2fsprogs_patch_review::ANALYSIS_STAGES.len()
                + e2fsprogs_patch_review::CONSOLIDATION_STAGES.len()
        }
        ProjectId::Llvm => {
            llvm_patch_review::ANALYSIS_STAGES.len() + llvm_patch_review::CONSOLIDATION_STAGES.len()
        }
        ProjectId::BinutilsGdb => {
            binutils_gdb_patch_review::ANALYSIS_STAGES.len()
                + binutils_gdb_patch_review::CONSOLIDATION_STAGES.len()
        }
    }
}

/// Whether a stage counts towards the review progress display.
///
/// The analysis and consolidation stages are the ones `planned_stages_from()`
/// totals in advance. The pre-screen and the planner cannot be totalled that
/// way, because whether either runs depends on `--stages`, so the display counts
/// them as it sees them start instead. Either way a stage that finishes has to
/// say so, or the bar stops short of the work it did.
pub fn is_counted_stage(project: ProjectId, name: &str) -> bool {
    stage_short_label(project, name).is_some() || matches!(name, "pre-screen" | "planning")
}

/// Resolves the ordered list of stages a review will run (analysis fan-out
/// followed by consolidation stages).
pub fn planned_stages_from(project: ProjectId, stage_names: &[&'static str]) -> Vec<String> {
    let is_combined = |n: &str| {
        guard::normalize_stage_name(n) == linux_patch_review::COMBINED_ANALYSIS_STAGE_NAME
    };
    match project {
        ProjectId::Linux => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    linux_patch_review::analysis_stage_by_name(n).is_some()
                        || is_combined(n)
                        || prior_feedback::is_prior_feedback_stage_name(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                // prior-links runs only for a pull request with earlier
                // findings, which the plan cannot tell, so it is counted as
                // it starts rather than planned.
                planned.extend(
                    linux_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .filter(|s| s.name != linux_patch_review::PRIOR_LINKS.name)
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
        ProjectId::Sashiko => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    sashiko_patch_review::analysis_stage_by_name(n).is_some()
                        || is_combined(n)
                        || prior_feedback::is_prior_feedback_stage_name(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                planned.extend(
                    sashiko_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .filter(|s| s.name != linux_patch_review::PRIOR_LINKS.name)
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
        ProjectId::Gcc => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    gcc_patch_review::analysis_stage_by_name(n).is_some()
                        || is_combined(n)
                        || prior_feedback::is_prior_feedback_stage_name(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                planned.extend(
                    gcc_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
        ProjectId::Qemu => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    qemu_patch_review::analysis_stage_by_name(n).is_some() || is_combined(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                planned.extend(
                    qemu_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
        ProjectId::Zephyr => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    zephyr_patch_review::analysis_stage_by_name(n).is_some() || is_combined(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                planned.extend(
                    zephyr_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
        ProjectId::E2fsprogs => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    e2fsprogs_patch_review::analysis_stage_by_name(n).is_some()
                        || is_combined(n)
                        || prior_feedback::is_prior_feedback_stage_name(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                planned.extend(
                    e2fsprogs_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
        ProjectId::Llvm => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    llvm_patch_review::analysis_stage_by_name(n).is_some()
                        || is_combined(n)
                        || prior_feedback::is_prior_feedback_stage_name(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                planned.extend(
                    llvm_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
        ProjectId::BinutilsGdb => {
            let mut planned: Vec<String> = stage_names
                .iter()
                .filter(|n| {
                    binutils_gdb_patch_review::analysis_stage_by_name(n).is_some()
                        || is_combined(n)
                        || prior_feedback::is_prior_feedback_stage_name(n)
                })
                .map(|n| n.to_string())
                .collect();
            if !planned.is_empty() {
                planned.extend(
                    binutils_gdb_patch_review::CONSOLIDATION_STAGES
                        .iter()
                        .map(|s| s.name.to_string()),
                );
            }
            planned
        }
    }
}

/// Replaces a dynamic consolidation placeholder (`"verification"` or
/// `"post-verification"`) in `planned_stages` with the concrete stages
/// resolved at runtime (for example `"verification-1..M"` when verification
/// shards >10 candidate clusters, or 0..=10 `"post-verification-*"` stages).
pub fn refine_planned_stages_with_post_verification(
    planned_stages: &[String],
    resolved_stages: &[&'static str],
) -> Vec<String> {
    if resolved_stages.first().is_some_and(|name| {
        prior_attribution::is_prior_attribution_stage_name(name)
            || related_preexisting::is_related_preexisting_stage_name(name)
    }) {
        // `prior-attribution` and the related pre-existing stages have no
        // placeholder: they run only when their inputs exist, so they are
        // inserted ahead of the report stages once resolved.
        let insert_at = planned_stages
            .iter()
            .position(|s| s == "report" || s == "summary")
            .unwrap_or(planned_stages.len());
        let mut updated = planned_stages.to_vec();
        updated.splice(
            insert_at..insert_at,
            resolved_stages.iter().map(|s| (*s).to_string()),
        );
        return updated;
    }
    let target_placeholder = if resolved_stages
        .first()
        .is_some_and(|name| name.starts_with(linux_patch_review::VERIFICATION.name))
    {
        linux_patch_review::VERIFICATION.name
    } else {
        linux_patch_review::POST_VERIFICATION.name
    };
    let mut updated =
        Vec::with_capacity(planned_stages.len().saturating_sub(1) + resolved_stages.len());
    for stage in planned_stages {
        if stage == target_placeholder {
            updated.extend(resolved_stages.iter().map(|s| (*s).to_string()));
        } else {
            updated.push(stage.clone());
        }
    }
    updated
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In no workflow may the review's deadline stop a stage whose stop
    /// would fail the review instead of shortening it: a required stage or
    /// one of a FailFast group. Checked for every project, because a stage
    /// builder one project opts in may be shared with another.
    #[test]
    fn test_no_workflow_lets_the_deadline_fail_a_review() {
        use crate::workflows::linux_patch_review::LinuxPatchReviewState;

        let state = LinuxPatchReviewState::default();
        let cheap = LinuxPatchReviewState {
            cheap_mode: true,
            ..Default::default()
        };
        let workflows = [
            (
                "linux",
                linux_patch_review::build_linux_patch_review_workflow(),
            ),
            (
                "sashiko",
                sashiko_patch_review::build_sashiko_patch_review_workflow(),
            ),
            ("gcc", gcc_patch_review::build_gcc_patch_review_workflow()),
            (
                "qemu",
                qemu_patch_review::build_qemu_patch_review_workflow(),
            ),
            (
                "zephyr",
                zephyr_patch_review::build_zephyr_patch_review_workflow(),
            ),
            (
                "e2fsprogs",
                e2fsprogs_patch_review::build_e2fsprogs_patch_review_workflow(),
            ),
        ];
        for (project, workflow) in &workflows {
            for state in [&state, &cheap] {
                assert_eq!(
                    workflow.stages_a_stop_would_fail(state),
                    Vec::<&str>::new(),
                    "{project}"
                );
            }
        }
    }

    /// Display order comes from the tables, in the order the pipeline runs
    /// them, for each project separately.
    #[test]
    fn test_stage_order_follows_each_projects_pipeline() {
        for project in [
            ProjectId::Linux,
            ProjectId::Sashiko,
            ProjectId::Gcc,
            ProjectId::Qemu,
            ProjectId::Zephyr,
            ProjectId::E2fsprogs,
        ] {
            let tables = stage_tables(project);
            let names: Vec<&str> = tables
                .analysis
                .iter()
                .map(|s| s.name)
                .chain(tables.consolidation.iter().map(|s| s.name))
                .collect();
            for (rank, name) in names.iter().enumerate() {
                assert_eq!(stage_order(project, name), Some(rank as u32), "{name}");
                assert!(reports_stage_row(project, name), "{name}");
            }
            // The planner and the pre-screen are the patch's phase, not rows,
            // and have no rank; nor does a name the table does not know.
            for name in ["planning", "pre-screen", "nonexistent"] {
                assert_eq!(stage_order(project, name), None, "{name}");
                assert!(!reports_stage_row(project, name), "{name}");
            }
        }
        // Each parallel post-verification stage ranks with the entry it runs
        // for, ahead of the report rather than unranked after it.
        for project in [ProjectId::Linux, ProjectId::Sashiko] {
            let base = stage_order(project, "post-verification").expect("ranked");
            for name in linux_patch_review::POST_VERIFICATION_STAGE_NAMES {
                assert_eq!(stage_order(project, name), Some(base), "{name}");
                assert!(reports_stage_row(project, name), "{name}");
            }
            assert!(stage_order(project, "report") > Some(base));
        }
        // Names are matched the way the rest of the pipeline matches them.
        assert_eq!(stage_order(ProjectId::Linux, "Stage_Goal"), Some(0));
        assert_eq!(stage_order(ProjectId::Sashiko, "llm-pipeline"), Some(5));
    }
}

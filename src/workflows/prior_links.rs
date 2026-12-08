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

//! Links a review's findings to the findings of its pull request's earlier
//! revisions (`prior-links` stage).
//!
//! The stage runs after every finding is decided, is the only stage shown the
//! block of earlier findings ([`crate::prior_revisions`]), and may only add a
//! link to a finding the review already has: it cannot add, drop, merge or
//! reclassify a finding, or change its severity. A link names the earlier
//! finding a finding repeats, or whose fix caused it; it is stored in
//! `findings.prior` and shown on the page and in the CLIs. The report is not
//! told about it, so it keeps upstream's rule of never crediting earlier
//! Sashiko reviews.
//!
//! This is separate from upstream's prior-version history (`prior-feedback`
//! and `prior-attribution`), which reads its own context and keeps its own
//! records; neither stage reads the other's.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::prior_revisions::ground_prior_link;
use crate::workflow::output::OutputFormat;
use crate::workflow::policy::{StagePolicy, ToolScope};
use crate::workflow::prompt::PromptTemplate;
use crate::workflow::stage::Stage;
use crate::workflows::linux_patch_review::{LinuxPatchReviewState, PRIOR_LINKS};

/// What the stage is asked to do, before the block of earlier findings. The
/// stage comes after every finding has been decided, so it is told plainly
/// that it judges nothing.
const PRIOR_LINKS_INSTRUCTION: &str = "# Link this review's findings to earlier revisions

This pull request had earlier revisions. The findings they were reported are \
listed below, under \"Findings From Earlier Revisions of This Pull Request\". \
This review has already decided its own findings, listed after them. Your only \
task is to say which of this review's findings repeat an earlier finding, or \
were caused by the change made for one. You do not judge, add, drop or change \
any finding.";

/// How the stage links a finding to an earlier one; one text for both
/// workflows. It names no section of a severity rubric, because the stage
/// writes nothing into a finding: the link is the whole record of the
/// history.
pub(crate) const PRIOR_LINKS_RULES: &str = "PRIOR LINK RULES:
1. REPEAT: link a finding with \"relation\": \"repeat\" when it is the same defect as an \
earlier finding and the current code still has it.
2. FIX REGRESSION: link it with \"relation\": \"fix_regression\" when the code it is about \
was added or changed in response to an earlier finding -- that finding no longer applies, \
and the change that resolved it creates this defect. Establish it by comparing the earlier \
revision's code (its diff above, or the commit named in its patch header, read with the git \
tools; that commit may no longer exist) with the current code; similar wording between two \
findings is not enough.
3. Name the earlier finding exactly as the block above lists it: \"revision\" is the label it \
is listed under (e.g. v3) and \"earlier_problem\" its title, copied exactly. Link only to a \
finding the block lists.
4. Leave a finding out when no earlier finding is its counterpart. Link two findings to the \
same earlier finding only when both are that defect.
5. Whether a finding is valid, and how severe it is, is settled. A link says nothing about \
either, and is never a reason to doubt or defend a finding.";

/// The output format the stage is given, after the findings.
const PRIOR_LINKS_OUTPUT_FORMAT: &str = "Return only JSON of this shape, with no other keys:

{\"links\": [{\"stage_item_id\": \"<the finding's stage_item_id>\", \"relation\": \"repeat\" or \
\"fix_regression\", \"revision\": \"<the label the earlier finding is listed under>\", \
\"earlier_problem\": \"<the earlier finding's title, copied exactly as listed>\"}]}

Return {\"links\": []} when no finding repeats an earlier one or was caused by the fix for \
one.";

/// The most turns the stage may take. It reads code only to tell a fix
/// regression, so a short run is enough.
pub const PRIOR_LINKS_MAX_TURNS: usize = 10;

/// How many outputs the validator rejects for a link that names no listed
/// earlier finding, in one patch review.
const PRIOR_LINK_REJECTIONS: usize = 1;

/// What the stage answers: the links it proposes, and nothing else. Unknown
/// keys are refused, so a model that adds a history field or edits a finding
/// is told so instead of being silently ignored.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriorLinksOutput {
    pub links: Vec<ProposedLink>,
}

/// One proposed link: the finding of this review it is for, by its stage
/// item id, and the earlier finding it names, as the block listed it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedLink {
    pub stage_item_id: String,
    pub relation: String,
    pub revision: String,
    pub earlier_problem: String,
}

impl ProposedLink {
    /// The link as a finding's `prior` key holds it before grounding.
    fn prior(&self) -> Value {
        json!({
            "relation": self.relation,
            "revision": self.revision,
            "earlier_problem": self.earlier_problem,
        })
    }
}

/// The stage item id a finding goes by: VF* for verification's findings,
/// PVF* for post-verification's.
fn stage_item_id(finding: &Value) -> Option<&str> {
    finding.get("stage_item_id").and_then(Value::as_str)
}

fn is_preexisting(item: &Value) -> bool {
    item.get("preexisting")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The review's findings as the stage is shown them: what a link is judged
/// on, and not the severity, the speculative or preexisting marks, or which
/// stage made the finding, since the stage links and does not weigh.
pub(crate) fn linkable_findings(state: &LinuxPatchReviewState) -> Vec<Value> {
    state
        .findings
        .iter()
        .filter(|f| stage_item_id(f).is_some())
        .map(|f| {
            json!({
                "stage_item_id": f.get("stage_item_id"),
                "problem": f.get("problem"),
                "severity_explanation": f.get("severity_explanation"),
                "locations": f.get("locations"),
            })
        })
        .collect()
}

/// Checks what the stage proposes.
///
/// A link for a finding the stage was not shown, or a second link for one
/// finding, is always rejected, naming the stage item id: the reduce could
/// only drop it. A link that names no earlier finding the block listed is
/// rejected once per patch review, with feedback that names the finding, what
/// was wrong and what was listed
/// ([`crate::prior_revisions::PriorReviewContext::link_feedback`]); the
/// closure remembers its rejection, and the workflow, and so the closure, is
/// built anew for each patch a worker reviews. A second faulty output passes,
/// and the reduce removes whatever still does not ground.
fn prior_links_validator()
-> impl Fn(&PriorLinksOutput, &LinuxPatchReviewState) -> Result<(), String> + Send + Sync + 'static
{
    let rejected = std::sync::atomic::AtomicBool::new(false);
    move |output, state| {
        let mut seen = std::collections::HashSet::new();
        let mut faults = Vec::new();
        let mut proposed = Vec::new();
        for link in &output.links {
            let id = Value::from(link.stage_item_id.as_str()).to_string();
            let Some(finding) = state
                .findings
                .iter()
                .find(|f| stage_item_id(f) == Some(link.stage_item_id.as_str()))
            else {
                faults.push(format!("- stage_item_id {id} names no finding in the list"));
                continue;
            };
            if !seen.insert(link.stage_item_id.as_str()) {
                faults.push(format!(
                    "- stage_item_id {id} is linked more than once; give each finding at most one link"
                ));
                continue;
            }
            proposed.push(json!({"problem": finding.get("problem"), "prior": link.prior()}));
        }
        if !faults.is_empty() {
            return Err(format!(
                "These links do not name the findings of this review:\n{}\n\
                 Link only findings in the list, each at most once, by the stage_item_id \
                 written there.",
                faults.join("\n")
            ));
        }
        let Some(context) = &state.prior_reviews else {
            return Ok(());
        };
        if rejected.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        match context.link_feedback(proposed.iter().map(|item| ("finding", item))) {
            Some(feedback) if !rejected.swap(true, std::sync::atomic::Ordering::Relaxed) => {
                Err(feedback)
            }
            _ => Ok(()),
        }
    }
}

/// Writes each link the stage proposes onto its finding, grounded against
/// the block the review was shown ([`ground_prior_link`]), and the same link
/// onto the finding's entry in the verification or post-verification
/// record, so the review map's items carry it too. A link for no finding, or
/// for a preexisting one, is dropped. Nothing else in a finding changes.
pub fn apply_prior_links_stage_output(state: &mut LinuxPatchReviewState, out: PriorLinksOutput) {
    let shown = state.prior_reviews.as_ref();
    for link in out.links {
        let Some(finding) = state
            .findings
            .iter_mut()
            .find(|f| stage_item_id(f) == Some(link.stage_item_id.as_str()))
        else {
            continue;
        };
        if is_preexisting(finding) {
            continue;
        }
        let Some(fields) = finding.as_object_mut() else {
            continue;
        };
        fields.insert("prior".to_string(), link.prior());
        ground_prior_link(finding, shown);
        let Some(grounded) = finding.get("prior").cloned() else {
            continue;
        };
        for record in state
            .verification_findings
            .iter_mut()
            .chain(state.post_verification_findings.iter_mut())
        {
            let id = record
                .get("stage_item_id")
                .or_else(|| record.get("id"))
                .and_then(Value::as_str);
            if id == Some(link.stage_item_id.as_str())
                && let Some(fields) = record.as_object_mut()
            {
                fields.insert("prior".to_string(), grounded.clone());
            }
        }
    }
}

/// Removes any `prior` key a model wrote into an item of a stage that
/// decides findings. Those stages are told nothing about earlier revisions,
/// so a link there was not asked for and was never checked; only this stage
/// writes links ([`apply_prior_links_stage_output`]).
pub(crate) fn drop_unasked_link(item: &mut serde_json::Map<String, Value>) {
    item.remove("prior");
}

/// The `prior-links` stage: links the review's findings to the findings of
/// the pull request's earlier revisions. It runs after every finding is
/// decided, only for a review shown earlier findings and with a finding to
/// link, and it may only add links. `system_prompt` is the workflow's own,
/// so each workflow builds the stage with this.
///
/// Like every consolidation stage it runs past the review's deadline: a
/// stage stopped there counts as missing coverage, and a review whose links
/// were cut short has lost no finding. It is not required: if it fails, the
/// review goes on without links.
pub fn prior_links_stage_for(
    system_prompt: PromptTemplate<LinuxPatchReviewState>,
    max_turns: usize,
    temperature: f32,
    effort: Option<crate::ai::EffortMode>,
) -> Stage<LinuxPatchReviewState, PriorLinksOutput> {
    let user_template = PromptTemplate::<LinuxPatchReviewState>::new(format!(
        r#"{PRIOR_LINKS_INSTRUCTION}{{{{prior_review_section}}}}

Findings of this review:
{{{{findings_to_link}}}}

{PRIOR_LINKS_OUTPUT_FORMAT}"#
    ))
    .with_var("prior_review_section", |s: &LinuxPatchReviewState| {
        s.prior_reviews
            .as_ref()
            .map(|context| format!("\n\n{}\n\n{PRIOR_LINKS_RULES}", context.rendered))
            .unwrap_or_default()
    })
    .with_var("findings_to_link", |s: &LinuxPatchReviewState| {
        serde_json::to_string_pretty(&linkable_findings(s)).unwrap_or_default()
    });
    let defaults = StagePolicy::default();
    Stage::builder(PRIOR_LINKS.name)
        .system_prompt(system_prompt)
        .user_prompt(user_template)
        .output_format(OutputFormat::json().with_validator(prior_links_validator()))
        .policy(StagePolicy {
            tools: ToolScope::All,
            max_turns: max_turns.min(PRIOR_LINKS_MAX_TURNS),
            temperature,
            reasoning_effort: effort.map(crate::ai::EffortMode::lightweight_stage_effort),
            max_validation_attempts: defaults.max_validation_attempts + PRIOR_LINK_REJECTIONS,
            ..defaults
        })
        .skip_if(|s| s.prior_reviews.is_none() || s.findings.is_empty())
        .reduce(apply_prior_links_stage_output)
        .build()
}

/// The Linux workflow's `prior-links` stage.
pub fn prior_links_stage_with_effort(
    max_turns: usize,
    temperature: f32,
    effort: Option<crate::ai::EffortMode>,
) -> Stage<LinuxPatchReviewState, PriorLinksOutput> {
    prior_links_stage_for(
        crate::workflows::linux_patch_review::linux_stage_system_prompt(PRIOR_LINKS.name, true),
        max_turns,
        temperature,
        effort,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prior_revisions::PriorReviewContext;
    use crate::workflow::stage::ExecutableStage;
    use crate::workflows::linux_patch_review::{
        POST_VERIFICATION_STAGE_NAMES, PostVerificationOutput, VerificationOutput,
        analysis_stage_by_name, apply_post_verification_stage_output,
        apply_verification_stage_output,
    };

    /// A block of earlier findings as the worker builds it: one finding on
    /// the earlier version of the patch under review, whose title holds a
    /// placeholder of a prompt template.
    fn prior_reviews() -> PriorReviewContext {
        use crate::prior_revisions::{
            PriorFinding, PriorPatch, PriorReviewTarget, PriorRevision, build_prior_review_context,
        };
        let revision = PriorRevision {
            label: "v1".to_string(),
            head: None,
            same_base: None,
            patches: vec![PriorPatch {
                index: 1,
                subject: "frob: refill the ring".to_string(),
                commit: None,
                same_change_as: None,
                diff: None,
                findings: vec![PriorFinding {
                    severity: crate::db::Severity::High,
                    problem: "frob: refill leaks {{aggregated_concerns}}".to_string(),
                    consequence: Some("a page leaks per failed refill.".to_string()),
                    locations: Vec::new(),
                    prior: None,
                }],
            }],
        };
        let target = PriorReviewTarget {
            index: 1,
            subject: "frob: refill the ring",
            diff: "diff --git a/ring.c b/ring.c\n+refill();\n",
        };
        build_prior_review_context(&[revision], target).expect("a finding to show")
    }

    /// The title `prior_reviews` lists, under v1.
    const LISTED: &str = "frob: refill leaks {{aggregated_concerns}}";

    /// A link to the v1 finding titled `earlier_problem`.
    fn link(earlier_problem: &str) -> Value {
        json!({"relation": "repeat", "revision": "v1", "earlier_problem": earlier_problem})
    }

    /// A finding with stage item id `id`, as `record_verified_findings`
    /// leaves it.
    fn decided_finding(id: &str, problem: &str) -> Value {
        json!({
            "id": id,
            "stage_item_id": id,
            "problem": problem,
            "severity": "High",
            "severity_explanation": "Consequence: a leak.",
            "preexisting": false,
            "locations": [],
        })
    }

    /// A review shown the earlier findings, whose verification kept VF1 and
    /// whose post-verification confirmed PVF1.
    fn decided_review_state() -> LinuxPatchReviewState {
        let vf = decided_finding("VF1", "frob: refill still leaks");
        let pvf = decided_finding("PVF1", "frob: ring stalls");
        LinuxPatchReviewState {
            prior_reviews: Some(prior_reviews()),
            findings: vec![vf.clone(), pvf.clone()],
            verification_findings: vec![vf],
            post_verification_findings: vec![pvf],
            ..Default::default()
        }
    }

    fn proposed(id: &str, earlier_problem: &str) -> Value {
        json!({"stage_item_id": id, "relation": "repeat", "revision": "v1",
               "earlier_problem": earlier_problem})
    }

    fn links_answer(links: Vec<Value>) -> String {
        json!({ "links": links }).to_string()
    }

    /// The `prior-links` stage of each workflow.
    fn prior_links_stages() -> Vec<(&'static str, Stage<LinuxPatchReviewState, PriorLinksOutput>)> {
        vec![
            ("linux", prior_links_stage_with_effort(20, 0.0, None)),
            (
                "sashiko",
                crate::workflows::sashiko_patch_review::prior_links_stage_with_effort(
                    20, 0.0, None,
                ),
            ),
        ]
    }

    /// The stage runs only for a review shown earlier findings that has a
    /// finding to link; it reads code with at most its own turn limit, runs
    /// past the deadline like every consolidation stage, and has one
    /// validation attempt more than the default, for the one link
    /// rejection.
    #[test]
    fn the_prior_links_stage_runs_only_with_history_and_findings() {
        let with_both = decided_review_state();
        let no_history = LinuxPatchReviewState {
            prior_reviews: None,
            ..decided_review_state()
        };
        let no_findings = LinuxPatchReviewState {
            findings: vec![],
            ..decided_review_state()
        };
        for (project, stage) in prior_links_stages() {
            let skips = |s: &LinuxPatchReviewState| stage.skip_if.as_ref().is_some_and(|p| p(s));
            assert!(!skips(&with_both), "{project}");
            assert!(skips(&no_history), "{project}");
            assert!(skips(&no_findings), "{project}");
            assert_eq!(stage.policy.max_turns, PRIOR_LINKS_MAX_TURNS, "{project}");
            assert!(!stage.interruptible(), "{project}");
            assert_eq!(
                stage.policy.max_validation_attempts,
                StagePolicy::default().max_validation_attempts + 1,
                "{project}"
            );
        }
    }

    /// The stage is shown the block, its rules and the findings to link,
    /// each by its stage item id and without its severity or marks, and is
    /// told it judges nothing.
    #[test]
    fn the_prior_links_stage_is_shown_the_findings_it_may_link() {
        let state = decided_review_state();
        for (project, stage) in prior_links_stages() {
            let prompt = stage.user_prompt.render_for_log(&state);
            let block = prompt
                .find("=== Findings From Earlier Revisions of This Pull Request ===")
                .expect("the block");
            let rules = prompt.find("PRIOR LINK RULES:").expect("the rules");
            let findings = prompt
                .find("Findings of this review:")
                .expect("the findings");
            assert!(block < rules && rules < findings, "{project}: {prompt}");
            assert!(prompt.contains(LISTED), "{project}: {prompt}");
            assert!(prompt.contains("\"stage_item_id\": \"PVF1\""), "{project}");
            assert!(
                !prompt.contains("\"severity\":"),
                "{project}: no severity shown"
            );
            assert!(
                prompt.contains("You do not judge, add, drop or change"),
                "{project}"
            );
        }
    }

    /// A link for a finding the stage was not shown, or a second link for
    /// one finding, is always rejected by its stage item id; a link naming no
    /// listed earlier finding is rejected once per review, naming the
    /// finding and what was listed, and the next such answer passes. An
    /// answer with a key the shape does not have does not parse.
    #[test]
    fn the_prior_links_validator_names_each_fault() {
        let state = decided_review_state();
        for (project, stage) in prior_links_stages() {
            let format = &stage.output_format;
            let good = links_answer(vec![proposed("VF1", LISTED)]);
            assert!(format.validate(&good, &state).is_ok(), "{project}");
            assert!(
                format.validate(&links_answer(vec![]), &state).is_ok(),
                "{project}"
            );

            let unknown = format
                .validate(&links_answer(vec![proposed("VF9", LISTED)]), &state)
                .expect_err("an unknown id");
            assert!(
                unknown.contains("stage_item_id \"VF9\" names no finding"),
                "{project}: {unknown}"
            );
            let twice = format
                .validate(
                    &links_answer(vec![proposed("VF1", LISTED), proposed("VF1", LISTED)]),
                    &state,
                )
                .expect_err("a finding linked twice");
            assert!(
                twice.contains("\"VF1\" is linked more than once"),
                "{project}: {twice}"
            );

            let extra = json!({"links": [proposed("VF1", LISTED)], "history": "x"}).to_string();
            assert!(
                format.validate(&extra, &state).is_err(),
                "{project}: unknown key"
            );
            let mut with_note = proposed("VF1", LISTED);
            with_note["note"] = json!("reported before");
            assert!(
                format
                    .validate(&links_answer(vec![with_note]), &state)
                    .is_err(),
                "{project}: unknown key in a link"
            );

            let unlisted = links_answer(vec![proposed("PVF1", "frob: ring stalls")]);
            let feedback = format
                .validate(&unlisted, &state)
                .expect_err("an unlisted earlier title");
            assert!(
                feedback.contains("- the finding \"frob: ring stalls\""),
                "{project}: {feedback}"
            );
            assert!(
                feedback.contains(LISTED),
                "{project}: names what was listed"
            );
            assert!(
                format.validate(&unlisted, &state).is_ok(),
                "{project}: rejected once per review"
            );
            // Id faults are rejected even after the one link rejection.
            assert!(
                format
                    .validate(&links_answer(vec![proposed("VF9", LISTED)]), &state)
                    .is_err(),
                "{project}"
            );
        }
    }

    /// The reduce writes each link, grounded, onto its finding and onto the
    /// finding's verification or post-verification record, and changes
    /// nothing else; a link for no finding, or one that does not ground,
    /// leaves nothing behind.
    #[test]
    fn the_prior_links_reduce_writes_only_grounded_links() {
        let mut state = decided_review_state();
        let before = state.findings.clone();
        apply_prior_links_stage_output(
            &mut state,
            serde_json::from_value(json!({"links": [
                proposed("VF1", &LISTED.to_uppercase()),
                proposed("PVF1", "frob: not listed"),
                proposed("VF9", LISTED),
            ]}))
            .unwrap(),
        );
        let vf = &state.findings[0];
        assert_eq!(
            vf["prior"]["earlier_problem"], LISTED,
            "written back as listed"
        );
        assert_eq!(vf["prior"]["relation"], "repeat");
        assert_eq!(
            vf["prior"]["revision"], "v1",
            "the label it is listed under"
        );
        assert!(
            state.findings[1].get("prior").is_none(),
            "an ungrounded link is removed"
        );
        assert_eq!(state.verification_findings[0]["prior"], vf["prior"]);
        assert!(state.post_verification_findings[0].get("prior").is_none());
        let without_links: Vec<Value> = state
            .findings
            .iter()
            .cloned()
            .map(|mut f| {
                f.as_object_mut().unwrap().remove("prior");
                f
            })
            .collect();
        assert_eq!(without_links, before, "nothing but the link changes");
    }

    /// A stage that decides findings is not asked for links, so any it
    /// returns anyway are dropped before they reach the review's findings.
    #[test]
    fn links_from_the_deciding_stages_are_dropped() {
        let mut state = LinuxPatchReviewState {
            prior_reviews: Some(prior_reviews()),
            all_concerns: vec![json!({"id": "C1", "description": "a ring leak"})],
            ..Default::default()
        };
        let mut finding = decided_finding("VF1", "frob: refill still leaks");
        finding["source_ids"] = json!(["C1"]);
        finding["prior"] = link(LISTED);
        apply_verification_stage_output(
            &mut state,
            VerificationOutput {
                findings: vec![finding],
                ..Default::default()
            },
            analysis_stage_by_name,
        );
        let mut pv = decided_finding("PVF1", "frob: ring stalls");
        pv["source_ids"] = json!(["H1"]);
        pv["prior"] = link(LISTED);
        apply_post_verification_stage_output(
            &mut state,
            POST_VERIFICATION_STAGE_NAMES[0],
            &[json!({"id": "H1", "description": "frob: ring may stall"})],
            PostVerificationOutput {
                findings: vec![pv],
                dismissed_concerns: vec![],
            },
            analysis_stage_by_name,
        );
        assert_eq!(state.findings.len(), 2, "{:?}", state.findings);
        assert!(state.findings.iter().all(|f| f.get("prior").is_none()));
        assert!(state.verification_findings[0].get("prior").is_none());
        assert!(state.post_verification_findings[0].get("prior").is_none());
    }

    /// The report is never handed a finding's link to an earlier Sashiko
    /// finding, so it cannot mention earlier reviews; it still gets
    /// everything else the finding says.
    #[test]
    fn the_report_is_not_given_the_links() {
        let mut state = decided_review_state();
        state.findings[0]["prior"] = link(LISTED);
        let findings = crate::workflows::prior_attribution::report_findings_with_related_json(
            &state.findings,
            &[],
        );
        assert!(!findings.contains("\"prior\""), "{findings}");
        assert!(!findings.contains("aggregated_concerns"), "{findings}");
        assert!(findings.contains("frob: refill still leaks"), "{findings}");
    }

    /// Answers each model request with the next queued text, and nothing
    /// once the queue is empty.
    struct QueuedAnswers(std::sync::Mutex<std::collections::VecDeque<String>>);

    #[async_trait::async_trait]
    impl crate::ai::AiProvider for QueuedAnswers {
        async fn generate_content(
            &self,
            _request: crate::ai::AiRequest,
        ) -> anyhow::Result<crate::ai::AiResponse> {
            Ok(crate::ai::AiResponse {
                content: self.0.lock().unwrap().pop_front(),
                thought: None,
                thought_signature: None,
                tool_calls: None,
                usage: None,
                truncated: false,
            })
        }

        fn get_capabilities(&self) -> crate::ai::ProviderCapabilities {
            crate::ai::ProviderCapabilities {
                model_name: "queued".to_string(),
                context_window_size: 100_000,
            }
        }
    }

    /// The session counts the link rejection and a JSON parse error alike,
    /// so the stage has one attempt more: a parse error, a rejected link and
    /// a second parse error still leave the attempt the correct answer
    /// needs.
    #[tokio::test]
    async fn the_link_rejection_leaves_the_attempts_a_parse_error_needs() {
        for (project, stage) in prior_links_stages() {
            let answers = [
                "not JSON".to_string(),
                links_answer(vec![proposed("VF1", "frob: refill races")]),
                "still not JSON".to_string(),
                links_answer(vec![proposed("VF1", LISTED)]),
            ];
            let tmp = tempfile::tempdir().unwrap();
            let env = crate::workflow::WorkflowEnv {
                provider: std::sync::Arc::new(QueuedAnswers(std::sync::Mutex::new(
                    answers.into_iter().collect(),
                ))),
                tools: std::sync::Arc::new(crate::toolbox::ToolBox::new(tmp.path().to_path_buf())),
                base_dir: tmp.path(),
                context_tag: None,
                wind_down: None,
            };
            let mut reduced = decided_review_state();
            stage
                .execute(&env, &mut reduced, None)
                .await
                .unwrap_or_else(|e| panic!("{project}: {e:#}"));
            assert_eq!(
                reduced.findings[0]["prior"]["earlier_problem"], LISTED,
                "{project}"
            );
        }
    }
}

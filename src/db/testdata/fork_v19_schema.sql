-- Copyright 2026 The Sashiko Authors
--
-- Licensed under the Apache License, Version 2.0 (the "License");
-- you may not use this file except in compliance with the License.
-- You may obtain a copy of the License at
--
--     https://www.apache.org/licenses/LICENSE-2.0
--
-- Unless required by applicable law or agreed to in writing, software
-- distributed under the License is distributed on an "AS IS" BASIS,
-- WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
-- See the License for the specific language governing permissions and
-- limitations under the License.

-- The schema of a deployed database migrated by the 0.6 port, release
-- v0.6.1-ricera.2, at user_version 19: the output of `sqlite3 .schema`
-- without the sqlite_sequence table, which SQLite creates itself. The
-- fork migration tests load it to check the bridge against a real fork
-- database rather than one rebuilt from today's migrations. Never edit
-- it to match a later schema.

CREATE TABLE mailing_lists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    nntp_group TEXT NOT NULL UNIQUE,
    last_article_num INTEGER DEFAULT 0
);
CREATE TABLE subsystems (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    mailing_list_address TEXT NOT NULL UNIQUE
);
CREATE TABLE threads (
    id INTEGER PRIMARY KEY,
    root_message_id TEXT,
    subject TEXT,
    last_updated INTEGER
);
CREATE TABLE messages (
    id INTEGER PRIMARY KEY,
    message_id TEXT NOT NULL UNIQUE,
    thread_id INTEGER,
    in_reply_to TEXT,
    author TEXT,
    subject TEXT,
    date INTEGER,
    body TEXT,
    to_recipients TEXT,
    cc_recipients TEXT,
    git_blob_hash TEXT,
    mailing_list TEXT,
    references_hdr TEXT,
    FOREIGN KEY(thread_id) REFERENCES threads(id)
);
CREATE TABLE baselines (
    id INTEGER PRIMARY KEY,
    repo_url TEXT,
    branch TEXT,
    last_known_commit TEXT
);
CREATE TABLE patchsets (
    id INTEGER PRIMARY KEY,
    thread_id INTEGER,
    cover_letter_message_id TEXT,
    subject TEXT,
    author TEXT,
    date INTEGER,
    status TEXT DEFAULT 'Incomplete', -- Incomplete, Pending, In Review, Cancelled, Reviewed, Failed
    total_parts INTEGER,
    received_parts INTEGER,
    subject_index INTEGER DEFAULT 9999,
    parser_version INTEGER DEFAULT 0,
    to_recipients TEXT,
    cc_recipients TEXT,
    baseline_id INTEGER,
    baseline_part_index INTEGER, -- part that supplied baseline_id; NULL if unknown
    model_name TEXT,
    mr_url TEXT,
    mr_title TEXT,
    mr_number INTEGER,
    prompts_git_hash TEXT,
    baseline_logs TEXT,
    failed_reason TEXT,
    skip_filters TEXT,
    only_filters TEXT,
    target_review_count INTEGER DEFAULT 1,
    provider TEXT,
    embargo_until INTEGER,
    embargo_release_started_at INTEGER,
    slug TEXT, -- URL-friendly slug like "reponame-725" (repo-mrnum)
    review_duration_seconds INTEGER, mr_body TEXT, b4_cover_letter TEXT, -- wall time from entering review to a final result
    FOREIGN KEY(thread_id) REFERENCES threads(id),
    FOREIGN KEY(cover_letter_message_id) REFERENCES messages(message_id),
    FOREIGN KEY(baseline_id) REFERENCES baselines(id)
);
CREATE INDEX idx_patchsets_status ON patchsets(status);
CREATE TABLE patchset_activity (
    key TEXT PRIMARY KEY,        -- "patchset:42", "patchset:42/patch:7/stage:5", "commit:<sha>"
    patchset_id INTEGER,         -- NULL for commit-keyed fetch work
    phase TEXT NOT NULL,         -- serialized Phase
    description TEXT NOT NULL,   -- human-readable summary
    updated_at INTEGER NOT NULL  -- unix seconds of the last report
);
CREATE INDEX idx_patchset_activity_patchset ON patchset_activity(patchset_id);
CREATE TABLE patches (
    id INTEGER PRIMARY KEY,
    patchset_id INTEGER NOT NULL,
    message_id TEXT NOT NULL,
    part_index INTEGER,
    diff TEXT,
    status TEXT,
    apply_error TEXT, git_patch_id TEXT,
    FOREIGN KEY(patchset_id) REFERENCES patchsets(id),
    FOREIGN KEY(message_id) REFERENCES messages(message_id),
    UNIQUE(patchset_id, message_id)
);
CREATE TABLE reviews (
    id INTEGER PRIMARY KEY,
    patchset_id INTEGER NOT NULL,
    patch_id INTEGER, -- Optional link to specific patch
    summary TEXT,
    result_description TEXT,
    created_at INTEGER,
    interaction_id TEXT,
    status TEXT DEFAULT 'Pending', -- Pending, In Review, Cancelled, Reviewed, Failed
    logs TEXT,
    inline_review TEXT,
    stage_failures TEXT,  -- JSON array of stages that did not complete
    attempt INTEGER,      -- 1-based; which retry of this patch produced this row
    duration_seconds INTEGER,  -- wall time from the first attempt to this result, retries included
    stage_durations TEXT,      -- JSON array of {stage, seconds} for this attempt
    baseline_id INTEGER,
    model TEXT,
    prompts_hash TEXT,
    provider TEXT, stage_outputs TEXT, resumed_from INTEGER, waits TEXT, reference_repos TEXT,
    FOREIGN KEY(patchset_id) REFERENCES patchsets(id),
    FOREIGN KEY(patch_id) REFERENCES patches(id),
    FOREIGN KEY(interaction_id) REFERENCES ai_interactions(id),
    FOREIGN KEY(baseline_id) REFERENCES baselines(id)
);
CREATE TABLE findings (
    id INTEGER PRIMARY KEY,
    review_id INTEGER NOT NULL,
    severity INTEGER NOT NULL, -- 1: Low, 2: Medium, 3: High, 4: Critical
    severity_explanation TEXT,
    problem TEXT,
    suggestion TEXT,
    preexisting INTEGER, -- 0 = false, 1 = true
    locations TEXT, headline TEXT, prior TEXT,
    FOREIGN KEY(review_id) REFERENCES reviews(id)
);
CREATE INDEX idx_findings_review_id ON findings(review_id);
CREATE INDEX idx_findings_severity ON findings(severity);
CREATE TABLE ai_interactions (
    id TEXT PRIMARY KEY,
    parent_interaction_id TEXT,
    workflow_id TEXT,
    provider TEXT,
    model TEXT,
    input_context TEXT,
    output_raw TEXT,
    tokens_in INTEGER,
    tokens_out INTEGER,
    tokens_cached INTEGER,
    created_at INTEGER
);
CREATE TABLE messages_subsystems (
    message_id INTEGER NOT NULL,
    subsystem_id INTEGER NOT NULL,
    PRIMARY KEY (message_id, subsystem_id),
    FOREIGN KEY(message_id) REFERENCES messages(id),
    FOREIGN KEY(subsystem_id) REFERENCES subsystems(id)
);
CREATE TABLE threads_subsystems (
    thread_id INTEGER NOT NULL,
    subsystem_id INTEGER NOT NULL,
    PRIMARY KEY (thread_id, subsystem_id),
    FOREIGN KEY(thread_id) REFERENCES threads(id),
    FOREIGN KEY(subsystem_id) REFERENCES subsystems(id)
);
CREATE TABLE patches_subsystems (
    patch_id INTEGER NOT NULL,
    subsystem_id INTEGER NOT NULL,
    PRIMARY KEY (patch_id, subsystem_id),
    FOREIGN KEY(patch_id) REFERENCES patches(id),
    FOREIGN KEY(subsystem_id) REFERENCES subsystems(id)
);
CREATE TABLE patchsets_subsystems (
    patchset_id INTEGER NOT NULL,
    subsystem_id INTEGER NOT NULL,
    PRIMARY KEY (patchset_id, subsystem_id),
    FOREIGN KEY(patchset_id) REFERENCES patchsets(id),
    FOREIGN KEY(subsystem_id) REFERENCES subsystems(id)
);
CREATE INDEX idx_patchsets_cover_message_id ON patchsets(cover_letter_message_id);
CREATE INDEX idx_messages_thread_id ON messages(thread_id);
CREATE INDEX idx_patches_patchset_id ON patches(patchset_id);
CREATE INDEX idx_messages_date ON messages(date);
CREATE INDEX idx_messages_day ON messages(strftime('%Y-%m-%d', date, 'unixepoch'));
CREATE INDEX idx_patchsets_day ON patchsets(strftime('%Y-%m-%d', date, 'unixepoch'));
CREATE INDEX idx_messages_subsystems_sid ON messages_subsystems(subsystem_id);
CREATE INDEX idx_patchsets_subsystems_sid ON patchsets_subsystems(subsystem_id);
CREATE TABLE people (
    id INTEGER PRIMARY KEY,
    name TEXT,
    email TEXT NOT NULL UNIQUE
);
CREATE TABLE messages_recipients (
    message_id INTEGER NOT NULL,
    person_id INTEGER NOT NULL,
    recipient_type TEXT NOT NULL, -- 'To', 'Cc'
    PRIMARY KEY (message_id, person_id),
    FOREIGN KEY(message_id) REFERENCES messages(id) ON DELETE CASCADE,
    FOREIGN KEY(person_id) REFERENCES people(id) ON DELETE CASCADE
);
CREATE TABLE messages_mailing_lists (
    message_id INTEGER NOT NULL,
    mailing_list_id INTEGER NOT NULL,
    PRIMARY KEY (message_id, mailing_list_id),
    FOREIGN KEY(message_id) REFERENCES messages(id) ON DELETE CASCADE,
    FOREIGN KEY(mailing_list_id) REFERENCES mailing_lists(id) ON DELETE CASCADE
);
CREATE TABLE tool_usages (
    id INTEGER PRIMARY KEY,
    review_id INTEGER NOT NULL,
    provider TEXT,
    model TEXT,
    tool_name TEXT,
    arguments TEXT,
    output_length INTEGER,
    created_at INTEGER, repo TEXT,
    FOREIGN KEY(review_id) REFERENCES reviews(id)
);
CREATE INDEX idx_tool_usages_review ON tool_usages(review_id);
CREATE TABLE email_outbox (
    id INTEGER PRIMARY KEY,
    patch_id INTEGER,
    status TEXT DEFAULT 'Pending',
    to_addresses TEXT,
    cc_addresses TEXT,
    subject TEXT,
    in_reply_to TEXT,
    references_hdr TEXT,
    body TEXT,
    locked_at INTEGER,
    error_log TEXT,
    created_at INTEGER, kind TEXT NOT NULL DEFAULT 'review_notification',
    FOREIGN KEY(patch_id) REFERENCES patches(id)
);
CREATE INDEX idx_email_outbox_status ON email_outbox(status);
CREATE INDEX idx_ai_interactions_tokens ON ai_interactions(id, tokens_in, tokens_out, tokens_cached);
CREATE INDEX idx_reviews_grouping ON reviews(provider, model, status, interaction_id);
CREATE INDEX idx_tool_usages_stats ON tool_usages(provider, model, tool_name, output_length);
CREATE INDEX idx_patchsets_date ON patchsets(date DESC);
CREATE INDEX idx_reviews_patchset_status ON reviews(patchset_id, status);
CREATE INDEX idx_reviews_day ON reviews(strftime('%Y-%m-%d', created_at, 'unixepoch'), status);
CREATE INDEX idx_email_outbox_patch_id ON email_outbox(patch_id);
CREATE TABLE patchwork_outbox (
    id INTEGER PRIMARY KEY,
    patch_msg_id TEXT NOT NULL,
    api_url TEXT NOT NULL,
    check_state TEXT NOT NULL,
    description TEXT NOT NULL,
    target_url TEXT NOT NULL,
    context TEXT NOT NULL DEFAULT 'sashiko',
    status TEXT DEFAULT 'Pending',
    retry_count INTEGER DEFAULT 0,
    next_retry_at INTEGER,
    locked_at INTEGER,
    error_log TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_patchwork_outbox_status ON patchwork_outbox(status);
CREATE INDEX idx_reviews_patch_status ON reviews(patch_id, status);
CREATE UNIQUE INDEX idx_patchsets_slug ON patchsets(slug) WHERE slug IS NOT NULL;
CREATE INDEX idx_patchsets_status_embargo_until ON patchsets(status, embargo_until);
CREATE INDEX idx_patchsets_mr_url ON patchsets(mr_url);
CREATE TABLE bugs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    bugid TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,

    -- Triage lifecycle. Written by humans, the API, and the dedup stage.
    lifecycle_status TEXT NOT NULL DEFAULT 'new'
        CHECK (lifecycle_status IN
            ('new', 'open', 'fixed', 'dismissed', 'duplicate', 'closed')),

    -- Analysis execution state. Written exclusively by the bug worker.
    pipeline_state TEXT NOT NULL DEFAULT 'pending'
        CHECK (pipeline_state IN
            ('pending', 'running', 'succeeded', 'failed', 'abandoned')),

    reporter TEXT NOT NULL,
    reported_at INTEGER NOT NULL,

    -- Assignment is a bare email address on purpose: Sashiko stores no
    -- persistent user records, so there is no table to reference here.
    assignee TEXT,
    assigned_at INTEGER,

    -- Immutable discovery provenance.
    discovered_in_patchset_id INTEGER,
    discovered_in_patch_id INTEGER,
    discovered_in_commit TEXT,
    source_ref TEXT,

    duplicate_of_id INTEGER,

    -- Worker lease. A claim is only valid until lease_expires_at, after which
    -- any worker may reclaim the bug.
    locked_by TEXT,
    lease_expires_at INTEGER,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,

    -- Fields projected out of enrichment payloads by trigger so that listing
    -- and sorting do not need a correlated json_extract subquery per row.
    severity_int INTEGER NOT NULL DEFAULT 0 CHECK (severity_int BETWEEN 0 AND 4),
    verified_on_sha TEXT,
    introducing_commit_sha TEXT,
    fixed_in_commit_sha TEXT,

    -- Attribution side channel read by the audit triggers below. Writers set
    -- these in the same statement as the change being audited. They are NOT
    -- NULL with a default so that a writer which forgets degrades to 'system'
    -- instead of silently inheriting whoever touched the row previously.
    audit_author TEXT NOT NULL DEFAULT 'system',
    audit_tool TEXT NOT NULL DEFAULT 'system',
    audit_model TEXT,

    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,

    CHECK (duplicate_of_id IS NULL OR duplicate_of_id != id),
    -- A bug is marked duplicate if and only if it points at a canonical bug.
    CHECK ((lifecycle_status = 'duplicate') = (duplicate_of_id IS NOT NULL)),
    CHECK (assignee IS NULL OR length(trim(assignee)) > 0),
    CHECK (assignee IS NOT NULL OR assigned_at IS NULL),

    FOREIGN KEY(discovered_in_patchset_id) REFERENCES patchsets(id) ON DELETE SET NULL,
    FOREIGN KEY(discovered_in_patch_id) REFERENCES patches(id) ON DELETE SET NULL,
    -- RESTRICT rather than SET NULL: nulling duplicate_of_id would violate the
    -- lifecycle_status CHECK above, so duplicates must be re-parented first.
    FOREIGN KEY(duplicate_of_id) REFERENCES bugs(id) ON DELETE RESTRICT
);
CREATE INDEX idx_bugs_lifecycle ON bugs(lifecycle_status, created_at DESC);
CREATE INDEX idx_bugs_pipeline ON bugs(pipeline_state, created_at);
CREATE INDEX idx_bugs_assignee ON bugs(assignee, lifecycle_status);
CREATE INDEX idx_bugs_severity ON bugs(severity_int DESC, id DESC);
CREATE INDEX idx_bugs_reporter ON bugs(reporter);
CREATE INDEX idx_bugs_reported_at ON bugs(reported_at);
CREATE INDEX idx_bugs_duplicate_of_id ON bugs(duplicate_of_id);
CREATE INDEX idx_bugs_lease ON bugs(pipeline_state, lease_expires_at);
CREATE TABLE bug_enrichments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    bug_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    tool TEXT NOT NULL,
    model TEXT,
    author TEXT,
    created_at INTEGER NOT NULL,
    content TEXT,
    data_json TEXT,
    tokens_in INTEGER,
    tokens_out INTEGER,
    tokens_cached INTEGER,
    logs TEXT,
    FOREIGN KEY(bug_id) REFERENCES bugs(id) ON DELETE CASCADE
);
CREATE INDEX idx_bug_enrichments_bug_id ON bug_enrichments(bug_id, created_at, id);
CREATE INDEX idx_bug_enrichments_kind ON bug_enrichments(kind, bug_id);
CREATE INDEX idx_bug_enrichments_tool ON bug_enrichments(tool);
CREATE TABLE bug_subsystems (
    bug_id INTEGER NOT NULL,
    subsystem TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'caller_supplied'
        CHECK (source IN ('maintainers_section', 'path_prefix', 'caller_supplied')),
    PRIMARY KEY (bug_id, subsystem),
    FOREIGN KEY(bug_id) REFERENCES bugs(id) ON DELETE CASCADE
);
CREATE INDEX idx_bug_subsystems_subsystem ON bug_subsystems(subsystem, bug_id);
CREATE INDEX idx_bug_subsystems_bug_id ON bug_subsystems(bug_id);
CREATE INDEX idx_bug_subsystems_authorizing
    ON bug_subsystems(bug_id, subsystem)
    WHERE source = 'maintainers_section';
CREATE TABLE bug_reviews (
    review_id INTEGER NOT NULL,
    bug_id INTEGER NOT NULL,
    is_newly_discovered INTEGER NOT NULL DEFAULT 1, -- 1 = newly discovered, 0 = matched existing
    PRIMARY KEY (review_id, bug_id),
    FOREIGN KEY(review_id) REFERENCES reviews(id) ON DELETE CASCADE,
    FOREIGN KEY(bug_id) REFERENCES bugs(id) ON DELETE CASCADE
);
CREATE INDEX idx_bug_reviews_review ON bug_reviews(review_id);
CREATE INDEX idx_bug_reviews_bug ON bug_reviews(bug_id);
CREATE TABLE bug_vectors (
    bug_id INTEGER NOT NULL,
    model TEXT NOT NULL DEFAULT '',
    vector_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (bug_id, model),
    FOREIGN KEY(bug_id) REFERENCES bugs(id) ON DELETE CASCADE
);
CREATE INDEX idx_bug_vectors_bug_id ON bug_vectors(bug_id);
CREATE TRIGGER trg_bugs_audit_insert
AFTER INSERT ON bugs
FOR EACH ROW
BEGIN
    INSERT INTO bug_enrichments (
        bug_id, kind, tool, author, model, created_at, content, data_json
    ) VALUES (
        new.id,
        'audit',
        new.audit_tool,
        new.audit_author,
        new.audit_model,
        strftime('%s', 'now'),
        'Bug created',
        json_object('action', 'created')
    );
END;
CREATE TRIGGER trg_bugs_audit_lifecycle_status
AFTER UPDATE OF lifecycle_status ON bugs
FOR EACH ROW
WHEN old.lifecycle_status IS NOT new.lifecycle_status
BEGIN
    INSERT INTO bug_enrichments (
        bug_id, kind, tool, author, model, created_at, content, data_json
    ) VALUES (
        new.id,
        'audit',
        new.audit_tool,
        new.audit_author,
        new.audit_model,
        strftime('%s', 'now'),
        'Status changed from "' || old.lifecycle_status || '" to "' || new.lifecycle_status || '"',
        json_object('field', 'lifecycle_status', 'old', old.lifecycle_status, 'new', new.lifecycle_status)
    );
END;
CREATE TRIGGER trg_bugs_audit_title
AFTER UPDATE OF title ON bugs
FOR EACH ROW
WHEN old.title IS NOT new.title
BEGIN
    INSERT INTO bug_enrichments (
        bug_id, kind, tool, author, model, created_at, content, data_json
    ) VALUES (
        new.id,
        'audit',
        new.audit_tool,
        new.audit_author,
        new.audit_model,
        strftime('%s', 'now'),
        'Field "title" changed from "' || substr(IFNULL(old.title, 'null'), 1, 50) || '" to "' || substr(IFNULL(new.title, 'null'), 1, 50) || '"',
        json_object('field', 'title', 'old', old.title, 'new', new.title)
    );
END;
CREATE TRIGGER trg_bugs_audit_duplicate_of_id
AFTER UPDATE OF duplicate_of_id ON bugs
FOR EACH ROW
WHEN old.duplicate_of_id IS NOT new.duplicate_of_id
BEGIN
    INSERT INTO bug_enrichments (
        bug_id, kind, tool, author, model, created_at, content, data_json
    ) VALUES (
        new.id,
        'audit',
        new.audit_tool,
        new.audit_author,
        new.audit_model,
        strftime('%s', 'now'),
        'Field "duplicate_of_id" changed from "' || IFNULL(CAST(old.duplicate_of_id AS TEXT), 'null') || '" to "' || IFNULL(CAST(new.duplicate_of_id AS TEXT), 'null') || '"',
        json_object('field', 'duplicate_of_id', 'old', old.duplicate_of_id, 'new', new.duplicate_of_id)
    );
END;
CREATE TRIGGER trg_bugs_audit_assignee
AFTER UPDATE OF assignee ON bugs
FOR EACH ROW
WHEN old.assignee IS NOT new.assignee
BEGIN
    INSERT INTO bug_enrichments (
        bug_id, kind, tool, author, model, created_at, content, data_json
    ) VALUES (
        new.id,
        'audit',
        new.audit_tool,
        new.audit_author,
        new.audit_model,
        strftime('%s', 'now'),
        CASE
            WHEN new.assignee IS NULL THEN 'Unassigned from ' || old.assignee
            WHEN old.assignee IS NULL THEN 'Assigned to ' || new.assignee
            ELSE 'Reassigned from ' || old.assignee || ' to ' || new.assignee
        END,
        json_object('field', 'assignee', 'old', old.assignee, 'new', new.assignee)
    );
END;
CREATE TRIGGER trg_bug_subsystems_audit_insert
AFTER INSERT ON bug_subsystems
FOR EACH ROW
BEGIN
    INSERT INTO bug_enrichments (
        bug_id, kind, tool, author, model, created_at, content, data_json
    ) VALUES (
        new.bug_id,
        'audit',
        IFNULL((SELECT audit_tool FROM bugs WHERE id = new.bug_id), 'system'),
        (SELECT audit_author FROM bugs WHERE id = new.bug_id),
        (SELECT audit_model FROM bugs WHERE id = new.bug_id),
        strftime('%s', 'now'),
        'Subsystem "' || new.subsystem || '" added',
        json_object('action', 'subsystem_added', 'subsystem', new.subsystem)
    );
END;
CREATE TRIGGER trg_bug_subsystems_audit_source
AFTER UPDATE OF source ON bug_subsystems
FOR EACH ROW
WHEN old.source <> new.source
BEGIN
    INSERT INTO bug_enrichments (
        bug_id, kind, tool, author, model, created_at, content, data_json
    ) VALUES (
        new.bug_id,
        'audit',
        IFNULL((SELECT audit_tool FROM bugs WHERE id = new.bug_id), 'system'),
        (SELECT audit_author FROM bugs WHERE id = new.bug_id),
        (SELECT audit_model FROM bugs WHERE id = new.bug_id),
        strftime('%s', 'now'),
        'Subsystem "' || new.subsystem || '" reattributed from ' || old.source
            || ' to ' || new.source,
        json_object(
            'action', 'subsystem_reattributed',
            'subsystem', new.subsystem,
            'old', old.source,
            'new', new.source
        )
    );
END;
CREATE TRIGGER trg_bug_enrichments_project_severity
AFTER INSERT ON bug_enrichments
FOR EACH ROW
WHEN new.kind = 'severity_calibration' AND new.data_json IS NOT NULL
BEGIN
    -- Precedence matches Bug::severity in db.rs: the severity string wins, and
    -- severity_int is only consulted when the string is absent or unknown.
    UPDATE bugs
    SET severity_int = COALESCE(
        CASE LOWER(json_extract(new.data_json, '$.severity'))
            WHEN 'critical' THEN 4
            WHEN 'high' THEN 3
            WHEN 'medium' THEN 2
            WHEN 'low' THEN 1
        END,
        CAST(json_extract(new.data_json, '$.severity_int') AS INTEGER),
        0)
    WHERE id = new.bug_id;
END;
CREATE TRIGGER trg_bug_enrichments_project_verification
AFTER INSERT ON bug_enrichments
FOR EACH ROW
WHEN new.kind = 'verification'
    AND json_extract(new.data_json, '$.verified_on_sha') IS NOT NULL
BEGIN
    UPDATE bugs
    SET verified_on_sha = json_extract(new.data_json, '$.verified_on_sha')
    WHERE id = new.bug_id;
END;
CREATE TRIGGER trg_bug_enrichments_project_origin
AFTER INSERT ON bug_enrichments
FOR EACH ROW
WHEN new.kind = 'origin_discovery'
    AND json_extract(new.data_json, '$.introducing_commit_sha') IS NOT NULL
BEGIN
    UPDATE bugs
    SET introducing_commit_sha = json_extract(new.data_json, '$.introducing_commit_sha')
    WHERE id = new.bug_id;
END;
CREATE TRIGGER trg_bug_enrichments_project_fix
AFTER INSERT ON bug_enrichments
FOR EACH ROW
WHEN new.kind = 'fix_candidate'
    AND json_extract(new.data_json, '$.commit_sha') IS NOT NULL
BEGIN
    UPDATE bugs
    SET fixed_in_commit_sha = json_extract(new.data_json, '$.commit_sha')
    WHERE id = new.bug_id;
END;
CREATE INDEX idx_email_outbox_kind_created
    ON email_outbox(kind, created_at);
CREATE INDEX idx_patches_message_id ON patches(message_id);
CREATE INDEX idx_patchsets_thread_id ON patchsets(thread_id);
CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE patchset_maintainer_sections (
    patchset_id INTEGER NOT NULL,
    subsystem TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'caller_supplied'
        CHECK (source IN ('maintainers_section', 'path_prefix', 'caller_supplied')),
    PRIMARY KEY (patchset_id, subsystem),
    FOREIGN KEY(patchset_id) REFERENCES patchsets(id) ON DELETE CASCADE
);
CREATE INDEX idx_patchset_maintainer_sections_subsystem
    ON patchset_maintainer_sections(subsystem, patchset_id);
CREATE INDEX idx_patchset_maintainer_sections_authorizing
    ON patchset_maintainer_sections(patchset_id, subsystem)
    WHERE source = 'maintainers_section';
CREATE TABLE forge_outbox (
    id INTEGER PRIMARY KEY,
    patchset_id INTEGER NOT NULL UNIQUE,
    provider TEXT NOT NULL,
    repo TEXT NOT NULL,
    pr_number INTEGER NOT NULL,
    head_sha TEXT,
    body TEXT NOT NULL,
    target_url TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'Pending',
    retry_count INTEGER NOT NULL DEFAULT 0,
    next_retry_at INTEGER,
    locked_at INTEGER,
    error_log TEXT,
    created_at INTEGER NOT NULL,
    FOREIGN KEY(patchset_id) REFERENCES patchsets(id)
);
CREATE INDEX idx_forge_outbox_status ON forge_outbox(status);
CREATE INDEX idx_patchsets_mr_number ON patchsets(mr_number) WHERE mr_number IS NOT NULL;
CREATE INDEX idx_patchsets_author_date ON patchsets(author, date);
CREATE INDEX idx_patches_git_patch_id
    ON patches(git_patch_id);
CREATE INDEX idx_bugs_fix_check
    ON bugs(lifecycle_status, pipeline_state, updated_at ASC, id ASC);
CREATE TABLE review_log_entries (
    id INTEGER PRIMARY KEY,
    review_id INTEGER NOT NULL,
    seq INTEGER NOT NULL,          -- position in the review's conversation; a rerun of the row continues past the last run's
    stage TEXT,                    -- stage name; NULL for the system message
    role TEXT NOT NULL,            -- AiRole as serde writes it: system, user, assistant, tool
    message TEXT NOT NULL,         -- the serialised AiMessage
    created_at INTEGER NOT NULL    -- unix seconds
);
CREATE UNIQUE INDEX idx_review_log_entries_review ON review_log_entries(review_id, seq);

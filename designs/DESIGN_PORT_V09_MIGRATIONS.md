# Fork Migrations on Upstream 0.9: A Separate Counter and a Bridge

## 1. Problem Statement

The fork's deployed databases were migrated by the 0.6 port. That port
numbered its own migrations after upstream's 0.6 chain, so they took
`PRAGMA user_version` 14 to 19:

| user_version | Fork (deployed) | Upstream 0.9 |
|---|---|---|
| 14 | `reviews.reference_repos` | patchset version lineage |
| 15 | `patchset_activity`; review attempt and timing columns | index on `reviews(patchset_id, patch_id, status)` |
| 16 | `review_log_entries` | `fetch_queue` |
| 17 | `patchsets.mr_body`, `idx_patchsets_mr_url` | `forge_comments`, `prior_feedback_resolutions`, six `findings` columns |
| 18 | `findings.prior` | `bug_upstream_sections`, `patchset_upstream_sections` |
| 19 | `patchsets.b4_cover_letter` | `preexisting_disclosures` |
| 20 | (none) | `patchsets.priority` |
| 21 | (none) | bug security evaluation columns, trigger, backfill |
| 22 | (none) | review reuse columns |

Upstream's `Database::migrate` runs each step `if current_version < N`. A
0.9-based fork binary that kept the fork's migrations at 14 to 19, or
renumbered them after upstream's, would open a deployed database at 19 and
run only upstream 20 to 22. Upstream's 14 to 19 would never run, so the
lineage columns, `fetch_queue`, `forge_comments`, the attribution columns,
the upstream sections and the disclosure tables would be missing. The
daemon would then fail at runtime with "no such table" or "no such column",
while the migration log looked normal.

Renumbering the fork's migrations after upstream's does not hold either:
upstream added 022 after the comparison was written, and every later
upstream migration would collide again.

## 2. Goals

- Upstream's migrations keep `PRAGMA user_version` and their numbers, so
  upstream migrations can be merged on every rebase without renumbering.
- The fork's migrations have their own counter, which upstream never
  touches.
- A database migrated by the 0.6 port, at any of its versions 14 to 19,
  ends up with every upstream table and column and every fork table and
  column, with no row lost.
- A fresh database and an upstream-only database end up with the same
  schema as a migrated fork database.
- Every step is transactional, idempotent and safe against a second process
  migrating at the same time, as upstream's steps already are.
- A binary refuses to start on a database newer than it knows.

## 3. Non-Goals

- Changing upstream's migrations or their files.
- Porting the fork features that use the fork's columns. They arrive in
  later port steps; this step only puts their schema in place.
- Retiring fork columns that upstream supersedes, such as `findings.prior`.
  That is decided with the earlier-revision history (decision D5), later.
- Migrating fork data into upstream's new columns, for example old
  earlier-finding links into upstream's attribution columns.

## 4. Anti-Goals

- **No editing of landed migrations.** The six fork migrations are already
  applied on the deployed databases, so their SQL is carried over byte for
  byte. Only their file names and numbering change.
- **No dropping or rewriting tables.** The bridge changes two counters and
  nothing else.

## 5. Design

### 5.1 Two counters

- **Upstream:** `PRAGMA user_version`, unchanged, owned by upstream's
  steps.
- **Fork:** the `meta` row `fork_schema_version` (the `meta` table is
  upstream migration 008). An absent row means 0.
- `meta` rather than SQLite's other header integer, `application_id`,
  because `application_id` identifies a file format to tools such as
  `file(1)` and should not change with the schema.

### 5.2 Fork migration files

The six fork migrations move to `src/migrations/fork/`, numbered from 1 in
the order the deployed databases applied them:

| Fork version | File | Was |
|---|---|---|
| 1 | `fork/001_review_reference_repos.sql` | 014 |
| 2 | `fork/002_review_activity_and_timing.sql` | 015 |
| 3 | `fork/003_review_log_entries.sql` | 016 |
| 4 | `fork/004_patchsets_mr_body.sql` | 017 |
| 5 | `fork/005_findings_prior.sql` | 018 |
| 6 | `fork/006_patchsets_b4_cover_letter.sql` | 019 |
| 7 | `fork/007_review_earlier_attempts.sql` | new: `reviews.earlier_attempts`, from the timeout port's row reuse (D3) |

All six land in this step, in this order, even though the features that use
them are ported later. The deployed databases applied them in this order,
so the numbering must match for the bridge to map one onto the other. Any
later fork migration is fork 7 and up.

Each keeps the guard it has on `port/v0.6.1`: a `PRAGMA table_info` check
before `ALTER TABLE ... ADD COLUMN`, and `IF NOT EXISTS` on tables and
indexes. The Rust that applied fork 2's columns and forks 4 to 6
(`migrate_text_column`) moves with them.

### 5.3 Order inside `migrate()`

1. The bridge (5.4).
2. Upstream's chain, unchanged.
3. `migrate_fork()`: for each fork version N not yet applied, in its own
   `BEGIN IMMEDIATE` transaction, re-read `fork_schema_version` under the
   lock, skip if it is already at N or later, otherwise apply the guarded
   DDL, set the row to N and commit. This mirrors upstream's locked steps
   14 to 22.

Fork migrations run after upstream's because they alter upstream tables
(`reviews`, `patchsets`, `findings`), which must exist first. Upstream's
first migration creates all of them and `meta`, so only a hand-built
partial schema lacks one; some upstream tests build such schemas and rely
on upstream's steps skipping what they cannot alter. `migrate_fork()`
skips as a whole, with a warning, when any of the four is missing.

### 5.4 The bridge

A database migrated by the 0.6 port is recognized by three facts. They are
read once on a read connection, and again inside a `BEGIN IMMEDIATE`
transaction before anything is written:

- `user_version` is between 14 and 19;
- the fork marker `reviews.reference_repos` exists (fork 1, the first fork
  migration, so every fork database at 14 or later has it);
- upstream's marker `patchsets.previous_patchset_id` is absent (upstream
  14, so every upstream database at 14 or later has it).

When all three hold, the bridge sets `fork_schema_version` to
`user_version - 13` (the fork migrations the database has applied, 1 to 6)
and `user_version` to 13, then commits. Upstream's 14 to 22 then run as on
any database at 13. Each is guarded, and none of their names exist on a
fork database, so they add their columns and tables. The fork steps then
find the counter where the bridge left it and apply only what is missing.

Other cases:

| State | Action |
|---|---|
| Upstream marker present | None, whatever else holds. Every database this binary has migrated has both markers, and upstream's own tests rewind a fully migrated database to an older `user_version`. |
| No fork marker | None: fresh, or upstream's. |
| Fork marker, no upstream marker, `user_version` at most 13 | None. It is a database bridged but not yet migrated, or one from before the 0.6 port's numbered migrations, whose fork columns came from unversioned startup changes. Upstream 14 to 22 run, then the fork migrations it lacks. |
| Fork marker, no upstream marker, `user_version` 14 to 19, counter present | Refuse to start: the 0.6 port never wrote the counter, so the database matches neither history, and guessing could skip a migration. |
| Fork marker, no upstream marker, `user_version` above 19 | Refuse to start, for the same reason. |

Refusing returns an error from `migrate()` before any write, so the daemon
does not start and the database is unchanged.

The bridge is idempotent: after it runs, either `user_version` is 13 with
the counter present, or upstream 14 has run and added the upstream marker.
Neither satisfies its condition again. A crash between the bridge and
upstream 14 leaves a database at 13 with the counter set, which the next
start migrates normally.

### 5.5 Refusing a newer database

Upstream's `migrate()` silently runs on a database newer than the binary.
A rollback to an older release would then run on a schema it does not
know. Before the bridge, `migrate()` returns an error when `user_version`
is above the newest upstream step the binary knows, or
`fork_schema_version` is above the newest fork step.

Upstream has no constant for its newest step, so the fork keeps one,
`UPSTREAM_SCHEMA_VERSION`, beside its own count. A rebase that brings an
upstream migration must bump it; until it does, the fresh-database test
fails, because a fresh database ends past the constant. Without that test
a stale constant would make the build refuse its own databases at their
second start.

Releases before this one lack the check. `upgrade.sh` already restores the
database backup when it rolls back across a migration, which covers them.

### 5.6 Fresh databases

A fresh database runs upstream 1 to 22, then fork 1 to 6, and ends at
`user_version` 22 with `fork_schema_version` 6. Test 3 (section 6) holds a
fresh database to the same tables and columns as a migrated fork database.

## 6. Tests

All are unit tests in `src/db/fork_migrations.rs`, on temporary database
files rather than in-memory databases: an in-memory database shares one
handle between the write and read connections, which would hide a read
made outside the write lock.

1. **Fork database at 19.** A fixture holding the schema of a deployed
   database migrated by `v0.6.1-ricera.2` (`sqlite3 .schema`, committed as
   `src/db/testdata/fork_v19_schema.sql`), with a row in `messages`,
   `patchsets`, `patches`, `reviews` and `findings` and values in the fork
   columns. After `migrate()`: `user_version` 22, counter 6, every upstream
   and fork object present, every row and fork value still there, and every
   table, column (with its type, `NOT NULL` and default), index and trigger
   of a fresh database present.
2. **Fork databases at 14 to 18.** The same fixture cut back to each
   version: the bridge records the fork migrations it had, and the counter
   ends at 6.
3. **Fresh database.** Ends at 22 and 6 with every fork and upstream
   object.
4. **Upstream-only database at 22.** A migrated database with every fork
   object and the counter removed: fork 1 to 6 apply, and the schema then
   matches a fresh database's exactly.
5. **Twice.** `migrate()` run again on a migrated fork database, or with
   the counter reset on a fresh one, changes nothing. A start that stops
   after the bridge, before upstream 14, leaves a database the next start
   migrates in full.
6. **Concurrent migrators.** Two handles on one fork database file run
   `migrate()` at once: both succeed and the counters end at 22 and 6.
   Upstream has no such test; its steps rely on re-reading the version
   under the write lock, which the bridge and fork runner copy, and this
   test checks the copy.
7. **Unknown lineage.** The counter present in the bridge range, or the
   fork marker without the upstream marker above 19: `migrate()` errors and
   changes nothing.
8. **Newer database.** `user_version` 23, or counter 7: `migrate()` errors.

The fork runner also has tests for the old shape of `review_log_entries`,
a malformed counter, and a hand-built partial schema.

## 7. Rehearsal on the deployed databases

Before any deployment, on copies of the three deployed databases (88 to
128 MB each, taken from the host's latest upgrade backup):

1. Run the new binary against each copy on a scratch port.
2. Check `PRAGMA integrity_check`, both counters, and row counts in
   `patchsets`, `patches`, `reviews` and `findings`, before and after. Run
   `scripts/check_invariants.sh` on each migrated copy.
3. Load the patchset list, a patchset page and a review page.

A check on 2026-11-13 found that none of the three has a table or column
that upstream 14 to 22 adds, and that all three carry the fork marker.

## 8. Deployment

`upgrade.sh` decides whether an upgrade migrates by reading
`const SCHEMA_VERSION` from `src/db.rs`. Upstream 0.9 has no such constant,
and one number cannot describe two counters. The binary gains a
`--schema-versions` flag that prints the two versions it knows, for
example `upstream=22 fork=6`. `upgrade.sh` compares them with each
database's `user_version` and `fork_schema_version`, and refuses a database
newer than the release on either counter. That change is in the deploy kit,
not this repository.

The first upgrade of a deployed instance to a 0.9-based release is a
migrating upgrade, so `upgrade.sh` backs up every database first and allows
15 minutes for the instances to come up.

## 9. Risks

| Risk | Mitigation |
|---|---|
| A future upstream migration adds a column or table with a fork name | The fork's guards make its own step a no-op, and upstream's guards do the same for theirs. Each rebase checks new upstream migrations for fork names. |
| The fork fixture drifts from the real deployed schema | It is generated from a database migrated by `v0.6.1-ricera.2`, and the rehearsal (section 7) runs on the real databases. |
| A later upstream change rewrites the shape of `migrate()` | The bridge and fork runner are separate functions called before and after upstream's chain, so a rebase only touches the two calls. |
| Upstream gains its own newer-database check | Ours then becomes redundant for `user_version` and is dropped, keeping the fork counter part. |

## 10. Alternatives Considered

- **Renumber the fork's migrations after upstream's.** Simpler code, but it
  collides with every new upstream migration, as 022 just did.
- **One `meta` row per fork migration, by name.** Removes the ordering
  constraint in 5.2, at the cost of a different runner shape from
  upstream's and a bridge that has to work out which named migrations a
  numbered database applied. The six existing migrations already have a
  fixed order, so a counter is enough.

## 11. Implementation Plan

Each step is one commit on `port/v0.9`:

1. This document.
2. The fork migration files and `migrate_fork()`, with tests 3 and 4.
3. The bridge, the fork fixture, and tests 1, 2, 5, 6 and 7.
4. The newer-database check and test 8.
5. `--schema-versions`.

The rehearsal (section 7) and the `upgrade.sh` change follow once the
branch reaches its first deployable state.

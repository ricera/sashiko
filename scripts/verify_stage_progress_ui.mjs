// Checks the review card in the web UI, the line naming the reference
// repositories each review had, and the live progress of a running review. More checks -- the live stage table, activity
// routing, the findings table -- come back as the features they cover are
// ported.
//
// static/index.html has no build step and no other test coverage, so this is the
// only thing standing between a bad edit and a page that silently renders
// nothing. Run via scripts/verify_stage_progress_ui.sh, which finds a node.
//
// The functions are read out of the shipped page rather than copied here: a
// harness with its own copy would keep passing after the page stopped working.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const src = fs.readFileSync(path.join(REPO, 'static/index.html'), 'utf8');
const script = [...src.matchAll(/<script(?![^>]*\bsrc=)[^>]*>([\s\S]*?)<\/script>/g)]
    .map(m => m[1]).join('\n');

// Extracts one top-level function's source.
//
// Brace counting does not survive this file: the render functions are mostly
// template literals, and a brace inside a string or a `${}` is indistinguishable
// from a structural one. Every function here sits at a known indent and closes
// with a lone `}` at that same indent, which is unambiguous.
function grab(name) {
    let start = script.indexOf(`function ${name}(`);
    if (start < 0) throw new Error(`no function ${name}`);
    // Keep the `async` marker; dropping it changes what the function is.
    if (script.slice(start - 6, start) === 'async ') start -= 6;

    const lineStart = script.lastIndexOf('\n', start) + 1;
    const indent = script.slice(lineStart, start).match(/^\s*/)[0];
    const closer = `\n${indent}}`;
    const end = script.indexOf(closer, start);
    if (end < 0) throw new Error(`no close for ${name} at indent ${indent.length}`);
    return script.slice(start, end + closer.length);
}

// renderReviewCard and every page function it calls, directly or through
// another on this list.
const NAMES = [
    'escapeHtml', 'formatTokenCount', 'renderReviewReferences', 'renderReviewCard',
    'countFindingsBySeverity', 'renderCollapsibleBlock', 'toggleCollapsible', 'copyToClipboard',
    // Live review progress, in the Review Map and on the patchset page.
    'formatDuration', 'describeStageWait', 'summarizeReason', 'compareStageRows',
    'stageStopCause', 'stageStopLabel', 'stageRowsFromActivity', 'liveStageLabel', 'liveStageCells', 'renderLiveStageRow',
    'isReviewRunning', 'liveLogRunOf', 'lastSeqOf', 'patchLiveSummary', 'liveStatusPlaceholder',
    // A stored log, which marks the stage of each entry that names one.
    'renderInteractionLogEntries', 'formatJsonExpandable', 'formatFuncCallExpandable',
    'formatSize', 'getToolPreview', 'sortToolArgs',
    // Partial and timed-out reviews: the per-patch summary, the card's run
    // notes and its list of the stages that did not complete.
    'renderFindingsBadges', 'patchSummaryStatus', 'reviewRunNotes', 'renderStoppedStages',
    'renderEarlierAttempts',
];

// Defines the named functions in a scope of their own and returns them, so a
// test can build a variant with one function's source replaced and check that
// the suite notices.
function load(sources) {
    const ctx = {};
    new Function('ctx', NAMES.map(n => sources[n]).join('\n\n') +
        `\n;` + NAMES.map(n => `ctx.${n} = ${n};`).join(''))(ctx);
    return ctx;
}
const sources = Object.fromEntries(NAMES.map(n => [n, grab(n)]));
const ctx = load(sources);

// ---- minimal DOM ---------------------------------------------------------
// The render functions build strings and touch the DOM only through event
// handlers written into them, which never run here. This is enough for a stray
// lookup at render time to come back empty rather than throw.
class El {
    constructor(id, tag = 'div') {
        this.id = id; this.tag = tag; this.style = {}; this.children = [];
        this.innerHTML = ''; this.textContent = ''; this.title = ''; this.className = '';
    }
    appendChild(node) { this.children.push(node); }
}
globalThis.document = {
    getElementById: () => null,
    querySelectorAll: () => [],
    querySelector: () => null,
    createElement: tag => new El(null, tag),
};

let failures = 0;
const check = (name, cond, detail = '') => {
    if (cond) { console.log(`  ok   ${name}`); }
    else { failures++; console.log(`  FAIL ${name}${detail ? ' :: ' + detail : ''}`); }
};

// ---- the review card -----------------------------------------------------
console.log('review card');
const done = ctx.renderReviewCard({ id: 42, status: 'Reviewed', patch_id: 10 });
check('a finished review links to its log', done.includes('#/log/42'), done.slice(0, 300));
check('a finished review shows its token count', done.includes('Tokens used'));
const noId = ctx.renderReviewCard({ status: 'Reviewed', patch_id: 10 });
check('no link when there is no review to link to', !noId.includes('#/log/'), noId.slice(0, 300));
const running = ctx.renderReviewCard({ id: 42, status: 'In Review', patch_id: 10 });
check('a running review shows no token count', !running.includes('Tokens used'));
check('a running review shows its live status line and map link',
    running.includes('data-patch-id="10"') && running.includes('#/map/42'), running.slice(0, 600));
check('a finished review has no live status line', !done.includes('live-patch-status'));
check('empty findings read as no regressions',
    ctx.renderReviewCard({ id: 7, status: 'Reviewed', patch_id: 3,
        output: JSON.stringify({ findings: [] }) }).includes('No regressions'));
let threw = null;
try {
    ctx.renderReviewCard({ id: 7, status: 'Reviewed', patch_id: 3, output: '{ not json' });
} catch (e) { threw = e; }
check('unparseable output does not throw', threw === null, String(threw));
const htmlResult = ctx.renderReviewCard({ id: 8, status: 'Reviewed', patch_id: 3,
    result: '<b>x</b>' });
check('an HTML result is escaped',
    !htmlResult.includes('<b>x</b>') && htmlResult.includes('&lt;b&gt;x&lt;/b&gt;'),
    htmlResult.slice(0, 400));

// ---- reference repositories ------------------------------------------------
const SHA = '1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d';
const RDMA_SHA = '9f8e7d6c5b4a39281706f5e4d3c2b1a098765432';
const finished = {
    attached: [
        { name: 'kernel', kind: 'kernel', revision: 'v6.18', commit: SHA, why: 'always', reads: 34 },
        { name: 'rdma-core', kind: 'source', revision: 'origin/ionic-rdma', commit: RDMA_SHA,
          why: 'match', file: 'rdma/drv/ionic/ionic_fw.h', glob: 'rdma/drv/**', reads: 1 },
    ],
    dormant: [{ name: 'iproute2', applies_to: ['ip/**'] }],
};

// Every reference check, against one set of functions. Returns the names of
// the checks that failed instead of reporting them, so the same list can be
// run against broken copies of the renderer and expected to fail there.
function referenceChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const card = r => fns.renderReviewCard(r);
    const render = refs => {
        try { return fns.renderReviewReferences(refs); } catch (e) { return `THREW ${e}`; }
    };

    // present
    const line = render(finished);
    expect('present: labelled', line.includes('References:'));
    expect('present: name and revision', line.includes('kernel @ v6.18'));
    expect('present: short commit', line.includes(`(${SHA.slice(0, 12)})`)
        && line.includes(`(${RDMA_SHA.slice(0, 12)})`));
    expect('present: read count', line.includes('34 reads'));
    expect('present: one read is singular', line.includes('1 read') && !line.includes('1 reads'));
    // A reference the patch was outside of is kept in the record, not shown:
    // named on every such patch it was noise.
    expect('present: dormant references are not named', !line.includes('iproute2')
        && !line.includes('Not attached') && !line.includes('ip/**'));
    expect('present: shown on the card', card({ id: 1, status: 'Reviewed',
        reference_repos: finished }).includes('kernel @ v6.18'));
    expect('present: shown while running', card({ id: 1, status: 'In Review',
        reference_repos: finished }).includes('References:'));
    expect('present: a JSON string is accepted',
        render(JSON.stringify(finished)).includes('kernel @ v6.18'));

    // title
    expect('title: why it was attached',
        line.includes('attached because rdma/drv/ionic/ionic_fw.h matches rdma/drv/**')
        && line.includes('attached to every patch'));
    expect('title: full commit', line.includes(`commit ${SHA}`));

    // absent
    const plain = card({ id: 1, status: 'Reviewed' });
    expect('absent: no line', !plain.includes('References:'));
    expect('absent: null renders like missing',
        plain === card({ id: 1, status: 'Reviewed', reference_repos: null }));
    expect('absent: empty lists render nothing', render({ attached: [], dormant: [] }) === '');

    // missing reads: the review did not finish
    const early = render({ attached: [{ name: 'kernel', kind: 'kernel', revision: 'v6.18',
        commit: SHA, why: 'always' }] });
    expect('missing reads: no count', early.includes('kernel @ v6.18') && !/\bread/.test(
        early.replace(/title="[^"]*"/g, '')));
    expect('missing reads: title says not reported', early.includes('read count not reported'));

    // escaping
    const evil = '<script>x</script>"onerror=alert(1)';
    const nasty = render({
        attached: [{ name: evil, kind: 'source', revision: evil, commit: SHA, why: 'match',
            file: evil, glob: evil, reads: 2 }],
        dormant: [{ name: evil, applies_to: [evil] }],
    });
    expect('escaping: no raw markup', !nasty.includes('<script>') && !nasty.includes('"onerror'));
    expect('escaping: shown escaped', nasty.includes('&lt;script&gt;') && nasty.includes('&quot;'));

    // malformed
    expect('malformed: not a list', render({ attached: 'x' }) === '');
    expect('malformed: bad JSON', render('{bad json') === '');
    expect('malformed: not an object', render(42) === '' && render(undefined) === '');
    const noMatchFields = render({ attached: [{ name: 'rdma-core', kind: 'source',
        revision: 'v1', commit: SHA, why: 'match', reads: 1 }] });
    expect('malformed: a match without file and glob names neither',
        noMatchFields.includes('rdma-core @ v1') && !noMatchFields.includes('undefined')
        && !noMatchFields.includes('matches'));
    const noWhy = render({ attached: [{ name: 'kernel', kind: 'kernel', revision: 'v6.18',
        commit: SHA, reads: 1 }] });
    expect('malformed: no reason does not claim every patch',
        noWhy.includes('kernel @ v6.18') && !noWhy.includes('every patch'));
    expect('absent: only dormant references render nothing',
        render({ attached: [], dormant: [{ name: 'rdma-core', applies_to: ['rdma/drv/**'] }] }) === '');
    return failed;
}

console.log('reference repositories');
const refFailures = referenceChecks(ctx);
check('every reference check passes', refFailures.length === 0, refFailures.join(', '));

// The checks above are only worth something if they fail on a broken renderer.
// Build two from the page's own source and make sure they are caught.
const replaceBody = (name, body) => {
    const fn = sources[name];
    const open = fn.indexOf('{');
    return fn.slice(0, open + 1) + body + '\n        }';
};
const unescaped = load({ ...sources,
    renderReviewReferences: sources.renderReviewReferences.replaceAll('escapeHtml(', 'String(') });
const empty = load({ ...sources,
    renderReviewReferences: replaceBody('renderReviewReferences', " return '';") });
const unwired = load({ ...sources,
    renderReviewCard: sources.renderReviewCard.replace('${referencesHtml}', '') });
check('a renderer that does not escape is caught', referenceChecks(unescaped).length > 0);
check('a renderer that returns nothing is caught', referenceChecks(empty).length > 0);
check('a card that drops the line is caught', referenceChecks(unwired).length > 0);

// ---- live review progress -------------------------------------------------
// One patch's activity as the server sends it: its own entry carrying the
// plan, and a stage in each state.
const activity = [
    { key: 'patchset:7/patch:70', patch_id: 70, stage: null, description: 'running review stages',
      phase: { kind: 'reviewing', attempt: 1, max_attempts: 3 },
      planned: [
          { stage: 'goal', stage_label: 'Goal', order: 0 },
          { stage: 'locking', stage_label: 'Locking', order: 3 },
          { stage: 'resource', stage_label: 'Resource Mgmt', order: 4 },
          { stage: 'report', stage_label: 'Report', order: 12 },
      ] },
    { key: 'x', patch_id: 70, stage: 'locking', stage_label: 'Locking', order: 3, age_seconds: 130,
      idle_seconds: 4, description: 'turn 6/20',
      phase: { kind: 'stage', stage: 'locking', turn: 6, max_turns: 20, waiting: { on: 'model' } } },
    { key: 'y', patch_id: 70, stage: 'goal', stage_label: 'Goal', order: 0,
      phase: { kind: 'stage_done', stage: 'goal', seconds: 252, turns: 11 } },
    { key: 'z', patch_id: 70, stage: 'odd', stage_label: null, order: null,
      phase: { kind: 'stage_failed', stage: 'odd', reason: 'boom\nmore detail', cause: 'error' },
      age_seconds: 30 },
    // Another patch of the same patchset, which must not leak into patch 70.
    { key: 'w', patch_id: 71, stage: 'security', stage_label: 'Security', order: 5,
      phase: { kind: 'stage', stage: 'security', turn: 1, max_turns: 20 } },
];

function liveChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const safe = f => { try { return f(); } catch (e) { return { threw: String(e) }; } };

    const { patch, rows } = safe(() => fns.stageRowsFromActivity(activity, 70)) || {};
    const list = Array.isArray(rows) ? rows : [];
    const byStage = new Map(list.map(r => [r.stage, r]));
    expect('rows: only this patch', !byStage.has('security'));
    expect('rows: the patch entry is kept apart', patch && patch.description === 'running review stages');
    expect('rows: done', byStage.get('goal') && byStage.get('goal').state === 'done');
    expect('rows: running', byStage.get('locking') && byStage.get('locking').state === 'running');
    expect('rows: failed', byStage.get('odd') && byStage.get('odd').state === 'stopped');
    expect('rows: a planned stage not started is pending',
        byStage.get('resource') && byStage.get('resource').state === 'pending'
        && byStage.get('report') && byStage.get('report').state === 'pending');
    expect('rows: a started stage is not also pending',
        list.filter(r => r.stage === 'locking').length === 1);
    expect('rows: ordered by rank, unknown last',
        list.map(r => r.stage).join(',') === 'goal,locking,resource,report,odd');
    expect('rows: nothing for a patch with no activity',
        (safe(() => fns.stageRowsFromActivity(activity, 99)) || {}).rows?.length === 0);

    const cells = r => safe(() => fns.liveStageCells(r)) || {};
    const run = cells(byStage.get('locking') || {});
    expect('cells: running says turn and wait',
        run.turns === '6/20' && /running · awaiting model/.test(run.status || '') && run.time === '2m 10s');
    expect('cells: a stalled stage says so', /no progress for 6m 40s/.test(
        cells({ state: 'running', idle: 400, max_turns: 0 }).status || ''));
    expect('cells: done', cells(byStage.get('goal') || {}).status === 'done'
        && cells(byStage.get('goal') || {}).time === '4m 12s');
    expect('cells: failed shows the first line of the reason',
        cells(byStage.get('odd') || {}).status === 'failed: boom');
    expect('cells: pending', cells({ state: 'pending' }).status === 'pending');

    const evil = '<img src=x onerror=alert(1)>';
    const row = safe(() => fns.renderLiveStageRow({ stage: evil, stage_label: evil, state: 'stopped',
        reason: evil, cause: evil, age: 1 }, 3, false));
    expect('row: escaped', typeof row === 'string' && !row.includes('<img') && row.includes('&lt;img'));
    expect('row: only the index reaches a handler', typeof row === 'string'
        && row.includes('toggleLiveMapStage(3)') && !/onclick="[^"]*img/.test(row));
    const pending = safe(() => fns.renderLiveStageRow({ stage: 'report', stage_label: 'Report',
        state: 'pending' }, 4, false));
    expect('row: a pending stage has nothing to open',
        typeof pending === 'string' && !pending.includes('onclick') && pending.includes('pending'));

    const summary = safe(() => fns.patchLiveSummary(patch, list));
    expect('summary: the running stage, its turn and wait, and progress',
        summary === 'Locking · turn 6/20 · awaiting model · 1/5 stages done');
    const many = ['a', 'b', 'c', 'd'].map((n, i) => ({ stage: n, stage_label: n.toUpperCase(),
        state: 'running', turn: i + 1, max_turns: 9 }));
    expect('summary: several running are listed, capped',
        safe(() => fns.patchLiveSummary(null, many)) === '4 stages running: A 1/9, B 2/9, C 3/9 +1 · 0/4 stages done');
    expect('summary: before any stage, the patch says what it is doing',
        safe(() => fns.patchLiveSummary({ description: 'planning stages' }, [])) === 'planning stages');
    expect('summary: nothing known, nothing said', safe(() => fns.patchLiveSummary(null, [])) === '');

    expect('running: a live log means running', safe(() => fns.isReviewRunning({ status: 'Reviewed', live_log: [] })) === true);
    expect('running: in review', safe(() => fns.isReviewRunning({ status: 'In Review' })) === true);
    expect('running: a finished review is not', safe(() => fns.isReviewRunning({ status: 'Reviewed', logs: '[]' })) === false);

    expect('cursor: last seq', safe(() => fns.lastSeqOf([{ seq: 3 }, { seq: 9 }, { seq: 'x' }])) === 9
        && safe(() => fns.lastSeqOf(null)) === -1);
    expect('cursor: run start', safe(() => fns.liveLogRunOf({ live_log_first_seq: 5 })) === 5
        && safe(() => fns.liveLogRunOf({})) === null);

    const slot = safe(() => fns.liveStatusPlaceholder({ id: 70 }));
    expect('placeholder: carries the patch id', typeof slot === 'string' && slot.includes('data-patch-id="70"'));
    const bad = safe(() => fns.liveStatusPlaceholder({ id: '"><img>' }));
    expect('placeholder: a non-numeric id is left out',
        typeof bad === 'string' && !bad.includes('data-patch-id') && !bad.includes('<img'));
    return failed;
}

console.log('live review progress');
const liveFailures = liveChecks(ctx);
check('every live progress check passes', liveFailures.length === 0, liveFailures.join(', '));
const noPending = load({ ...sources,
    stageRowsFromActivity: sources.stageRowsFromActivity.replace("state: 'pending'", "state: 'running'") });
const liveUnescaped = load({ ...sources,
    renderLiveStageRow: sources.renderLiveStageRow.replaceAll('escapeHtml(', 'String(') });
const noProgress = load({ ...sources,
    patchLiveSummary: sources.patchLiveSummary.replace('stages done', 'stages') });
check('rows that drop pending stages are caught', liveChecks(noPending).length > 0);
check('a stage row that does not escape is caught', liveChecks(liveUnescaped).length > 0);
check('a summary without progress is caught', liveChecks(noProgress).length > 0);

// ---- why a stage stopped ----------------------------------------------------
// Each cause has its own words, the same ones the activity descriptions and
// the CLI use, and only a stage's own error is coloured as a fault. A phase
// written before the cause existed reads as it always did.
function causeChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const guard = f => { try { return f(); } catch (e) { return `THREW ${e}`; } };
    const live = phase => {
        const got = guard(() => fns.stageRowsFromActivity([{ patch_id: 1, stage: 'goal', order: 0,
            phase: { kind: 'stage_failed', stage: 'goal', reason: 'why', ...phase } }], 1));
        const rows = got && Array.isArray(got.rows) ? got.rows : null;
        return rows ? String(guard(() => fns.renderLiveStageRow(rows[0], 0, false))) : String(got);
    };
    // The text a reader sees: tags dropped, entities decoded.
    const text = html => html.replace(/<[^>]*>/g, '').replaceAll('&amp;', '&');
    const shows = (html, words) => text(html).includes(`${words}: why`);
    const red = html => html.includes('var(--status-failed)');

    for (const [cause, words] of [
        ['error', 'failed'], ['cancelled', 'cancelled'], ['out_of_time', 'stopped: out of time'],
        ['cut_short', 'cut short'], ['interrupted', 'still running when the review stopped'],
    ]) {
        const html = live({ cause });
        expect(`cause: ${cause} reads "${words}"`, shows(html, words));
        expect(`cause: only an error is coloured as a fault (${cause})`, red(html) === (cause === 'error'));
    }
    expect('cause: a cause wins over a legacy flag beside it',
        shows(live({ cause: 'error', cancelled: true }), 'failed'));
    expect('legacy: cancelled reads "stopped", not "cancelled"',
        shows(live({ cancelled: true }), 'stopped') && !red(live({ cancelled: true })));
    expect('legacy: not cancelled reads "failed"',
        shows(live({ cancelled: false }), 'failed') && red(live({ cancelled: false })));
    expect('legacy: no flag at all reads "failed"', shows(live({}), 'failed'));
    expect('cause: an unknown cause reads "stopped" and claims no fault',
        shows(live({ cause: 'constructor' }), 'stopped') && !red(live({ cause: 'constructor' })));
    return failed;
}
console.log('stage stop causes');
const causeFailures = causeChecks(ctx);
check('every cause check passes', causeFailures.length === 0, causeFailures.join(', '));
const oneLabel = load({ ...sources, stageStopLabel: replaceBody('stageStopLabel', " return 'failed';") });
check('a label that ignores the cause is caught', causeChecks(oneLabel).length > 0);
const noLegacy = load({ ...sources, stageStopCause: replaceBody('stageStopCause',
    " return record.cause != null ? String(record.cause) : 'error';") });
check('a reader that ignores the legacy flag is caught', causeChecks(noLegacy).length > 0);

// ---- a stored log with stages -----------------------------------------------
// A review that did not finish keeps the conversation it streamed as its log,
// under a header saying so, and each entry keeps its stage. The log view marks
// those entries as the live view does; a worker's own log has no stages.
function storedLogChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const evil = '<img src=x onerror=alert(1)>';
    const log = [
        { role: 'system', content: '[The review did not finish. This is the conversation streamed while it ran.]' },
        { seq: 1, stage: 'goal', stage_label: 'Goal Analysis', role: 'user', content: 'look' },
        { seq: 2, stage: 'goal', stage_label: 'Goal Analysis', role: 'assistant', content: 'done' },
        { seq: 3, stage: evil, role: 'assistant', content: 'odd' },
    ];
    let html = '';
    try { html = String(fns.renderInteractionLogEntries(log)); } catch (e) { html = `THREW ${e}`; }
    expect('stored log: the header is shown', html.includes('The review did not finish'));
    expect('stored log: every staged entry is marked', html.split('class="log-stage"').length - 1 === 3);
    expect('stored log: the label is shown', html.includes('>Goal Analysis<'));
    expect('stored log: a stage name is escaped', !html.includes('<img') && html.includes('&lt;img'));
    let plain = '';
    try { plain = String(fns.renderInteractionLogEntries([{ role: 'user', content: 'x' }])); } catch (e) { plain = `THREW ${e}`; }
    expect('stored log: a worker log has no stage marks', !plain.includes('log-stage') && plain.includes('x'));
    let oneStage = '';
    try { oneStage = String(fns.renderInteractionLogEntries(log.slice(1, 3), '', false)); } catch (e) { oneStage = `THREW ${e}`; }
    expect('stored log: a one-stage slice is not marked', !oneStage.includes('log-stage') && oneStage.includes('done'));
    return failed;
}
console.log('stored log stages');
const storedFailures = storedLogChecks(ctx);
check('every stored log check passes', storedFailures.length === 0, storedFailures.join(', '));
const noStageMark = load({ ...sources, renderInteractionLogEntries:
    sources.renderInteractionLogEntries.replace("if (markStages && entry.stage != null && entry.stage !== '')", 'if (false)') });
check('a log that drops its stage marks is caught', storedLogChecks(noStageMark).length > 0);

// ---- partial and timed-out reviews -------------------------------------------
// A Partial review shows the findings of the stages that finished, says so,
// and never claims a clean review; a patch whose review timed out says so
// instead of Failed; the stages that did not complete are listed with what
// stopped them and how far they got.
function partialChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const guard = f => { try { return String(f()); } catch (e) { return `THREW ${e}`; } };
    const text = html => html.replace(/<[^>]*>/g, '').replaceAll('&amp;', '&');
    const withFindings = (status, n) => ({ status, output: JSON.stringify({
        findings: Array.from({ length: n }, () => ({ severity: 'High' })) }) });

    const partial = guard(() => fns.patchSummaryStatus([withFindings('Partial', 2)], { id: 1, status: 'Partial' }));
    expect('summary: a Partial review shows its findings', text(partial).includes('2'));
    expect('summary: tagged partial', text(partial).includes('partial'));
    const over = guard(() => fns.patchSummaryStatus(
        [withFindings('Partial', 2), withFindings('Reviewed', 1)], { id: 1, status: 'Reviewed' }));
    expect('summary: a Reviewed review takes over', !text(over).includes('partial'));
    const clean = guard(() => fns.patchSummaryStatus([withFindings('Partial', 0)], { id: 1, status: 'Partial' }));
    expect('summary: a Partial review without findings is not a check mark', !clean.includes('✓'));
    const timedOut = guard(() => fns.patchSummaryStatus(
        [{ status: 'Failed', result: 'Tool error: Review tool timed out (active time exceeded)' }],
        { id: 1, status: 'TimedOut' }));
    expect('summary: a timed-out patch reads Timed out', text(timedOut).includes('Timed out')
        && !text(timedOut).includes('Failed'));
    const failedRun = guard(() => fns.patchSummaryStatus([{ status: 'Failed' }], { id: 1, status: 'Failed' }));
    expect('summary: a failed patch still reads Failed', text(failedRun).includes('Failed'));
    const runs = guard(() => fns.patchSummaryStatus(
        [withFindings('Reviewed', 1), withFindings('Partial', 3), { status: 'Failed' }], { id: 1 }));
    expect('summary: the runs note leaves out the Partial run', text(runs).includes('max of 2 runs'));

    const card = guard(() => fns.renderReviewCard({ id: 9, patch_id: 1, ...withFindings('Partial', 1),
        duration_seconds: 3700, attempt: 2,
        stage_failures: [{ stage: 'security', reason: 'cut short', cause: 'cut_short' }],
        stage_durations: [{ stage: 'security', seconds: 252, turns: 7, stopped_by: 'cut_short' }] }));
    expect('card: a Partial card shows its findings', text(card).includes('High: 1'));
    expect('card: says its findings come from the stages that finished',
        text(card).includes('come only from the stages that finished'));
    expect('card: lists the stopped stage once, with how far it got',
        text(card).includes('security: cut short after 4m 12s and 7 turns')
        && text(card).split('cut short').length - 1 === 1);
    expect('card: the run notes say it stopped out of time, on its second attempt',
        /Stopped \(out of time\) after \S.* total, on attempt 2/.test(text(card)), text(card).slice(0, 300));
    const empty = guard(() => fns.renderReviewCard({ id: 9, patch_id: 1, ...withFindings('Partial', 0) }));
    expect('card: no findings is not "No regressions" for a Partial review',
        !text(empty).includes('No regressions') && text(empty).includes('No findings from the stages that finished'));
    const reviewed = guard(() => fns.renderReviewCard({ id: 9, patch_id: 1, ...withFindings('Reviewed', 0),
        duration_seconds: 60 }));
    expect('card: a Reviewed review with no findings still reads No regressions',
        text(reviewed).includes('No regressions') && !text(reviewed).includes('stages that finished'));
    expect('card: a Reviewed review reads Reviewed in', text(reviewed).includes('Reviewed in 60s'));

    const evil = '<img src=x onerror=alert(1)>';
    const stopped = guard(() => fns.renderStoppedStages({ stage_failures: [
        { stage: evil, reason: evil, cause: 'error' },
        { stage: 'goal', stage_label: 'Goal', reason: 'boom', cause: 'out_of_time' }] }));
    expect('stopped: escaped', !stopped.includes('<img') && stopped.includes('&lt;img'));
    expect('stopped: counts the stages', text(stopped).includes('2 stage(s) did not complete'));
    expect('stopped: names each cause', text(stopped).includes('Goal: stopped: out of time'));
    expect('stopped: nothing for a complete review', guard(() => fns.renderStoppedStages({})) === '');
    return failed;
}
console.log('partial and timed-out reviews');
const partialFailures = partialChecks(ctx);
check('every partial check passes', partialFailures.length === 0, partialFailures.join(', '));
const ignoresPartial = load({ ...sources, patchSummaryStatus:
    sources.patchSummaryStatus.replace("r.status === 'Partial'", "r.status === 'Partial-not'") });
check('a summary that ignores Partial reviews is caught', partialChecks(ignoresPartial).length > 0);
const cleanPartial = load({ ...sources, renderReviewCard:
    sources.renderReviewCard.replace("const partial = String(r.status || '').toLowerCase() === 'partial';", 'const partial = false;') });
check('a card that calls a Partial review clean is caught', partialChecks(cleanPartial).length > 0);

// ---- earlier attempts ------------------------------------------------------
// A retry reuses the review row, so the attempts it replaced are kept as a
// list on the row, and the card shows each: why it failed, how long it ran
// and what it left unfinished.
function earlierChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const guard = f => { try { return String(f()); } catch (e) { return `THREW ${e}`; } };
    const text = html => html.replace(/<[^>]*>/g, '').replaceAll('&amp;', '&');
    const evil = '<img src=x onerror=alert(1)>';
    const r = { id: 9, patch_id: 1, status: 'Reviewed', attempt: 3, earlier_attempts: [
        { attempt: 1, reason: 'Tool error: worker exited\nmore', seconds: 125,
          stopped: [{ stage: 'security', cause: 'error' }, { stage: 'locking', cause: 'interrupted' }] },
        { attempt: 2, reason: evil, seconds: 5, stopped: [{ stage: evil, cause: 'cancelled' }] }] };
    const list = guard(() => fns.renderEarlierAttempts(r));
    expect('earlier: counts them', text(list).includes('Earlier attempts (2)'));
    expect('earlier: each with its time and the first line of its reason',
        text(list).includes('Attempt 1 failed after 2m 5s: Tool error: worker exited')
        && !text(list).includes('more'));
    expect('earlier: names what each stage stopped on',
        text(list).includes('security (failed), locking (still running when the review stopped)'));
    expect('earlier: escaped', !list.includes('<img') && list.includes('&lt;img'));
    expect('earlier: nothing without any', guard(() => fns.renderEarlierAttempts({})) === '');
    const card = guard(() => fns.renderReviewCard(r));
    expect('earlier: on the card', text(card).includes('Earlier attempts (2)'));
    return failed;
}
console.log('earlier attempts');
const earlierFailures = earlierChecks(ctx);
check('every earlier-attempt check passes', earlierFailures.length === 0, earlierFailures.join(', '));
const noEarlier = load({ ...sources, renderReviewCard:
    sources.renderReviewCard.replace('${renderEarlierAttempts(r)}', '') });
check('a card that drops its earlier attempts is caught', earlierChecks(noEarlier).length > 0);

console.log(failures ? `\n${failures} FAILURE(S)` : '\nALL CHECKS PASSED');
process.exit(failures ? 1 : 0);

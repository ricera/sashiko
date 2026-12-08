// Checks the review card in the web UI, the line naming the reference
// repositories each review had, the live progress of a running review, and the
// findings listed on a card. More checks -- the live stage table, activity
// routing -- come back as the features they cover are ported.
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
    'escapeHtml', 'formatTokenCount', 'renderReviewReferences', 'reviewCardFooter', 'renderReviewCard',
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
    // The findings listed on a review card.
    'getSeverityColor', 'findingObject', 'findingTitle', 'renderFindingLocations', 'wordsOneLine', 'priorTag', 'reviewMapThreadLink', 'maintainerNoteTag',
    'findingTags',
    'firstReportedCount', 'firstReportedNote', 'maxFirstReported',
    'renderFindingRow', 'renderFindingsList', 'parseSeverityCalibration', 'renderSeverityCalibration',
    // The repository a finding's location is in, on the card and in the
    // review map's Code Trace.
    'referencePins', 'oneLine', 'locationRepoParts', 'dedentCodeSnippet', 'renderReviewMapCodeSnippets',
    // A review's tool calls, on its card.
    'isCallCount', 'toolCallBreakdown', 'toolCallsText', 'toolCallsTitle', 'reviewToolCallsValue',
    'toolCallsByPatch', 'livePatchStatusHtml',
    // The patchset page's own links and its error line for an address that
    // found no revision.
    'patchsetPath', 'patchsetLinkId', 'renderPatchsetPagination', 'patchsetLoadError',
    // The header's version and the release the build names.
    'buildVersionLabel',
];

// Top-level consts the functions above read.
const CONSTS = ['SEVERITY_COLORS', 'FINDING_TITLE_MAX_CHARS', 'PATCHSET_REASON_MAX_CHARS',
                'PRIOR_REVISION_LABEL_MAX_CHARS'];

// Extracts one top-level const, from its keyword to the semicolon that ends
// it. The consts here are single literals, so the first ';' at a line end
// closes each.
function grabConst(name) {
    const start = script.indexOf(`const ${name} =`);
    if (start < 0) throw new Error(`no const ${name}`);
    const end = script.indexOf(';\n', start);
    return script.slice(start, end + 1);
}

// Defines the named functions in a scope of their own and returns them, so a
// test can build a variant with one function's source replaced and check that
// the suite notices.
function load(sources) {
    const ctx = {};
    new Function('ctx', CONSTS.map(grabConst).join('\n') + '\n' + NAMES.map(n => sources[n]).join('\n\n') +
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
// The map link: upstream's footer row on a finished card, and the same row,
// words and style on a running one, which has no raw log to link yet.
const mapLink = id => `<a href="#/map/${id}" style="font-weight:600; color:var(--link); text-decoration:none;"`;
check('a running review links its map from the footer, as a finished one does',
    running.includes(mapLink(42)) && done.includes(mapLink(42))
        && running.includes('>View Review Map</a>') && !running.includes('Live map'),
    running.slice(0, 800));
check('the footer row is the same on both cards',
    running.includes('↑ Back to Summary') && done.includes('↑ Back to Summary')
        && running.indexOf('View Review Map') > running.indexOf('data-patch-id="10"'));
check('a running review has no raw log link yet', !running.includes('#/log/42'));
check('a finished card keeps its raw log link after the map link',
    done.indexOf('#/log/42') > done.indexOf('#/map/42'));
check('a review that is neither running nor finished has no footer',
    !ctx.renderReviewCard({ id: 5, status: 'Cancelled', patch_id: 1 }).includes('View Review Map'));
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
    // The per-reference count is on the "Tool calls:" line, from the same rows
    // as the live figure. A read count the record still carries must not be
    // shown beside it as a second, possibly different, count.
    const shown = html => html.replace(/title="[^"]*"/g, '');
    expect('present: the line shows no read count', !/\bread/.test(shown(line))
        && !shown(line).includes('34'));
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

    // reads: whether or not the record carries them, the hover says nothing
    // about them, since the line no longer shows any
    const titles = html => [...html.matchAll(/title="([^"]*)"/g)].map(m => m[1]).join(' ');
    const early = render({ attached: [{ name: 'kernel', kind: 'kernel', revision: 'v6.18',
        commit: SHA, why: 'always' }] });
    expect('reads: the title says nothing about reads', early.includes('kernel @ v6.18')
        && titles(early) !== '' && !/\bread/.test(titles(early))
        && titles(line) !== '' && !/\bread/.test(titles(line)));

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

// ---- the findings on a review card -----------------------------------------
// A finished card lists the findings its Result line counts, worst first, each
// with its title and tags and opening onto why it got its level and where it
// is. The list starts open and the inline review then starts collapsed, so a
// card never opens on the same findings twice. Model text is escaped
// everywhere, and an entry the counts cannot read gives no list at all.
const visibleText = html => html.replace(/<[^>]*>/g, ' ');
const findingsCard = (fns, findings, extra = {}) => {
    try {
        return String(fns.renderReviewCard({ id: 70, status: 'Reviewed', patch_id: 80,
            output: JSON.stringify({ findings }), inline_review: 'the inline review', ...extra }));
    } catch (e) { return `THREW ${e}`; }
};
// The Findings block of a card: from its button to the inline review's.
const findingsBlock = card => {
    const start = card.indexOf('Findings (');
    if (start < 0) return '';
    const end = card.indexOf('Inline Review', start);
    return card.slice(start, end < 0 ? card.length : end);
};

function findingTitleChecks(fns, expect) {
    const guard = f => { try { return f(); } catch (e) { return { title: `THREW ${e}`, clipped: null }; } };
    const short = 'net: ionic: leak of the rx ring in ionic_lif_open() when the queue fails';
    const shortTitle = guard(() => fns.findingTitle({ problem: `  ${short}  ` }));
    expect('title: a short problem is the title, trimmed',
        shortTitle.title === short && shortTitle.clipped === false);
    expect('title: an empty or missing problem reads "(no description)"',
        ['   ', undefined, 7].every(problem =>
            guard(() => fns.findingTitle({ problem })).title === '(no description)'));
    const shortCard = findingsCard(fns, [{ severity: 'High', problem: short, severity_explanation: 'why' }]);
    expect('title: a short title is not repeated in the body',
        visibleText(shortCard).split(short).length === 2);
    // A multibyte character at the cut: the clip keeps it whole.
    const long = 'a'.repeat(159) + '😀' + ' b'.repeat(120);
    const clipped = guard(() => fns.findingTitle({ problem: long }));
    expect('title: a long problem is clipped at the limit and ends in "…"',
        clipped.clipped === true && Array.from(clipped.title).length === 161
            && clipped.title.endsWith('😀…'));
    const exact = guard(() => fns.findingTitle({ problem: 'y'.repeat(160) }));
    expect('title: a problem exactly at the limit is not clipped',
        exact.title === 'y'.repeat(160) && exact.clipped === false);
    expect('title: trailing space at the cut is trimmed',
        guard(() => fns.findingTitle({ problem: 'a'.repeat(159) + ' ' + 'b'.repeat(50) })).title
            === 'a'.repeat(159) + '…');
    const longCard = findingsCard(fns, [{ severity: 'Low', problem: long }]);
    expect('title: a clipped title puts the full problem in the body',
        longCard.includes(long) && longCard.includes('<details class="finding">'));
}

function findingOrderChecks(fns, expect) {
    const ordered = findingsCard(fns, [
        { severity: 'Medium', problem: 'm-one' },
        { severity: 'High', problem: 'h-one' },
        { severity: 'high', problem: 'h-two' },
    ]);
    const at = name => ordered.indexOf(`>${name}<`);
    expect('order: "Findings (3)"', ordered.includes('▼ Findings (3)'));
    expect('order: severest first, equal severities in the model\'s order',
        at('h-one') > 0 && at('h-one') < at('h-two') && at('h-two') < at('m-one'));
    const unknown = findingsCard(fns, [
        { severity: 'bogus', problem: 'u-one' }, { severity: 'Low', problem: 'l-one' },
        { severity: 'Medium', problem: 'm-two' },
    ]);
    expect('order: an unknown severity is listed with the Lows',
        unknown.indexOf('>m-two<') < unknown.indexOf('>u-one<')
            && unknown.indexOf('>u-one<') < unknown.indexOf('>l-one<'));
    expect('order: a severity is coloured by its level',
        ordered.includes('color:var(--sev-high);">High<')
            && ordered.includes('color:var(--sev-medium);">Medium<'));
}

function findingCardChecks(fns, expect) {
    const card = findingsCard(fns, [{ severity: 'High', problem: 'h', severity_explanation: 'why' }],
        { summary: 'the summary' });
    expect('card: the findings block starts open',
        card.includes('▼ Findings (1)') && /id="findings-[^"]+" class="collapsible open"/.test(card));
    expect('card: the inline review starts collapsed beside it',
        card.includes('▶ Inline Review') && !card.includes('▼ Inline Review'));
    expect('card: summary, then findings, then inline review',
        card.indexOf('the summary') < card.indexOf('Findings (')
            && card.indexOf('Findings (') < card.indexOf('Inline Review'));

    const both = [{ severity: 'High', problem: 'new-one' },
                  { severity: 'High', problem: 'old-one', preexisting: true }];
    const related = [{ description: 'related-one', severity: 'Medium', relation: 'SameCode',
        locations: [{ file: 'r.c', function_or_symbol: 'rfn' }] }];
    const withRelated = extra => findingsCard(fns, [], {
        output: JSON.stringify({ findings: both, related_preexisting: related }), ...extra });
    const patchset = withRelated({ patch_id: null });
    expect('card: a patchset-level card leaves preexisting and related findings out, as its counts do',
        patchset.includes('Findings (1)') && !patchset.includes('old-one') && !patchset.includes('related-one')
            && /High: <span[^>]*>1</.test(patchset));
    const patch = withRelated();
    const patchBlock = findingsBlock(patch);
    expect('card: a patch card lists preexisting and related findings, tagged',
        patch.includes('Findings (3)') && patchBlock.split('(preexisting)').length === 3);
    expect('card: a related finding is titled by its description and shows its location',
        patchBlock.includes('>related-one<') && patchBlock.includes('<code>r.c (rfn)</code>')
            && patchBlock.indexOf('>related-one<') > patchBlock.indexOf('>old-one<'));
    expect('tags: only a JSON true is preexisting',
        fns.findingTags({ preexisting: 'yes' }).length === 0
            && fns.findingTags({ preexisting: true }).join('').includes('(preexisting)'));

    const reasoned = findingsBlock(findingsCard(fns, [{ severity: 'High', problem: 'h',
        severity_explanation: 'it crashes on every boot' }]));
    const reasonedBody = reasoned.slice(reasoned.indexOf('<div class="finding-body">'));
    expect('card: a finding opens onto its severity reasoning',
        reasoned.includes('<details class="finding">') && reasonedBody.includes('it crashes on every boot'));
    const bare = findingsCard(fns, [{ severity: 'Low', problem: 'bare' }]);
    expect('card: a finding with no body is a plain row',
        bare.includes('<div class="finding">') && !bare.includes('<details class="finding"'));

    expect('card: no findings, no block', !findingsCard(fns, []).includes('Findings ('));
    for (const [what, output] of [['unparseable output', '{ not json'],
                                  ['output with no findings array', JSON.stringify({ summary: 's' })]]) {
        const c = findingsCard(fns, [], { output });
        expect(`card: ${what} gives no block and keeps the inline review collapsed`,
            !c.includes('Findings (') && c.includes('▶ Inline Review') && !c.includes('THREW'));
    }
}

function findingMalformedChecks(fns, expect) {
    const withNull = findingsCard(fns, [null, { severity: 'High', problem: 'x' }]);
    expect('malformed: a null entry renders the card without a list',
        !withNull.includes('THREW') && !withNull.includes('Findings (')
            && withNull.includes('font-weight:bold;">Finished<'));
    const withString = findingsCard(fns, ['junk', { severity: 'High', problem: 'x' }]);
    const block = findingsBlock(withString);
    expect('malformed: a string entry is listed as a Low "(no description)"',
        withString.includes('Findings (2)')
            && /color:var\(--sev-low\);">Low<\/span><span[^>]*>\(no description\)</.test(block));
    expect('malformed: and the Result line counts the same two',
        /High: <span[^>]*>1</.test(withString) && /Low: <span[^>]*>1</.test(withString));
}

function findingEscapingChecks(fns, expect) {
    const evil = '<script>x</script>"onerror=alert(1)\'';
    const card = findingsCard(fns, [{ severity: 'High', problem: evil, severity_explanation: evil,
        locations: [{ file: evil, line: 3, function_or_symbol: evil, why_this_location_matters: evil }] }]);
    const block = findingsBlock(card);
    expect('escaping: no raw markup or attribute break-out in a finding',
        block.length > 0 && !block.includes('<script>') && !block.includes('"onerror'));
    // Six places show the text: the title and its tooltip, the severity
    // reasoning, the file and function in the location, and why it matters.
    // An exact count catches any one of them going missing.
    expect('escaping: problem, reasoning and location shown escaped',
        block.split('&lt;script&gt;').length === 7);
    const injected = findingsBlock(findingsCard(fns, [{ severity: 'low;" onmouseover="x', problem: 'p' }]));
    expect('escaping: a severity is neither injected nor coloured',
        !injected.includes('" onmouseover="x')
            && injected.includes('color:var(--sev-unknown);">low;&quot; onmouseover=&quot;x<'));
}

function findingLocationChecks(fns, expect) {
    const where = locations => visibleText(String(fns.renderFindingLocations(locations))).trim();
    expect('location: file:line (function)',
        where([{ file: 'f.c', line: 12, function_or_symbol: 'fn' }]) === 'f.c:12 (fn)');
    expect('location: absent parts are dropped',
        where([{ file: 'f.c', function_or_symbol: 'fn' }]) === 'f.c (fn)'
            && where([{ file: 'f.c', line: 12 }]) === 'f.c:12'
            && where([{ function_or_symbol: 'fn' }]) === 'fn');
    expect('location: only a non-negative integer is a line',
        where([{ file: 'f.c', line: '12' }]) === 'f.c' && where([{ file: 'f.c', line: -1 }]) === 'f.c'
            && where([{ file: 'f.c', line: 12.5 }]) === 'f.c');
    expect('location: non-objects and non-arrays render nothing',
        fns.renderFindingLocations(['f.c', null, 4]) === '' && fns.renderFindingLocations('f.c') === '');
    const card = findingsCard(fns, [{ severity: 'Medium', problem: 'p', locations: [
        { file: 'f.c', line: 12, function_or_symbol: 'fn', why_this_location_matters: 'the ring leaks here',
          code_snippet: 'SNIPPET' }] }]);
    expect('location: the card shows it with why it matters, without the snippet',
        card.includes('<code>f.c:12 (fn)</code>') && card.includes('the ring leaks here')
            && !card.includes('SNIPPET'));
}

// What `parseSeverityCalibration` makes of an explanation, as [label, body]
// pairs, so a check can state the whole split at once. PAGE_CASES in
// src/finding_view.rs copies every split stated in the three checks below,
// so that its splitter and the page apply one rule; a case added or changed
// here is added or changed there too.
const calibration = (fns, text) => {
    const r = fns.parseSeverityCalibration(text);
    return r && { preamble: r.preamble, sections: r.sections.map(x => [x.label, x.body]) };
};
const sameSplit = (got, preamble, sections) => !!got && got.preamble === preamble
    && JSON.stringify(got.sections) === JSON.stringify(sections);

function findingCalibrationLabelChecks(fns, expect) {
    const split = text => calibration(fns, text);
    expect('calibration: the kernel rubric\'s three steps, as the worked example labels them',
        sameSplit(split('Consequence: a leak. Actor and privilege: any user. Likelihood: every call.'), '',
            [['Consequence', 'a leak'], ['Actor and privilege', 'any user'], ['Likelihood', 'every call.']]));
    expect('calibration: the kernel rubric\'s three steps, as its headings spell them',
        sameSplit(split('Consequence and blast radius: a.\nActor, privilege, and kernel threat-model boundary: b.'
            + '\nLikelihood, trigger preconditions, and confidence: c.'), '',
            [['Consequence and blast radius', 'a.'], ['Actor, privilege, and kernel threat-model boundary', 'b.'],
             ['Likelihood, trigger preconditions, and confidence', 'c.']]));
    expect('calibration: the Zephyr rubric\'s trigger step',
        sameSplit(split('Blast radius: a board.\nWho controls the trigger: a remote peer.'), '',
            [['Blast radius', 'a board.'], ['Who controls the trigger', 'a remote peer.']]));
    expect('calibration: all three kernel labels, in order, each body stopping at the next',
        sameSplit(split('Consequence: a leak. Triggering path: a caller passes Y. Reachability: ioctl.'), '',
            [['Consequence', 'a leak'], ['Triggering path', 'a caller passes Y'], ['Reachability', 'ioctl.']]));
    expect('calibration: the Sashiko headings, in the plain form',
        sameSplit(split('Blast radius and irreversibility: one queue. Likelihood and preconditions: rare.'), '',
            [['Blast radius and irreversibility', 'one queue'], ['Likelihood and preconditions', 'rare.']]));
    expect('calibration: the short Sashiko headings',
        sameSplit(split('Blast radius: one queue.\nLikelihood: rare.'), '',
            [['Blast radius', 'one queue.'], ['Likelihood', 'rare.']]));
    const bullets = split('- **Blast radius and irreversibility**: data loss.\n- **Likelihood and preconditions**: needs root.');
    expect('calibration: the bold bullet form, with no markup left in a body',
        sameSplit(bullets, '', [['Blast radius and irreversibility', 'data loss.'],
                                ['Likelihood and preconditions', 'needs root.']]));
    expect('calibration: the colon may sit inside the bold',
        sameSplit(split('**Consequence:** a. **Triggering path:** b'), '',
            [['Consequence', 'a'], ['Triggering path', 'b']])
            && sameSplit(split('**Consequence:** a.\n**Triggering path:** b'), '',
                [['Consequence', 'a.'], ['Triggering path', 'b']]));
    expect('calibration: labels on their own lines give two sections',
        sameSplit(split('Consequence: a.\nTriggering path: b.'), '',
            [['Consequence', 'a.'], ['Triggering path', 'b.']]));
    expect('calibration: a label after a blank line, and after two spaces',
        sameSplit(split('Consequence: a.\n\nReachability: c'), '',
            [['Consequence', 'a.'], ['Reachability', 'c']])
            && sameSplit(split('Consequence: a.  Triggering path: b'), '',
                [['Consequence', 'a'], ['Triggering path', 'b']]));
    expect('calibration: text before the first label is the preamble',
        sameSplit(split('It breaks. Consequence: a leak.'), 'It breaks',
            [['Consequence', 'a leak.']]));
    expect('calibration: only the first occurrence of a label opens a section',
        sameSplit(split('Consequence: a.\nConsequence: b.'), '', [['Consequence', 'a.\nConsequence: b.']]));
    expect('calibration: a section with an empty body is dropped',
        sameSplit(split('Consequence:\nTriggering path: b'), '', [['Triggering path', 'b']]));
    expect('calibration: the short and the long spelling of a heading each open a section',
        sameSplit(split('Blast radius: a. Blast radius and irreversibility: b.'), '',
            [['Blast radius', 'a'], ['Blast radius and irreversibility', 'b.']]));
}

function findingCalibrationShapeChecks(fns, expect) {
    const split = text => calibration(fns, text);
    // Shapes the deployments' explanations take (kernel-fork #35,
    // driver-a #59, #42, #153).
    const list = split('1. Consequence: a.\n2. Triggering path: b.\n3. Reachability: c.');
    expect('calibration: a numbered list gives three sections and no stray list number',
        sameSplit(list, '', [['Consequence', 'a.'], ['Triggering path', 'b.'], ['Reachability', 'c.']]));
    expect('calibration: the same list on one line gives two sections',
        sameSplit(split('x. 1. Consequence: a. 2. Triggering path: b.'), 'x',
            [['Consequence', 'a'], ['Triggering path', 'b.']]));
    expect('calibration: a parenthesised qualifier stays in the label',
        sameSplit(split('Consequence: a.\nTriggering path (verified, not speculative): b'), '',
            [['Consequence', 'a.'], ['Triggering path (verified, not speculative)', 'b']]));
    expect('calibration: a plain qualifier stays in the label',
        sameSplit(split('Consequence: a.\nTriggering path verified in code: b'), '',
            [['Consequence', 'a.'], ['Triggering path verified in code', 'b']]));
    expect('calibration: "Consequence first:" opens a section',
        sameSplit(split('Consequence first: a'), '', [['Consequence first', 'a']]));
    expect('calibration: a number that ends a sentence stays in the previous body',
        sameSplit(split('Consequence: it leaves it at 1. Triggering path: b'), '',
            [['Consequence', 'it leaves it at 1'], ['Triggering path', 'b']]));
    expect('calibration: a closing parenthesis stays in the body before a label on the same line',
        sameSplit(split('Consequence: crash (null deref) Triggering path: x'), '',
            [['Consequence', 'crash (null deref)'], ['Triggering path', 'x']])
            && sameSplit(split('It breaks (badly) Consequence: a'), 'It breaks (badly)', [['Consequence', 'a']]));
    expect('calibration: a bullet marker before a label is not carried into either body',
        sameSplit(split('* Consequence: a.\n* Reachability: c.'), '',
            [['Consequence', 'a.'], ['Reachability', 'c.']]));
}

function findingCalibrationProseChecks(fns, expect) {
    const split = text => calibration(fns, text);
    expect('calibration: prose that names a label is not a section',
        sameSplit(split('Consequence: nothing, because reachability is speculative here.'), '',
            [['Consequence', 'nothing, because reachability is speculative here.']]));
    expect('calibration: "Not lowered for reachability:" is prose',
        sameSplit(split('Not lowered for reachability: x'), 'Not lowered for reachability: x', []));
    expect('calibration: a lowercase label after a sentence end is prose',
        sameSplit(split('Consequence: a. consequence: x'), '', [['Consequence', 'a. consequence: x']]));
    expect('calibration: a label after unpunctuated text on the line is prose',
        sameSplit(split('Consequence: a, the Reachability: x'), '',
            [['Consequence', 'a, the Reachability: x']]));
    expect('calibration: a half-bold label is prose',
        sameSplit(split('**Consequence: x'), '**Consequence: x', [])
            && sameSplit(split('Consequence**: x'), 'Consequence**: x', []));
    expect('calibration: a qualifier that starts with a capital letter is prose',
        sameSplit(split('Consequence: a.\nTriggering path Verified: b'), '',
            [['Consequence', 'a.\nTriggering path Verified: b']]));
    expect('calibration: a label with no colon is prose',
        sameSplit(split('Consequence is bad. Reachability is fine.'), 'Consequence is bad. Reachability is fine.', []));
    expect('calibration: an unlabelled numbered list is all preamble',
        sameSplit(split('1. Condition Y is met.\n2. The buffer leaks.'), '1. Condition Y is met.\n2. The buffer leaks.', []));
    expect('calibration: empty and whitespace text give null',
        ['', '   \n\t', undefined, null, 7].every(text => fns.parseSeverityCalibration(text) === null));
    const text = 'Consequence: a. Triggering path: b. Reachability: c.';
    const first = JSON.stringify(fns.parseSeverityCalibration(text));
    expect('calibration: repeated calls agree, so no regex state carries over',
        [1, 2, 3].every(() => JSON.stringify(fns.parseSeverityCalibration(text)) === first)
            && JSON.parse(first).sections.length === 3);
}

function findingCalibrationRenderChecks(fns, expect) {
    const rendered = text => String(fns.renderSeverityCalibration(text));
    expect('calibration: nothing to render for empty text',
        rendered('') === '' && rendered('  ') === '' && rendered(undefined) === '');
    const html = rendered('It breaks. Consequence: a leak. Reachability: ioctl.');
    expect('calibration: the preamble, then one line per step with its label in muted bold',
        html.indexOf('It breaks') >= 0 && html.indexOf('It breaks') < html.indexOf('Consequence:')
            && html.indexOf('Consequence:') < html.indexOf('Reachability:')
            && (html.match(/<span class="finding-label">/g) || []).length === 2
            && visibleText(html).replace(/\s+/g, ' ').includes('Consequence: a leak'));
    const unlabelled = rendered('just prose, no labels');
    expect('calibration: an unlabelled explanation is shown whole',
        unlabelled.includes('just prose, no labels') && !unlabelled.includes('finding-label'));
    const evil = '<img src=x onerror=alert(1)>';
    const escaped = rendered(`${evil}. Consequence (${evil.slice(1, 4)}): ${evil}`);
    expect('calibration: model text is escaped in the preamble, the label and the body',
        !escaped.includes('<img') && escaped.split('&lt;img').length === 3);
    const card = findingsCard(fns, [{ severity: 'High', problem: 'h',
        severity_explanation: 'Consequence: it crashes. Triggering path: boot. Reachability: always.' }]);
    expect('calibration: a card opens onto the split reasoning',
        card.includes('<span class="finding-label">Triggering path:</span> boot')
            && card.includes('<span class="finding-label">Reachability:</span> always.'));
}

// The speculative tag and the note for findings that do not say either way.
function findingSpeculativeChecks(fns, expect) {
    const tagText = f => fns.findingTags(f).join('');
    expect('speculative: true tags the finding',
        tagText({ speculative: true }).includes('(speculative)'));
    expect('speculative: false, absent and "true" do not',
        [{ speculative: false }, {}, { speculative: 'true' }, { speculative: 1 }, null].every(f =>
            !tagText(f).includes('(speculative)')));
    expect('speculative: the tooltip says the severity is capped',
        tagText({ speculative: true }).includes(
            'title="The reviewer could not establish how this bug is triggered, so its severity is capped"'));
    expect('speculative: it is read from the key, not from the reasoning',
        !tagText({ speculative: false,
                   severity_explanation: 'Triggering path (verified, not speculative): boot' })
            .includes('(speculative)'));
    expect('speculative: the tag comes before the preexisting tag',
        (() => {
            const text = tagText({ speculative: true, preexisting: true });
            return text.includes('(speculative)') && text.indexOf('(speculative)') < text.indexOf('(preexisting)');
        })());

    const high = findingsBlock(findingsCard(fns,
        [{ severity: 'High', problem: 'h-one', speculative: true }]));
    expect('speculative: a High finding shows the tag too',
        high.includes('>High<') && high.includes('(speculative)'));
    const mixed = findingsBlock(findingsCard(fns, [
        { severity: 'High', problem: 'h-one', speculative: true },
        { severity: 'Low', problem: 'l-one', speculative: false }]));
    expect('speculative: only the marked row carries the tag',
        mixed.split('(speculative)').length === 2
            && mixed.indexOf('(speculative)') < mixed.indexOf('>l-one<'));

    const NOTE = 'These findings do not say whether they are speculative.';
    const countNotes = findings => findingsBlock(findingsCard(fns, findings)).split(NOTE).length - 1;
    const unmarked = [{ severity: 'High', problem: 'a' }, { severity: 'Low', problem: 'b' },
                      { severity: 'Low', problem: 'c' }];
    expect('note: shown once when no finding says whether it is speculative', countNotes(unmarked) === 1);
    const unmarkedBlock = findingsBlock(findingsCard(fns, unmarked));
    expect('note: it opens the list, before the first row',
        unmarkedBlock.indexOf(NOTE) >= 0 && unmarkedBlock.indexOf(NOTE) < unmarkedBlock.indexOf('>a<'));
    expect('note: not shown when one finding says false',
        countNotes([...unmarked, { severity: 'Low', problem: 'd', speculative: false }]) === 0);
    expect('note: not shown when one finding says true',
        countNotes([...unmarked, { severity: 'Low', problem: 'd', speculative: true }]) === 0);
    expect('note: a value that is not a boolean does not count as marked',
        countNotes([{ severity: 'High', problem: 'a', speculative: 'true' },
                    { severity: 'Low', problem: 'b', speculative: null }]) === 1);
    const patchset = findingsCard(fns, [{ severity: 'High', problem: 'new-one' },
        { severity: 'High', problem: 'old-one', preexisting: true, speculative: false }], { patch_id: null });
    expect('note: a finding the card does not list cannot mark the others',
        findingsBlock(patchset).includes(NOTE) && !patchset.includes('old-one'));
    expect('note: absent from a card with no findings block',
        !findingsCard(fns, []).includes(NOTE));
}

// The Findings button must open the block it sits beside. The id is built in
// two places of one template, so a typo in either leaves a button that does
// nothing and no error anywhere.
function findingToggleChecks(fns, expect) {
    const card = findingsCard(fns, [{ severity: 'High', problem: 'h' }]);
    const toggled = /toggleCollapsible\('([^']*)'/.exec(card);
    const opened = /id="(findings-[^"]*)" class="collapsible open"/.exec(card);
    expect('toggle: the Findings button opens exactly the block it sits beside',
        !!toggled && !!opened && toggled[1] === opened[1]);
    expect('toggle: the id is built from the review, never "undefined"',
        !!toggled && toggled[1].startsWith('findings-') && !card.includes('undefined')
            && toggled[1] !== 'findings-');
}

// Padded and blank location parts are trimmed or dropped, as the CLIs do, so a
// location never prints as "a.c  (   )".
function findingLocationTrimChecks(fns, expect) {
    const where = locations => visibleText(String(fns.renderFindingLocations(locations))).trim();
    expect('location trim: padded parts are trimmed and a blank function is dropped',
        where([{ file: '  a.c  ', function_or_symbol: '  ' }]) === 'a.c');
    expect('location trim: a padded line and function keep one space between them',
        where([{ file: '  a.c ', line: 3, function_or_symbol: ' fn ' }]) === 'a.c:3 (fn)');
    expect('location trim: a blank file leaves the function alone',
        where([{ file: ' \t ', function_or_symbol: ' fn ' }]) === 'fn');
    expect('location trim: a location with only blank parts is dropped',
        fns.renderFindingLocations([{ file: ' ', function_or_symbol: ' ',
            why_this_location_matters: ' ' }]) === '');
}

// A line number is a non-negative integer a JSON reader can hold exactly, the
// CLIs' rule: 1e22 is an integer to JavaScript but prints as "1e+22".
function findingLineNumberChecks(fns, expect) {
    const shown = line => visibleText(String(fns.renderFindingLocations([{ file: 'f.c', line }]))).trim();
    for (const line of [12, 0, 9007199254740991]) {
        expect(`line number: ${line} is shown`, shown(line) === `f.c:${line}`);
    }
    for (const line of [1e22, 9007199254740992, 12.5, -1, '12', null]) {
        expect(`line number: ${String(line)} is not shown`, shown(line) === 'f.c');
    }
}

// A whitespace-only severity is Low on the page, as in the severity counts. A
// padded severity is not trimmed, because the counts and the ordering do not
// trim it either: the row must not colour it as a level they do not count.
function findingBlankSeverityChecks(fns, expect) {
    const block = findingsBlock(findingsCard(fns, [{ severity: '  ', problem: 'p' }]));
    expect('severity: a whitespace-only severity reads Low',
        block.includes('color:var(--sev-low);">Low<'));
    const padded = findingsBlock(findingsCard(fns, [{ severity: ' High ', problem: 'p' }]));
    expect('severity: a padded severity is not coloured as the level it pads',
        !padded.includes('--sev-high'));
    const counts = fns.countFindingsBySeverity([{ severity: ' High ', problem: 'p' }]);
    expect('severity: the row and the Result line agree on a padded severity',
        counts.high === 0 && counts.low === 1);
}

// The order of a row inside its <details>: the summary reads severity, tags,
// title; the body reads the full problem (when the title was clipped), the
// severity reasoning, then the locations. Every block is checked against the
// next, so swapping any two is caught.
function findingRowLayoutChecks(fns, expect) {
    const problem = 'FULLPROBLEM ' + 'x'.repeat(200);
    const block = findingsBlock(findingsCard(fns, [{
        severity: 'High', problem, speculative: true, preexisting: true,
        severity_explanation: 'Triggering path: REASONMARK', locations: [{ file: 'loc.c', line: 4 }],
    }]));
    const details = /<details class="finding"><summary>([\s\S]*?)<\/summary><div class="finding-body">([\s\S]*)<\/div><\/details>/
        .exec(block);
    expect('layout: a finding with a body is one details with a summary and a body', !!details);
    if (!details) return;
    const [, summary, body] = details;
    const inOrder = (text, marks) => marks.every(mark => text.indexOf(mark) >= 0)
        && marks.every((mark, i) => i === 0 || text.indexOf(marks[i - 1]) < text.indexOf(mark));
    expect('layout: summary reads severity, then tags, then title',
        inOrder(summary, ['finding-severity', '(speculative)', '(preexisting)', 'FULLPROBLEM']));
    expect('layout: body reads full problem, then severity reasoning, then locations',
        inOrder(body, ['FULLPROBLEM', 'REASONMARK', '<code>loc.c:4</code>']));
}

// The tag of a finding linked to a finding of an earlier revision: which links
// tag a finding, what the tag says, and where it goes among the other tags.
const PRIOR_REPEAT = { relation: 'repeat', revision: 'v3',
    earlier_problem: 'ionic: rx page leak on refill error', revision_head: '1a2b3c4d5e6f' };
function findingPriorTagChecks(fns, expect) {
    const tagText = f => fns.findingTags(f).join('');
    const tagOf = prior => tagText({ prior });
    expect('prior: a repeat reads "(repeat of v3)"',
        visibleText(tagOf(PRIOR_REPEAT)).trim() === '(repeat of v3)');
    expect('prior: a fix regression reads "(caused by the fix for v3)"',
        visibleText(tagOf({ ...PRIOR_REPEAT, relation: 'fix_regression' })).trim()
            === '(caused by the fix for v3)');
    expect('prior: the tag is styled as the other tags are',
        tagOf(PRIOR_REPEAT).startsWith('<span class="finding-tag" title="'));
    const malformed = [
        ['an unknown relation', { ...PRIOR_REPEAT, relation: 'duplicate' }],
        ['a padded relation', { ...PRIOR_REPEAT, relation: ' repeat' }],
        ['a relation in another case', { ...PRIOR_REPEAT, relation: 'Repeat' }],
        ['a relation that is not a string', { ...PRIOR_REPEAT, relation: ['repeat'] }],
        ['a missing relation', { ...PRIOR_REPEAT, relation: undefined }],
        ['a missing revision', { ...PRIOR_REPEAT, revision: undefined }],
        ['a blank revision', { ...PRIOR_REPEAT, revision: ' \n\t ' }],
        ['an invisible revision', { ...PRIOR_REPEAT, revision: '\u200B\u202E' }],
        ['a revision of control characters', { ...PRIOR_REPEAT, revision: '\u001b\u0000\u0085' }],
        ['a revision that is not a string', { ...PRIOR_REPEAT, revision: 3 }],
        ['a revision label over the limit', { ...PRIOR_REPEAT, revision: 'v'.repeat(33) }],
        ['a missing earlier problem', { ...PRIOR_REPEAT, earlier_problem: undefined }],
        ['a blank earlier problem', { ...PRIOR_REPEAT, earlier_problem: '   ' }],
        ['the fork\'s headline form', { relation: 'repeat', revision: 'v3', headline: 'leak' }],
    ];
    for (const [what, prior] of malformed) {
        expect(`prior: ${what} adds no tag`, fns.findingTags({ prior }).length === 0);
    }
    expect('prior: a link that is a string, an array, a number or null adds no tag',
        ['repeat of v3', ['repeat', 'v3', 'leak'], 7, null, true].every(prior =>
            fns.findingTags({ prior }).length === 0));
    expect('prior: a label at the limit, counted in code points, is kept',
        visibleText(tagOf({ ...PRIOR_REPEAT, revision: '😀'.repeat(32) })).includes('😀'.repeat(32)));
    expect('prior: a padded or broken label is shown as one trimmed line',
        visibleText(tagOf({ ...PRIOR_REPEAT, revision: '  v3\n  (fixup) ' })).trim()
            === '(repeat of v3 (fixup))');
    expect('prior: a control character in a label splits it as a space does',
        visibleText(tagOf({ ...PRIOR_REPEAT, revision: 'v3\u001b[31m' })).trim()
            === '(repeat of v3 [31m)');
    const all = tagText({ speculative: true, preexisting: true, prior: PRIOR_REPEAT });
    expect('prior: the order is speculative, preexisting, then the earlier finding',
        fns.findingTags({ speculative: true, preexisting: true, prior: PRIOR_REPEAT }).length === 3
            && all.indexOf('(speculative)') < all.indexOf('(preexisting)')
            && all.indexOf('(preexisting)') < all.indexOf('(repeat of v3)'));
    const row = findingsBlock(findingsCard(fns, [
        { severity: 'High', problem: 'h-one', prior: PRIOR_REPEAT },
        { severity: 'Low', problem: 'l-one' }]));
    expect('prior: the row shows the tag before its title, and only on the linked finding',
        row.split('(repeat of v3)').length === 2
            && row.indexOf('(repeat of v3)') < row.indexOf('>h-one<')
            && row.indexOf('>h-one<') < row.indexOf('>l-one<'));
}

// The hover of the earlier-finding tag: the earlier finding, the head commit
// of its revision when that is a commit prefix, and nothing unescaped.
function findingPriorHoverChecks(fns, expect) {
    const hoverOf = prior => {
        const m = /title="([^"]*)"/.exec(fns.findingTags({ prior }).join(''));
        return m ? m[1] : null;
    };
    expect('prior hover: names the revision, its head and the earlier finding',
        hoverOf(PRIOR_REPEAT)
            === 'Earlier finding (v3, head 1a2b3c4d5e6f): ionic: rx page leak on refill error');
    const { revision_head: _, ...headless } = PRIOR_REPEAT;
    expect('prior hover: without a head it names the revision alone',
        hoverOf(headless) === 'Earlier finding (v3): ionic: rx page leak on refill error');
    for (const [what, head] of [['six hex characters', '1a2b3c'], ['41 hex characters', 'a'.repeat(41)],
                                ['a character that is not hex', '1a2b3c4d5e6g'],
                                ['padding', ' 1a2b3c4d5e6f'], ['a number', 1234567]]) {
        expect(`prior hover: a head with ${what} is left out and the tag kept`,
            hoverOf({ ...PRIOR_REPEAT, revision_head: head })
                === 'Earlier finding (v3): ionic: rx page leak on refill error');
    }
    expect('prior hover: heads of 7 and 40 hex characters are shown, in lower case',
        hoverOf({ ...PRIOR_REPEAT, revision_head: 'ABCDEF1' }).includes('(v3, head abcdef1)')
            && hoverOf({ ...PRIOR_REPEAT, revision_head: 'f'.repeat(40) }).includes(`head ${'f'.repeat(40)})`));
    expect('prior hover: an earlier problem over several lines is one line',
        hoverOf({ ...PRIOR_REPEAT, earlier_problem: ' leak\n\n  on refill ' })
            === 'Earlier finding (v3, head 1a2b3c4d5e6f): leak on refill');
    const evil = '<script>x</script>"onmouseover=alert(1)\'';
    const tag = fns.findingTags({ prior: { ...PRIOR_REPEAT, revision: 'v3"><b', earlier_problem: evil } }).join('');
    expect('prior escaping: the earlier problem and the label never break out of the tag',
        tag.length > 0 && !tag.includes('<script>') && !tag.includes('"onmouseover')
            && !tag.includes('"><b') && tag.includes('&lt;script&gt;')
            && tag.split('&quot;&gt;&lt;b').length === 3);
}

// The link a review map thread is tagged with: its final finding's, never a
// dismissed or unresolved thread's.
function reviewMapThreadLinkChecks(fns, expect) {
    const other = { ...PRIOR_REPEAT, revision: 'v2' };
    const maps = {
        vfById: new Map([['VF1', { prior: PRIOR_REPEAT }], ['VF2', {}], ['VF3', { prior: 'v3' }]]),
        pvfById: new Map([['PVF1', { prior: other }], ['PVF2', {}]]),
    };
    const linkOf = thread => fns.reviewMapThreadLink(thread, maps);
    expect('map link: a confirmed thread takes its PVF\'s link',
        linkOf({ verification_ids: ['VF1'], post_verification_id: 'PVF1' }) === other);
    expect('map link: a confirmed thread whose PVF has none has none',
        linkOf({ verification_ids: ['VF1'], post_verification_id: 'PVF2' }) === null);
    expect('map link: a thread post-verification dismissed has none',
        linkOf({ verification_ids: ['VF1'], post_verification_id: 'PVD1' }) === null);
    expect('map link: a verified thread takes its first linked VF\'s link',
        linkOf({ verification_ids: ['VF2', 'VF1'] }) === PRIOR_REPEAT
            && linkOf({ verification_id: 'VF1' }) === PRIOR_REPEAT);
    expect('map link: a link that is not an object, or no finding, is none',
        linkOf({ verification_ids: ['VF3'] }) === null && linkOf({ verification_ids: ['VF9'] }) === null
            && linkOf({}) === null && linkOf(null) === null);
    expect('map link: the tag is the card\'s',
        fns.priorTag(linkOf({ verification_id: 'VF1' })).includes('(repeat of v3)'));
}

// How many findings a review reported first, rather than repeated from an
// earlier revision: on the card's Result line and the per-patch summary, and
// only when some finding is a repeat.
function findingFirstReportedChecks(fns, expect) {
    const repeat = { severity: 'High', problem: 'r', prior: PRIOR_REPEAT };
    const regression = { severity: 'Low', problem: 'g',
        prior: { ...PRIOR_REPEAT, relation: 'fix_regression' } };
    const plain = { severity: 'Medium', problem: 'p' };
    const oldRepeat = { severity: 'Low', problem: 'o', preexisting: true, prior: PRIOR_REPEAT };
    const unreadable = { severity: 'Low', problem: 'u', prior: { relation: 'repeat', revision: 'v3' } };
    expect('first reported: repeats are left out, a fix regression and an unlinked finding count',
        fns.firstReportedCount([repeat, regression, plain, oldRepeat,
            { severity: 'Low', problem: 'old', preexisting: true }]) === 2);
    expect('first reported: no figure without a repeat',
        fns.firstReportedCount([regression, plain]) === null && fns.firstReportedCount([]) === null
            && fns.firstReportedCount(undefined) === null);
    expect('first reported: a link the tag cannot show is not a repeat',
        fns.firstReportedCount([unreadable, plain]) === null);
    expect('first reported: the note reads "(2 first reported)", and nothing for no figure',
        visibleText(fns.firstReportedNote(2)).trim() === '(2 first reported)'
            && fns.firstReportedNote(null) === '');
    expect('first reported: a patch takes the most of its runs, as its badges do',
        fns.maxFirstReported([
            { output: JSON.stringify({ findings: [repeat, plain] }) },
            { output: { findings: [repeat, plain, regression] } },
            { output: { findings: [plain] } },
        ]) === 2
            && fns.maxFirstReported([{ output: { findings: [plain] } }]) === null);
    const card = findingsCard(fns, [repeat, plain]);
    expect('first reported: the Result line gives the figure beside the counts',
        visibleText(card).includes('First reported:') && /First reported: <span[^>]*>1</.test(card));
    expect('first reported: no figure on a card with no repeat',
        !visibleText(findingsCard(fns, [plain])).includes('First reported'));
    const summary = runs => visibleText(fns.patchSummaryStatus(runs, { status: 'Reviewed' }));
    expect('first reported: the per-patch summary shows the figure beside a repeat',
        summary([{ status: 'Reviewed', output: { findings: [repeat, plain] } }]).includes('(1 first reported)')
            && summary([{ status: 'Partial', output: { findings: [repeat] } }]).includes('(0 first reported)'));
    expect('first reported: the per-patch summary shows none without a repeat',
        !summary([{ status: 'Reviewed', output: { findings: [plain] } }]).includes('first reported'));
}

// A maintainer note's tag on the review map says why the review got it.
function maintainerNoteTagChecks(fns, expect) {
    const reasons = [
        { note: 'RDMA User ABI', reason: 'path drivers/infiniband/hw/ionic/x.c, from rdma/drv/ionic/x.c, matches drivers/infiniband/' },
        { note: 'Locking', reason: 'the diff uses mutex_lock, which matches mutex_*' },
    ];
    const tag = fns.maintainerNoteTag('RDMA User ABI', reasons);
    expect('note tag: the hover gives the reason',
        tag.includes('title="path drivers/infiniband/hw/ionic/x.c, from rdma/drv/ionic/x.c, matches drivers/infiniband/"')
            && visibleText(tag).trim() === 'RDMA User ABI');
    expect('note tag: each note gets its own reason',
        fns.maintainerNoteTag('Locking', reasons).includes('mutex_lock'));
    expect('note tag: no reason, an old review or malformed reasons give the plain tag',
        fns.maintainerNoteTag('General', reasons) === '<span class="tag">General</span>'
            && fns.maintainerNoteTag('General', undefined) === '<span class="tag">General</span>'
            && fns.maintainerNoteTag('General', [null, 'x', { note: 'General', reason: 7 }])
                === '<span class="tag">General</span>');
    const evil = fns.maintainerNoteTag('<b>x</b>', [{ note: '<b>x</b>', reason: '"><script>' }]);
    expect('note tag: the name and the reason are escaped',
        !evil.includes('<script>') && !evil.includes('<b>') && evil.includes('&lt;b&gt;'));
}

function findingChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const groups = [findingTitleChecks, findingOrderChecks, findingCardChecks, findingMalformedChecks,
                    findingEscapingChecks, findingLocationChecks, findingCalibrationLabelChecks,
                    findingCalibrationShapeChecks, findingCalibrationProseChecks,
                    findingCalibrationRenderChecks, findingSpeculativeChecks,
                    findingToggleChecks, findingLocationTrimChecks, findingLineNumberChecks,
                    findingBlankSeverityChecks, findingRowLayoutChecks,
                    findingPriorTagChecks, findingPriorHoverChecks, reviewMapThreadLinkChecks,
                    findingFirstReportedChecks, maintainerNoteTagChecks];
    for (const group of groups) {
        try { group(fns, expect); } catch (e) { failed.push(`${group.name}: threw ${e}`); }
    }
    return failed;
}
console.log('findings on a review card');
{
    const findingFailures = findingChecks(ctx);
    check('every finding check passes', findingFailures.length === 0, findingFailures.join(', '));
    const mutate = (name, from, to) => {
        if (!sources[name].includes(from)) throw new Error(`mutation: ${name} has no ${from}`);
        return load({ ...sources, [name]: sources[name].replace(from, to) });
    };
    const OPEN_RULE = 'parsedFindings && !foundNothing && !findingsHtml';
    const findingMutations = [
        ['a list ranked by index only is caught',
            mutate('renderFindingsList', 'a.rank - b.rank || a.index - b.index', 'a.index - b.index')],
        ['a title that is never clipped is caught',
            mutate('findingTitle', 'chars.length > FINDING_TITLE_MAX_CHARS', 'false')],
        ['a finding row that does not escape is caught',
            load({ ...sources, renderFindingRow: sources.renderFindingRow.replaceAll('escapeHtml(', 'String(') })],
        ['a location list that does not escape is caught',
            load({ ...sources,
                renderFindingLocations: sources.renderFindingLocations.replaceAll('escapeHtml(', 'String(') })],
        ['a severity colour built from the model\'s text is caught',
            mutate('renderFindingRow', '${getSeverityColor(severity)}',
                'var(--sev-${String(severity).toLowerCase()})')],
        ['an inline review opened beside the findings is caught',
            mutate('renderReviewCard', OPEN_RULE, 'parsedFindings && !foundNothing')],
        ['a list that ignores includePreexisting is caught',
            mutate('renderFindingsList', 'includePreexisting || !f.preexisting', 'true')],
        ['a patch list that drops the related findings is caught',
            mutate('renderFindingsList', 'findings.concat(relatedFindings)', 'findings')],
        ['a list built outside the parsedFindings guard is caught',
            mutate('renderReviewCard', 'const findingsHtml = parsedFindings',
                'const findingsHtml = outputJson && Array.isArray(outputJson.findings)')],
        ['a finding with no body that still opens is caught',
            mutate('renderFindingRow', 'if (!body) return', 'if (false) return')],
        ['a preexisting tag on any truthy value is caught',
            mutate('findingTags', 'f.preexisting === true', 'f.preexisting')],
        ['a note tag without its reason is caught',
            mutate('maintainerNoteTag', 'const title = entry ?', 'const title = false ?')],
        ['a note tag that does not escape its reason is caught',
            mutate('maintainerNoteTag', 'title="${escapeHtml(entry.reason)}"', 'title="${entry.reason}"')],
        ['a first-reported count that leaves out fix regressions is caught',
            mutate('firstReportedCount', "prior.relation === 'repeat'", "prior.relation !== undefined")],
        ['a first-reported count that counts preexisting findings is caught',
            mutate('firstReportedCount', 'f && !findingObject(f).preexisting', 'f')],
        ['a per-patch summary without the first-reported figure is caught',
            mutate('patchSummaryStatus', '+ firstReportedNote(maxFirstReported(reviewed))', '')],
        ['a map link taken from a dismissed thread\'s verification is caught',
            mutate('reviewMapThreadLink', "pvId.startsWith('PVF') ? linkOf(maps.pvfById.get(pvId)) : null",
                "pvId.startsWith('PVF') ? linkOf(maps.pvfById.get(pvId)) : linkOf(maps.vfById.get('VF1'))")],
        ['a map link that ignores post-verification is caught',
            mutate('reviewMapThreadLink', 'if (pvId) return', 'if (false) return')],
        ['a map link that reads any value as a link is caught',
            mutate('reviewMapThreadLink', "item.prior && typeof item.prior === 'object' ? item.prior : null",
                'item.prior ? item.prior : null')],
        ['an earlier-finding tag that does not escape is caught',
            load({ ...sources, priorTag: sources.priorTag.replaceAll('escapeHtml(', 'String(') })],
        ['an earlier-finding tag that escapes only its text, not its hover, is caught',
            mutate('priorTag', 'title="${escapeHtml(hover)}"', 'title="${hover}"')],
        ['findingTags without the earlier-finding tag is caught',
            mutate('findingTags', 'if (prior) tags.push(prior);', '')],
        ['an earlier-finding tag before the others is caught',
            mutate('findingTags', 'if (prior) tags.push(prior);', 'if (prior) tags.unshift(prior);')],
        ['an earlier-finding tag for any relation is caught',
            mutate('priorTag', "'caused by the fix for' : ''", "'caused by the fix for' : 'repeat of'")],
        ['an earlier-finding tag that reads every relation as a repeat is caught',
            mutate('priorTag', "prior.relation === 'fix_regression' ? 'caused by the fix for'",
                "prior.relation === 'fix_regression' ? 'repeat of'")],
        ['an earlier-finding tag without a revision is caught',
            mutate('priorTag', '!relation || !revision || !problem', '!relation || !problem')],
        ['an earlier-finding tag without an earlier problem is caught',
            mutate('priorTag', '!relation || !revision || !problem', '!relation || !revision')],
        ['an earlier-finding tag with no limit on the label is caught',
            mutate('priorTag', 'Array.from(revision).length > PRIOR_REVISION_LABEL_MAX_CHARS', 'false')],
        ['an earlier-finding label limit counted in UTF-16 units is caught',
            mutate('priorTag', 'Array.from(revision).length', 'revision.length')],
        ['an earlier-finding tag that reads any value as text is caught',
            mutate('priorTag', "typeof prior[key] === 'string' ? wordsOneLine(prior[key]) : ''",
                "prior[key] == null ? '' : wordsOneLine(prior[key])")],
        ['an earlier-finding tag that throws on a null link is caught',
            mutate('priorTag', "if (!prior || typeof prior !== 'object') return '';", '')],
        ['a one-line rule that keeps invisible characters is caught',
            mutate('wordsOneLine', '\\p{Cc}\\u2028\\u2029\\u200B-\\u200F\\u202A-\\u202E\\u2066-\\u2069', '')],
        ['a one-line rule that keeps control characters is caught',
            mutate('wordsOneLine', '\\p{Cc}', '')],
        ['an earlier-finding label that is not made one line is caught',
            mutate('priorTag', "typeof prior[key] === 'string' ? wordsOneLine(prior[key])",
                "typeof prior[key] === 'string' ? prior[key].trim()")],
        ['an earlier-finding hover that shows any head is caught',
            mutate('priorTag', '/^[0-9a-fA-F]{7,40}$/.test(prior.revision_head)', 'true')],
        ['an earlier-finding hover that accepts a head of any length is caught',
            mutate('priorTag', '{7,40}', '+')],
        ['an earlier-finding hover that shows a head as written is caught',
            mutate('priorTag', 'prior.revision_head.toLowerCase()', 'prior.revision_head')],
        ['an earlier-finding hover without the head is caught',
            mutate('priorTag', "? `, head ${prior.revision_head.toLowerCase()}` : ''", "? '' : ''")],
        ['a card without the findings list is caught',
            mutate('renderReviewCard', '${findingsHtml}', '')],
        ['a finding body without the severity reasoning is caught',
            mutate('renderFindingRow', '+ renderSeverityCalibration(f.severity_explanation)', "+ ''")],
        ['a severity reasoning that is not split into its steps is caught',
            mutate('renderSeverityCalibration', 'parseSeverityCalibration(text)', "{ preamble: String(text), sections: [] }")],
        ['a label list without the kernel rubric\'s Actor step is caught',
            mutate('parseSeverityCalibration', '|Actor|', '|')],
        ['a label list without the Zephyr rubric\'s trigger step is caught',
            mutate('parseSeverityCalibration', '|Who controls the trigger', '')],
        ['a label match without the list-number boundary is caught',
            mutate('parseSeverityCalibration', "const listNumber = '\\\\d+[.)][ \\\\t]+';",
                "const listNumber = '(?!)';")],
        ['a label match that drops the list number after a sentence end is caught',
            mutate('parseSeverityCalibration', '[.;)][ \\\\t]+(?:${listNumber})?)', '[.;)][ \\\\t]+)')],
        ['a label match without the qualifier is caught',
            mutate('parseSeverityCalibration', 'const full = `((${labels})${qualifier})`', 'const full = `((${labels}))`')],
        ['a body that loses its closing parenthesis is caught',
            mutate('parseSeverityCalibration', "m[1].startsWith(')') ? 1 : 0", '0')],
        ['a label match that ignores case is caught',
            mutate('parseSeverityCalibration', "new RegExp(pattern, 'g')", "new RegExp(pattern, 'gi')")],
        ['a label match without the boundary is caught',
            mutate('parseSeverityCalibration', '|[.;)][ \\\\t]+(?:${listNumber})?)', '|)')],
        ['a label match that accepts the half-bold form is caught',
            mutate('parseSeverityCalibration', '(?::\\\\*\\\\*|\\\\*\\\\*:)|${full}:)', '(?::\\\\*\\\\*|\\\\*\\\\*:)?|${full}:)')],
        ['a label match that lets every occurrence open a section is caught',
            mutate('parseSeverityCalibration', 'if (seen.has(base)) continue;', '')],
        ['a label match that keeps the preamble out is caught',
            mutate('parseSeverityCalibration', 'whole.slice(0, marks[0].start).trim() : whole', "'' : whole")],
        ['a label match that keeps the bold in the label is caught',
            mutate('parseSeverityCalibration', 'label: m[2] ?? m[4]', 'label: m[0]')],
        ['a speculative tag read from the severity reasoning is caught',
            mutate('findingTags', 'f.speculative === true', '/speculative/.test(f.severity_explanation)')],
        ['a speculative tag on any truthy value is caught',
            mutate('findingTags', 'f.speculative === true', 'f.speculative')],
        ['a not-marked note shown on every row is caught',
            mutate('renderFindingsList', '${notMarked}${listed.map(({ f }) => renderFindingRow(f, pins)).join(\'\')}',
                '${listed.map(({ f }) => notMarked + renderFindingRow(f, pins)).join(\'\')}')],
        ['a not-marked note that never shows is caught',
            mutate('renderFindingsList', "typeof f.speculative !== 'boolean'", 'false')],
        ['a not-marked note that shows beside marked findings is caught',
            mutate('renderFindingsList', "listed.every(({ f }) => typeof f.speculative !== 'boolean')", 'true')],
        ['a not-marked note that counts any value as marked is caught',
            mutate('renderFindingsList', "typeof f.speculative !== 'boolean'", 'f.speculative === undefined')],
        ['a not-marked note that looks at unlisted findings is caught',
            mutate('renderFindingsList', 'listed.every(({ f }) =>', 'findings.every(f =>')],
        ['a title clipped at exactly the limit is caught',
            mutate('findingTitle', 'chars.length > FINDING_TITLE_MAX_CHARS',
                'chars.length >= FINDING_TITLE_MAX_CHARS')],
        ['a fractional line number shown as a line is caught',
            mutate('renderFindingLocations', 'Number.isSafeInteger(loc.line)', "typeof loc.line === 'number'")],
        ['a line number that is only an integer, not a safe one, is caught',
            mutate('renderFindingLocations', 'Number.isSafeInteger(loc.line)', 'Number.isInteger(loc.line)')],
        ['a Findings button that toggles another id is caught',
            mutate('renderFindingsList', "toggleCollapsible('findings-${uniqueId}'",
                "toggleCollapsible('findings-${uniqueId}-x'")],
        ['a Findings button that toggles no id is caught',
            mutate('renderFindingsList', "toggleCollapsible('findings-${uniqueId}'", "toggleCollapsible('findings-'")],
        ['a location that does not trim its parts is caught',
            mutate('renderFindingLocations', "loc[key].trim() : ''", "loc[key] : ''")],
        ['a severity that is trimmed for the row but not for the counts is caught',
            mutate('renderFindingRow', "f.severity.trim() !== ''\n                ? f.severity : 'Low'",
                "f.severity.trim() !== ''\n                ? f.severity.trim() : 'Low'")],
        ['a blank severity that is not read as Low is caught',
            mutate('renderFindingRow', "f.severity.trim() !== ''", "f.severity !== ''")],
        ['a row with the reasoning after the locations is caught',
            mutate('renderFindingRow',
                '+ renderSeverityCalibration(f.severity_explanation)\n                + renderFindingLocations(f.locations, pins)',
                '+ renderFindingLocations(f.locations, pins)\n                + renderSeverityCalibration(f.severity_explanation)')],
        ['a row with the full problem after the reasoning is caught',
            mutate('renderFindingRow',
                "const body = (clipped ? `<div class=\"finding-text\">${escapeHtml(f.problem.trim())}</div>` : '')\n                + renderSeverityCalibration(f.severity_explanation)",
                "const body = renderSeverityCalibration(f.severity_explanation)\n                + (clipped ? `<div class=\"finding-text\">${escapeHtml(f.problem.trim())}</div>` : '')")],
        ['a row with the title before the tags is caught',
            mutate('renderFindingRow',
                "+ findingTags(f).map(tag => `${tag} `).join('')\n                + `<span title=\"${escapeHtml(title)}\">${escapeHtml(title)}</span>`;",
                "+ `<span title=\"${escapeHtml(title)}\">${escapeHtml(title)}</span>`\n                + findingTags(f).map(tag => ` ${tag}`).join('');")],
        ['a row with the severity after the title is caught',
            mutate('renderFindingRow',
                "const head = `<span class=\"finding-severity\" style=\"color:${getSeverityColor(severity)};\">`\n                + `${escapeHtml(severity)}</span>`\n                + findingTags(f).map(tag => `${tag} `).join('')\n                + `<span title=\"${escapeHtml(title)}\">${escapeHtml(title)}</span>`;",
                "const head = findingTags(f).map(tag => `${tag} `).join('')\n                + `<span title=\"${escapeHtml(title)}\">${escapeHtml(title)}</span>`\n                + `<span class=\"finding-severity\" style=\"color:${getSeverityColor(severity)};\">`\n                + `${escapeHtml(severity)}</span>`;")],
    ];
    for (const [name, broken] of findingMutations) {
        check(name, findingChecks(broken).length > 0);
    }
}

// ---- tool calls on the card ----------------------------------------------
// How much looking a review did, and where. Every attached reference is named
// once the review has made a call, a zero included, because "0 to kernel" on a
// review that looked elsewhere is the reading the count exists for. With no
// call, or no record of which references the review had, there is no clause.
// A retry reuses its row and restarts its counts, so a card on a retry says
// its count is of that attempt.
const KERNEL_AND_RDMA = { total: 350, by_reference: { references: [
    { name: 'kernel', calls: 72 }, { name: 'rdma-core', calls: 0 }], unattached: 0 } };
const callSplit = (references, unattached = 0) => ({ references, unattached });

function toolCallWordingChecks(fns, expect) {
    const text = (counts, attempt) => fns.toolCallsText(counts, attempt);
    expect('wording: one call is singular', text({ total: 1 }) === '1 tool call');
    expect('wording: many calls are plural', text({ total: 350 }) === '350 tool calls');
    expect('wording: every reference in order, zeros included',
        text(KERNEL_AND_RDMA) === '350 tool calls (72 to kernel, 0 to rdma-core)');
    // KERNEL_AND_RDMA is already alphabetical, so it cannot tell the configured
    // order from a sorted one. These are not, so a page that sorts is caught.
    expect('wording: references keep their configured order, not their alphabetical one',
        text({ total: 9, by_reference: callSplit([{ name: 'rdma-core', calls: 4 }, { name: 'kernel', calls: 0 }]) })
            === '9 tool calls (4 to rdma-core, 0 to kernel)'
        && text({ total: 5, by_reference: callSplit([{ name: 'zeta', calls: 2 }, { name: 'alpha', calls: 3 }]) })
            === '5 tool calls (2 to zeta, 3 to alpha)');
    const kernel = [{ name: 'kernel', calls: 72 }];
    expect('wording: calls to unattached repositories are added',
        fns.toolCallBreakdown({ total: 80, by_reference: callSplit(kernel, 3) })
            === ' (72 to kernel; 3 to unattached repositories)');
    expect('wording: one call to an unattached repository is singular',
        fns.toolCallBreakdown({ total: 80, by_reference: callSplit(kernel, 1) })
            === ' (72 to kernel; 1 to an unattached repository)');
    expect('wording: no unattached clause at zero',
        fns.toolCallBreakdown({ total: 80, by_reference: callSplit(kernel, 0) }) === ' (72 to kernel)');
    expect('wording: unattached calls with nothing attached',
        fns.toolCallBreakdown({ total: 3, by_reference: callSplit([], 3) }) === ' (3 to unattached repositories)');
    expect('wording: nothing attached and nothing unattached gives no clause',
        fns.toolCallBreakdown({ total: 3, by_reference: callSplit([], 0) }) === '');
    expect('wording: no call gives no clause, references or not',
        text({ total: 0, by_reference: callSplit([{ name: 'kernel', calls: 0 }]) }) === '0 tool calls');
    expect('wording: an unknown split gives the total alone',
        text({ total: 350, by_reference: null }) === '350 tool calls'
        && text({ total: 350 }) === '350 tool calls');
    expect('wording: a retry says which attempt the count is of',
        text({ total: 47 }, 3) === '47 tool calls on attempt 3');
    expect('wording: a first attempt does not',
        text({ total: 47 }, 1) === '47 tool calls' && text({ total: 47 }) === '47 tool calls');
    const evil = text({ total: 2, by_reference: callSplit([{ name: '<script>x</script>', calls: 2 }]) });
    expect('wording: a reference name is escaped',
        !evil.includes('<script>') && evil.includes('2 to &lt;script&gt;x&lt;/script&gt;'));
    const clauses = [text(KERNEL_AND_RDMA), fns.toolCallBreakdown({ total: 3, by_reference: callSplit([], 3) }),
                     fns.toolCallBreakdown({ total: 3, by_reference: callSplit([], 1) }), fns.toolCallsTitle()];
    expect('wording: nothing is called refused', clauses.every(c => !/refused/i.test(c)));
}

function toolCallMalformedChecks(fns, expect) {
    const quiet = f => { try { return f(); } catch (e) { return `THREW ${e}`; } };
    const bad = [null, undefined, 'three', { total: -1 }, { total: 1.5 }, { total: '3' }];
    expect('malformed: bad counts render nothing',
        bad.every(c => quiet(() => fns.toolCallsText(c, 1)) === ''
            && quiet(() => fns.toolCallBreakdown(c)) === ''));
    expect('malformed: references that are not a list give no clause',
        quiet(() => fns.toolCallsText({ total: 4, by_reference: { references: 'kernel', unattached: 0 } }))
            === '4 tool calls');
    expect('malformed: an entry with no name or a bad count is skipped',
        quiet(() => fns.toolCallBreakdown({ total: 4, by_reference: callSplit([{ calls: 2 },
            { name: 'kernel', calls: -1 }, null, { name: 'rdma-core', calls: 2 }]) })) === ' (2 to rdma-core)');
}

// The value of a card's "Tool calls:" line, or null when the card has none.
const toolCallsLine = card => {
    const m = /<strong>Tool calls:<\/strong>([^<]*)<\/div>/.exec(card);
    return m ? m[1].trim() : null;
};

function toolCallCardChecks(fns, expect) {
    const card = r => { try { return String(fns.renderReviewCard(r)); } catch (e) { return `THREW ${e}`; } };
    const reviewed = card({ id: 1, status: 'Reviewed', patch_id: 10, tool_calls: KERNEL_AND_RDMA });
    expect('card: shows the line', toolCallsLine(reviewed) === '350 (72 to kernel, 0 to rdma-core)');
    expect('card: the line explains itself',
        /title="([^"]*)">\s*<strong>Tool calls:/.exec(reviewed)?.[1] === fns.escapeHtml(fns.toolCallsTitle()));
    const seven = { total: 7, by_reference: callSplit([{ name: 'kernel', calls: 2 }]) };
    expect('card: a retry counts its own attempt',
        toolCallsLine(card({ id: 2, status: 'Failed', attempt: 3, tool_calls: seven }))
            === '7 on this attempt (2 to kernel)');
    expect('card: a first attempt carries no marker',
        toolCallsLine(card({ id: 2, status: 'Failed', attempt: 1, tool_calls: seven })) === '7 (2 to kernel)'
        && toolCallsLine(card({ id: 2, status: 'Failed', tool_calls: seven })) === '7 (2 to kernel)');
    expect('card: no call gives no per-reference zero',
        toolCallsLine(card({ id: 3, status: 'Failed', tool_calls:
            { total: 0, by_reference: callSplit([{ name: 'kernel', calls: 0 }]) } })) === '0');
    expect('card: Partial and Failed cards show the line',
        toolCallsLine(card({ id: 4, status: 'Partial', tool_calls: seven })) === '7 (2 to kernel)'
        && toolCallsLine(card({ id: 4, status: 'Failed', tool_calls: seven })) === '7 (2 to kernel)');
    expect('card: In Review and Cancelled cards do not',
        !card({ id: 5, status: 'In Review', tool_calls: seven }).includes('Tool calls')
        && !card({ id: 5, status: 'Cancelled', tool_calls: seven }).includes('Tool calls'));
    expect('card: no counts from the daemon shows a dash',
        toolCallsLine(card({ id: 6, status: 'Reviewed' })) === '—'
        && toolCallsLine(card({ id: 6, status: 'Reviewed', tool_calls: null })) === '—');
    // The payload is untyped JSON, so a total is printed only when it is a
    // count. Anything else, markup included, is a dash and never the value.
    const badTotals = ['3', '<img src=x>', -1, 1.5, NaN, Infinity, null, {}];
    const badCards = badTotals.map(total => card({ id: 8, status: 'Reviewed',
        tool_calls: { total, by_reference: callSplit([{ name: 'kernel', calls: 2 }]) } }));
    expect('card: a total that is not a count shows a dash',
        badCards.every(c => toolCallsLine(c) === '—'));
    expect('card: a total that is not a count is never printed',
        !badCards[1].includes('<img src=x>') && !badCards[1].includes('&lt;img'));
    // The breakdown is escaped once where it is built; escaping it again on
    // the way into the card would show the entities to the reader.
    const oddName = card({ id: 9, status: 'Reviewed',
        tool_calls: { total: 1, by_reference: callSplit([{ name: 'a&b<c', calls: 1 }]) } });
    expect('card: a reference name is escaped exactly once',
        toolCallsLine(oddName) === '1 (1 to a&amp;b&lt;c)');
}

// While a patch is reviewed its status line carries the count of the attempt
// it is on, from the activity poll, keyed by patch so it lands on its own line.
function toolCallLiveChecks(fns, expect) {
    const quiet = f => { try { return f(); } catch (e) { return `THREW ${e}`; } };
    const byPatch = quiet(() => fns.toolCallsByPatch([
        { patch_id: 7, attempt: 1, total: 3 }, null, 'x', { total: 9 }, { patch_id: '8', attempt: 2, total: 5 }]));
    expect('live: the poll is keyed by numeric patch id, malformed entries skipped',
        byPatch instanceof Map && byPatch.size === 2 && byPatch.get(7)?.total === 3 && byPatch.get(8)?.total === 5);
    expect('live: no list from an older daemon gives no counts',
        [undefined, null, 'x', {}].every(l => quiet(() => fns.toolCallsByPatch(l)).size === 0));
    const calls = { patch_id: 7, attempt: 1, total: 12,
        by_reference: callSplit([{ name: 'kernel', calls: 4 }, { name: 'rdma-core', calls: 0 }]) };
    expect('live: the status line reads the summary, then the count',
        fns.livePatchStatusHtml('Goal · turn 2/40', calls)
            === 'Goal · turn 2/40 · 12 tool calls (4 to kernel, 0 to rdma-core)');
    expect('live: a retry says which attempt the count is of',
        fns.livePatchStatusHtml('Goal', { ...calls, attempt: 2 }) === 'Goal · 12 tool calls on attempt 2 (4 to kernel, 0 to rdma-core)');
    expect('live: the count alone when there is no summary',
        fns.livePatchStatusHtml('', calls) === '12 tool calls (4 to kernel, 0 to rdma-core)');
    expect('live: the summary alone when there is no count',
        fns.livePatchStatusHtml('Goal', null) === 'Goal' && fns.livePatchStatusHtml('Goal', 'x') === 'Goal');
    expect('live: nothing to say gives an empty line', fns.livePatchStatusHtml('', null) === '');
    // The line is assigned as markup, so the name must arrive escaped, and
    // escaped once: a second pass would show "&amp;" to the reader.
    expect('live: a reference name is escaped exactly once',
        fns.livePatchStatusHtml('Goal', { patch_id: 7, attempt: 1, total: 1,
            by_reference: callSplit([{ name: 'a&b<c', calls: 1 }]) }) === 'Goal · 1 tool call (1 to a&amp;b&lt;c)');
    const evil = fns.livePatchStatusHtml('<img src=x onerror=alert(1)>', calls);
    expect('live: the summary is escaped', !evil.includes('<img') && evil.includes('&lt;img'));
    const poll = grab('startPatchStatusPolling');
    expect('live: the poller paints each line with its own patch\'s count',
        poll.includes('toolCallsByPatch(act.tool_calls)') && poll.includes('toolCalls.get(pid)')
            && poll.includes('livePatchStatusHtml(patchLiveSummary(patch, rows), calls)'));
    expect('live: the poller explains the count on hover only when there is one',
        poll.includes("span.title = calls ? toolCallsTitle() : ''"));
}

function toolCallChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    for (const group of [toolCallWordingChecks, toolCallMalformedChecks, toolCallCardChecks,
                         toolCallLiveChecks]) {
        try { group(fns, expect); } catch (e) { failed.push(`${group.name}: threw ${e}`); }
    }
    return failed;
}
console.log('tool calls on the card and the live status line');
{
    const toolCallFailures = toolCallChecks(ctx);
    check('every tool-call check passes', toolCallFailures.length === 0, toolCallFailures.join(', '));
    const mutate = (name, from, to) => {
        if (!sources[name].includes(from)) throw new Error(`mutation: ${name} has no ${from}`);
        return load({ ...sources, [name]: sources[name].replace(from, to) });
    };
    const SHORT_COMMIT = '(${escapeHtml(commit.slice(0, 12))})`;';
    const stillReads = mutate('renderReviewReferences', SHORT_COMMIT,
        '(${escapeHtml(commit.slice(0, 12))}), ${a.reads} reads`;');
    check('a References line that still shows reads is caught', referenceChecks(stillReads).length > 0);
    const toolCallMutations = [
        ['a breakdown that drops zero references is caught',
            mutate('toolCallBreakdown', 'const references = split.references',
                'const references = split.references.filter(r => r && r.calls > 0)')],
        ['a breakdown shown for a review with no call is caught',
            mutate('toolCallBreakdown', 'if (!isCallCount(counts.total) || counts.total === 0) return',
                'if (!isCallCount(counts.total)) return')],
        ['a breakdown that does not escape the name is caught',
            mutate('toolCallBreakdown', '${escapeHtml(r.name)}', '${r.name}')],
        ['an unattached clause shown at zero is caught',
            mutate('toolCallBreakdown', "!isCallCount(n) || n === 0 ? ''", "!isCallCount(n) ? ''")],
        ['an attempt note on a first attempt is caught',
            mutate('toolCallsText', 'attempt > 1', 'attempt >= 1')],
        ['an attempt note that never shows is caught',
            mutate('toolCallsText', 'Number.isSafeInteger(attempt) && attempt > 1', 'false')],
        ['a card that drops the on-this-attempt marker is caught',
            mutate('reviewToolCallsValue', 'r.attempt > 1', 'false')],
        ['a card that marks a first attempt is caught',
            mutate('reviewToolCallsValue', 'r.attempt > 1', 'r.attempt >= 1')],
        ['a card without the tool-call line is caught',
            mutate('renderReviewCard', '<strong>Tool calls:</strong> ${reviewToolCallsValue(r)}', '')],
        ['a tool-call line without its explanation is caught',
            mutate('renderReviewCard', ' title="${escapeHtml(toolCallsTitle())}"', '')],
        ['a live line that does not escape its summary is caught',
            mutate('livePatchStatusHtml', 'escapeHtml(summary)', 'summary')],
        ['a live line that drops the count is caught',
            mutate('livePatchStatusHtml', 'toolCallsText(calls, calls.attempt)', "''")],
        ['a live line that ignores the attempt is caught',
            mutate('livePatchStatusHtml', 'toolCallsText(calls, calls.attempt)', 'toolCallsText(calls, 1)')],
        ['a live line with the count before the summary is caught',
            mutate('livePatchStatusHtml', "[summary ? escapeHtml(summary) : '', callsText]",
                "[callsText, summary ? escapeHtml(summary) : '']")],
        ['a breakdown that sorts the references by name is caught',
            mutate('toolCallBreakdown', 'const references = split.references',
                'const references = [...split.references]'
                + '.sort((a, b) => String(a && a.name).localeCompare(String(b && b.name)))')],
        ['a card that prints any total it is served is caught',
            mutate('reviewToolCallsValue', "typeof counts !== 'object' || !isCallCount(counts.total)",
                "typeof counts !== 'object'")],
        ['a live line that escapes the counts twice is caught',
            mutate('livePatchStatusHtml', "'', callsText]", "'', escapeHtml(callsText)]")],
        ['a card that escapes the counts twice is caught',
            mutate('renderReviewCard', '${reviewToolCallsValue(r)}', '${escapeHtml(reviewToolCallsValue(r))}')],
        ['a poll map keyed by string ids is caught',
            mutate('toolCallsByPatch', '.map(c => [Number(c.patch_id), c])', '.map(c => [c.patch_id, c])')],
        ['a poll map that keeps malformed entries is caught',
            mutate('toolCallsByPatch', "c && typeof c === 'object' && ", '')],
    ];
    for (const [name, broken] of toolCallMutations) {
        check(name, toolCallChecks(broken).length > 0);
    }
}

// ---- a location's repository ------------------------------------------------
// A location in a reference repository says which one before its path, on the
// review card and in the review map's Code Trace, with the reference's pin in
// the hover; the warnings the review's checks left on it are shown beside it.
// A location in the code under review, and every location stored before
// locations named their repository, renders exactly as it did.
const KERNEL_LOC = { repo: 'kernel', file: 'include/linux/pds/pds_adminq.h', line: 7,
    function_or_symbol: 'pdsc_notify', why_this_location_matters: 'the kernel side',
    code_snippet: 'int pdsc_notify(void);' };
const REVIEW_LOC = { repo: 'review', file: 'vfio/dirty.c', line: 681,
    function_or_symbol: 'pds_vfio_dirty_reset', why_this_location_matters: 'the module side',
    code_snippet: 'reset();' };
const PLAIN_LOC = { file: 'vfio/dirty.c', line: 681, function_or_symbol: 'pds_vfio_dirty_reset',
    why_this_location_matters: 'the module side', code_snippet: 'reset();' };

// The Code Trace of some locations, or "THREW ..." when the renderer throws.
const codeTrace = (fns, locations, refs) => {
    try {
        return String(fns.renderReviewMapCodeSnippets(locations, fns.referencePins(refs)));
    } catch (e) { return `THREW ${e}`; }
};
const titlesOf = html => [...html.matchAll(/title="([^"]*)"/g)].map(m => m[1]);
// Text as read, with tags dropped rather than turned into spaces, since the
// label is its own element directly before the path.
const readText = html => html.replace(/<[^>]*>/g, '');

function locationRepoLabelChecks(fns, expect) {
    const card = findingsBlock(findingsCard(fns, [{ severity: 'High', problem: 'p',
        locations: [KERNEL_LOC, REVIEW_LOC] }], { reference_repos: finished }));
    expect('label: the card names a reference location\'s repository before its path',
        readText(card).includes('kernel:include/linux/pds/pds_adminq.h:7 (pdsc_notify)'));
    expect('label: a "review" location has no label',
        card.includes('<code>vfio/dirty.c:681 (pds_vfio_dirty_reset)</code>')
            && !visibleText(card).includes('review:'));
    const trace = codeTrace(fns, [KERNEL_LOC, REVIEW_LOC], finished);
    expect('label: the Code Trace names it too',
        /kernel:<\/span><strong>include\/linux\/pds\/pds_adminq\.h:7<\/strong>/.test(trace)
            && !visibleText(trace).includes('review:'));
    expect('label: a location with only a function is labelled',
        readText(fns.renderFindingLocations([{ repo: 'kernel', function_or_symbol: 'kref_put' }]))
            === 'kernel:kref_put');
    const padded = String(fns.renderFindingLocations([{ ...KERNEL_LOC, repo: ' kernel\n' }],
        fns.referencePins(finished)));
    expect('label: a padded repo is made one line and still finds its pin',
        readText(padded).startsWith('kernel:include/')
            && titlesOf(padded).some(t => t.includes('kernel @ v6.18')));
    const blank = visibleText(fns.renderFindingLocations([
        { repo: ' ', file: 'a.c' }, { repo: 7, file: 'b.c' }, { repo: null, file: 'c.c' }]));
    expect('label: a blank or non-string repo is no label',
        blank.includes('a.c') && !blank.includes(':a.c') && !blank.includes(':b.c') && !blank.includes(':c.c'));
}

function locationRepoHoverChecks(fns, expect) {
    const card = findingsBlock(findingsCard(fns, [{ severity: 'High', problem: 'p',
        locations: [KERNEL_LOC] }], { reference_repos: JSON.stringify(finished) }));
    const pin = `kernel @ v6.18 (${SHA.slice(0, 12)})`;
    expect('hover: the card\'s label carries the pin, from a record stored as text',
        titlesOf(card).some(t => t.includes(pin)));
    expect('hover: the Code Trace\'s label carries the pin',
        titlesOf(codeTrace(fns, [KERNEL_LOC], finished)).some(t => t.includes(pin)));
    const rdma = codeTrace(fns, [{ ...KERNEL_LOC, repo: 'rdma-core' }], finished);
    expect('hover: each reference carries its own pin',
        titlesOf(rdma).some(t => t.includes(`rdma-core @ origin/ionic-rdma (${RDMA_SHA.slice(0, 12)})`)));
    const unknown = codeTrace(fns, [KERNEL_LOC], undefined);
    expect('hover: without a record the label stays, with no pin',
        visibleText(unknown).includes('kernel:') && !titlesOf(unknown).some(t => t.includes(' @ '))
            && !unknown.includes('undefined'));
    expect('hover: a malformed record gives no pins',
        fns.referencePins('{bad').size === 0 && fns.referencePins({ attached: 'x' }).size === 0
            && fns.referencePins({ attached: [null, { name: 3 }] }).size === 0);
}

function locationRepoEscapingChecks(fns, expect) {
    const evil = '<script>x</script>"onerror=alert(1)';
    const loc = { repo: evil, file: 'a.c', repo_conflict: true, unverified_path: true };
    const refs = { attached: [{ name: evil, revision: evil, commit: SHA }] };
    for (const [where, html] of [
        ['card', findingsBlock(findingsCard(fns, [{ severity: 'High', problem: 'p', locations: [loc] }],
            { reference_repos: refs }))],
        ['Code Trace', codeTrace(fns, [loc], refs)]]) {
        expect(`escaping: no raw markup in the ${where}'s label, hover or warnings`,
            html.length > 0 && !html.includes('<script>') && !html.includes('"onerror'));
        // The label, its hover (name and revision), both warnings and both of
        // their hovers.
        expect(`escaping: the ${where} shows the name escaped everywhere it appears`,
            html.split('&lt;script&gt;').length - 1 >= 7);
    }
}

function locationRepoWarningChecks(fns, expect) {
    const conflict = { ...KERNEL_LOC, repo_conflict: true };
    const missing = { ...KERNEL_LOC, repo: 'rdma-core', unverified_path: true };
    const missingHere = { ...REVIEW_LOC, unverified_path: true };
    const card = visibleText(findingsBlock(findingsCard(fns, [{ severity: 'High', problem: 'p',
        locations: [conflict, missing, missingHere] }], { reference_repos: finished })));
    const trace = visibleText(codeTrace(fns, [conflict, missing, missingHere], finished));
    for (const [where, text] of [['card', card], ['Code Trace', trace]]) {
        expect(`warning: the ${where} tags a conflict with the repository's name`,
            text.includes('(kernel copy of module code)'));
        expect(`warning: the ${where} tags a path not found in its reference`,
            text.includes('(path not found in rdma-core)'));
        expect(`warning: the ${where} tags a path not found in the code under review`,
            text.includes('(path not found in the code under review)'));
    }
    const notTrue = visibleText(fns.renderFindingLocations([
        { ...KERNEL_LOC, repo_conflict: 'yes', unverified_path: 1 }]));
    expect('warning: only a JSON true is a warning',
        !notTrue.includes('copy of module code') && !notTrue.includes('not found'));
    const reviewConflict = visibleText(fns.renderFindingLocations([{ ...REVIEW_LOC, repo_conflict: true }]));
    expect('warning: a location under review is never a reference\'s copy',
        !reviewConflict.includes('copy of module code'));
}

function locationRepoUnchangedChecks(fns, expect) {
    const card = findingsBlock(findingsCard(fns, [{ severity: 'High', problem: 'p',
        locations: [PLAIN_LOC] }], { reference_repos: finished }));
    const before = '<div><div><code>vfio/dirty.c:681 (pds_vfio_dirty_reset)</code>'
        + '<div class="finding-muted">the module side</div></div></div>';
    expect('unchanged: an unlabelled location renders as before on the card',
        card.includes(before) && String(fns.renderFindingLocations([PLAIN_LOC])) === before);
    expect('unchanged: a "review" location renders as an unlabelled one',
        String(fns.renderFindingLocations([REVIEW_LOC], fns.referencePins(finished))) === before);
    const plainTrace = codeTrace(fns, [PLAIN_LOC], finished);
    expect('unchanged: an unlabelled Code Trace entry renders as before',
        plainTrace.includes('<div><strong>vfio/dirty.c:681</strong> <span style="color:var(--text-dim);">'
            + '&middot;</span> <span class="fn-name">pds_vfio_dirty_reset</span></div>')
            && plainTrace === codeTrace(fns, [REVIEW_LOC], finished)
            && plainTrace === codeTrace(fns, [PLAIN_LOC], undefined));
}

function locationRepoChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    for (const group of [locationRepoLabelChecks, locationRepoHoverChecks, locationRepoEscapingChecks,
                         locationRepoWarningChecks, locationRepoUnchangedChecks]) {
        try { group(fns, expect); } catch (e) { failed.push(`${group.name}: threw ${e}`); }
    }
    return failed;
}
console.log('a location\'s repository');
{
    const repoFailures = locationRepoChecks(ctx);
    check('every location repository check passes', repoFailures.length === 0, repoFailures.join(', '));
    // The review map is drawn by an async view that fetches, so its wiring is
    // held to the source: its Code Trace gets the pins of the review it shows.
    const mapView = grab('renderReviewMapView');
    check('the review map reads its pins from the review it shows',
        mapView.includes('const referencePinsOfReview = referencePins(data.reference_repos);')
            && mapView.includes('renderReviewMapCodeSnippets(primaryLocations, referencePinsOfReview)'));
    const mutate = (name, from, to) => {
        if (!sources[name].includes(from)) throw new Error(`mutation: ${name} has no ${from}`);
        return load({ ...sources, [name]: sources[name].replace(from, to) });
    };
    const locationRepoMutations = [
        ['a card location without its repository label is caught',
            mutate('renderFindingLocations', '<code>${repo.label}', '<code>')],
        ['a Code Trace entry without its repository label is caught',
            mutate('renderReviewMapCodeSnippets', '${stepNum}${item.repo.label}', '${stepNum}')],
        ['a label on a "review" location is caught',
            mutate('locationRepoParts', "repo !== '' && repo !== 'review' ? repo : ''", "repo")],
        ['a label that is not escaped is caught',
            load({ ...sources, locationRepoParts: sources.locationRepoParts.replaceAll('escapeHtml(', 'String(') })],
        ['a label whose hover is not escaped is caught',
            mutate('locationRepoParts', 'title="${escapeHtml(hover)}"', 'title="${hover}"')],
        ['a hover without the pin is caught',
            mutate('locationRepoParts', 'const pin = reference ? pins.get(reference) : undefined;',
                'const pin = undefined;')],
        ['pins that ignore a record stored as text are caught',
            mutate('referencePins', "if (typeof refs === 'string') refs = JSON.parse(refs);", '')],
        ['pins without the short commit are caught',
            mutate('referencePins', "commit ? ` (${commit})` : ''", "''")],
        ['a card that does not pass the review\'s pins is caught',
            mutate('renderReviewCard', 'pins: referencePins(r.reference_repos)', 'pins: new Map()')],
        ['a row that does not pass the pins to its locations is caught',
            mutate('renderFindingRow', 'renderFindingLocations(f.locations, pins)', 'renderFindingLocations(f.locations)')],
        ['a list that does not pass the pins to its rows is caught',
            mutate('renderFindingsList', 'renderFindingRow(f, pins)', 'renderFindingRow(f)')],
        ['a conflict warning that hard-codes kernel is caught',
            mutate('locationRepoParts', '">(${escapeHtml(reference)} copy of module code)', '">(kernel copy of module code)')],
        ['a conflict warning that never shows is caught',
            mutate('locationRepoParts', 'reference && loc.repo_conflict === true', 'false')],
        ['a conflict warning on any truthy value is caught',
            mutate('locationRepoParts', 'loc.repo_conflict === true', 'loc.repo_conflict')],
        ['a conflict warning on a location under review is caught',
            mutate('locationRepoParts', 'reference && loc.repo_conflict === true', 'loc.repo_conflict === true')],
        ['a path warning that never shows is caught',
            mutate('locationRepoParts', 'if (loc.unverified_path === true)', 'if (false)')],
        ['a path warning on any truthy value is caught',
            mutate('locationRepoParts', 'if (loc.unverified_path === true)', 'if (loc.unverified_path)')],
        ['a path warning that does not name the repository is caught',
            mutate('locationRepoParts', "const tree = reference || 'the code under review';",
                "const tree = 'the code under review';")],
        ['a card location without its warnings is caught',
            mutate('renderFindingLocations', "+ repo.warnings.map(tag => ` ${tag}`).join('')", "+ ''")],
        ['a Code Trace entry without its warnings is caught',
            mutate('renderReviewMapCodeSnippets', '${warningsHtml}</div>', '</div>')],
        ['a label that is not trimmed to one line is caught',
            mutate('locationRepoParts', "typeof loc.repo === 'string' ? oneLine(loc.repo) : ''",
                "loc.repo == null ? '' : String(loc.repo)")],
        ['a label always shown, changing unlabelled locations, is caught',
            mutate('renderFindingLocations', '<code>${repo.label}', '<code><span></span>${repo.label}')],
    ];
    for (const [name, broken] of locationRepoMutations) {
        check(name, locationRepoChecks(broken).length > 0);
    }
}

// ---- the patchset page's address -----------------------------------------
// A pull request revision opened by its head commit keeps that address on
// the page's own links, and a 404 reason the daemon gave reaches the error
// line as text.
const fakeResponse = (status, type, body, statusText = 'Not Found') => ({
    status,
    statusText,
    headers: { get: name => (name.toLowerCase() === 'content-type' ? type : null) },
    text: async () => {
        if (body instanceof Error) throw body;
        return body;
    },
});
async function patchsetAddressChecks(fns) {
    const failed = [];
    const expect = (name, cond) => { if (!cond) failed.push(name); };
    const address = 'frob-7-abcdef1';
    const paging = fns.renderPatchsetPagination(address, 2, 50, 160);
    const targets = [...paging.matchAll(/data-href="([^"]*)"/g)].map(m => m[1]);
    expect('paging targets keep the opened address, in order',
        JSON.stringify(targets) === JSON.stringify([1, 1, 3, 4].map(
            n => `#/patchset/frob-7-abcdef1?page=${n}&amp;limit=50`)));
    expect('paging names the page count', paging.includes('Page 2 of 4 (160 total)'));
    const first = fns.renderPatchsetPagination(address, 1, 50, 160);
    expect('first page disables First and Prev only',
        (first.match(/ disabled>/g) || []).length === 2 && !paging.includes(' disabled>'));
    expect('no paging for one page', fns.renderPatchsetPagination(address, 1, 50, 50) === '');
    const hostile = fns.renderPatchsetPagination("x');alert(1);//\"<b>", 1, 50, 160);
    expect('a hostile address leaves the handler constant and the target escaped',
        (hostile.match(/onclick="navigate\(this\.dataset\.href\)"/g) || []).length === 4
            && !hostile.includes('<b>') && !hostile.includes('alert(1);//"'));

    expect('a page opened by address links by that address',
        fns.patchsetLinkId(address, { slug: 'frob-7', id: 9 }) === address);
    expect('a page opened by number links by its slug',
        fns.patchsetLinkId('9', { slug: 'frob-7-v1', id: 9 }) === 'frob-7-v1'
            && fns.patchsetLinkId(9, { message_id: 'm@x', id: 9 }) === 'm@x'
            && fns.patchsetLinkId('9', { id: 9 }) === '9');

    const reason = 'no revision of that pull request has a head starting with abcdef1';
    expect('a 404 plain-text reason is shown',
        await fns.patchsetLoadError(fakeResponse(404, 'text/plain; charset=utf-8', `${reason}\nsecond`)) === reason);
    expect('a long reason is cut',
        await fns.patchsetLoadError(fakeResponse(404, 'text/plain', 'é'.repeat(400))) === 'é'.repeat(300) + '…');
    for (const [label, res] of [
        ['an HTML 404', fakeResponse(404, 'text/html', '<h1>nope</h1>')],
        ['an empty 404', fakeResponse(404, 'text/plain', '  ')],
        ['an unreadable 404', fakeResponse(404, 'text/plain', new Error('reset'))],
        ['a 500 with text', fakeResponse(500, 'text/plain', 'boom', 'Internal Server Error')],
    ]) {
        const line = await fns.patchsetLoadError(res);
        expect(`${label} reads as the status line`, line === `${res.status} ${res.statusText}`);
    }
    return failed;
}
console.log('the patchset page\'s address');
{
    const addressFailures = await patchsetAddressChecks(ctx);
    check('every patchset address check passes', addressFailures.length === 0, addressFailures.join(', '));
    const view = grab('renderPatchsetView');
    check('the page pages and links by the address it was opened at',
        view.includes('renderPatchsetPagination(\n                state.patchsetId,')
            && view.includes('patchsetPath(patchsetLinkId(state.patchsetId, data))')
            && view.includes('throw new Error(await patchsetLoadError(res))'));
    check('the baseline log view shows the reason too',
        grab('renderBaselineLogView').includes('throw new Error(await patchsetLoadError(res))'));
    check('the router escapes the error line',
        script.includes('app.innerHTML = `<div class="error">Error: ${escapeHtml(e.message)}</div>`;'));
    const mutate = (name, from, to) => {
        if (!sources[name].includes(from)) throw new Error(`mutation: ${name} has no ${from}`);
        return load({ ...sources, [name]: sources[name].replace(from, to) });
    };
    const addressMutations = [
        ['paging that ignores the page is caught',
            mutate('renderPatchsetPagination', "button('Next', page + 1", "button('Next', 1")],
        ['a target that is not escaped is caught',
            mutate('renderPatchsetPagination', 'data-href="${escapeHtml(`${base}', 'data-href="${(`${base}')],
        ['a target pasted into the handler is caught',
            mutate('renderPatchsetPagination', 'onclick="navigate(this.dataset.href)"',
                "onclick=\"navigate('${base}')\"")],
        ['paging shown for one page is caught',
            mutate('renderPatchsetPagination', 'if (!(total > limit)) return', 'if (false) return')],
        ['a link that prefers the slug is caught',
            mutate('patchsetLinkId', 'if (!/^\\d+$/.test(String(openedId))) return openedId;', '')],
        ['a reason shown for a non-404 is caught',
            mutate('patchsetLoadError', 'res.status !== 404 || ', '')],
        ['a reason read from HTML is caught',
            mutate('patchsetLoadError', " || !type.toLowerCase().startsWith('text/plain')", '')],
        ['a reason that is never cut is caught',
            mutate('patchsetLoadError', 'reason.length > PATCHSET_REASON_MAX_CHARS', 'false')],
        ['a reason past its first line is caught',
            mutate('patchsetLoadError', ".split('\\n')[0]", '')],
    ];
    for (const [name, broken] of addressMutations) {
        check(name, (await patchsetAddressChecks(broken)).length > 0);
    }
}

// ---- the page as a whole -------------------------------------------------
console.log('the page as a whole');
{
    // A second top-level function of one name silently replaces the first in
    // a classic script, so a port that brings a helper whose name upstream
    // has since taken breaks the other caller with nothing to show for it.
    const names = [...script.matchAll(/^ {8}(?:async )?function ([A-Za-z_$][\w$]*)\(/gm)].map(m => m[1]);
    const seen = new Set();
    const twice = [...new Set(names.filter(n => seen.has(n) || !seen.add(n)))];
    check('no top-level function is defined twice', twice.length === 0, twice.join(', '));
}

console.log('the header\'s version');
{
    check('a build that names a tag is shown beside the version',
        ctx.buildVersionLabel('0.9.7', 'v0.9.7-ricera.1') === 'v0.9.7 (v0.9.7-ricera.1)');
    check('a build that only repeats the version is left out',
        ctx.buildVersionLabel('0.9.7', '0.9.7') === 'v0.9.7'
            && ctx.buildVersionLabel('0.9.7', 'v0.9.7') === 'v0.9.7'
            && ctx.buildVersionLabel('0.9.7', undefined) === 'v0.9.7');
    check('the build is escaped',
        ctx.buildVersionLabel('0.9.7', '<b>x</b>') === 'v0.9.7 (&lt;b&gt;x&lt;/b&gt;)');
    check('the header shows it',
        script.includes('${buildVersionLabel(data.version, data.build)}'));
}

console.log(failures ? `\n${failures} FAILURE(S)` : '\nALL CHECKS PASSED');
process.exit(failures ? 1 : 0);

import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
  authorRole,
  ciState,
  closingIssues,
  closingIssuesIncludingCode,
  createClient,
  deleteHeadWithLease,
  isApprovalOf,
  isHeld,
  isImplementationPr,
  latestReview,
  STAND_IN_REVIEWER_UNTIL,
  mergeMethod,
  originalRole,
  parseBacklog,
  run,
  runWithRetries,
  touchedPaths,
} from './handoff.mjs';
import { notifyMainCheck, waitForMainCheck } from './main-check-followup.mjs';

const OWNER = 'owner';
const REPO = `${OWNER}/openut`;
const WAKE_PR = 1;
const SHA = 'abcdef1234567890';
const viaClaude = { slug: 'claude' };
const viaChatgpt = { slug: 'chatgpt-codex-connector' };
const classifications = [
  'bug', 'enhancement', 'documentation', 'question', 'maintenance', 'research', 'testing',
  'dongle', 'connectivity', 'mapping', 'tracking', 'calibration', 'steamvr', 'power', 'ui', 'cli',
  'diagnostics', 'ci', 'automation', 'release', 'performance', 'security', 'accessibility',
];
const waitingStates = ['waiting', 'deferred', 'needs-triage'];
// Every comment made here is a second later than the one before, like comments on GitHub.
let clock = Date.parse('2026-11-28T00:00:00Z');
const tick = () => new Date((clock += 1000)).toISOString();
const comment = (body, app = null, login = OWNER) => {
  const created_at = tick();
  return { body, user: { login }, performed_via_github_app: app, created_at, updated_at: created_at };
};

test('merge method and author role follow the changed paths', () => {
  assert.equal(mergeMethod(['docs/design/a.md', 'docs/research/b.md']), 'squash');
  assert.equal(mergeMethod(['docs/a.md', 'src/lib.rs']), 'merge');
  assert.equal(authorRole(['docs/design/ui/x.css']), 'role:ux');
  assert.equal(authorRole(['docs/design/ui/x.css', 'docs/design/a.md']), 'role:design');
  assert.equal(authorRole(['src/lib.rs']), 'role:impl');
  assert.equal(authorRole(['src/lib.rs', 'tests/replay.rs']), 'role:impl');
  assert.equal(authorRole(['tests/replay.rs']), 'role:impl');
  assert.equal(authorRole(['Cargo.toml', 'Cargo.lock']), 'role:impl');
  assert.equal(authorRole([]), 'role:impl');
  // The process documents, the research notes and the hand-off belong to the PM.
  assert.equal(authorRole(['README.md', 'AGENTS.md', 'docs/research/findings.md']), 'role:pm');
  assert.equal(authorRole(['.github/workflows/ci.yml', '.github/scripts/handoff.mjs']), 'role:pm');
  assert.equal(authorRole(['README.md', 'src/lib.rs']), 'role:impl');
  // The README and the user guide belong to the documentation role (D-84, D-100),
  // but only when the PR touches nothing else.
  assert.equal(authorRole(['README.md']), 'role:docs');
  assert.equal(authorRole(['docs/guide/watch.md', 'docs/guide/img/tray.png']), 'role:docs');
  assert.equal(authorRole(['README.md', 'docs/guide/faq.md']), 'role:docs');
  assert.equal(authorRole(['README.md', 'docs/project/STATUS.md']), 'role:pm');
  assert.equal(authorRole(['docs/guide/watch.md', 'docs/design/a.md']), 'role:pm');
  assert.equal(authorRole(['docs/guide/watch.md', 'src/lib.rs']), 'role:impl');
  assert.equal(authorRole(['docs/guidebook.md']), 'role:pm');
  assert.equal(authorRole([{ filename: 'README.md', previous_filename: 'docs/README.md' }].flatMap((f) => [f.filename, f.previous_filename])), 'role:pm');
  assert.equal(authorRole(['docs/design/a.md', 'docs/project/STATUS.md']), 'role:pm');
  // A file moved out of src/ into docs/design/ is still an implementation change.
  const moved = touchedPaths([{ filename: 'docs/design/a.md', previous_filename: 'src/lib.rs' }]);
  assert.equal(authorRole(moved), 'role:impl');
  // Only PRs of the implementer count toward the cap on open implementation PRs.
  assert.equal(isImplementationPr(['docs/project/STATUS.md', 'docs/design/a.md']), false);
  assert.equal(isImplementationPr(['.github/workflows/ci.yml']), false);
  assert.equal(isImplementationPr(['src/lib.rs', 'docs/a.md']), true);
});

test('only the reviewer (or the owner) can approve, and only the head commit', () => {
  const approve = `REVIEW: APPROVE\n\n対象: \`${SHA.slice(0, 7)}\``;
  // The Claude side (PM, design, UI/UX) cannot approve anything.
  assert.equal(latestReview([comment(approve, viaClaude)], OWNER), null);
  assert.ok(isApprovalOf(latestReview([comment(approve, viaChatgpt)], OWNER), SHA));
  assert.ok(isApprovalOf(latestReview([comment(approve)], OWNER), SHA));
  // Someone else's account never counts (the repository is public).
  assert.equal(latestReview([comment(approve, null, 'stranger')], OWNER), null);
  assert.equal(latestReview([comment(approve, viaChatgpt, 'stranger')], OWNER), null);
  // A later REQUEST_CHANGES wins; an approval of an older commit does not count.
  const later = [comment(approve, viaChatgpt), comment('REVIEW: REQUEST_CHANGES\n対象: abcdef1', viaChatgpt)];
  assert.equal(isApprovalOf(latestReview(later, OWNER), SHA), false);
  assert.equal(isApprovalOf(comment('REVIEW: APPROVE\n対象: `1111111`', viaChatgpt), SHA), false);
  // Only the first SHA on the 対象 line counts; SHAs elsewhere do not.
  assert.equal(isApprovalOf(comment(`REVIEW: APPROVE\n対象: 1111111\n前回（${SHA.slice(0, 7)}）の [必須] は直った`, viaChatgpt), SHA), false);
  assert.equal(isApprovalOf(comment(`REVIEW: APPROVE\n\n${SHA.slice(0, 7)} を見た`, viaChatgpt), SHA), false);
  assert.ok(isApprovalOf(comment(`REVIEW: APPROVE\r\n対象： ${SHA}`, viaChatgpt), SHA));
  // "REVIEW:" must start the comment; a quoted mention is not a review.
  assert.equal(latestReview([comment(`上の REVIEW: APPROVE は ${SHA}`, viaChatgpt)], OWNER), null);
  // The stand-in reviewer on the Claude side (D-380): its signed review counts
  // until STAND_IN_REVIEWER_UNTIL. Other signatures and later reviews do not.
  const at = (c, created_at) => ({ ...c, created_at, updated_at: created_at });
  const signed = `${approve}\n\n— レビュー担当 (Claude Opus 5.6 xhigh)`;
  const before = '2026-12-27T14:59:59Z';
  assert.ok(isApprovalOf(latestReview([at(comment(signed, viaClaude), before)], OWNER), SHA));
  assert.ok(isApprovalOf(latestReview([at(comment(`${signed}\n\n---\n_Generated by Claude Code_`, viaClaude), before)], OWNER), SHA));
  assert.equal(latestReview([at(comment(signed, viaClaude), STAND_IN_REVIEWER_UNTIL)], OWNER), null);
  assert.equal(latestReview([at(comment(signed, viaClaude), '2026-12-28T00:00:00Z')], OWNER), null);
  assert.equal(latestReview([at(comment(`${approve}\n\n— 実装担当 (Claude Opus 5.6 xhigh)`, viaClaude), before)], OWNER), null);
  assert.equal(latestReview([at(comment(`${approve}\n\n— PM・PdM (Claude Fable 5.2 high)`, viaClaude), before)], OWNER), null);
  assert.equal(latestReview([at(comment(`${approve}\n\n設計担当は — レビュー担当 (Claude Opus 5.6 xhigh) ではない`, viaClaude), before)], OWNER), null);
  assert.equal(latestReview([at(comment(signed, viaClaude, 'stranger'), before)], OWNER), null);
  assert.equal(latestReview([at(comment(signed, { slug: 'some-other-app' }), before)], OWNER), null);
});

test('a マージの条件 line in a comment holds the merge until a later comment confirms it', () => {
  const held = (comments, body = '説明') => isHeld({ body }, comments, { owner: OWNER });
  assert.equal(held([]), false);
  assert.equal(held([comment('前置き\nマージの条件： #5 のあと', viaChatgpt)]), true);
  assert.equal(held([comment('マージの条件: A', viaChatgpt), comment('確認しました。\nマージの条件を確認: OK', viaClaude)]), false);
  assert.equal(held([comment('- `マージの条件:` の行はない'), comment('| `マージの条件:` | OK |')]), false);
  // A confirmation written before the hold lifts nothing, in whatever order the list comes.
  const early = comment('マージの条件を確認: OK', viaClaude);
  const late = comment('マージの条件: B', viaClaude);
  assert.equal(held([early, late]), true);
  assert.equal(held([late, early]), true);
  // Two holds need a confirmation after the later one.
  const first = comment('マージの条件: A', viaChatgpt);
  const ok = comment('マージの条件を確認: OK', viaClaude);
  const second = comment('マージの条件: B', viaChatgpt);
  assert.equal(held([first, ok, second]), true);
  assert.equal(held([first, ok, second, comment('マージの条件を確認: OK', viaClaude)]), false);
});

test('a hold in the PR body lasts as long as the line is there', () => {
  const body = '## 目的\nマージの条件: 設計の PR #5 が先に入っていること';
  // The time of an edit of the body cannot be read, so no comment lifts it: not a role's, not the owner's.
  assert.equal(isHeld({ body }, [], { owner: OWNER }), true);
  assert.equal(isHeld({ body }, [comment('マージの条件を確認: OK', viaClaude)], { owner: OWNER }), true);
  assert.equal(isHeld({ body }, [comment('マージの条件を確認: OK')], { owner: OWNER }), true);
  assert.equal(isHeld({ body: '## 目的\n（条件は確認済みで、行を消した）' }, [comment('マージの条件を確認: OK', viaClaude)], { owner: OWNER }), false);
});

test('only the owner\'s account sets or lifts a hold, and a hold on the owner\'s consent needs the owner in person', () => {
  const held = (comments) => isHeld({ body: '説明' }, comments, { owner: OWNER });
  const plain = () => comment('マージの条件: #5 のあと', viaChatgpt);
  const consent = () => comment('マージの条件: オーナーの了承（公開の範囲）', viaChatgpt);
  const ok = (app, login) => comment('マージの条件を確認: OK', app, login);

  // Someone else's comment neither holds nor lifts (the repository is public).
  assert.equal(held([comment('マージの条件: 止めて', null, 'stranger')]), false);
  assert.equal(held([plain(), ok(null, 'stranger')]), true);
  assert.equal(held([consent(), ok(null, 'stranger')]), true);

  // No role can lift a hold on the owner's consent, with or without a link to the owner's words elsewhere.
  assert.equal(held([consent(), ok(viaChatgpt)]), true);
  assert.equal(held([consent(), ok(viaClaude)]), true);
  const relayed = `マージの条件を確認: OK\nhttps://github.com/${REPO}/issues/7#issuecomment-501`;
  assert.equal(held([consent(), comment(relayed, viaChatgpt)]), true);
  // What the owner says about something else lifts nothing: only the confirmation line does.
  assert.equal(held([consent(), comment('了承します（別の件）')]), true);
  assert.equal(held([consent(), comment('LGTM')]), true);
  // The owner in person, on this PR, after the hold.
  assert.equal(held([consent(), ok(null)]), false);
  assert.equal(held([ok(null), consent()]), true);
  // The owner's confirmation also covers an ordinary hold; a role's covers only the ordinary one.
  assert.equal(held([plain(), consent(), ok(null)]), false);
  assert.equal(held([plain(), consent(), ok(viaClaude)]), true);

  // A hold that was edited after the confirmation (the condition changed) holds again.
  const changed = consent();
  const confirmed = ok(null);
  changed.updated_at = tick();
  assert.equal(held([changed, confirmed]), true);
  assert.equal(held([changed, confirmed, ok(null)]), false);
  // A comment that was edited into a confirmation does not count (anyone with write access can edit a comment).
  const doctored = comment('マージの条件を確認: OK');
  const h = consent();
  doctored.created_at = tick();
  doctored.updated_at = tick();
  assert.equal(held([h, doctored]), true);
});

test('the newest CI run on a commit decides', () => {
  const r = (created_at, status, conclusion = null) => ({ created_at, status, conclusion });
  assert.equal(ciState([]).state, 'pending');
  assert.equal(ciState([r('2026-11-28T01:00:00Z', 'completed', 'success')]).state, 'success');
  assert.equal(ciState([r('2026-11-28T01:00:00Z', 'completed', 'failure')]).state, 'failure');
  assert.equal(ciState([r('2026-11-28T01:00:00Z', 'completed', 'timed_out')]).state, 'failure');
  // A run that was cancelled or is still going is nothing to act on.
  assert.equal(ciState([r('2026-11-28T01:00:00Z', 'completed', 'cancelled')]).state, 'pending');
  assert.equal(ciState([r('2026-11-28T01:00:00Z', 'in_progress')]).state, 'pending');
  // A re-run after a failure wins, in either order of the list.
  const failed = r('2026-11-28T01:00:00Z', 'completed', 'failure');
  const passed = r('2026-11-28T02:00:00Z', 'completed', 'success');
  assert.equal(ciState([failed, passed]).state, 'success');
  assert.equal(ciState([passed, failed]).state, 'success');
  assert.equal(ciState([passed, r('2026-11-28T03:00:00Z', 'queued')]).state, 'pending');
});

test('backlog headers', () => {
  assert.deepEqual(parseBacklog('担当: role:impl\n着手の条件: なし（#43 は閉じた）\n\n本文'), { role: 'role:impl', conditions: [] });
  assert.deepEqual(parseBacklog('担当: role:design\r\n着手の条件: #53 が閉じている\r\n'), {
    role: 'role:design',
    conditions: [{ number: 53, kind: 'closed' }],
  });
  assert.deepEqual(parseBacklog('担当: role:impl\n着手の条件: #44 が閉じている、#14 がマージ済み').conditions, [
    { number: 44, kind: 'closed' },
    { number: 14, kind: 'merged' },
  ]);
  assert.equal(parseBacklog('担当: role:impl\n着手の条件: オーナーが了承したら'), null);
  assert.equal(parseBacklog('担当: role:pm\n着手の条件: なし'), null);
  assert.deepEqual(parseBacklog('担当: role:ux\n着手の条件: なし'), { role: 'role:ux', conditions: [] });
  assert.deepEqual(parseBacklog('担当: role:docs\n着手の条件: #230 がマージ済み'), {
    role: 'role:docs',
    conditions: [{ number: 230, kind: 'merged' }],
  });
  assert.equal(parseBacklog('担当: role:review\n着手の条件: なし'), null);
  assert.equal(parseBacklog('担当: role:test\n着手の条件: なし'), null);
  assert.equal(parseBacklog('着手の条件: なし'), null);
});

test('closing keywords in a PR body', () => {
  assert.deepEqual(closingIssues('Closes #12\nRefs #13\nfixes: #14, resolved #15'), [12, 14, 15]);
  assert.deepEqual(closingIssues('Refs #3。other/repo#4 は別。 discloses #5'), []);
  assert.deepEqual(closingIssues(null), []);
});

test('closing examples in PR #478 do not complete the later implementation Issue', () => {
  const body = 'Closes #465\n\n#471 は EX-1（`Refs #471`）と EX-2（`Closes #471`）の 2 本になる。';
  assert.deepEqual(closingIssues(body), [465]);
  assert.deepEqual(closingIssuesIncludingCode(body), [465, 471]);
});

test('closing keywords stay in prose around exact-length inline code spans', () => {
  for (const code of ['`Fixes #2`', '``a ` Closes #2 ` b``', '`Closes\n#2`']) {
    assert.deepEqual(closingIssues(`Closes #1 ${code} Resolves #3`), [1, 3], code);
    assert.deepEqual(closingIssues(`Closes ${code} #4`), [], code);
  }
  assert.deepEqual(closingIssues('`unclosed Closes #1\nFixes #2'), [1, 2]);
  assert.deepEqual(closingIssues('``unclosed Closes #1 `Fixes #2` Resolves #3'), [1, 3]);
  assert.deepEqual(closingIssues('\\`Closes #1\\` and Fixes #2'), [1, 2]);
  assert.deepEqual(closingIssues('\\``Closes #1` and Fixes #2'), [2]);
  assert.deepEqual(closingIssues('\\```Closes #1`` and Fixes #2'), [2]);
  assert.deepEqual(closingIssues('\\\\`Closes #1` and Fixes #2'), [2]);
  assert.deepEqual(closingIssues('`unclosed\n\nCloses #1 `also unclosed'), [1]);
});

test('closing examples in fenced code use the matching character and minimum closing length', () => {
  for (const fence of ['```', '~~~~']) {
    const body = `Closes #1\r\n ${fence}text\r\nFixes #2\r\n ${fence}\r\nResolves #3`;
    assert.deepEqual(closingIssues(body), [1, 3], fence);
    assert.deepEqual(closingIssues(`Closes #1\n${fence}\nFixes #2`), [1], fence);
  }
  assert.deepEqual(closingIssues('````\nCloses #1\n```\nFixes #2\n~~~~\nResolves #3\n`````\nCloses #4'), [4]);
  assert.deepEqual(closingIssues('~~~\nCloses #1\n~~~ not a closer\nFixes #2\n~~~\nResolves #3'), [3]);
  assert.deepEqual(closingIssues('Closes\n```\nexample\n```\n#9'), []);
  assert.deepEqual(closingIssues('~~~ Closes #1\nFixes #2\n~~~\nCloses #3'), [3]);
});

test('quoted and list-item fences exclude code without swallowing following prose', () => {
  for (const mark of ['```', '~~~']) {
    for (const [start, continued] of [['> ', '> '], ['- ', '  '], ['10. ', '    '], ['> - ', '>   ']]) {
      const body = `Closes #1\n\n${start}${mark}\n${continued}Fixes #2\n${continued}${mark}\nResolves #3`;
      assert.deepEqual(closingIssues(body), [1, 3], body);
      assert.deepEqual(closingIssues(`${start}${mark}\n${continued}Fixes #2\n\nCloses #3`), [3], start);
    }
  }
  assert.deepEqual(closingIssues('~~~\nCloses #1\n- ~~~\nFixes #2\n~~~\nResolves #3'), [3]);
  assert.deepEqual(closingIssues('> ~~~\n> Closes #1\n> - ~~~\n> Fixes #2\n> ~~~\nResolves #3'), [3]);
  assert.deepEqual(closingIssues('- ~~~\n\tCloses #1\n\t~~~\nFixes #2'), [2]);
  assert.deepEqual(closingIssues('> - ~~~\n>\tCloses #1\n>\t~~~\nFixes #2'), [2]);
});

test('fences on list continuation lines keep their containing list through EOF', () => {
  for (const mark of ['~~~', '```']) {
    for (const [item, continued] of [
      ['- example', '    '],
      ['1. example', '     '],
      ['- outer\n  - example', '      '],
      ['> - outer\n>   1. example', '>       '],
      ['-', '    '],
    ]) {
      const code = `${item}\n${continued}${mark}\n${continued}Closes #9`;
      assert.deepEqual(closingIssues(code), [], code);
      const closed = `${code}\n${continued}${mark}\n\nCloses #7`;
      assert.deepEqual(closingIssues(closed), [7], closed);
    }
  }
});

test('code spans never consume prose from a different Markdown block', () => {
  for (const body of [
    '- `example\n- Closes #7\n- ending`',
    '- `example\n  - Closes #7\n  - ending`',
    '# `example\nCloses #7\nending`',
    '`example\n# Closes #7\nending`',
    '`example\n---\nCloses #7\nending`',
    '> `example\n>\n> Closes #7\n> ending`',
    '> `example\n> > Closes #7\n> ending`',
  ]) assert.deepEqual(closingIssues(body), [7], body);
  for (const body of [
    '- `example\nCloses #9\nending`\n\nCloses #7',
    '> `example\nCloses #9\nending`\n\nCloses #7',
    '- `example\n  Closes #9\n  ending`\n\nCloses #7',
    '> `example\n> Closes #9\n> ending`\n\nCloses #7',
    '> `example\n> 10. Closes #9\n> ending`\n\nCloses #7',
    '- `example\n  2. Closes #9\n  ending`\n\nCloses #7',
  ]) assert.deepEqual(closingIssues(body), [7], body);
  assert.deepEqual(closingIssues('> ~~~\n> Closes #9\n\n> Closes #7'), [7]);
  assert.deepEqual(closingIssues('> ~~~\n> Closes #9\n>\n> Closes #8'), []);
  assert.deepEqual(closingIssues('Fixes： #7\nResolves　#8\nCloses\n#9'), [7, 8, 9]);
  assert.deepEqual(closingIssues('Closes\n\n#9'), []);
  // An ordered list starting after 1 cannot interrupt an existing paragraph.
  assert.deepEqual(closingIssues('paragraph\n10. ~~~\n    Closes #7\n    ~~~'), [7]);
  assert.deepEqual(closingIssues('1. `example\n2. Closes #7\n3. ending`'), [7]);
  assert.deepEqual(closingIssues('> `example\n10. Closes #9\nending`\n\nCloses #7'), [9, 7]);
  assert.deepEqual(closingIssues('- `example\n2. Closes #9\nending`\n\nCloses #7'), [9, 7]);
  assert.deepEqual(closingIssues('1. `example\n2) Closes #9\nending`'), [9]);
});

test('empty new list items cannot interrupt a paragraph inside the same container', () => {
  for (const body of [
    '> `open\n> +\n> Closes #9\n> end`',
    '`open\n+\nCloses #9\nend`',
    '- `open\n  +\n  Closes #9\n  end`',
  ]) assert.deepEqual(closingIssues(body), [], body);
  for (const body of [
    '> `open\n+\nCloses #9\nend`',
    '+ `open\n+\n+ Closes #9\n+ end`',
    '1. `open\n2.\n3. Closes #9\n4. end`',
  ]) assert.deepEqual(closingIssues(body), [9], body);
});

test('nested fences close or end on dedent without hiding following prose', () => {
  for (const [body, expected] of [
    ['- outer\n  - inner\n    ~~~\n    Closes #11\n    ~~~\n    Fixes #12\nResolves #13', [12, 13]],
    ['> 10. outer\n>     - inner\n>       ```\n>       Fixes #21\n>       ```\n>       Resolves #22\nCloses #23', [22, 23]],
    ['- outer\n  - inner\n    ~~~\n    Closes #31\n  Fixes #32\nResolves #33', [32, 33]],
  ]) assert.deepEqual(closingIssues(body), expected, body);
});

const mainSha = (number) => number.toString(16).padStart(40, '0');

// An in-memory GitHub with just what the sweep touches.
function fakeGitHub({ pulls = [], issues = [], paused = false, mainConclusion = 'success', failMerge = [], repo = REPO } = {}) {
  const owner = repo.split('/')[0];
  const state = { pulls, issues, calls: [], wakes: [], dispatched: 0, built: 0, failBuild: false, throwBuild: false, mainTip: mainSha(0), ciTips: new Set([mainSha(0)]), buildTips: new Set([mainSha(0)]), mainRunId: 1, mainConclusion, failWakes: 0, failLabels: 0, failComments: 0 };
  const find = (n) => [...state.pulls, ...state.issues].find((x) => x.number === Number(n));
  const asIssue = (x) => ({ ...x, user: structuredClone(x.user ?? { login: x.author ?? owner }), labels: x.labels.map((name) => ({ name })) });
  const asPull = (p) => ({
    ...asIssue(p),
    head: { sha: p.sha, ref: p.head, repo: { full_name: p.headRepo ?? (p.fork ? 'stranger/openut' : repo) } },
    base: { ref: p.base, sha: p.baseSha, repo: { full_name: p.baseRepo ?? repo } },
    changed_files: p.changedFiles ?? p.files.length,
    merge_commit_sha: p.mergeSha,
  });
  const ciRuns = (sha) => {
    const p = state.pulls.find((x) => x.sha === sha);
    const kind = p?.ci ?? 'success';
    if (kind === 'none') return [];
    const base = { id: 100, head_sha: sha, created_at: '2026-11-28T01:00:00Z', event: 'pull_request', html_url: `https://ci/run/${sha}` };
    if (kind === 'pending') return [{ ...base, status: 'in_progress', conclusion: null }];
    return [{ ...base, status: 'completed', conclusion: kind }];
  };
  const handle = (method, path, body) => {
    state.calls.push({ method, path, body });
    let m;
    if (path === '/contents/docs/project/PAUSED') return paused ? {} : null;
    if (path === '') return { default_branch: 'main' };
    if ((m = path.match(/^\/actions\/workflows\/ci\.yml\/runs\?head_sha=(\S+?)&branch=main/))) {
      return { workflow_runs: state.ciTips.has(m[1]) ? [{}] : [] };
    }
    if ((m = path.match(/^\/actions\/workflows\/ci\.yml\/runs\?head_sha=(\S+)$/))) return { workflow_runs: ciRuns(m[1]) };
    if ((m = path.match(/^\/actions\/workflows\/build\.yml\/runs\?head_sha=(\S+)$/))) {
      return { workflow_runs: ciRuns(m[1]).map((run) => ({ ...run, id: 200, status: 'completed', conclusion: 'success' })) };
    }
    if ((m = path.match(/^\/actions\/runs\?head_sha=(\S+)$/))) {
      return { workflow_runs: ciRuns(m[1]).map((run) => ({ ...run, id: 300, event: 'dynamic',
        path: 'dynamic/github-code-scanning/codeql', status: 'completed', conclusion: 'success' })) };
    }
    if ((m = path.match(/^\/actions\/runs\/(100|200|300)\/jobs\?filter=all$/))) {
      const names = m[1] === '100' ? ['verify (ubuntu-latest)', 'verify (windows-latest)', 'hand-off scripts',
        'release checksum (ubuntu-latest)', 'release checksum (windows-latest)'] : m[1] === '200'
        ? ['build (windows-latest)'] : ['Analyze (actions)', 'Analyze (javascript-typescript)', 'Analyze (rust)'];
      return { jobs: names.map((name) => ({ name, status: 'completed', conclusion: 'success' })) };
    }
    if ((m = path.match(/^\/commits\/([^/]+)\/check-runs\?filter=latest$/))) {
      return { check_runs: [{ id: 1000, name: 'CodeQL', head_sha: m[1], app: { slug: 'github-advanced-security' },
        status: 'completed', conclusion: 'success' }] };
    }
    if (path.startsWith('/code-scanning/analyses?')) {
      const ref = new URL(path, 'https://example.invalid').searchParams.get('ref');
      const n = Number(ref.match(/refs\/pull\/(\d+)\/(?:head|merge)/)[1]);
      return ['actions', 'javascript-typescript', 'rust'].map((language, index) => ({
        id: index + 1, ref, commit_sha: find(n).sha, created_at: '2026-11-28T01:01:00Z',
        tool: { name: 'CodeQL' }, error: '', category: `/language:${language}`,
      }));
    }
    if (path.startsWith('/code-scanning/alerts?')) return [];
    if (path.startsWith('/actions/workflows/ci.yml/runs?branch=main')) {
      const sha = state.mainCiSha ?? state.mainTip;
      return { workflow_runs: state.ciTips.has(sha) ? [{ id: state.mainRunId, head_branch: 'main', head_sha: sha,
        event: 'push', status: 'completed', conclusion: state.mainConclusion,
        created_at: '2026-11-28T01:00:00Z', html_url: 'https://ci/run' }] : [] };
    }
    if (path.startsWith('/actions/workflows/build.yml/runs?branch=main')) {
      const sha = state.mainBuildSha ?? state.mainTip;
      const filter = path.split('&head_sha=')[1];
      const exists = state.buildTips.has(sha) && (!filter || filter === sha);
      return { workflow_runs: exists ? [{ id: state.mainBuildRunId ?? 500, head_branch: 'main', head_sha: sha,
        event: 'push', status: 'completed', conclusion: state.mainBuildConclusion ?? 'success',
        created_at: '2026-11-28T01:00:00Z' }] : [] };
    }
    if (path.startsWith('/compare/')) {
      return { status: 'ahead', merge_base_commit: { sha: state.mainBuildSha }, files: state.comparedBuildFiles };
    }
    if (path === '/actions/workflows/ci.yml/dispatches') return void (state.dispatched++, state.ciTips.add(state.mainTip)) ?? {};
    if (path === '/actions/workflows/build.yml/dispatches') {
      if (state.throwBuild) throw new Error('fetch failed');
      return state.failBuild ? null : void (state.built++, state.buildTips.add(state.mainTip)) ?? {};
    }
    if (path === '/commits/main') return { sha: state.mainTip };
    if ((m = path.match(/^\/commits\/([^/]+)$/))) {
      const ref = decodeURIComponent(m[1]);
      if (state.branchTips?.[ref]) return { sha: state.branchTips[ref] };
      const owners = state.pulls.filter((p) => p.head === ref);
      return owners.length ? { sha: owners.at(-1).sha } : null;
    }
    if ((m = path.match(/^\/branches\/([^/]+)$/))) {
      const branch = decodeURIComponent(m[1]);
      if (state.branchDetails && Object.hasOwn(state.branchDetails, branch)) return state.branchDetails[branch];
      const pr = state.pulls.find((p) => p.head === branch);
      return pr ? { name: branch, protected: false, commit: { sha: pr.sha } } : null;
    }
    if (path.startsWith('/pulls?state=open')) {
      const parameters = new URL(path, 'https://example.invalid').searchParams;
      const head = parameters.get('head');
      const base = parameters.get('base');
      return state.pulls
        .filter((p) => p.state === 'open' && (!head || head === `${owner}:${p.head}`)
          && (!base || base === p.base))
        .map(asPull);
    }
    if ((m = path.match(/^\/pulls\?state=closed&head=([^:]+):([^&]+)/))) {
      return state.pulls
        .filter((p) => m[1] === owner && p.state === 'closed' && p.head === decodeURIComponent(m[2]))
        .map((p) => ({ ...asPull(p), merged_at: p.merged ? 'now' : null }));
    }
    if (path.startsWith('/pulls?state=closed&base=main')) {
      return state.pulls
        .filter((p) => p.state === 'closed')
        .map((p) => ({ ...asPull(p), merged_at: p.merged ? (p.mergedAt ?? new Date().toISOString()) : null }));
    }
    if (path.startsWith('/issues?state=all')) return state.issues.map(asIssue);
    if (path.startsWith('/issues?state=open&labels=')) {
      const label = path.match(/labels=([^&]+)/)[1];
      return state.issues.filter((i) => i.state === 'open' && i.labels.includes(label)).map(asIssue);
    }
    if (method === 'POST' && path === '/issues') {
      const issue = { number: 900 + state.issues.length, author: 'github-actions[bot]', state: 'open', title: body.title, body: body.body, labels: body.labels, comments: [] };
      state.issues.push(issue);
      return asIssue(issue);
    }
    if ((m = path.match(/^\/pulls\/(\d+)\/files/))) return find(m[1]).files.map((file) =>
      typeof file === 'string' ? { filename: file } : { ...file });
    if ((m = path.match(/^\/pulls\/(\d+)\/merge$/))) {
      const p = find(m[1]);
      if (state.modifiedOnce?.includes(p.number)) {
        state.modifiedOnce.splice(state.modifiedOnce.indexOf(p.number), 1);
        throw new Error('405 Base branch was modified. Review and try the merge again.');
      }
      if (failMerge.includes(p.number) || body.sha !== p.sha) throw new Error('405 not allowed');
      Object.assign(p, { state: 'closed', merged: true, method: body.merge_method, mergeSha: 'f'.repeat(40) });
      state.mainTip = mainSha(p.number);
      return { merged: true, sha: p.mergeSha };
    }
    if ((m = path.match(/^\/pulls\/(\d+)$/))) {
      const p = find(m[1]);
      if (!p || !p.files) return null;
      if (method === 'PATCH') return Object.assign(p, body) && {};
      return asPull(p);
    }
    if ((m = path.match(/^\/issues\/(\d+)\/comments/))) {
      const x = find(m[1]);
      if (method === 'POST') {
        if (state.failNoticeComments > 0 && body.body.includes('handoff:review-failed')) {
          state.failNoticeComments--;
          throw new Error(`POST /issues/${m[1]}/comments -> 502`);
        }
        if (state.failComments > 0) {
          state.failComments--;
          throw new Error(`POST /issues/${m[1]}/comments -> 502`);
        }
        return void x.comments.push(comment(body.body, { slug: 'github-actions' }, 'github-actions[bot]')) ?? {};
      }
      return x.comments;
    }
    if ((m = path.match(/^\/issues\/(\d+)\/labels\/(.+)$/))) {
      const x = find(m[1]);
      const name = decodeURIComponent(m[2]);
      if (!x.labels.includes(name)) return null; // GitHub answers 404 for a label that is not there
      x.labels = x.labels.filter((l) => l !== name);
      return {};
    }
    if ((m = path.match(/^\/issues\/(\d+)\/labels$/))) {
      const x = find(m[1]);
      if (state.failLabels > 0) {
        state.failLabels--;
        throw new Error(`POST /issues/${m[1]}/labels -> 502`);
      }
      x.labels.push(...body.labels);
      x.events = [...(x.events ?? []), ...body.labels.map((name) => ({ event: 'labeled', label: { name }, actor: { login: 'github-actions[bot]' }, created_at: tick() }))];
      return {};
    }
    if ((m = path.match(/^\/issues\/(\d+)\/events/))) return find(m[1]).events ?? [];
    if ((m = path.match(/^\/issues\/(\d+)$/))) {
      const x = find(m[1]);
      if (!x) return null;
      if (method === 'PATCH') return Object.assign(x, body) && {};
      return x.files ? { ...asIssue(x), pull_request: { merged_at: x.merged ? 'now' : null } } : asIssue(x);
    }
    throw new Error(`unhandled ${method} ${path}`);
  };
  const call = async (method, path, body) => {
    const data = handle(method, path, body);
    return data === null ? { ok: false, status: 404, data: null } : { ok: true, status: 200, data };
  };
  const gh = {
    call,
    get: (path) => call('GET', path),
    must: async (method, path, body) => {
      const data = handle(method, path, body);
      if (data === null) throw new Error(`404 ${path}`);
      return data;
    },
    list: async (path) => {
      const data = handle('GET', path);
      return Array.isArray(data) ? data : (data.check_runs ?? data.workflow_runs ?? data.jobs);
    },
    wake: async (wakePr, line) => {
      if (state.failWakes > 0) {
        state.failWakes--;
        throw new Error('POST /issues/1/comments -> 502');
      }
      state.wakes.push(`${wakePr}: ${line}`);
    },
  };
  return { gh, state, find };
}

const approveBy = (app, sha) => comment(`REVIEW: APPROVE\n\n対象: \`${sha.slice(0, 7)}\``, app);
const pull = (number, extra = {}) => ({
  number, state: 'open', draft: false, merged: false, mergeable: true, body: 'Closes #1000', labels: ['role:pm'],
  sha: `${number}`.repeat(8).slice(0, 8), head: `feat/${number}`, base: 'main', files: ['src/lib.rs'], comments: [], ...extra,
});
const approved = (number, extra = {}) => {
  const p = pull(number, extra);
  p.comments.push(approveBy(viaChatgpt, p.sha));
  return p;
};
const issue = (number, body, labels = ['backlog'], state = 'open', extra = {}) => ({ number, state, title: `Issue ${number}`, body, labels, comments: [], ...extra });
const sweep = (world, extra = {}) => run({ gh: world.gh, repo: REPO, wakePr: WAKE_PR, log: () => {}, sleep: async () => {}, ...extra });

// Exercise the real HTTP client against the sweep's existing in-memory API.
// This adapter never makes a network request or changes the merge fixtures.
function httpGitHub(world, intercept = async (_url, _options, next) => next(), options = {}) {
  const requests = [];
  const fetchImpl = async (url, request) => {
    assert.ok(request.signal instanceof AbortSignal);
    requests.push({ method: request.method, path: new URL(url).pathname + new URL(url).search });
    const next = async () => {
      const path = url.slice(`https://api.github.com/repos/${REPO}`.length)
        .replace(/[?&]per_page=100&page=\d+$/, '');
      const reply = await world.gh.call(request.method, path, request.body ? JSON.parse(request.body) : undefined);
      let data = reply.data;
      const page = new URL(url).searchParams.get('page');
      if (request.method === 'GET' && page) {
        const key = Array.isArray(data) ? null : ['check_runs', 'workflow_runs', 'jobs']
          .find((name) => Array.isArray(data?.[name]));
        if (key || Array.isArray(data)) {
          const items = key ? data[key] : data;
          const start = (Number(page) - 1) * 100;
          data = key ? { ...data, [key]: items.slice(start, start + 100) } : items.slice(start, start + 100);
        }
      }
      return new Response(JSON.stringify(data), { status: reply.status });
    };
    return intercept(url, request, next);
  };
  const gh = createClient({ repo: REPO, token: 'synthetic-job-secret', fetchImpl,
    sleep: async () => {}, log: () => {}, ...options });
  return { ...world, requests, gh: { ...gh, wake: world.gh.wake } };
}
const retryingSweep = (world, extra = {}) => runWithRetries({ gh: world.gh, repo: REPO,
  wakePr: WAKE_PR, log: () => {}, sleep: async () => {}, ...extra });

const quotaReply = (status = 403) => new Response('{"message":"API rate limit exceeded for installation"}', {
  status, headers: { 'x-ratelimit-remaining': '0', 'x-ratelimit-reset': '1800000000' },
});

test('primary quota responses stop one physical request before reading any JSON, HTML or failed body', async () => {
  for (const [status, body] of [[403, '{"message":"quota"}'], [429, '<html>quota</html>'], [403, null]]) {
    let fetches = 0;
    let bodyReads = 0;
    const sleeps = [];
    const logs = [];
    const gh = createClient({ repo: REPO, token: 'synthetic-secret', log: (line) => logs.push(line),
      sleep: async (ms) => sleeps.push(ms), fetchImpl: async () => {
        fetches++;
        return { status, headers: new Headers({ 'x-ratelimit-remaining': '0',
          'x-ratelimit-reset': '1800000000', 'retry-after': '60' }),
        text: async () => { bodyReads++; if (body === null) throw new Error('private body failure'); return body; } };
      } });
    const result = await runWithRetries({ gh, repo: REPO, wakePr: WAKE_PR,
      log: (line) => logs.push(line), sleep: async (ms) => sleeps.push(ms) });
    assert.deepEqual(result, { status: 'deferred', reason: 'rate-limit', kind: 'primary',
      resetAt: 1800000000, retryAfter: 60 });
    assert.equal(fetches, 1);
    assert.equal(bodyReads, 0);
    assert.deepEqual(sleeps, [], 'neither HTTP nor full-sweep retries spend exhausted quota');
    const limited = gh.rateLimit();
    assert.equal(limited.rateLimited, true);
    assert.equal(limited.retryable, false);
    for (const operation of [() => gh.get('/later'), () => gh.must('POST', '/later', {}),
      () => gh.list('/later'), () => gh.wake(WAKE_PR, 'WAKE role:review #12')]) {
      await assert.rejects(async () => operation(), (error) => error === limited);
    }
    assert.equal(fetches, 1, 'a caught quota signal cannot start a later HTTP request or wake');
    assert.deepEqual(gh.requestCounts(), { total: 1, byMethod: { GET: 1 } });
    const copy = gh.requestCounts();
    copy.total = 99; copy.byMethod.GET = 99;
    assert.deepEqual(gh.requestCounts(), { total: 1, byMethod: { GET: 1 } });
    assert.ok(!logs.join('\n').includes('synthetic-secret'));
    assert.ok(!logs.join('\n').includes('private body failure'));
    assert.match(logs.at(-1), /^Handoff API requests: \{"total":1,"byMethod":\{"GET":1\}\}$/);
  }
});

test('secondary limits defer without retries, including Retry-After before an unreadable body', async () => {
  for (const variant of ['retry-after', 'html429', 'secondary-message']) {
    let calls = 0;
    let reads = 0;
    const sleeps = [];
    const gh = createClient({ repo: REPO, token: 'synthetic', sleep: async (ms) => sleeps.push(ms),
      fetchImpl: async () => {
        calls++;
        if (variant === 'retry-after') return { status: 403, headers: new Headers({ 'retry-after': '15' }),
          text: async () => { reads++; throw new Error('must not read the rate-limited body'); } };
        return new Response(variant === 'html429' ? '<html>temporary limit</html>'
          : '{"message":"You have exceeded a secondary rate limit"}', { status: variant === 'html429' ? 429 : 403 });
      } });
    const result = await retryingSweep({ gh }, { sleep: async (ms) => sleeps.push(ms) });
    assert.equal(result.status, 'deferred');
    assert.equal(result.kind, 'secondary');
    assert.equal(result.retryAfter, variant === 'retry-after' ? 15 : undefined);
    assert.equal(calls, 1);
    assert.equal(reads, 0);
    assert.deepEqual(sleeps, []);
  }
});

test('headerless primary quota messages in JSON or HTML defer without retaining their response body', async () => {
  for (const body of ['{"message":"API rate limit exceeded for installation"}',
    '<html>API rate limit exceeded for installation synthetic-private-marker</html>']) {
    let calls = 0;
    const sleeps = [];
    const logs = [];
    const gh = createClient({ repo: REPO, token: 'synthetic', sleep: async (ms) => sleeps.push(ms),
      fetchImpl: async () => { calls++; return new Response(body, { status: 403 }); } });
    const result = await retryingSweep({ gh }, { sleep: async (ms) => sleeps.push(ms), log: (line) => logs.push(line) });
    assert.equal(result.kind, 'primary');
    assert.equal(result.status, 'deferred');
    assert.equal(calls, 1);
    assert.deepEqual(sleeps, []);
    assert.ok(!logs.join('\n').includes('synthetic-private-marker'));
    assert.ok(!JSON.stringify(gh.rateLimit()).includes('synthetic-private-marker'));
  }
});

test('the executable shares preflight quota and physical-request counters with the sweep client', () => {
  const directory = mkdtempSync(join(tmpdir(), 'handoff-quota-cli-'));
  const preload = join(directory, 'synthetic fetch.mjs');
  const recorded = join(directory, 'requests.json');
  const key = 'synthetic-cli-token';
  try {
    writeFileSync(preload, `
import { writeFileSync } from 'node:fs';
const requests = [];
globalThis.fetch = async (url, options) => {
  requests.push({ method: options.method, path: new URL(url).pathname });
  writeFileSync(${JSON.stringify(recorded)}, JSON.stringify(requests));
  if (requests.length !== 1) throw new Error('quota must stop all subsequent requests');
  return { status: 403, headers: new Headers({ 'x-ratelimit-remaining': '0' }),
    text: async () => { throw new Error('quota body must remain unread'); } };
};
`);
    const cli = new URL('./handoff.mjs', import.meta.url);
    const result = spawnSync(process.execPath, ['--import', pathToFileURL(preload).href, fileURLToPath(cli)], {
      encoding: 'utf8', timeout: 10_000,
      env: { ...process.env, NODE_OPTIONS: '', GITHUB_TOKEN: key, REPO, WAKE_PR: '1', EVENTS_URL: '',
        SOURCE_RUN_ID: '101', SOURCE_RUN_ATTEMPT: '1', SOURCE_SHA: 'a'.repeat(40) },
    });
    assert.equal(result.error, undefined);
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(JSON.parse(readFileSync(recorded, 'utf8')), [
      { method: 'GET', path: `/repos/${REPO}/actions/runs/101` },
    ]);
    assert.match(result.stdout, /Handoff sweep deferred: GitHub API primary rate limit/);
    assert.match(result.stdout, /Handoff API requests: \{"total":1,"byMethod":\{"GET":1\}\}/);
    assert.ok(!`${result.stdout}${result.stderr}`.includes(key));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test('ordinary permission 403 and invalid Retry-After remain failures rather than successful deferrals', async () => {
  for (const retryAfter of [null, 'not-seconds', '-1']) {
    let calls = 0;
    const gh = createClient({ repo: REPO, token: 'synthetic', fetchImpl: async () => {
      calls++;
      return new Response('{"message":"Resource not accessible by integration"}', { status: 403,
        headers: retryAfter === null ? {} : { 'retry-after': retryAfter } });
    } });
    const delays = [];
    await assert.rejects(retryingSweep({ gh }, { sleep: async (ms) => delays.push(ms) }), /cannot read PAUSED state \(403\)/);
    assert.equal(gh.rateLimit(), null);
    assert.equal(calls, 3);
    assert.deepEqual(delays, [10_000, 30_000]);
  }
});

test('rate exhaustion swallowed by optional read, write, merge or cleanup paths cannot continue or report success', async () => {
  const cases = [
    ['main-health', (path, request) => path === '/commits/main' && request.method === 'GET'],
    ['PR-checks', (path, request, world) => path === '/actions/workflows/ci.yml/runs'
      && new URL(request.url).searchParams.get('head_sha') === world.find(91).sha],
    ['completion-comment', (path, request) => path === '/issues/91/comments' && request.method === 'POST'
      && JSON.parse(request.body).body.includes('handoff:review-ready')],
    ['merge', (path, request) => path === '/pulls/91/merge' && request.method === 'PUT'],
    ['build-dispatch', (path, request) => path === '/actions/workflows/build.yml/dispatches' && request.method === 'POST'],
    ['cleanup', (path, request, world) => path === '/pulls/91' && request.method === 'GET' && world.find(91).merged],
  ];
  for (const [name, matches] of cases) {
    const p = name === 'completion-comment' ? pull(91, { labels: ['role:review'] })
      : approved(91, { labels: [], sha: '9'.repeat(40) });
    const world = fakeGitHub({ pulls: [p], issues: [issue(1000, 'completion target', [])] });
    let atLimit = 0;
    const sleeps = [];
    const http = httpGitHub(world, async (url, request, next) => {
      const path = new URL(url).pathname.slice(`/repos/${REPO}`.length);
      if (matches(path, { ...request, url }, world)) { atLimit = http.requests.length; return quotaReply(); }
      return next();
    }, { sleep: async (ms) => sleeps.push(ms) });
    const result = await retryingSweep(http, { deleteBranch: async () => assert.fail('rate limit cannot delete a branch'),
      sleep: async (ms) => sleeps.push(ms) });
    assert.ok(atLimit > 0, `the ${name} fixture must reach its intended API boundary`);
    assert.equal(result.status, 'deferred', name);
    assert.equal(result.kind, 'primary', name);
    assert.equal(http.requests.length, atLimit, name);
    assert.equal(http.gh.requestCounts().total, atLimit, name);
    assert.deepEqual(sleeps, [], name);
  }
});

test('a fresh invocation after quota reset completes the merge, Issue close and backlog release once', async () => {
  const world = fakeGitHub({ pulls: [approved(92)], issues: [issue(1000, 'completion target', []),
    issue(1001, '担当: role:impl\n着手の条件: #1000 が閉じている')] });
  const first = httpGitHub(world, async (url, request, next) => request.method === 'PUT' ? quotaReply() : next());
  assert.equal((await retryingSweep(first)).status, 'deferred');
  assert.equal(world.find(92).merged, false);
  assert.equal(world.find(1000).state, 'open');
  const fresh = httpGitHub(world);
  await retryingSweep(fresh);
  await retryingSweep(httpGitHub(world));
  assert.equal(world.find(92).merged, true);
  assert.equal(world.find(1000).state, 'closed');
  assert.deepEqual(world.find(1001).labels, ['role:impl']);
  assert.equal(world.state.calls.filter((call) => call.method === 'PUT').length, 1);
  assert.equal(world.find(1000).comments.length, 1);
  assert.equal(world.state.wakes.length, 1);
});

test('actual HTTP request counters cover full sweeps and pagination without a live GitHub request', async () => {
  for (const [name, pulls, expected] of [
    ['empty', [], { total: 10, byMethod: { GET: 10 } }],
    ['three-WIP', [1, 2, 3].map((n) => pull(100 + n, { body: 'no completion', labels: [] })),
      { total: 22, byMethod: { GET: 22 } }],
    ['three-approved-held', [1, 2, 3].map((n) => approved(110 + n, { body: 'マージの条件: オーナーの了承', labels: [] })),
      { total: 55, byMethod: { GET: 52, POST: 3 } }],
  ]) {
    const http = httpGitHub(fakeGitHub({ pulls }));
    await retryingSweep(http);
    assert.deepEqual(http.gh.requestCounts(), expected, name);
    assert.equal(http.requests.length, expected.total, name);
  }
  // Logical fixture calls alone undercount real pages. The HTTP adapter slices
  // a 1,250-row history just like GitHub; all other collections fit one page.
  const world = fakeGitHub({ issues: Array.from({ length: 1250 }, (_, n) => issue(1000 + n, 'old fixture', [], 'closed')) });
  const http = httpGitHub(world);
  await retryingSweep(http);
  assert.deepEqual(http.gh.requestCounts(), { total: 22, byMethod: { GET: 22 } });
  assert.equal(http.requests.filter(({ path }) => path.includes('/issues?state=all')).length, 13);
  assert.equal(http.requests.length, 22);
});

test('an HTML API reply is retried and the real client completes the merge, close, and backlog sweep', async () => {
  const world = fakeGitHub({ pulls: [approved(12)], issues: [issue(1000, 'complete', []),
    issue(1001, '担当: role:impl\n着手の条件: #1000 が閉じている')] });
  let rejected = 0;
  const delays = [];
  const http = httpGitHub(world, async (url, _request, next) => {
    if (url.includes('/pulls?state=open') && rejected++ === 0) {
      return new Response('<!DOCTYPE html><title>temporary outage</title>', { status: 200 });
    }
    return next();
  }, { sleep: async (ms) => delays.push(ms) });
  await retryingSweep(http);
  assert.deepEqual(delays, [1000]);
  assert.equal(world.find(12).merged, true);
  assert.equal(world.find(1000).state, 'closed');
  assert.deepEqual(world.find(1001).labels, ['role:impl']);
  assert.equal(world.state.calls.filter((c) => c.method === 'PUT').length, 1);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #1001']);
});

test('GET retries network, body-read, 5xx JSON, 5xx HTML, malformed and empty JSON with bounded delays', async () => {
  for (const failure of ['network', 'body', 'server-json', 'server-html', 'json', 'empty']) {
    const delays = [];
    let calls = 0;
    const gh = createClient({ repo: REPO, token: 'synthetic-job-secret', log: () => {},
      sleep: async (ms) => delays.push(ms), fetchImpl: async (_url, request) => {
        assert.ok(request.signal instanceof AbortSignal);
        if (++calls === 3) return new Response('{"done":true}');
        if (failure === 'network') throw new Error('private request authorization and token');
        if (failure === 'body') return { status: 200, text: async () => { throw new Error('private body'); } };
        if (failure === 'empty') return new Response('');
        if (failure === 'server-json') return new Response('{"message":"unavailable"}', { status: 502 });
        return new Response('<!DOCTYPE html>unavailable', { status: failure === 'json' ? 200 : 503 });
      } });
    assert.deepEqual(await gh.must('GET', '/pulls'), { done: true });
    assert.equal(calls, 3, failure);
    assert.deepEqual(delays, [1000, 2000], failure);
  }
});

test('exhausted API reads preserve status and safe body prefix but never credentials or raw transport errors', async () => {
  const tokens = ['synthetic-job-secret', 'synthetic-wake-secret', 'synthetic-request-secret'];
  const logs = [];
  const delays = [];
  let calls = 0;
  const gh = createClient({ repo: REPO, token: tokens[0], wakeToken: tokens[1],
    events: { idTokenRequestToken: tokens[2] }, log: (line) => logs.push(line),
    sleep: async (ms) => delays.push(ms), fetchImpl: async () => {
      calls++;
      return new Response(`<!DOCTYPE html> outage ${tokens.join(' ')}\nAuthorization: Bearer reflected-credential\n{"access_token":"unknown-secret"}`, { status: 503 });
    } });
  let message;
  await assert.rejects(gh.must('GET', '/pulls'), (error) => {
    assert.equal(error.status, 503);
    assert.equal(error.cause, undefined);
    message = error.message;
    return true;
  });
  assert.equal(calls, 3);
  assert.deepEqual(delays, [1000, 2000]);
  assert.match(message, /GET \/pulls -> 503.*<!DOCTYPE html> outage/);
  for (const token of [...tokens, 'reflected-credential', 'unknown-secret', 'Authorization:']) {
    assert.equal([message, ...logs].some((line) => line.includes(token)), false, token);
  }
  const network = createClient({ repo: REPO, token: tokens[0], log: () => {}, sleep: async () => {},
    fetchImpl: async () => { throw Object.assign(new Error(tokens.join(' ')), { cause: tokens }); } });
  await assert.rejects(network.must('GET', '/pulls'), /GET \/pulls -> network transport unavailable/);
});

test('ordinary 4xx and empty 204 retain their semantics and mutations are never blindly replayed', async () => {
  for (const status of [403, 404, 204]) {
    let calls = 0;
    const gh = createClient({ repo: REPO, token: 'synthetic-job-secret',
      sleep: async () => assert.fail('no retry for a valid non-5xx response'),
      fetchImpl: async () => { calls++; return new Response(status === 204 ? null : '{"message":"not found"}', { status }); } });
    const reply = await gh.get('/missing');
    assert.equal(reply.status, status);
    assert.equal(reply.ok, status === 204);
    if (status === 204) assert.equal(reply.data, null);
    assert.equal(calls, 1);
  }
  let posts = 0;
  const gh = createClient({ repo: REPO, token: 'synthetic-job-secret',
    sleep: async () => assert.fail('ambiguous writes require a fresh sweep'),
    fetchImpl: async () => { posts++; return new Response('<html>unavailable</html>', { status: 502 }); } });
  await assert.rejects(gh.must('POST', '/issues/12/comments', { body: 'hello' }), /POST.*502.*invalid JSON/);
  assert.equal(posts, 1);
});

test('a full sweep retries immediately after exhausted API attempts and stops after its third failure', async () => {
  const world = fakeGitHub();
  let calls = 0;
  const apiDelays = [];
  const sweepDelays = [];
  const logs = [];
  const http = httpGitHub(world, async () => {
    calls++;
    return new Response('<!DOCTYPE html> outage', { status: 502 });
  }, { sleep: async (ms) => apiDelays.push(ms) });
  await assert.rejects(retryingSweep(http, { sleep: async (ms) => sweepDelays.push(ms),
    log: (line) => logs.push(line) }), /GET \/contents\/docs\/project\/PAUSED -> 502.*<!DOCTYPE/);
  assert.equal(calls, 9);
  assert.deepEqual(apiDelays, [1000, 2000, 1000, 2000, 1000, 2000]);
  assert.deepEqual(sweepDelays, [10_000, 30_000]);
  assert.ok(logs.some((line) => /attempt 3\/3 failed; no retries remain/.test(line)));
  assert.equal(world.state.calls.length, 0);
});

test('a stale preflight hint still reconciles the current repository without bypassing any merge gate', async () => {
  const world = fakeGitHub({ pulls: [approved(12)], issues: [issue(1000, 'completed source', []),
    issue(1001, '担当: role:impl\n着手の条件: #1000 が閉じている')] });
  let preflights = 0;
  const delays = [];
  await retryingSweep(world, { beforeSweep: async () => {
    if (++preflights === 1) throw new Error('Main-check follow-up API unavailable');
    return false; // The freshly read source became stale.
  }, sleep: async (ms) => delays.push(ms) });
  assert.equal(preflights, 2);
  assert.deepEqual(delays, [10_000]);
  assert.ok(world.state.calls.length > 0);
  assert.equal(world.find(12).merged, true);
  assert.equal(world.find(1000).state, 'closed');
  assert.deepEqual(world.find(1001).labels, ['role:impl']);
  assert.equal(world.state.wakes.length, 1);
  const pending = fakeGitHub({ pulls: [approved(13, { ci: 'pending' })] });
  await retryingSweep(pending, { beforeSweep: async () => false });
  assert.equal(pending.find(13).merged, false, 'an ignored hint is never a green required check');
});

test('a lost merge response is reconciled by a fresh sweep without merging twice', async () => {
  const world = fakeGitHub({ pulls: [approved(12)], issues: [issue(1000, 'complete', [])] });
  let lost = false;
  const delays = [];
  const http = httpGitHub(world, async (url, request, next) => {
    const result = await next();
    if (request.method === 'PUT' && url.endsWith('/pulls/12/merge') && !lost) {
      lost = true;
      return new Response('<!DOCTYPE html> gateway lost response', { status: 502 });
    }
    return result;
  });
  await retryingSweep(http, { sleep: async (ms) => delays.push(ms) });
  assert.equal(lost, true);
  assert.deepEqual(delays, [10_000]);
  assert.equal(world.find(12).merged, true);
  assert.equal(world.find(1000).state, 'closed');
  assert.equal(world.state.calls.filter((c) => c.method === 'PUT').length, 1);
  assert.deepEqual(world.state.wakes, []);
});

test('a lost completion-comment response is read back before another POST or wake', async () => {
  for (const kind of ['review-ready', 'conflict']) {
    const p = kind === 'review-ready' ? pull(12, { labels: ['role:review'] }) : approved(12, { mergeable: false });
    const world = fakeGitHub({ pulls: [p] });
    let lost = false;
    const http = httpGitHub(world, async (_url, request, next) => {
      const result = await next();
      if (request.method === 'POST' && request.body?.includes(`handoff:${kind}`) && !lost) {
        lost = true;
        return new Response('<!DOCTYPE html> lost comment response', { status: 502 });
      }
      return result;
    });
    await retryingSweep(http);
    assert.equal(lost, true, kind);
    assert.equal(p.comments.filter((c) => c.body.includes(`handoff:${kind}`)).length, 1, kind);
    assert.equal(world.state.wakes.length, 1, kind);
  }
});

test('confirmed notification receipts prevent a repeat after completion-comment retries are exhausted', async () => {
  const p = pull(12, { labels: ['role:review'] });
  const world = fakeGitHub({ pulls: [p] });
  let refused = 0;
  const delays = [];
  const http = httpGitHub(world, async (_url, request, next) => {
    if (request.method === 'POST' && request.body?.includes('handoff:review-ready') && refused++ < 3) {
      return new Response('{"message":"temporarily unavailable"}', { status: 503 });
    }
    return next();
  });
  await retryingSweep(http, { sleep: async (ms) => delays.push(ms) });
  assert.deepEqual(delays, [1000, 2000, 10_000]);
  assert.equal(refused, 4);
  assert.equal(world.state.wakes.length, 1);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-ready')).length, 1);
});

test('notification receipts never suppress a new head or a new explicit resume request in a retry', async () => {
  for (const change of ['head', 'resume']) {
    const p = pull(12, { labels: [change === 'head' ? 'role:review' : 'role:impl'], sha: 'a'.repeat(40) });
    if (change === 'resume') p.comments.push(comment(`再開依頼: role:impl ${p.sha}`));
    const world = fakeGitHub({ pulls: [p] });
    let failures = 0;
    let attempts = 0;
    const http = httpGitHub(world, async (_url, request, next) => {
      const completion = request.body?.includes(change === 'head' ? 'handoff:review-ready' : 'handoff:author-resume');
      if (request.method === 'POST' && completion && failures++ < 3) {
        return new Response('{"message":"temporarily unavailable"}', { status: 503 });
      }
      return next();
    });
    await retryingSweep(http, { beforeSweep: async () => {
      if (++attempts === 2) {
        if (change === 'head') p.sha = 'b'.repeat(40);
        else p.comments.push(comment(`再開依頼: role:impl ${p.sha}`));
      }
      return true;
    } });
    assert.equal(attempts, 2, change);
    assert.equal(world.state.wakes.length, 2, change);
    assert.equal(p.merged, false, change);
  }
});

test('a fresh sweep still enforces a new hold, stale approval, or PAUSED after a transient failure', async () => {
  for (const change of ['hold', 'head', 'pause']) {
    const p = approved(12);
    const world = fakeGitHub({ pulls: [p] });
    let failures = 0;
    let attempts = 0;
    const http = httpGitHub(world, async (url, request, next) => {
      if (url.endsWith('/contents/docs/project/PAUSED')) {
        if (failures++ < 3) return new Response('<html>outage</html>', { status: 502 });
        if (change === 'pause') return new Response('{}');
      }
      return next();
    });
    await retryingSweep(http, { beforeSweep: async () => {
      if (++attempts === 2) {
        if (change === 'hold') p.body += '\nマージの条件: オーナーの確認';
        if (change === 'head') p.sha = 'b'.repeat(40);
      }
      return true;
    } });
    assert.equal(attempts, 2, change);
    assert.equal(p.merged, false, change);
    assert.equal(world.state.calls.some((c) => c.method === 'PUT'), false, change);
  }
});

test('OIDC and notification failures never leak request, GitHub, wake, or issued tokens', async () => {
  const tokens = ['synthetic-job-secret', 'synthetic-wake-secret', 'synthetic-request-secret', 'synthetic-issued-secret'];
  for (const failure of ['network', 'oidc-json', 'notify']) {
    const gh = createClient({ repo: REPO, token: tokens[0], wakeToken: tokens[1],
      events: { url: 'https://events.example', idTokenUrl: 'https://oidc.example?x=1',
        idTokenRequestToken: tokens[2] }, fetchImpl: async (url) => {
        if (failure === 'network') throw new Error(`Authorization: Bearer ${tokens.join(' ')}`);
        if (new URL(url).origin === 'https://oidc.example') return { ok: true, status: 200, json: async () => {
          if (failure === 'oidc-json') throw new Error(tokens.join(' '));
          return { value: tokens[3] };
        } };
        return new Response(`temporary failure ${tokens.join(' ')}\nAuthorization: Bearer reflected-credential`, { status: 503 });
      } });
    await assert.rejects(gh.wake(1, 'WAKE role:review #12'), (error) => {
      assert.match(error.message, /(?:OIDC token|POST \/notify) -> (?:network|200|503)/);
      assert.equal(error.cause, undefined);
      for (const token of [...tokens, 'reflected-credential', 'Authorization:']) assert.equal(error.message.includes(token), false, `${failure}: ${token}`);
      return true;
    });
  }
});
const previouslyReady = (p) => {
  p.comments.push(comment(`<!-- handoff:review-ready ${p.sha} initial -->`, { slug: 'github-actions' }, 'github-actions[bot]'));
  return p;
};

const DOCS_REPO = 'Rytaryu/OpenUT';
const DOCS_USER = { login: 'openut-docs[bot]', type: 'Bot', id: 363834118 };
const docsApproval = (sha, app = viaChatgpt, login = 'Rytaryu') =>
  comment(`REVIEW: APPROVE\n\n対象: \`${sha}\``, app, login);
function republishDocs(pr) {
  pr.labels = [...pr.labels.filter((label) => !label.startsWith('role:') && label !== 'waiting'), 'waiting'];
  const at = tick();
  pr.events = [...(pr.events ?? []), { id: Date.parse(at), event: 'labeled', label: { name: 'waiting' },
    actor: { ...DOCS_USER }, created_at: at }];
  return pr;
}
function docsPull(number, extra = {}) {
  const pr = pull(number, { user: { ...DOCS_USER }, sha: 'a'.repeat(40), baseSha: 'b'.repeat(40),
    files: ['README.md', 'docs/guide/use.md'], labels: ['documentation', 'calibration'],
    body: '担当: ドキュメント担当 (Gemini 4 Hydrogen)', ...extra });
  if (!Object.hasOwn(extra, 'events')) republishDocs(pr);
  return pr;
}
const docsWorld = (options) => fakeGitHub({ repo: DOCS_REPO, ...options });
const docsSweep = (world, extra = {}) => sweep(world, { repo: DOCS_REPO, ...extra });

test('a genuine docs publication waits for all checks and notifies review once without a publisher review label', async () => {
  const pr = docsPull(900, { ci: 'pending', files: [
    { filename: 'docs/guide/new.md', previous_filename: 'docs/guide/old.md', status: 'renamed' }, 'README.md',
  ] });
  const world = docsWorld({ pulls: [pr] });
  await docsSweep(world);
  await docsSweep(world);
  assert.deepEqual(pr.labels, ['documentation', 'calibration', 'waiting']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(pr.merged, false);
  assert.equal(pr.comments.some((c) => c.body.includes('handoff:review-ready')), false);
  pr.ci = 'success';
  await docsSweep(world);
  await docsSweep(world);
  assert.deepEqual(pr.labels, ['documentation', 'calibration', 'role:review']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #900']);
  assert.equal(pr.comments.filter((c) => c.body.includes(`handoff:review-ready ${pr.sha}`)).length, 1);
  assert.equal(pr.comments.some((c) => c.body.includes('handoff:author-role role:docs')), true);
  assert.equal(pr.merged, false);
});

test('docs trust rejects impersonation, forks and every out-of-scope changed or previous path before mutation', async () => {
  for (const change of [
    (p) => { p.user = { login: DOCS_USER.login }; },
    (p) => { p.user.id++; },
    (p) => { p.user.id = String(DOCS_USER.id); },
    (p) => { p.user.type = 'User'; },
    (p) => { p.user.login = 'other-docs[bot]'; },
    (p) => { p.headRepo = 'stranger/OpenUT'; },
    (p) => { p.baseRepo = 'Rytaryu/another-repo'; },
    (p) => { p.files.push('.github/workflows/handoff.yml'); },
    (p) => { p.files = [{ filename: 'docs/guide/moved.md', previous_filename: 'src/lib.rs', status: 'renamed' }]; },
    (p) => { p.files = [{ filename: 'src/lib.rs', previous_filename: 'docs/guide/moved.md', status: 'renamed' }]; },
  ]) {
    const pr = docsPull(901);
    change(pr);
    pr.comments.push(docsApproval(pr.sha));
    const world = docsWorld({ pulls: [pr] });
    await docsSweep(world);
    assert.deepEqual(world.state.wakes, []);
    assert.equal(pr.comments.length, 1);
    assert.equal(pr.merged, false);
    assert.equal(world.state.calls.some((c) => c.method !== 'GET'
      && (c.path.startsWith('/issues/901/') || c.path === '/pulls/901/merge')), false);
  }
});

test('green docs WIP needs a waiting event from the exact docs bot and cannot retake another role', async () => {
  for (const change of [
    (p) => { p.events = []; },
    (p) => { p.events[0].actor = { login: DOCS_USER.login }; },
    (p) => { p.events[0].actor.id++; },
    (p) => { p.events[0].actor.type = 'User'; },
    (p) => { p.labels.push('role:docs'); },
    (p) => { p.labels.push('role:pm'); },
  ]) {
    const pr = docsPull(902);
    change(pr);
    const labels = [...pr.labels];
    const world = docsWorld({ pulls: [pr] });
    await docsSweep(world);
    await docsSweep(world);
    assert.deepEqual(world.state.wakes, []);
    assert.deepEqual(pr.labels, labels);
    assert.equal(pr.comments.some((c) => c.body.includes('handoff:review-ready')), false);
  }
});

test('unavailable docs check evidence never becomes a success or a review notification', async () => {
  for (const mode of ['cancelled', 'none', 'unreadable']) {
    const pr = docsPull(903, { ci: mode === 'unreadable' ? 'success' : mode });
    const world = docsWorld({ pulls: [pr] });
    if (mode === 'unreadable') {
      const list = world.gh.list;
      world.gh.list = (path) => {
        if (path.startsWith('/code-scanning/')) throw new Error('synthetic-private-api-detail');
        return list(path);
      };
    }
    const logs = [];
    await docsSweep(world, { log: (line) => logs.push(line) });
    assert.deepEqual(world.state.wakes, [], mode);
    assert.equal(pr.labels.includes('role:review'), false, mode);
    assert.equal(pr.comments.some((c) => c.body.includes('handoff:review-ready')), false, mode);
    assert.doesNotMatch(JSON.stringify(pr.comments) + logs.join('\n'), /synthetic-private-api-detail/);
  }
});

test('a docs check failure routes implementation work to the PM and does not automatically review later green WIP', async () => {
  const pr = docsPull(904, { ci: 'failure' });
  const world = docsWorld({ pulls: [pr] });
  await docsSweep(world);
  await docsSweep(world);
  assert.deepEqual(pr.labels, ['documentation', 'calibration', 'role:pm']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(pr.comments.some((c) => c.body.includes('handoff:review-blocked')), false);
  assert.equal(pr.comments.filter((c) => c.body.includes('handoff:review-failed')).length, 1);
  const notices = pr.comments.length;
  pr.ci = 'success';
  pr.sha = 'd'.repeat(40);
  await docsSweep(world);
  assert.deepEqual(pr.labels, ['documentation', 'calibration', 'role:pm']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(pr.comments.length, notices);
  republishDocs(pr);
  await docsSweep(world);
  await docsSweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #904']);
  assert.deepEqual(pr.labels, ['documentation', 'calibration', 'role:review']);
});

for (const priorReview of [false, true]) {
  test(`a same-head conflicted docs republication returns to the PM once per publication (${priorReview ? 'after review' : 'without review'})`, async () => {
    const comments = priorReview
      ? [comment('REVIEW: REQUEST_CHANGES\n対象: ' + 'a'.repeat(40), viaChatgpt, 'Rytaryu')]
      : [];
    const pr = docsPull(priorReview ? 913 : 912, { mergeable: false, comments });
    const world = docsWorld({ pulls: [pr] });
    const pmAssignments = () => (pr.events ?? []).filter((event) => event.event === 'labeled'
      && event.label.name === 'role:pm' && event.actor.login === 'github-actions[bot]');
    const conflictNotices = () => pr.comments.filter((entry) => /handoff:(?:review-)?conflict /.test(entry.body));
    await docsSweep(world);
    await docsSweep(world);
    assert.deepEqual(pr.labels, ['documentation', 'calibration', 'role:pm']);
    assert.equal(pmAssignments().length, 1);
    assert.equal(conflictNotices().length, 1);
    const firstReturn = pmAssignments()[0].created_at;

    // A fresh publish does not change this still-conflicted head. Its old PM
    // event and old conflict marker cannot discharge the new hand-off.
    republishDocs(pr);
    const publishedAt = pr.events.at(-1).created_at;
    assert.ok(Date.parse(publishedAt) > Date.parse(firstReturn));
    await docsSweep(world);
    await docsSweep(world);
    assert.deepEqual(pr.labels, ['documentation', 'calibration', 'role:pm']);
    assert.equal(pmAssignments().length, 2);
    assert.ok(Date.parse(pmAssignments().at(-1).created_at) > Date.parse(publishedAt));
    assert.equal(conflictNotices().length, 2);
    assert.deepEqual(world.state.wakes, []);
    assert.equal(pr.merged, false);
  });
}

test('a same-head docs answer after REQUEST_CHANGES starts one new review only after republishing', async () => {
  const pr = docsPull(905);
  const world = docsWorld({ pulls: [pr] });
  await docsSweep(world);
  pr.comments.push(comment(`REVIEW: REQUEST_CHANGES\n対象: ${pr.sha}`, viaChatgpt, 'Rytaryu'));
  // A stale waiting label/event from before this review is not a new answer.
  pr.labels = ['documentation', 'calibration', 'waiting'];
  await docsSweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #905']);
  pr.labels = ['documentation', 'calibration', 'role:docs'];
  await docsSweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #905']);
  republishDocs(pr);
  await docsSweep(world);
  await docsSweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #905', '1: WAKE role:review #905']);
  assert.equal(pr.comments.filter((c) => c.body.includes(`handoff:review-ready ${pr.sha}`)).length, 2);
  assert.equal(pr.merged, false);
});

test('docs PRs still require independent approval of the latest SHA and every ordinary merge gate', async () => {
  const pr = docsPull(906);
  const world = docsWorld({ pulls: [pr] });
  await docsSweep(world);
  pr.comments.push(docsApproval(pr.sha, viaChatgpt, DOCS_USER.login));
  await docsSweep(world);
  assert.equal(pr.merged, false);
  pr.comments.push(docsApproval(pr.sha, viaClaude));
  await docsSweep(world);
  assert.equal(pr.merged, false);
  pr.comments.push(docsApproval('e'.repeat(40)));
  await docsSweep(world);
  assert.equal(pr.merged, false);
  pr.comments.push(docsApproval(pr.sha));
  pr.body += '\nマージの条件: 準備の完了';
  await docsSweep(world);
  assert.equal(pr.merged, false);
  pr.body = '担当: ドキュメント担当 (Gemini 4 Hydrogen)';
  await docsSweep(world);
  assert.equal(pr.merged, true);
  assert.equal(pr.method, 'merge');
  const merges = world.state.calls.filter((c) => c.method === 'PUT' && c.path === '/pulls/906/merge');
  assert.equal(merges.length, 1);
  assert.equal(merges[0].body.sha, pr.sha);

  for (const options of [{ paused: true }, { mainConclusion: 'failure' }]) {
    const blocked = docsPull(907);
    blocked.comments.push(docsApproval(blocked.sha));
    const blockedWorld = docsWorld({ pulls: [blocked], ...options });
    await docsSweep(blockedWorld);
    assert.equal(blocked.merged, false);
    assert.equal(blockedWorld.state.calls.some((c) => c.method === 'PUT' && c.path === '/pulls/907/merge'), false);
  }
});

test('a docs head, identity or scope snapshot changing during reads cannot produce stale writes', async () => {
  for (const stage of ['files', 'checks']) {
    for (const change of [
      (p) => { p.sha = 'd'.repeat(40); p.files.push('src/lib.rs'); },
      (p) => { p.baseSha = 'e'.repeat(40); },
      (p) => { p.user.id++; },
      (p) => { p.headRepo = 'outside/fork'; },
    ]) {
      const pr = docsPull(908);
      const world = docsWorld({ pulls: [pr] });
      const list = world.gh.list;
      const must = world.gh.must;
      let changed = false;
      let snapshotted = false;
      world.gh.must = async (method, path, body) => {
        const value = await must(method, path, body);
        if (method === 'GET' && path === '/pulls/908') snapshotted = true;
        return value;
      };
      world.gh.list = async (path) => {
        const value = await list(path);
        if (!changed && (stage === 'files' ? snapshotted && path === '/pulls/908/files'
          : path.startsWith('/code-scanning/alerts?'))) {
          changed = true;
          change(pr);
        }
        return value;
      };
      await docsSweep(world);
      assert.deepEqual(world.state.wakes, [], stage);
      assert.equal(pr.comments.length, 0, stage);
      assert.equal(pr.labels.includes('role:review'), false, stage);
    }
  }
});

test('a docs changed-file count mismatch stays untrusted even when every returned path is in scope', async () => {
  const pr = docsPull(909, { changedFiles: 3 });
  const world = docsWorld({ pulls: [pr] });
  await docsSweep(world);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(pr.comments.length, 0);
  assert.equal(pr.labels.includes('role:review'), false);
});

test('a docs scope cached before another merge is not reused for a different head in the next pass', async () => {
  const pr = docsPull(910, { ci: 'pending' });
  const other = pull(911, { user: { login: 'Rytaryu' }, body: '', labels: [], comments: [] });
  other.comments.push(docsApproval(other.sha));
  const world = docsWorld({ pulls: [pr, other] });
  const must = world.gh.must;
  world.gh.must = async (method, path, body) => {
    const value = await must(method, path, body);
    if (method === 'PUT' && path === '/pulls/911/merge') {
      pr.sha = 'd'.repeat(40);
      pr.files.push('.github/workflows/handoff.yml');
      pr.ci = 'success';
    }
    return value;
  };
  await docsSweep(world);
  assert.equal(other.merged, true);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(pr.comments.some((c) => c.body.includes('handoff:review-ready')), false);
  assert.equal(pr.labels.includes('role:review'), false);
  assert.equal(pr.merged, false);
});

test('retargeting a merged base never advances outsiders, forks or out-of-scope docs app PRs', async () => {
  for (const change of [
    (p) => { p.user = { login: 'outside', type: 'User', id: 42 }; },
    (p) => { p.headRepo = 'outside/fork'; },
    (p) => { p.files.push('.github/scripts/handoff.mjs'); },
  ]) {
    const lower = docsPull(920, { state: 'closed', merged: true, head: 'docs/base', sha: 'c'.repeat(40) });
    const upper = docsPull(921, { base: 'docs/base', baseSha: lower.sha });
    change(upper);
    const world = docsWorld({ pulls: [lower, upper] });
    await docsSweep(world);
    assert.equal(upper.base, 'docs/base');
    assert.equal(world.state.calls.some((c) => c.method === 'PATCH' && c.path === '/pulls/921'), false);
    assert.deepEqual(world.state.wakes, []);
    assert.equal(upper.merged, false);
  }
});

test('a genuine in-scope docs app PR retargets its merged base with stable identity and scope', async () => {
  const lower = docsPull(922, { state: 'closed', merged: true, head: 'docs/base', sha: 'c'.repeat(40) });
  const upper = docsPull(923, { base: 'docs/base', baseSha: lower.sha });
  const world = docsWorld({ pulls: [lower, upper] });
  await docsSweep(world);
  await docsSweep(world);
  assert.equal(upper.base, 'main');
  const retargets = world.state.calls.filter((c) => c.method === 'PATCH' && c.path === '/pulls/923');
  assert.equal(retargets.length, 1);
  assert.deepEqual(retargets[0].body, { base: 'main' });
  assert.equal(upper.merged, false);
});

test('the original role follows a trusted explicit declaration and survives later edits', () => {
  const pr = { user: { login: OWNER }, body: '## 次の担当へ\n担当: 実装担当 (GPT-6.2 Sol Ultra)' };
  const infrastructure = ['.github/scripts/ci.mjs'];
  assert.equal(originalRole(pr, [], infrastructure, OWNER), 'role:impl');
  const forged = comment('<!-- handoff:author-role role:pm -->', null, 'stranger');
  assert.equal(originalRole(pr, [forged], infrastructure, OWNER), 'role:impl');
  const bot = comment('<!-- handoff:author-role role:impl -->', { slug: 'github-actions' }, 'github-actions[bot]');
  assert.equal(originalRole({ ...pr, body: '担当: PM' }, [forged, bot], infrastructure, OWNER), 'role:impl');
  assert.equal(originalRole({ ...pr, user: { login: 'stranger' } }, [bot], infrastructure, OWNER), null);
  assert.equal(originalRole({ ...pr, body: '担当: role:impl\n担当: 未知の担当' }, [], infrastructure, OWNER), 'role:pm');
});

test('three infrastructure PRs by the implementer stop backlog release, including a persisted author role', async () => {
  const explicit = (number) => pull(number, { files: ['.github/scripts/ci.mjs'], labels: [],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const first = explicit(820);
  const second = explicit(821);
  const persisted = pull(822, { files: ['.github/workflows/ci.yml'], labels: [], body: '担当: PM' });
  persisted.comments.push(comment('<!-- handoff:author-role role:impl -->', { slug: 'github-actions' }, 'github-actions[bot]'));
  const queued = issue(823, '担当: role:impl\n着手の条件: なし');
  const world = fakeGitHub({ pulls: [first, second, persisted], issues: [queued] });
  await sweep(world);
  assert.deepEqual(queued.labels, ['backlog']);
  assert.deepEqual(world.state.wakes, []);
  first.state = 'closed';
  await sweep(world);
  assert.deepEqual(queued.labels, ['role:impl']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #823']);
});

test('a requested review waits without a role, then advances exactly once on the same SHA', async () => {
  const p = pull(800, { ci: 'pending', labels: ['role:review', 'maintenance'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['maintenance']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-pending')).length, 1);
  p.ci = 'success';
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['maintenance', 'role:review']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #800']);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-ready')).length, 1);
  assert.equal(p.merged, false);
});

test('a new commit while checks are pending keeps the review request and only advances the new SHA', async () => {
  const p = pull(801, { ci: 'pending', labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  const old = p.sha;
  p.sha = 'd'.repeat(40);
  await sweep(world);
  assert.deepEqual(p.labels, []);
  p.ci = 'success';
  await sweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #801']);
  assert.equal(p.comments.some((c) => c.body.includes(`handoff:review-ready ${old}`)), false);
  assert.equal(p.comments.some((c) => c.body.includes(`handoff:review-ready ${p.sha}`)), true);
});

test('successful WIP never starts review, and REQUEST_CHANGES cancels a pending request', async () => {
  const wip = pull(802, { labels: ['role:impl'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const pending = pull(803, { ci: 'pending', labels: ['role:review'] });
  const world = fakeGitHub({ pulls: [wip, pending] });
  await sweep(world);
  pending.comments.push(comment('REVIEW: REQUEST_CHANGES\n対象: ' + pending.sha, viaChatgpt));
  pending.labels = ['role:impl'];
  pending.ci = 'success';
  await sweep(world);
  assert.deepEqual(world.state.wakes, []);
  assert.deepEqual(wip.labels, ['role:impl']);
  assert.deepEqual(pending.labels, ['role:impl']);
});

test('an initial failed check stays with the current author run until an explicit successful review request', async () => {
  const p = pull(804, { ci: 'failure', files: ['.github/scripts/release-checksum.mjs'], labels: ['role:review', 'ci'],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['ci']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-blocked')).length, 1);
  assert.equal(p.events?.length ?? 0, 0);
  p.ci = 'success';
  await sweep(world);
  assert.deepEqual(world.state.wakes, []);
  p.labels = ['ci', 'role:review'];
  await sweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #804']);
});

test('a failing work-in-progress does not issue another author event while the same run repairs it', async () => {
  const p = pull(830, { sha: 'a'.repeat(40), ci: 'failure', labels: ['role:impl', 'ci'],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['role:impl', 'ci']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.length, 0);
  assert.equal(world.state.calls.some((c) => c.path.startsWith('/code-scanning/')), false);
  p.sha = 'b'.repeat(40);
  p.ci = 'success';
  await sweep(world);
  assert.deepEqual(world.state.wakes, []);
  p.labels = ['ci', 'role:review'];
  await sweep(world);
  await sweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #830']);
  assert.equal(p.comments.filter((c) => c.body.includes(`handoff:review-ready ${p.sha}`)).length, 1);
  assert.equal(p.events?.filter((e) => e.label.name === 'role:impl').length ?? 0, 0);
});

test('cancelled checks and an interrupted pending sweep are recovered by later full sweeps exactly once', async () => {
  const p = pull(831, { ci: 'cancelled', labels: ['role:review'] });
  const world = fakeGitHub({ pulls: [p] });
  world.state.failComments = 1;
  await assert.rejects(sweep(world), /502/);
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, []);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-pending')).length, 1);
  p.ci = 'success';
  await sweep(world);
  await sweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #831']);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-ready')).length, 1);
});

test('legacy early failure notifications without a successful handoff are not resumed automatically', async () => {
  const p = pull(832, { ci: 'failure', labels: ['role:impl'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  p.comments.push(comment(`<!-- handoff:review-returning ${p.sha} initial -->`, { slug: 'github-actions' }, 'github-actions[bot]'));
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['role:impl']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-blocked')).length, 1);
});

test('an explicit same-head interruption resumes the original author once and retains classifications', async () => {
  const p = pull(833, { sha: 'c'.repeat(40), ci: 'failure', labels: ['maintenance', 'waiting'],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  p.comments.push(comment(`再開依頼: role:impl ${p.sha}\n外部障害のため残作業を引き継ぐ。`, viaChatgpt));
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['maintenance', 'role:impl']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #833']);
  assert.equal(p.events.filter((e) => e.label.name === 'role:impl').length, 1);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:author-resume')).length, 1);
  assert.equal(world.state.calls.some((c) => c.path.startsWith('/code-scanning/')), false);
});

test('an interrupted explicit resume retries a failed transport without repeating its role assignment', async () => {
  const p = pull(834, { sha: 'd'.repeat(40), ci: 'failure', labels: ['ci'],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  p.comments.push(comment(`再開依頼: role:impl ${p.sha}`, viaChatgpt));
  const world = fakeGitHub({ pulls: [p] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['ci', 'role:impl']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #834']);
  assert.equal(p.events.filter((e) => e.label.name === 'role:impl').length, 1);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:author-resume')).length, 1);
});

test('a successful explicit resume is not sent again when its completion comment temporarily fails', async () => {
  const p = pull(835, { sha: 'e'.repeat(40), ci: 'failure', labels: ['ci'],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  p.comments.push(comment(`再開依頼: role:impl ${p.sha}`, viaChatgpt));
  const world = fakeGitHub({ pulls: [p] });
  world.state.failComments = 1;
  await sweep(world);
  await sweep(world);
  await sweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #835']);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:author-resume')).length, 1);
});

test('foreign, stale, wrong-role and abbreviated interruption requests cannot start another run', async () => {
  for (const kind of ['foreign', 'stale', 'wrong role', 'short SHA', 'quote', 'draft']) {
    const p = pull(836, { sha: 'f'.repeat(40), ci: 'failure', labels: ['ci'], draft: kind === 'draft',
      body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
    const sha = kind === 'stale' ? 'e'.repeat(40) : kind === 'short SHA' ? p.sha.slice(0, 7) : p.sha;
    const role = kind === 'wrong role' ? 'role:pm' : 'role:impl';
    p.comments.push(comment(`${kind === 'quote' ? '> ' : ''}再開依頼: ${role} ${sha}`, viaChatgpt,
      kind === 'foreign' ? 'stranger' : OWNER));
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    await sweep(world);
    assert.deepEqual(p.labels, ['ci'], kind);
    assert.deepEqual(world.state.wakes, [], kind);
    assert.equal(p.events?.length ?? 0, 0, kind);
  }
});

test('a resume command below the first comment line never starts another run', async () => {
  const sha = 'f'.repeat(40);
  const command = `再開依頼: role:impl ${sha}`;
  const examples = [
    ['explanation', `以下は書式の例です。\n${command}`],
    ['blank line', `\n${command}`],
    ['fenced example', `\`\`\`text\n${command}\n\`\`\``],
  ];
  for (const [example, body] of examples) {
    const p = pull(836, { sha, ci: 'failure', labels: ['ci'],
      body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
    p.comments.push(comment(body, viaChatgpt));
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    await sweep(world);
    assert.deepEqual(p.labels, ['ci'], example);
    assert.deepEqual(world.state.wakes, [], example);
    assert.equal(p.events?.length ?? 0, 0, example);
  }
});

test('a head moving during an explicit resume lease leaves the old request unnotified', async () => {
  const p = pull(837, { sha: 'a'.repeat(40), labels: ['ci'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  p.comments.push(comment(`再開依頼: role:impl ${p.sha}`, viaChatgpt));
  const world = fakeGitHub({ pulls: [p] });
  const must = world.gh.must;
  let reads = 0;
  world.gh.must = async (method, path, body) => {
    if (method === 'GET' && path === `/pulls/${p.number}` && ++reads === 2) p.sha = 'b'.repeat(40);
    return must(method, path, body);
  };
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['ci']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:author-resume')).length, 0);
});

test('a known conflict returns before waiting for a merge-ref CodeQL scan that cannot run', async () => {
  const p = pull(816, { mergeable: false, ci: 'pending', files: ['.github/scripts/ci.mjs'], labels: ['role:review'],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  const list = world.gh.list;
  world.gh.list = (path) => { assert.ok(!path.startsWith('/code-scanning/')); return list(path); };
  await sweep(world);
  assert.deepEqual(p.labels, ['role:impl']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #816']);
});

test('#782 alerts block the initial author run despite successful ordinary CI without waking another run', async () => {
  const p = pull(805, { files: ['.github/scripts/release-checksum.test.mjs'], labels: ['role:review'],
    body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  const list = world.gh.list;
  world.gh.list = (path) => path.startsWith('/code-scanning/alerts?') ? [{}, {}, {}, {}] : list(path);
  await sweep(world);
  assert.deepEqual(p.labels, []);
  assert.deepEqual(world.state.wakes, []);
  assert.match(p.comments.at(-1).body, /CodeQL alerts/);
  assert.equal(p.merged, false);
});

test('a regression after a successful review handoff returns to the author once without publishing alert details', async () => {
  for (const kind of ['CI', 'CodeQL alerts']) {
    const p = previouslyReady(pull(838, { ci: kind === 'CI' ? 'failure' : 'success', labels: ['role:review'],
      body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' }));
    const world = fakeGitHub({ pulls: [p] });
    const list = world.gh.list;
    world.gh.list = (path) => kind === 'CodeQL alerts' && path.startsWith('/code-scanning/alerts?')
      ? [{ message: 'private path or token', rule: { description: 'untrusted alert body' } }]
      : list(path);
    await sweep(world);
    await sweep(world);
    assert.deepEqual(p.labels, ['role:impl'], kind);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #838'], kind);
    assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-failed')).length, 1, kind);
    assert.equal(p.comments.some((c) => /private path|token|untrusted alert body/.test(c.body)), false, kind);
  }
});

test('a forged or old successful-handoff marker cannot turn an initial failure into another author run', async () => {
  for (const kind of ['owner marker', 'old SHA']) {
    const p = pull(839, { ci: 'failure', labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
    p.comments.push(comment(`<!-- handoff:review-ready ${kind === 'old SHA' ? 'f'.repeat(40) : p.sha} initial -->`,
      { slug: 'github-actions' }, kind === 'owner marker' ? OWNER : 'github-actions[bot]'));
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    assert.deepEqual(p.labels, [], kind);
    assert.deepEqual(world.state.wakes, [], kind);
    assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-blocked')).length, 1, kind);
  }
});

test('unreadable CodeQL evidence leaves review queued and does not leak API details', async () => {
  const p = pull(806, { labels: ['role:review'] });
  const world = fakeGitHub({ pulls: [p] });
  const list = world.gh.list;
  world.gh.list = (path) => { if (path.startsWith('/code-scanning/')) throw new Error('private path or token'); return list(path); };
  const logs = [];
  await sweep(world, { log: (line) => logs.push(line) });
  assert.deepEqual(p.labels, []);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.some((c) => /private path|token/.test(c.body)), false);
  assert.equal(logs.some((line) => /private path|token/.test(line)), false);
  assert.ok(logs.some((line) => line.includes('required checks pending') && line.includes('api-unreadable')));
});

test('the handoff workflow coalesces serialized sweeps and executes only default-branch mutation code', () => {
  const workflow = readFileSync(new URL('../workflows/handoff.yml', import.meta.url), 'utf8');
  assert.match(workflow, /concurrency:\s*\n\s+group: handoff\s*\n\s+cancel-in-progress: false/);
  assert.doesNotMatch(workflow, /queue:\s*max/);
  assert.match(workflow, /ref: \$\{\{ github\.event\.repository\.default_branch \}\}/);
  assert.match(workflow, /startsWith\(github\.event\.comment\.body, '再開依頼:'\)/);
  assert.match(workflow, /workflows: \[CI, Windows build\]/);
  assert.match(workflow, /schedule:\s*\n[^\n]*\n\s+- cron:/);
});

test('a moved head or changed labels during check reads cannot publish a stale hand-off', async () => {
  for (const mutation of [(p) => { p.sha = 'e'.repeat(40); }, (p) => { p.labels = ['role:impl']; }, (p) => { p.draft = true; }]) {
    const p = pull(807, { labels: ['role:review'] });
    const world = fakeGitHub({ pulls: [p] });
    const list = world.gh.list;
    world.gh.list = async (path) => { const value = await list(path); if (path.startsWith('/code-scanning/alerts?')) mutation(p); return value; };
    await sweep(world);
    assert.deepEqual(world.state.wakes, []);
    assert.equal(p.comments.length, 0);
  }
});

test('a same-repository outsider PR cannot request a role or be merged', async () => {
  const p = approved(808, { author: 'stranger', labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.length, 1);
  assert.equal(p.merged, false);
});

test('review transport failure is retried without repeatedly assigning its label', async () => {
  const p = pull(809, { labels: ['role:review'] });
  const world = fakeGitHub({ pulls: [p] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['role:review']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #809']);
  assert.equal(p.events?.length ?? 0, 0);
});

test('checks regressing after verification but before review delivery still resume the author once', async () => {
  const p = pull(840, { labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' });
  const world = fakeGitHub({ pulls: [p] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  assert.equal(p.comments.filter((c) => c.body.includes(`handoff:review-verified ${p.sha}`)).length, 1);
  assert.equal(p.comments.some((c) => c.body.includes('handoff:review-ready')), false);
  assert.deepEqual(world.state.wakes, []);
  p.ci = 'failure';
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['role:impl']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #840']);
  assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-failed')).length, 1);
  assert.equal(p.comments.some((c) => c.body.includes('handoff:review-blocked')), false);
});

for (const nextCi of ['failure', 'success']) {
  test(`an interrupted author notification retries only that same SHA even if its checks become ${nextCi}`, async () => {
    const p = previouslyReady(pull(824, { ci: 'failure', labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' }));
    const world = fakeGitHub({ pulls: [p] });
    world.state.failWakes = 1;
    await assert.rejects(sweep(world), /502/);
    assert.deepEqual(p.labels, ['role:impl']);
    assert.ok(p.comments.some((c) => c.body.includes(`handoff:review-returning ${p.sha}`)));
    p.ci = nextCi;
    await sweep(world);
    await sweep(world);
    assert.deepEqual(p.labels, ['role:impl']);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #824']);
    assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-failed')).length, 1);
    assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-ready')).length, 1);
    assert.equal(p.events.filter((event) => event.label.name === 'role:impl').length, 1);
  });
}

test('an interrupted notification cannot promote a new green implementation head or retake a different current role', async () => {
  for (const change of ['new head', 'different current role']) {
    const p = previouslyReady(pull(825, { ci: 'failure', labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' }));
    const world = fakeGitHub({ pulls: [p] });
    world.state.failWakes = 1;
    await assert.rejects(sweep(world), /502/);
    if (change === 'new head') p.sha = 'd'.repeat(40);
    else p.labels = ['role:pm'];
    p.ci = 'success';
    const labels = [...p.labels];
    const callStart = world.state.calls.length;
    await sweep(world);
    await sweep(world);
    assert.deepEqual(p.labels, labels, change);
    assert.deepEqual(world.state.wakes, [], change);
    assert.equal(p.comments.filter((c) => c.body.includes('handoff:review-ready')).length, 1);
    assert.equal(world.state.calls.slice(callStart).some((call) => call.path.startsWith('/code-scanning/')), false);
  }
});

test('a new head explicitly requested after an interrupted notification waits for checks then starts review once', async () => {
  const p = previouslyReady(pull(826, { ci: 'failure', labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' }));
  const world = fakeGitHub({ pulls: [p] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  const old = p.sha;
  p.sha = 'e'.repeat(40);
  p.ci = 'pending';
  p.labels = ['role:review'];
  await sweep(world);
  assert.deepEqual(p.labels, []);
  assert.equal(p.comments.some((c) => c.body.includes(`handoff:review-pending ${p.sha}`)), true);
  p.ci = 'success';
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['role:review']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:review #826']);
  assert.equal(p.comments.filter((c) => c.body.includes(`handoff:review-ready ${old}`)).length, 1);
  assert.equal(p.comments.filter((c) => c.body.includes(`handoff:review-ready ${p.sha}`)).length, 1);
});

test('a failed main package still routes regressions after review handoff and admits only one verified repair', async () => {
  const normal = approved(810, { labels: [] });
  const bad = previouslyReady(pull(811, { ci: 'failure', labels: ['role:review'], body: '担当: 実装担当 (GPT-6.2 Sol Ultra)' }));
  const world = fakeGitHub({ pulls: [normal, bad] });
  world.state.mainBuildConclusion = 'failure';
  await sweep(world);
  const incident = world.state.issues.find((i) => i.body.includes('handoff:main-health'));
  assert.ok(incident);
  assert.equal(normal.merged, false);
  assert.deepEqual(bad.labels, ['role:impl']);
  const makeRepair = (n) => approved(n, { labels: [],
    body: `Refs #${incident.number}\n修復対象: #${incident.number}\n担当: 実装担当 (GPT-6.2 Sol Ultra)` });
  const first = makeRepair(812);
  const second = makeRepair(813);
  world.state.pulls.push(first, second);
  await sweep(world);
  assert.equal(first.merged, true);
  assert.equal(second.merged, false);
  assert.equal(normal.merged, false);
  assert.equal(incident.state, 'open');
  assert.equal(world.state.built, 1);
  world.state.mainBuildConclusion = 'success';
  world.state.mainBuildRunId = 501;
  await sweep(world);
  assert.equal(incident.state, 'closed');
  assert.equal(normal.merged, true);
});

for (const alreadyRecorded of [true, false]) {
  test(`an older ancestor rerun cannot bypass a newer main failure, previously recorded=${alreadyRecorded}`, async () => {
    const ordinary = approved(827, { labels: [] });
    const world = fakeGitHub({ pulls: [ordinary] });
    const mainRun = (id, conclusion, at, run_attempt = 1) => ({ id, head_branch: 'main', event: 'push',
      head_sha: `${id}`.repeat(40).slice(0, 40), status: 'completed', conclusion, run_attempt,
      created_at: `2026-12-08T${id === 10 ? '01' : id === 20 ? '02' : '04'}:00:00Z`, run_started_at: at });
    const failure = mainRun(20, 'failure', '2026-12-08T02:00:00Z');
    const ancestor = mainRun(10, 'success', '2026-12-08T03:00:00Z', 2);
    let mainRuns = alreadyRecorded ? [failure] : [ancestor, failure];
    world.state.mainTip = failure.head_sha;
    world.state.ciTips.add(failure.head_sha);
    world.state.buildTips.add(failure.head_sha);
    const list = world.gh.list;
    world.gh.list = (path) => path.startsWith('/actions/workflows/ci.yml/runs?branch=main') ? mainRuns : list(path);
    await sweep(world);
    const incident = world.state.issues.find((item) => item.body.includes('handoff:main-health'));
    assert.ok(incident);
    assert.match(incident.body, /handoff:main-failed ci.yml 20 1/);
    assert.equal(ordinary.merged, false);
    mainRuns = [ancestor, failure];
    await sweep(world);
    assert.equal(incident.state, 'open');
    assert.equal(ordinary.merged, false);
    assert.equal(world.state.calls.filter((call) => call.method === 'PUT' && call.path.endsWith('/merge')).length, 0);
    mainRuns = [mainRun(21, 'success', '2026-12-08T04:00:00Z'), ...mainRuns];
    world.state.mainTip = mainRuns[0].head_sha;
    world.state.ciTips.add(world.state.mainTip);
    world.state.buildTips.add(world.state.mainTip);
    await sweep(world);
    assert.equal(incident.state, 'closed');
    assert.equal(ordinary.merged, true);
    assert.equal(world.state.calls.filter((call) => call.method === 'PUT' && call.path.endsWith('/merge')).length, 1);
  });
}

test('repair declarations cannot bypass approval, latest PR checks, holds or incident provenance', async () => {
  const incident = issue(890, '<!-- handoff:main-health -->\n<!-- handoff:main-failed build.yml 500 1 -->', ['waiting'],
    'open', { author: 'github-actions[bot]' });
  for (const extra of [{ skipApproval: true }, { ci: 'pending' }, { ci: 'failure' }, { body: 'マージの条件: オーナーの了承' },
    { body: 'Closes #890\n修復対象: #890' }]) {
    const p = approved(814, { labels: [], body: 'Refs #890\n修復対象: #890', ...extra });
    if (extra.skipApproval) p.comments = [];
    const world = fakeGitHub({ pulls: [p], issues: [structuredClone(incident)] });
    world.state.mainBuildConclusion = 'failure';
    await sweep(world);
    assert.equal(p.merged, false);
    assert.equal(world.find(890).state, 'open');
  }
  const forged = { ...incident, author: 'stranger' };
  const p = approved(815, { labels: [], body: 'Refs #890\n修復対象: #890' });
  const world = fakeGitHub({ pulls: [p], issues: [forged] });
  world.state.mainBuildConclusion = 'failure';
  await sweep(world);
  assert.equal(p.merged, false);
});

function assertClassificationUnchanged(world) {
  const removed = world.state.calls.filter(({ method }) => method === 'DELETE')
    .map(({ path }) => decodeURIComponent(path.split('/labels/')[1] ?? ''));
  assert.deepEqual(removed.filter((name) => classifications.includes(name)), []);
}

function assertWaitingRemovedBeforeRole(world, number, role) {
  const calls = world.state.calls;
  const assigned = calls.findIndex(({ method, path, body }) =>
    method === 'POST' && path === `/issues/${number}/labels` && body.labels.includes(role));
  assert.ok(assigned >= 0, `missing ${role} assignment`);
  for (const name of waitingStates) {
    const removed = calls.findIndex(({ method, path }) =>
      method === 'DELETE' && path === `/issues/${number}/labels/${name}`);
    assert.ok(removed >= 0 && removed < assigned, `${name} must be removed before ${role}`);
  }
}

test('CI handback removes waiting states before assigning a role and retains every classification', async () => {
  const p = approved(600, { ci: 'failure', labels: [...classifications, ...waitingStates, 'role:review'] });
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  assert.deepEqual(p.labels, [...classifications, 'role:impl']);
  assertWaitingRemovedBeforeRole(world, p.number, 'role:impl');
  assertClassificationUnchanged(world);
});

test('merge, Issue completion and backlog release retain every classification', async () => {
  const p = approved(601, { body: 'Closes #602', labels: [...classifications, ...waitingStates, 'role:review'] });
  const completed = issue(602, 'Work complete', [...classifications, ...waitingStates, 'role:impl']);
  const next = issue(603, '担当: role:design\n着手の条件: #602 が閉じている', [...classifications, ...waitingStates, 'backlog']);
  const world = fakeGitHub({ pulls: [p], issues: [completed, next] });
  await sweep(world);
  assert.equal(p.merged, true);
  assert.equal(completed.state, 'closed');
  assert.deepEqual(p.labels, classifications);
  assert.deepEqual(completed.labels, classifications);
  assert.deepEqual(next.labels, [...classifications, 'role:design']);
  assertWaitingRemovedBeforeRole(world, next.number, 'role:design');
  assertClassificationUnchanged(world);
});

test('a merged design example never closes or releases work for the later implementation', async () => {
  const p = approved(478, {
    body: 'Closes #465\n\n#471 は EX-1（`Refs #471`）と EX-2（`Closes #471`）の 2 本になる。',
    files: ['docs/design/implementation-plan.md'],
  });
  const completed = issue(465, 'Design work', ['waiting']);
  const implementation = issue(471, 'Implementation work', ['role:impl']);
  const next = issue(488, '担当: role:impl\n着手の条件: #471 が閉じている');
  const world = fakeGitHub({ pulls: [p], issues: [completed, implementation, next] });
  await sweep(world);
  assert.equal(p.merged, true);
  assert.equal(completed.state, 'closed');
  assert.equal(implementation.state, 'open');
  assert.deepEqual(implementation.labels, ['role:impl']);
  assert.deepEqual(next.labels, ['backlog']);
  assert.equal(world.state.calls.some(({ method, path }) => method === 'PATCH' && path === '/issues/471'), false);
});

test('waiting states and classification alone do not wake, release, merge or close work', async () => {
  const p = pull(604, { body: 'Closes #605', labels: [...classifications, ...waitingStates] });
  const queued = issue(605, '担当: role:impl\n着手の条件: なし', [...classifications, ...waitingStates]);
  const world = fakeGitHub({ pulls: [p], issues: [queued] });
  await sweep(world);
  assert.deepEqual(world.state.wakes, []);
  assert.deepEqual(world.state.calls.filter(({ method }) => method !== 'GET'), []);
  assert.equal(p.merged, false);
  assert.equal(queued.state, 'open');
  assert.deepEqual(p.labels, [...classifications, ...waitingStates]);
  assert.deepEqual(queued.labels, [...classifications, ...waitingStates]);
});

// Keep the sweep's existing fake API, but exercise the real wake transport.
// Every fetch is local; a docs dispatch must never fall back to a wake comment.
function docsTransport(world, failures = 0, withEvents = true) {
  const calls = [];
  const gh = createClient({
    repo: REPO,
    token: 'job-token',
    wakeToken: 'unused-owner-token',
    events: withEvents ? { url: 'https://events.example' } : undefined,
    fetchImpl: async (url, options) => {
      assert.equal(url, `https://api.github.com/repos/${REPO}/actions/workflows/docs-agent.yml/dispatches`);
      assert.equal(options.method, 'POST');
      assert.equal(options.headers.authorization, 'Bearer job-token');
      const failed = failures-- > 0;
      calls.push({ body: JSON.parse(options.body), failed });
      return { ok: !failed, status: failed ? 500 : 204, text: async () => failed ? '{"message":"synthetic dispatch failure"}' : '' };
    },
  });
  world.gh.wake = gh.wake;
  return calls;
}

for (const origin of ['backlog', 'failed CI']) {
  test(`a docs ${origin} hand-off dispatches the docs workflow exactly once`, async () => {
    const target = origin === 'backlog'
      ? issue(12, '担当: role:docs\n着手の条件: なし')
      : approved(12, { files: ['README.md'], ci: 'failure', labels: [] });
    const world = fakeGitHub(origin === 'backlog' ? { issues: [target] } : { pulls: [target] });
    const calls = docsTransport(world, 0, origin !== 'backlog');
    await sweep(world);
    await sweep(world);
    assert.deepEqual(calls, [{ body: { ref: 'main', inputs: { number: '12' } }, failed: false }]);
    assert.deepEqual(target.labels, ['role:docs']);
    assert.deepEqual(world.state.wakes, []);
    const notices = target.comments.filter((entry) => /担当に渡しました|必須検査が通っていません/.test(entry.body));
    assert.equal(notices.length, 1);
    assert.equal(target.events.filter((entry) => entry.label.name === 'role:docs').length, 1);
  });

  test(`a failed docs dispatch leaves the ${origin} hand-off unfinished until the next sweep`, async () => {
    const target = origin === 'backlog'
      ? issue(12, '担当: role:docs\n着手の条件: なし')
      : approved(12, { files: ['README.md'], ci: 'failure', labels: [] });
    const world = fakeGitHub(origin === 'backlog' ? { issues: [target] } : { pulls: [target] });
    const calls = docsTransport(world, 1);
    await assert.rejects(sweep(world), /500/);
    assert.deepEqual(target.labels, origin === 'backlog' ? ['backlog', 'role:docs'] : ['role:docs']);
    assert.equal(target.comments.filter((entry) => /担当に渡しました|必須検査が通っていません/.test(entry.body)).length, 0);
    await sweep(world);
    await sweep(world);
    assert.deepEqual(calls, [
      { body: { ref: 'main', inputs: { number: '12' } }, failed: true },
      { body: { ref: 'main', inputs: { number: '12' } }, failed: false },
    ]);
    assert.deepEqual(target.labels, ['role:docs']);
    assert.equal(target.comments.filter((entry) => /担当に渡しました|必須検査が通っていません/.test(entry.body)).length, 1);
    assert.equal(target.events.filter((entry) => entry.label.name === 'role:docs').length, 1);
    assert.deepEqual(world.state.wakes, []);
  });
}

test('the number of the wake PR is required', async () => {
  await assert.rejects(run({ gh: fakeGitHub().gh, repo: REPO, wakePr: NaN, log: () => {} }), /wakePr/);
});

test('merges an approved PR whose CI passed, then the PR stacked on it, and releases what they unblock', async () => {
  const lower = approved(46);
  const upper = approved(49, { base: 'feat/46' });
  const world = fakeGitHub({
    pulls: [lower, upper],
    issues: [
      issue(52, '担当: role:impl\n着手の条件: #46 がマージ済み、#49 がマージ済み'),
      issue(54, '担当: role:design\n着手の条件: #53 が閉じている'),
      issue(53, 'M1', ['role:impl']),
    ],
  });
  await sweep(world);
  assert.deepEqual([lower.merged, lower.method, upper.merged, upper.base], [true, 'merge', false, 'main']);
  assert.deepEqual(lower.labels, []);
  assert.match(lower.comments.at(-1).body, /マージしました/);
  assert.deepEqual(world.find(52).labels, ['backlog']);
  assert.equal(world.state.dispatched, 1);
  assert.equal(world.state.built, 1);

  world.state.mainCiSha = mainSha(0); // Only the previous tip's successful run is visible.
  await sweep(world);
  assert.equal(upper.merged, false);
  assert.equal(world.state.dispatched, 1);
  world.state.mainCiSha = world.state.mainTip;
  await sweep(world);
  assert.equal(upper.merged, true);
  assert.deepEqual(world.find(52).labels, ['role:impl']);
  assert.deepEqual(world.find(54).labels, ['backlog']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #52']);
  assert.equal(world.state.dispatched, 2);
  assert.equal(world.state.built, 2);
});

test('explicit main-check notifications continue multiple merges without workflow_run or cron events', async () => {
  for (const order of [['ci.yml', 'build.yml'], ['build.yml', 'ci.yml']]) {
    const lower = approved(801, { body: '' });
    const upper = approved(802, { body: '' });
    const world = fakeGitHub({ pulls: [lower, upper] });
    await sweep(world);
    assert.equal(lower.merged, true);
    assert.equal(upper.merged, false);
    const queued = [];
    const sources = new Map();
    const originalMust = world.gh.must;
    const originalList = world.gh.list;
    world.gh.must = async (method, path, body) => {
      if (method === 'GET' && /^\/actions\/runs\/\d+$/.test(path)) return sources.get(Number(path.split('/').at(-1)));
      if (method === 'POST' && path === '/actions/workflows/handoff.yml/dispatches') {
        queued.push({ repo: REPO, runId: body.inputs.source_run_id,
          runAttempt: body.inputs.source_run_attempt, sha: body.inputs.source_sha });
        return null;
      }
      return originalMust(method, path, body);
    };
    world.gh.list = async (path) => {
      const workflow = path.match(/^\/actions\/workflows\/(ci\.yml|build\.yml)\/runs\?branch=main/);
      if (workflow) return [...sources.values()].filter((r) => r.path.endsWith(`/${workflow[1]}`)
        && r.head_sha === world.state.mainTip);
      return originalList(path);
    };
    const options = { gh: world.gh, log: () => {}, sleep: async () => {} };
    const deliver = async (input, sleep = options.sleep) => {
      if (await waitForMainCheck({ ...input, ...options, sleep })) await sweep(world);
    };
    const addSources = (offset) => {
      for (const [index, workflow] of order.entries()) {
        const id = offset + index;
        sources.set(id, { id, run_attempt: 1, head_sha: world.state.mainTip, head_branch: 'main',
          repository: { full_name: REPO }, head_repository: { full_name: REPO },
          path: `.github/workflows/${workflow}`, event: 'workflow_dispatch',
          created_at: '2026-12-13T08:00:00Z', status: 'in_progress', conclusion: null });
      }
    };
    const notify = async (id) => {
      const source = sources.get(id);
      await notifyMainCheck({ ...options, repo: REPO, runId: id, runAttempt: 1, sha: source.head_sha,
        eventName: source.event, ref: 'refs/heads/main' });
    };
    addSources(1001);
    await notify(1001); // The final job is still running when the dispatch arrives.
    await deliver(queued.shift(), async () => Object.assign(sources.get(1001), { status: 'completed', conclusion: 'success' }));
    assert.equal(upper.merged, false, 'the other main workflow is still pending');
    await notify(1001); // Duplicate notification while the peer is pending.
    await deliver(queued.shift());
    assert.equal(upper.merged, false);
    Object.assign(sources.get(1002), { status: 'completed', conclusion: 'success' });
    await notify(1002);
    const replay = queued.shift();
    await deliver(replay);
    assert.equal(upper.merged, true, 'the last required main check resumes the next merge');
    await deliver(replay); // A delayed notification for the old main SHA.
    addSources(2001);
    for (const id of [2001, 2002]) {
      Object.assign(sources.get(id), { status: 'completed', conclusion: 'success' });
      await notify(id);
      await deliver(queued.shift());
    }
    assert.equal(queued.length, 0);
    assert.equal(world.state.calls.filter((c) => c.path === '/pulls/801/merge').length, 1);
    assert.equal(world.state.calls.filter((c) => c.path === '/pulls/802/merge').length, 1);
    assert.equal(world.state.dispatched, 2, 'idle follow-ups never restart product checks');
    assert.equal(world.state.built, 2);
  }
});

test('the Windows build is started after a merge only, and a failure to start it does not stop the hand-off', async () => {
  // Nothing merged: no build.
  const idle = fakeGitHub({ pulls: [pull(6)], issues: [] });
  await sweep(idle);
  assert.equal(idle.state.built, 0);

  // The build workflow cannot be started (for example it does not exist): the merge and the rest still happen.
  const p = approved(7, { body: 'Closes #8' });
  const world = fakeGitHub({ pulls: [p], issues: [issue(8, 'x', ['role:impl'])] });
  world.state.failBuild = true;
  await sweep(world);
  assert.equal(p.merged, true);
  assert.equal(world.state.built, 0);
  assert.equal(world.state.dispatched, 1);
  assert.equal(world.find(8).state, 'closed');
});

test('Windows build waits for the current product revision and dispatches when evidence is missing', async () => {
  const pr = approved(8);
  const world = fakeGitHub({ pulls: [pr] });
  world.state.mainTip = mainSha(2000);
  world.state.ciTips.add(world.state.mainTip);
  world.state.mainBuildSha = mainSha(0);
  world.state.comparedBuildFiles = [{ filename: 'src/main.rs', status: 'modified' }];
  await sweep(world);
  assert.equal(pr.merged, false);
  assert.equal(world.state.built, 1);
  world.state.mainBuildSha = world.state.mainTip;
  await sweep(world);
  assert.equal(pr.merged, true);
  assert.equal(world.state.built, 2);
});

test('an exception while starting the Windows build does not stop the hand-off', async () => {
  // The call itself throws (a network failure, a reply that is not JSON).
  const p = approved(7, { body: 'Closes #8' });
  const world = fakeGitHub({
    pulls: [p],
    issues: [issue(8, 'x', ['role:impl']), issue(9, '担当: role:impl\n着手の条件: #8 が閉じている')],
  });
  world.state.throwBuild = true;
  const lines = [];
  await sweep(world, { log: (line) => lines.push(line) });
  assert.equal(p.merged, true);
  assert.equal(world.state.dispatched, 1);
  // The linked Issue is closed and the next work, whose condition is now met, is handed over.
  assert.equal(world.find(8).state, 'closed');
  assert.deepEqual(world.find(9).labels, ['role:impl']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #9']);
  assert.ok(lines.some((line) => /build not started on main \(fetch failed\)/.test(line)));
});

test('documents are squashed; the Claude side cannot approve', async () => {
  const design = approved(7, { files: ['docs/design/overview.md'] });
  const wrongSide = pull(8, { files: ['docs/design/stage1.md'] });
  wrongSide.comments.push(approveBy(viaClaude, wrongSide.sha));
  const world = fakeGitHub({ pulls: [design, wrongSide] });
  await sweep(world);
  assert.deepEqual([design.merged, design.method], [true, 'squash']);
  assert.equal(wrongSide.merged, false);
});

test('does not merge without approval of the head, before CI finishes, while held, a draft, a fork, or when paused', async () => {
  const stale = pull(11, { comments: [approveBy(viaChatgpt, 'ffffffff')] });
  const otherSide = pull(12);
  otherSide.comments.push(approveBy(viaClaude, otherSide.sha));
  const running = approved(13, { ci: 'pending' });
  const noRun = approved(14, { ci: 'none' });
  const cancelled = approved(15, { ci: 'cancelled' });
  const held = approved(16, { files: ['docs/design/a.md'], body: 'マージの条件: オーナーの了承' });
  const draft = approved(17, { draft: true });
  const fork = approved(18, { fork: true });
  const stranger = pull(19);
  stranger.comments.push(comment(`REVIEW: APPROVE\n対象: ${stranger.sha}`, null, 'stranger'));
  const all = [stale, otherSide, running, noRun, cancelled, held, draft, fork, stranger];
  const world = fakeGitHub({ pulls: all });
  await sweep(world);
  assert.deepEqual(all.map((p) => p.merged), all.map(() => false));
  // Waiting records provenance, but never reports a failed check or wakes a role.
  assert.deepEqual(all.map((p) => p.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length), all.map(() => 0));
  assert.deepEqual(world.state.wakes, []);
  assert.equal(world.state.dispatched, 0);

  const ok = approved(20);
  const pausedWorld = fakeGitHub({ pulls: [ok], paused: true, issues: [issue(21, '担当: role:impl\n着手の条件: なし')] });
  await sweep(pausedWorld);
  assert.equal(ok.merged, false);
  assert.deepEqual(pausedWorld.find(21).labels, ['backlog']);
});

test('a failed CI sends the PR back to its author once', async () => {
  const red = approved(3, { ci: 'failure', labels: [] });
  const design = approved(4, { ci: 'failure', files: ['docs/design/a.md'], labels: [] });
  const world = fakeGitHub({ pulls: [red, design] });
  await sweep(world);
  await sweep(world);
  assert.deepEqual([red.merged, red.labels], [false, ['role:impl']]);
  assert.deepEqual([design.merged, design.labels], [false, ['role:design']]);
  assert.equal(red.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length, 1);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #3', '1: WAKE role:design #4']);
});

test('a conflict goes back to the author once; a refused merge goes to the PM once, without a wake', async () => {
  const conflict = approved(5, { mergeable: false, labels: [] });
  const workflow = approved(6, { files: ['.github/workflows/ci.yml'], labels: [] });
  const world = fakeGitHub({ pulls: [conflict, workflow], failMerge: [6] });
  await sweep(world);
  await sweep(world);
  assert.deepEqual(conflict.labels, ['role:impl']);
  assert.equal(conflict.comments.filter((c) => /競合/.test(c.body)).length, 1);
  assert.deepEqual(workflow.labels, ['role:pm']);
  assert.equal(workflow.comments.filter((c) => /PM がマージしてください/.test(c.body)).length, 1);
  // The PM runs once a day and has no wake.
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #5']);
});

test('a new conflicted head after the author republishes is handed back once before another review', async () => {
  for (const recordRemoval of [false, true]) {
    const p = approved(501, { mergeable: false, labels: ['bug', 'tracking'], sha: 'a'.repeat(40) });
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    assert.deepEqual(p.labels, ['bug', 'tracking', 'role:impl']);
    assert.equal(world.state.wakes.length, 1);

    // The original approval and bot label remain in history. The author
    // incorporated main and requested review; main then moved again.
    p.sha = 'b'.repeat(40);
    p.labels = ['bug', 'tracking', 'role:review'];
    const at = tick();
    if (recordRemoval) p.events.push({ event: 'unlabeled', label: { name: 'role:impl' },
      actor: { login: OWNER }, created_at: at });
    p.events.push({ event: 'labeled', label: { name: 'role:review' }, actor: { login: OWNER }, created_at: at });
    await sweep(world);
    await sweep(world);
    assert.deepEqual(p.labels, ['bug', 'tracking', 'role:impl']);
    assert.equal(world.state.wakes.length, 2);
    assert.equal(p.comments.filter((c) => c.body.includes(`handoff:conflict ${p.sha}`)).length, 1);
    assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:impl').length, 2);
  }
});

test('a stale conflict completion marker cannot conceal a missing current assignment', async () => {
  for (const currentLabels of [['role:review'], []]) {
    const p = approved(502, { mergeable: false, labels: currentLabels });
    p.events = [{ event: 'labeled', label: { name: 'role:impl' },
      actor: { login: 'github-actions[bot]' }, created_at: tick() }];
    // Older handoff code wrote this marker while skipping the actual return.
    p.comments.push(comment(`legacy notice\n<!-- handoff:conflict ${p.sha} -->`,
      { slug: 'github-actions' }, 'github-actions[bot]'));
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    await sweep(world);
    assert.deepEqual(p.labels, ['role:impl']);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #502']);
    assert.equal(p.comments.filter((c) => /main と競合/.test(c.body)).length, 1);
  }
});

for (const sameHead of [false, true]) {
  test(`a renewed conflict notification recovers on later sweeps after a single failure (${sameHead ? 'same head' : 'new head'})`, async () => {
    const p = approved(504, { mergeable: false, labels: ['bug', 'tracking'], sha: 'a'.repeat(40) });
    const world = fakeGitHub({ pulls: [p] });
    const http = httpGitHub(world);
    await sweep(http);
    assert.equal(world.state.wakes.length, 1);

    if (!sameHead) p.sha = 'b'.repeat(40);
    p.labels = ['bug', 'tracking', 'role:review'];
    p.events.push({ event: 'labeled', label: { name: 'role:review' },
      actor: { login: OWNER }, created_at: tick() });
    world.state.failWakes = 1;
    await assert.rejects(sweep(http), /502/);
    assert.deepEqual(p.labels, ['bug', 'tracking', 'role:impl']);
    assert.equal(world.state.wakes.length, 1);
    assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:impl').length, 2);

    await sweep(http);
    await sweep(http);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #504', '1: WAKE role:impl #504']);
    assert.deepEqual(p.labels, ['bug', 'tracking', 'role:impl']);
    assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:impl').length, 2);
    assert.equal(p.comments.filter((c) => c.body.includes('<!-- handoff:conflict ')).length, 2);
  });

  test(`runWithRetries finishes the current conflict assignment after a single notification failure (${sameHead ? 'same head' : 'new head'})`, async () => {
    const p = approved(505, { mergeable: false, labels: ['bug', 'tracking'], sha: 'a'.repeat(40) });
    const world = fakeGitHub({ pulls: [p] });
    const http = httpGitHub(world);
    await retryingSweep(http);

    if (!sameHead) p.sha = 'b'.repeat(40);
    p.labels = ['bug', 'tracking', 'role:review'];
    p.events.push({ event: 'labeled', label: { name: 'role:review' },
      actor: { login: OWNER }, created_at: tick() });
    world.state.failWakes = 1;
    const delays = [];
    await retryingSweep(http, { sleep: async (ms) => delays.push(ms) });
    await retryingSweep(http);
    assert.deepEqual(delays, [10_000]);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #505', '1: WAKE role:impl #505']);
    assert.deepEqual(p.labels, ['bug', 'tracking', 'role:impl']);
    assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:impl').length, 2);
    assert.equal(p.comments.filter((c) => c.body.includes('<!-- handoff:conflict ')).length, 2);
  });
}

for (const change of ['resolved', 'stacked']) {
  test(`an assigned conflict notification recovers after its original conflict is ${change}`, async () => {
    const p = approved(508, { mergeable: false, labels: ['bug'], sha: 'a'.repeat(40) });
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    p.sha = 'b'.repeat(40);
    p.labels = ['bug', 'role:review'];
    p.events.push({ event: 'labeled', label: { name: 'role:review' },
      actor: { login: OWNER }, created_at: tick() });
    world.state.failWakes = 1;
    await assert.rejects(sweep(world), /502/);
    assert.deepEqual(p.labels, ['bug', 'role:impl']);
    if (change === 'resolved') p.mergeable = true;
    else p.base = 'feat/lower';

    await sweep(world);
    await sweep(world);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #508', '1: WAKE role:impl #508']);
    assert.deepEqual(p.labels, ['bug', 'role:impl']);
    assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:impl').length, 2);
    assert.equal(p.merged, false);
    const completed = p.comments.filter((c) => c.body.includes('<!-- handoff:conflict '));
    assert.equal(completed.length, 2);
    assert.match(completed.at(-1).body, /競合修正の担当への通知を再開しました/);
    assert.doesNotMatch(completed.at(-1).body, /main と競合していて/);
  });
}

test('an interrupted conflict notification never crosses a head, review epoch, role or fresh snapshot', async () => {
  for (const change of ['head', 'review', 'role', 'multiple roles', 'fresh head', 'fresh role', 'fresh trust']) {
    const p = approved(509, { mergeable: false, labels: ['bug'], sha: 'a'.repeat(40) });
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    p.sha = 'b'.repeat(40);
    p.labels = ['bug', 'role:review'];
    p.events.push({ event: 'labeled', label: { name: 'role:review' },
      actor: { login: OWNER }, created_at: tick() });
    world.state.failWakes = 1;
    await assert.rejects(sweep(world), /502/);
    p.mergeable = true;
    if (change === 'head') p.sha = 'c'.repeat(40);
    if (change === 'review') p.comments.push(comment(`REVIEW: REQUEST_CHANGES\n対象: ${p.sha}`, viaChatgpt));
    if (change === 'role') p.labels = ['bug', 'role:pm'];
    if (change === 'multiple roles') p.labels.push('role:pm');
    let freshReads = 0;
    let changedDuringRead = false;
    const must = world.gh.must;
    world.gh.must = async (method, path, body) => {
      if (method === 'GET' && path === '/pulls/509' && ++freshReads === 2 && change.startsWith('fresh ')) {
        changedDuringRead = true;
        if (change === 'fresh head') p.sha = 'c'.repeat(40);
        if (change === 'fresh role') p.labels = ['bug', 'role:pm'];
        if (change === 'fresh trust') p.user = { login: 'stranger' };
      }
      return must(method, path, body);
    };
    const writes = world.state.calls.filter((c) => c.method !== 'GET').length;
    await sweep(world);
    await sweep(world);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #509'], change);
    assert.equal(world.state.calls.filter((c) => c.method !== 'GET').length, writes, change);
    assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:impl').length, 2, change);
    assert.equal(p.merged, false, change);
    if (change.startsWith('fresh ')) assert.equal(changedDuringRead, true, change);
  }
});

test('a same-head conflict completion cannot use an earlier assignment after its POST is refused', async () => {
  const p = approved(506, { mergeable: false, labels: ['bug'], sha: 'a'.repeat(40) });
  const world = fakeGitHub({ pulls: [p] });
  let renewed = false;
  let completionAttempts = 0;
  const http = httpGitHub(world, async (url, request, next) => {
    if (renewed && request.method === 'POST' && url.endsWith('/issues/506/comments')
        && request.body?.includes('handoff:conflict') && completionAttempts++ < 3) {
      return new Response('{"message":"temporarily unavailable"}', { status: 503 });
    }
    return next();
  });
  await retryingSweep(http);
  p.labels = ['bug', 'role:review'];
  p.events.push({ event: 'labeled', label: { name: 'role:review' },
    actor: { login: OWNER }, created_at: tick() });
  renewed = true;
  const delays = [];
  await retryingSweep(http, { sleep: async (ms) => delays.push(ms) });
  await retryingSweep(http);
  assert.deepEqual(delays, [1000, 2000, 10_000]);
  assert.equal(completionAttempts, 4);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #506', '1: WAKE role:impl #506']);
  assert.deepEqual(p.labels, ['bug', 'role:impl']);
  assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:impl').length, 2);
  const completions = p.comments.filter((c) => c.body.includes('<!-- handoff:conflict '));
  assert.equal(completions.length, 2);
  assert.equal(new Set(completions.map((c) => c.body)).size, 2);
});

test('an interrupted renewed conflict never takes an assignment back from another role', async () => {
  for (const sameHead of [false, true]) {
    const p = approved(507, { mergeable: false, labels: ['bug'], sha: 'a'.repeat(40), files: ['docs/design/a.md'] });
    const world = fakeGitHub({ pulls: [p] });
    await sweep(world);
    if (!sameHead) p.sha = 'b'.repeat(40);
    p.labels = ['bug', 'role:review'];
    p.events.push({ event: 'labeled', label: { name: 'role:review' },
      actor: { login: OWNER }, created_at: tick() });
    world.state.failWakes = 1;
    await assert.rejects(sweep(world), /502/);
    assert.deepEqual(p.labels, ['bug', 'role:design']);
    p.events.push({ event: 'unlabeled', label: { name: 'role:design' },
      actor: { login: OWNER }, created_at: tick() });
    p.events.push({ event: 'labeled', label: { name: 'role:pm' },
      actor: { login: OWNER }, created_at: tick() });
    p.labels = ['bug', 'role:pm'];
    await retryingSweep(world);
    await retryingSweep(world);
    assert.deepEqual(p.labels, ['bug', 'role:pm']);
    assert.deepEqual(world.state.wakes, ['1: WAKE role:design #507']);
    assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:design').length, 2);
    assert.equal(p.comments.filter((c) => /main と競合/.test(c.body)).length, 2);
  }
});

test('an approved formal docs conflict preserves legacy completion markers and finishes a renewed PM assignment once', async () => {
  const p = docsPull(950, { mergeable: false });
  p.comments.push(docsApproval(p.sha));
  const world = docsWorld({ pulls: [p] });
  // PM handoffs deliberately have no wake transport to fail.
  world.state.failWakes = 1;
  await docsSweep(world);
  const first = p.comments.find((c) => c.body.includes('<!-- handoff:review-conflict '));
  assert.ok(first);
  assert.match(first.body, /<!-- handoff:review-conflict \S+ \S+ -->/);
  // Keep only the pre-serial completion representation for subsequent scans.
  first.body = first.body.replace(/\n<!-- handoff:review-conflict \S+ \S+ \d+ -->$/, '');
  await docsSweep(world);
  await docsSweep(world);
  assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:pm').length, 1);

  republishDocs(p);
  let completionAttempts = 0;
  const must = world.gh.must;
  world.gh.must = async (method, path, body) => {
    if (method === 'POST' && path === '/issues/950/comments'
        && body.body.includes('<!-- handoff:review-conflict ') && completionAttempts++ < 3) {
      throw new Error('POST /issues/950/comments -> 502');
    }
    return must(method, path, body);
  };
  const delays = [];
  await retryingSweep(world, { repo: DOCS_REPO, sleep: async (ms) => delays.push(ms) });
  await docsSweep(world);
  await docsSweep(world);
  assert.deepEqual(delays, [1000, 2000, 10_000]);
  assert.equal(completionAttempts, 4);
  assert.deepEqual(p.labels, ['documentation', 'calibration', 'role:pm']);
  assert.equal(p.events.filter((e) => e.event === 'labeled' && e.label.name === 'role:pm').length, 2);
  assert.equal(p.comments.filter((c) => c.body.includes('<!-- handoff:review-conflict ')).length, 2);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(world.state.failWakes, 1);
  assert.equal(p.merged, false);
});

test('a cut-short conflict notice preserves a real subsequent handoff to another role', async () => {
  const p = approved(503, { mergeable: false, files: ['docs/design/a.md'], labels: [] });
  const world = fakeGitHub({ pulls: [p] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  assert.deepEqual(p.labels, ['role:design']);
  p.events.push({ event: 'unlabeled', label: { name: 'role:design' }, actor: { login: OWNER }, created_at: tick() });
  p.events.push({ event: 'labeled', label: { name: 'role:pm' }, actor: { login: OWNER }, created_at: tick() });
  p.labels = ['role:pm'];
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['role:pm']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.filter((c) => /main と競合/.test(c.body)).length, 1);
});

test('a merge refused because a branch just moved is retried', async () => {
  const p = approved(9);
  const world = fakeGitHub({ pulls: [p] });
  world.state.modifiedOnce = [9];
  await sweep(world);
  assert.equal(p.merged, true);
});

test('a red main stops merges and asks the implementer once', async () => {
  const p = approved(30);
  const world = fakeGitHub({ pulls: [p], mainConclusion: 'failure' });
  await sweep(world);
  await sweep(world);
  assert.equal(p.merged, false);
  const raised = world.state.issues.filter((i) => i.title.startsWith('main の CI または Windows build が失敗している'));
  assert.equal(raised.length, 1);
  assert.deepEqual(raised[0].labels, ['bug', 'ci', 'role:impl']);
  assert.deepEqual(world.state.calls.find(({ method, path }) => method === 'POST' && path === '/issues').body.labels,
    ['bug', 'ci', 'role:impl']);
  assert.deepEqual(world.state.wakes, [`1: WAKE role:impl #${raised[0].number}`]);
  // Main has not moved past the failed run, so CI is not started again.
  assert.equal(world.state.dispatched, 0);
  // Once the fix is on main (merged by the PM), CI is started there.
  world.state.mainTip = mainSha(4000);
  await sweep(world);
  assert.equal(world.state.dispatched, 1);
});

test('a merge closes the Issues the PR completes, and releases the backlog that waited for them', async () => {
  const p = approved(60, { body: '## 目的\nCloses #61\nRefs #62' });
  const world = fakeGitHub({
    pulls: [p],
    issues: [
      issue(61, '実装の依頼', ['role:impl']),
      issue(62, '別の依頼', ['role:impl']),
      issue(63, '担当: role:ux\n着手の条件: #61 が閉じている'),
    ],
  });
  await sweep(world);
  assert.deepEqual([world.find(61).state, world.find(61).labels], ['closed', []]);
  assert.equal(world.find(62).state, 'open');
  assert.deepEqual(world.find(63).labels, ['role:ux']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:ux #63']);
});

test('Issues of PRs merged earlier are closed by a later sweep, unless they were opened again', async () => {
  const merged = pull(70, { state: 'closed', merged: true, mergedAt: new Date(Date.now() - 3600e3).toISOString(), body: 'Closes #71\nCloses #72' });
  const world = fakeGitHub({
    pulls: [merged],
    issues: [
      issue(71, 'x', []),
      issue(72, 'y', [], 'open', { events: [{ event: 'reopened', created_at: new Date().toISOString() }] }),
    ],
  });
  await sweep(world);
  assert.equal(world.find(71).state, 'closed');
  assert.equal(world.find(72).state, 'open');
});

test('backlog release is capped by open implementation PRs and per role, and skips what the PM must look at', async () => {
  const open = [pull(81), pull(82), pull(83)];
  const world = fakeGitHub({
    pulls: open,
    issues: [
      issue(84, '担当: role:impl\n着手の条件: なし'),
      issue(85, '担当: role:design\n着手の条件: なし'),
      issue(86, '担当: role:design\n着手の条件: なし'),
      issue(87, '担当: role:design\n着手の条件: なし'),
      issue(88, '担当: role:ux\n着手の条件: オーナーの返事のあと'),
      issue(89, '担当: role:ux\n着手の条件: なし', ['backlog'], 'open', { author: 'stranger' }),
    ],
  });
  await sweep(world);
  assert.deepEqual(world.find(84).labels, ['backlog']); // three implementation PRs are open
  assert.deepEqual([85, 86, 87].map((n) => world.find(n).labels[0]), ['role:design', 'role:design', 'backlog']);
  assert.deepEqual(world.find(88).labels, ['backlog']);
  assert.deepEqual(world.find(89).labels, ['backlog']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:design #85', '1: WAKE role:design #86']);
});

test('a condition is met only by work that was done: not by "not planned" or an unmerged PR', async () => {
  const closedUnmerged = pull(90, { state: 'closed', merged: false });
  const world = fakeGitHub({
    pulls: [closedUnmerged],
    issues: [
      issue(91, 'x', [], 'closed', { state_reason: 'not_planned' }),
      issue(92, '担当: role:impl\n着手の条件: #91 が閉じている'),
      issue(93, '担当: role:impl\n着手の条件: #90 がマージ済み'),
      issue(94, '担当: role:impl\n着手の条件: #90 が閉じている'),
    ],
  });
  await sweep(world);
  assert.deepEqual([92, 93, 94].map((n) => world.find(n).labels), [['backlog'], ['backlog'], ['backlog']]);
});

test('a stacked PR is retargeted only when its base branch is exactly what was merged into main', async () => {
  const lower = pull(100, { state: 'closed', merged: true, head: 'feat/lower', sha: 'aaaa1111' });
  const upper = approved(101, { base: 'feat/lower' });
  const world = fakeGitHub({ pulls: [lower, upper] });
  world.state.branchTips = { 'feat/lower': 'bbbb2222' }; // the branch moved after the merge
  await sweep(world);
  assert.deepEqual([upper.base, upper.merged], ['feat/lower', false]);
  world.state.branchTips = { 'feat/lower': 'aaaa1111' };
  await sweep(world);
  assert.deepEqual([upper.base, upper.merged], ['main', true]);
});

const CLOSED_HEAD = 'a'.repeat(40);
const wakePull = () => pull(WAKE_PR, { head: 'wake', labels: [] });

test('only this sweep’s merged heads are cleaned, after retargeting stacked PRs and handing off Issues', async () => {
  const merged = approved(102, { sha: CLOSED_HEAD, body: 'Closes #103' });
  const stacked = pull(105, { base: merged.head });
  const historical = pull(106, { state: 'closed', merged: true, sha: 'b'.repeat(40) });
  const world = fakeGitHub({
    pulls: [wakePull(), merged, stacked, historical],
    issues: [
      issue(103, 'currently in progress', ['role:impl']),
      issue(104, '担当: role:impl\n着手の条件: #103 が閉じている'),
    ],
  });
  const cleanup = [];
  const deleteBranch = async (branch, sha) => {
    cleanup.push([branch, sha, stacked.base, world.find(103).state, world.find(104).labels]);
  };
  await sweep(world, { deleteBranch });
  await sweep(world, { deleteBranch });
  assert.deepEqual(cleanup, [[merged.head, CLOSED_HEAD, 'main', 'closed', ['role:impl']]]);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #104']);
});

test('merged head cleanup keeps reserved, protected, moved and unverifiable branches', async (t) => {
  const branchInfo = (head, extra) => ({ name: head, protected: false, commit: { sha: CLOSED_HEAD }, ...extra });
  const cases = [
    { name: 'main', head: 'main', reason: 'not a work branch' },
    { name: 'wake branch', head: 'wake', reason: 'wake branch' },
    { name: 'missing wake PR', wake: false, reason: 'wake branch is unknown' },
    { name: 'protected', branch: (head) => branchInfo(head, { protected: true }), reason: 'protected branch' },
    { name: 'legacy protection', branch: (head) => branchInfo(head, { protection: { enabled: true } }), reason: 'protected branch' },
    { name: 'unknown protection', branch: (head) => branchInfo(head, { protected: undefined }), reason: 'protection is unknown' },
    { name: 'moved tip', branch: (head) => branchInfo(head, { commit: { sha: 'b'.repeat(40) } }), reason: 'head SHA changed' },
    { name: 'already absent', branch: () => null, reason: 'head branch already absent' },
    { name: 'unverified merge response', readPull: (pr) => ({ ...pr, merge_commit_sha: undefined }), reason: 'merge into the main branch is not confirmed' },
    { name: 'fork head', readPull: (pr) => ({ ...pr, head: { ...pr.head, repo: { full_name: 'fork/openut' } } }), reason: 'merge into the main branch is not confirmed' },
    { name: 'changed merge base', readPull: (pr) => ({ ...pr, base: { ...pr.base, ref: 'other' } }), reason: 'merge into the main branch is not confirmed' },
  ];
  for (const scenario of cases) {
    await t.test(scenario.name, async () => {
      const { head = 'feat/work', wake = true, branch, readPull, reason } = scenario;
      const candidate = approved(107, { head, sha: CLOSED_HEAD });
      const world = fakeGitHub({ pulls: wake ? [wakePull(), candidate] : [candidate] });
      if (branch) world.state.branchDetails = { [head]: branch(head) };
      const get = world.gh.get;
      if (readPull) {
        world.gh.get = async (path) => {
          const r = await get(path);
          return path === '/pulls/107' && candidate.merged ? { ...r, data: readPull(r.data) } : r;
        };
      }
      const logs = [];
      const cleanup = [];
      await sweep(world, { log: (line) => logs.push(line), deleteBranch: async (name) => cleanup.push(name) });
      assert.equal(candidate.merged, true);
      assert.deepEqual(cleanup, []);
      assert.ok(logs.some((line) => line.includes(reason)), logs.join('\n'));
    });
  }
});

test('fresh head and base queries include drafts and fail closed when references are unknown', async (t) => {
  for (const kind of ['head', 'base', 'unknown']) {
    await t.test(kind, async () => {
      const candidate = approved(110, { sha: CLOSED_HEAD });
      const world = fakeGitHub({ pulls: [wakePull(), candidate] });
      const get = world.gh.get;
      const queried = [];
      world.gh.get = async (path) => {
        const query = new URL(path, 'https://example.invalid').searchParams;
        if (query.get('state') === 'open' && query.get('per_page') === '1') {
          queried.push(query.has('head') ? 'head' : 'base');
          if (query.has('head') && kind === 'unknown') return { status: 502, data: null, ok: false };
          if (query.has(kind)) {
            world.state.pulls.push(pull(111, { draft: true, [kind]: candidate.head }));
          }
        }
        return get(path);
      };
      const cleanup = [];
      await sweep(world, { deleteBranch: async (branch) => cleanup.push(branch) });
      assert.deepEqual(queried, ['head', 'base']);
      assert.deepEqual(cleanup, []);
    });
  }
});

test('a failed deletion neither interrupts Issue hand-offs nor retries on a later sweep', async () => {
  const candidate = approved(112, { sha: CLOSED_HEAD, body: 'Closes #113' });
  const world = fakeGitHub({
    pulls: [wakePull(), candidate],
    issues: [issue(113, 'work', ['role:impl']), issue(114, '担当: role:impl\n着手の条件: #113 が閉じている')],
  });
  const logs = [];
  let cleanup = 0;
  const deleteBranch = async () => {
    cleanup++;
    throw new Error('raw Git output');
  };
  await sweep(world, { log: (line) => logs.push(line), deleteBranch });
  await sweep(world, { deleteBranch });
  assert.equal(cleanup, 1);
  assert.equal(world.find(113).state, 'closed');
  assert.deepEqual(world.find(114).labels, ['role:impl']);
  assert.ok(logs.some((line) => line.includes('conditional Git deletion failed')));
  assert.ok(!logs.some((line) => line.includes('raw Git output')));
});

test('a real Git deletion leases one branch against its full remote SHA', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'openut-handoff-lease-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const bare = join(dir, 'remote.git');
  const writer = join(dir, 'writer');
  const shallow = join(dir, 'shallow');
  const ref = 'refs/heads/feat/work';
  const remote = pathToFileURL(bare).href;
  const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
  const commit = (message) => git(writer, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
    'commit', '--allow-empty', '-m', message);
  git(dir, 'init', '--bare', '--initial-branch=main', bare);
  git(dir, 'init', '--initial-branch=main', writer);
  commit('first');
  const oldHead = git(writer, 'rev-parse', 'HEAD');
  git(writer, 'push', remote, 'HEAD:refs/heads/main', `HEAD:${ref}`, 'HEAD:refs/heads/wake');
  git(dir, 'clone', '--depth=1', '--single-branch', '--branch=main', remote, shallow);
  commit('moved');
  const newHead = git(writer, 'rev-parse', 'HEAD');
  git(writer, 'push', remote, `HEAD:${ref}`);

  await assert.rejects(deleteHeadWithLease(remote, 'feat/work', oldHead, shallow));
  assert.equal(git(bare, 'rev-parse', ref), newHead);
  assert.throws(() => git(shallow, 'cat-file', '-e', newHead));
  await deleteHeadWithLease(remote, 'feat/work', newHead, shallow);
  assert.throws(() => git(bare, 'rev-parse', '--verify', ref));
  assert.equal(git(bare, 'rev-parse', 'refs/heads/main'), oldHead);
  assert.equal(git(bare, 'rev-parse', 'refs/heads/wake'), oldHead);
});

test('in a sweep, a hold on the owner\'s consent is lifted only by the owner in person, on that PR', async () => {
  const hold = () => comment('マージの条件: オーナーの了承', viaChatgpt);
  const make = (number, ...after) => {
    const p = pull(number);
    p.comments.push(hold());
    p.comments.push(approveBy(viaChatgpt, p.sha), ...after.map((f) => f()));
    return p;
  };
  const link = `https://github.com/${REPO}/issues/200#issuecomment-901`;
  const none = make(201);
  const byStranger = make(202, () => comment('マージの条件を確認: OK', null, 'stranger'));
  const byRole = make(203, () => comment('マージの条件を確認: OK', viaChatgpt));
  const relayed = make(204, () => comment(`マージの条件を確認: OK\n${link}`, viaChatgpt));
  const otherTopic = make(205, () => comment('了承します'));
  const inPerson = make(206, () => comment('マージの条件を確認: OK'));
  // The owner's consent on the needs-human Issue is not a confirmation on the PR.
  const ask = issue(200, 'オーナーへの確認', ['needs-human']);
  ask.comments.push({ ...comment('マージの条件を確認: OK'), id: 901 });
  const bodyHold = approved(207, { body: 'マージの条件: オーナーの了承' });
  bodyHold.comments.push(comment('マージの条件を確認: OK'));
  const all = [none, byStranger, byRole, relayed, otherTopic, inPerson, bodyHold];
  const world = fakeGitHub({ pulls: all, issues: [ask] });
  await sweep(world);
  assert.deepEqual(all.map((p) => p.merged), [false, false, false, false, false, true, false]);
});

test('CI that passes when it is run again on the same commit lets the merge go on', async () => {
  const p = approved(210, { ci: 'failure', labels: [] });
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  await sweep(world);
  assert.equal(p.merged, false);
  assert.equal(p.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length, 1);
  p.ci = 'success'; // the same SHA, run again
  p.comments.push(approveBy(viaChatgpt, p.sha));
  await sweep(world);
  assert.deepEqual([p.merged, p.labels], [true, []]);
});

test('a marker written by someone else does not silence a notice', async () => {
  const p = approved(215, { ci: 'failure', labels: [] });
  p.comments.push(comment(`<!-- handoff:ci-failed ${p.sha} -->`, null, 'stranger'));
  const world = fakeGitHub({ pulls: [p] });
  await sweep(world);
  assert.equal(p.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length, 1);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #215']);
});

test('a wake that could not be posted is sent by the next sweep: failed CI, conflict, backlog, red main', async () => {
  const red = approved(220, { ci: 'failure', labels: [] });
  let world = fakeGitHub({ pulls: [red] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  assert.deepEqual(world.state.wakes, []);
  await sweep(world);
  await sweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #220']);
  assert.deepEqual(red.labels, ['role:impl']);
  assert.equal(red.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length, 1);

  const conflict = approved(221, { mergeable: false, labels: [] });
  world = fakeGitHub({ pulls: [conflict] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  await sweep(world);
  await sweep(world);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #221']);
  assert.equal(conflict.comments.filter((c) => /競合/.test(c.body)).length, 1);

  // Backlog: the Issue keeps `backlog` until the wake is out, so it is found again
  // (even when the caps would now hold it back).
  world = fakeGitHub({
    pulls: [pull(231), pull(232)],
    issues: [issue(230, '担当: role:impl\n着手の条件: なし')],
  });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  assert.deepEqual(world.find(230).labels, ['backlog', 'role:impl']);
  world.state.pulls.push(pull(233)); // three implementation PRs are open by now
  await sweep(world);
  await sweep(world);
  assert.deepEqual(world.find(230).labels, ['role:impl']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:impl #230']);
  assert.equal(world.find(230).comments.filter((c) => /担当に渡しました/.test(c.body)).length, 1);

  world = fakeGitHub({ mainConclusion: 'failure' });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  await sweep(world);
  await sweep(world);
  const raised = world.state.issues.filter((i) => i.title.startsWith('main の CI または Windows build が失敗している'));
  assert.equal(raised.length, 1);
  assert.deepEqual(world.state.wakes, [`1: WAKE role:impl #${raised[0].number}`]);
});

test('the red-main Issue is closed when CI on main passes again, and the next failure raises a new one', async () => {
  const p = approved(240);
  // An Issue by someone else with the same title neither stands in for ours nor gets closed.
  const lookalike = issue(241, '<!-- handoff:red-main 1 -->', [], 'open', { author: 'stranger', title: 'main の CI が失敗している' });
  const world = fakeGitHub({ pulls: [p], issues: [lookalike], mainConclusion: 'failure' });
  await sweep(world);
  const raised = () => world.state.issues.filter((i) => i.number >= 900);
  assert.equal(raised().length, 1);
  assert.equal(p.merged, false);

  world.state.mainConclusion = 'success';
  world.state.mainRunId = 2;
  await sweep(world);
  assert.deepEqual([raised()[0].state, raised()[0].labels], ['closed', ['bug', 'ci']]);
  assertClassificationUnchanged(world);
  assert.match(raised()[0].comments.at(-1).body, /CI と Windows build が成功し、回復を確認/);
  assert.equal(lookalike.state, 'open');
  assert.equal(p.merged, true);

  world.state.mainConclusion = 'failure';
  world.state.mainRunId = 3;
  await sweep(world);
  assert.equal(raised().length, 2);
  assert.equal(raised()[1].state, 'open');
});

test('taking a cut-short release up again never gives the label a second time', async () => {
  // The design role starts on its label, so it can work although the wake failed:
  // it opened a PR and took its label off the Issue before the next sweep.
  let world = fakeGitHub({ issues: [issue(300, '担当: role:design\n着手の条件: なし')] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  assert.deepEqual(world.find(300).labels, ['backlog', 'role:design']);
  world.find(300).labels = ['backlog']; // handed on by the role
  await sweep(world);
  await sweep(world);
  assert.deepEqual(world.find(300).labels, []);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(world.find(300).comments.filter((c) => /担当に渡しました/.test(c.body)).length, 1);

  // The role has started (its comment is there) but still holds the Issue: the wake is sent, the label is left alone.
  world = fakeGitHub({ issues: [issue(301, '担当: role:design\n着手の条件: なし')] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  world.find(301).comments.push(comment('着手: 設計担当', viaClaude));
  await sweep(world);
  assert.deepEqual(world.find(301).labels, ['role:design']);
  assert.deepEqual(world.state.wakes, ['1: WAKE role:design #301']);
  assert.equal(world.find(301).events.filter((e) => e.event === 'labeled').length, 1);

  // The label could not be given at all: nothing was handed over, and the next sweep does all of it once.
  world = fakeGitHub({ issues: [issue(302, '担当: role:impl\n着手の条件: なし')] });
  world.state.failLabels = 1;
  await assert.rejects(sweep(world), /502/);
  assert.deepEqual([world.find(302).labels, world.state.wakes], [['backlog'], []]);
  await sweep(world);
  assert.deepEqual([world.find(302).labels, world.state.wakes], [['role:impl'], ['1: WAKE role:impl #302']]);

  // An Issue the PM put back into the backlog later is a new request.
  const again = issue(303, '担当: role:impl\n着手の条件: なし', ['backlog']);
  again.events = [
    { event: 'labeled', label: { name: 'role:impl' }, actor: { login: 'github-actions[bot]' }, created_at: tick() },
    { event: 'labeled', label: { name: 'backlog' }, actor: { login: OWNER }, created_at: tick() },
  ];
  world = fakeGitHub({ issues: [again] });
  await sweep(world);
  assert.deepEqual([again.labels, world.state.wakes], [['role:impl'], ['1: WAKE role:impl #303']]);

  // The same when the earlier label and the new request carry the same second: the order of the events decides.
  const sameSecond = issue(304, '担当: role:impl\n着手の条件: なし', ['backlog']);
  const at = tick();
  sameSecond.events = [
    { event: 'labeled', label: { name: 'backlog' }, actor: { login: OWNER }, created_at: at },
    { event: 'labeled', label: { name: 'role:impl' }, actor: { login: 'github-actions[bot]' }, created_at: at },
    { event: 'unlabeled', label: { name: 'role:impl' }, actor: { login: OWNER }, created_at: at },
    { event: 'labeled', label: { name: 'backlog' }, actor: { login: OWNER }, created_at: at },
  ];
  world = fakeGitHub({ issues: [sameSecond] });
  await sweep(world);
  assert.deepEqual([sameSecond.labels, world.state.wakes], [['role:impl'], ['1: WAKE role:impl #304']]);
});

test('taking a cut-short notice up again does not move a label the role has moved on', async () => {
  // CI failed on an approved design PR; the label was given, the wake failed.
  const p = approved(310, { ci: 'failure', files: ['docs/design/a.md'], labels: [] });
  let world = fakeGitHub({ pulls: [p] });
  world.state.failWakes = 1;
  await assert.rejects(sweep(world), /502/);
  assert.deepEqual(p.labels, ['role:design']);
  // The design role started on the label and passed the PR to the PM with a question, without a new commit.
  p.labels = ['role:pm'];
  await sweep(world);
  await sweep(world);
  assert.deepEqual(p.labels, ['role:pm']);
  assert.deepEqual(world.state.wakes, []);
  assert.equal(p.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length, 1);

  // The notice itself could not be posted: it is posted by the next sweep, and the role is not woken twice for nothing.
  const q = approved(311, { ci: 'failure', labels: [] });
  world = fakeGitHub({ pulls: [q] });
  world.state.failNoticeComments = 3;
  await assert.rejects(sweep(world), /502/);
  assert.deepEqual([q.labels, world.state.wakes], [['role:impl'], ['1: WAKE role:impl #311']]);
  q.labels = ['role:review']; // fixed nothing yet, but moved on
  await sweep(world);
  assert.deepEqual([q.labels, world.state.wakes.length], [['role:review'], 1]);
  assert.equal(q.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length, 1);

  // A label given before this approval (an earlier round) does not count as given now.
  const r = pull(312, { ci: 'failure', labels: [] });
  r.events = [{ event: 'labeled', label: { name: 'role:impl' }, actor: { login: 'github-actions[bot]' }, created_at: tick() }];
  r.comments.push(approveBy(viaChatgpt, r.sha));
  world = fakeGitHub({ pulls: [r] });
  await sweep(world);
  assert.deepEqual([r.labels, world.state.wakes], [['role:impl'], ['1: WAKE role:impl #312']]);
});

test('a locked wake PR is never opened: the job\'s account is refused, the owner\'s token writes', async () => {
  // A stand-in for the API: a locked conversation takes comments only from the owner's token.
  const server = () => {
    const state = { locked: true, comments: [], calls: [] };
    const reply = (status, data) => ({ ok: status < 300, status, text: async () => (data ? JSON.stringify(data) : '') });
    const fetchImpl = async (url, { method, headers, body }) => {
      const path = url.replace('https://api.github.com/repos/o/r', '');
      const token = headers.authorization.replace('Bearer ', '');
      state.calls.push(`${method} ${path} ${token}`);
      if (path === '/issues/1/lock') {
        state.locked = method === 'PUT';
        return reply(204);
      }
      if (state.locked && token !== 'owner') return reply(403, { message: 'Unable to create comment because issue is locked.' });
      state.comments.push(JSON.parse(body).body);
      return reply(201, { id: 1 });
    };
    return { state, fetchImpl };
  };
  let s = server();
  await assert.rejects(createClient({ repo: 'o/r', token: 'job', fetchImpl: s.fetchImpl }).wake(1, 'WAKE role:impl #9'), /403.*locked/);
  assert.deepEqual([s.state.calls, s.state.comments, s.state.locked], [['POST /issues/1/comments job'], [], true]);
  s = server();
  await createClient({ repo: 'o/r', token: 'job', wakeToken: 'owner', fetchImpl: s.fetchImpl }).wake(1, 'WAKE role:review #3');
  assert.deepEqual([s.state.calls, s.state.comments, s.state.locked], [['POST /issues/1/comments owner'], ['WAKE role:review #3'], true]);
});

test('with an events server, a wake reports the label with the job\'s OIDC token and writes no comment', async () => {
  const calls = [];
  const state = { notify: 200 };
  const fetchImpl = async (url, { method = 'GET', headers, body } = {}) => {
    calls.push(`${method} ${url} ${headers.authorization}${body ? ` ${body}` : ''}`);
    if (url.startsWith('https://token.example/')) return { ok: true, status: 200, json: async () => ({ value: 'oidc' }) };
    return { ok: state.notify < 300, status: state.notify, text: async () => 'refused' };
  };
  const events = {
    url: 'https://events.example/',
    audience: 'openut-handoff-events',
    idTokenUrl: 'https://token.example/id?x=1',
    idTokenRequestToken: 'request',
  };
  const gh = createClient({ repo: 'o/r', token: 'job', wakeToken: 'owner', events, fetchImpl });
  assert.equal(await gh.wake(1, 'WAKE role:impl #245'), true);
  assert.deepEqual(calls, [
    'GET https://token.example/id?x=1&audience=openut-handoff-events Bearer request',
    'POST https://events.example/notify Bearer oidc {"role":"role:impl","number":245}',
  ]);
  // The Claude-side roles start on the label itself: nothing is sent for them.
  calls.length = 0;
  assert.equal(await gh.wake(1, 'WAKE role:design #251'), false);
  assert.deepEqual(calls, []);
  // A refused report is an error, so the sweep takes the hand-off up again.
  state.notify = 401;
  await assert.rejects(gh.wake(1, 'WAKE role:review #252'), /POST \/notify -> 401 refused/);
  await assert.rejects(async () => gh.wake(1, 'hello'), /not a wake line/);
});

test('implementation and review wakes keep their OIDC event transport without a docs dispatch', async () => {
  const notifications = [];
  const client = createClient({
    repo: REPO,
    token: 'unused-job-token',
    events: {
      url: 'https://events.example',
      idTokenUrl: 'https://token.example/id?x=1',
      idTokenRequestToken: 'synthetic-request-token',
    },
    fetchImpl: async (url, options = {}) => {
      if (url.startsWith('https://token.example/'))
        return { ok: true, status: 200, json: async () => ({ value: 'synthetic-oidc' }) };
      assert.equal(url, 'https://events.example/notify');
      assert.equal(options.headers.authorization, 'Bearer synthetic-oidc');
      notifications.push(JSON.parse(options.body));
      return { ok: true, status: 200, text: async () => '' };
    },
  });
  await client.wake(1, 'WAKE role:impl #12');
  await client.wake(1, 'WAKE role:review #13');
  assert.deepEqual(notifications, [{ role: 'role:impl', number: 12 }, { role: 'role:review', number: 13 }]);
});

function workflowJob(workflow, name) {
  const job = workflow.match(new RegExp(`^  ${name}:\\n[\\s\\S]*?(?=^  [a-zA-Z0-9_-]+:\\n|(?![\\s\\S]))`, 'm'))?.[0];
  assert.ok(job, `missing workflow job ${name}`);
  return job.trimEnd();
}

test('the docs relay preserves permissions while PR reviewer notifications wait for the check gate', () => {
  const workflow = readFileSync(new URL('../workflows/handoff-events.yml', import.meta.url), 'utf8');
  const originalEvents = [
    'on:',
    '  issues:',
    '    types: [labeled]',
    '  pull_request_target:',
    '    types: [labeled]',
  ].join('\n');
  assert.equal(workflow.match(/^on:\n[\s\S]*?(?=^\S)/m)?.[0].trimEnd(), originalEvents);
  // This job is the established ChatGPT relay; DA-4 adds a separate job.
  const originalNotify = [
    '  notify:',
    '    if: >-',
    "      github.repository == 'Rytaryu/OpenUT' &&",
    "      (github.event.label.name == 'role:impl' ||",
    "       (github.event.label.name == 'role:review' && !github.event.pull_request))",
    '    runs-on: ubuntu-latest',
    '    timeout-minutes: 3',
    '    steps:',
    "      # Always the default branch: this job never runs a PR's code.",
    '      - uses: actions/checkout@v7',
    '        with:',
    '          ref: ${{ github.event.repository.default_branch }}',
    '          sparse-checkout: .github/scripts',
    '      - name: Report the label',
    '        env:',
    '          EVENTS_URL: https://openut-handoff-events.ryou79pd.workers.dev',
    '          ROLE: ${{ github.event.label.name }}',
    '          NUMBER: ${{ github.event.issue.number || github.event.pull_request.number }}',
    "          KIND: ${{ github.event.pull_request && 'pull_request' || 'issue' }}",
    '          TITLE: ${{ github.event.issue.title || github.event.pull_request.title }}',
    '        run: .github/scripts/notify-events.sh',
  ].join('\n');
  assert.equal(workflowJob(workflow, 'notify'), originalNotify);
  const docs = workflowJob(workflow, 'docs');
  assert.match(docs, /github\.event\.label\.name\s*==\s*['"]role:docs['"]/);
  assert.doesNotMatch(docs, /role:impl|role:review/);
  const permissions = docs.match(/^    permissions:\n((?:^      [^\n]*(?:\n|$))*)/m)?.[1];
  assert.ok(permissions);
  assert.deepEqual(permissions.trim().split('\n').map((line) => line.trim()), ['actions: write']);
  assert.doesNotMatch(docs, /actions\/checkout|secrets\./);
  assert.match(docs, /actions\/workflows\/docs-agent\.yml\/dispatches/);
  assert.match(docs, /ref=main/);
  assert.match(docs, /inputs\[number\]/);
  assert.match(docs, /github\.event\.issue\.number \|\| github\.event\.pull_request\.number/);
});

test('wakes that cannot be posted do not stop the sweep; the owner and the PM are told once, and the run fails', async () => {
  const red = approved(400, { ci: 'failure', labels: [] });
  const good = approved(401);
  const world = fakeGitHub({
    pulls: [red, good],
    issues: [issue(402, '担当: role:impl\n着手の条件: なし'), issue(403, '担当: role:design\n着手の条件: なし')],
  });
  world.state.failWakes = 99; // every wake is refused (a locked wake PR, no WAKE_TOKEN)
  await assert.rejects(sweep(world), /3 wake comment\(s\) could not be posted/);
  // Everything that needs no wake was done, and the labels were given.
  assert.equal(good.merged, true);
  assert.deepEqual(red.labels, ['role:impl']);
  assert.deepEqual(world.find(402).labels, ['backlog', 'role:impl']);
  assert.deepEqual(world.find(403).labels, ['backlog', 'role:design']);
  assert.deepEqual(world.state.wakes, []);
  const told = () => world.state.issues.filter((i) => i.title === '受け渡しの仕組みが、起動の合図を書けません');
  assert.equal(told().length, 1);
  assert.deepEqual(told()[0].labels, ['maintenance', 'automation', 'needs-human']);
  assert.deepEqual(world.state.calls.find(({ method, path }) => method === 'POST' && path === '/issues').body.labels,
    ['maintenance', 'automation', 'needs-human']);
  for (const line of ['WAKE role:impl #400', 'WAKE role:impl #402', 'WAKE role:design #403']) assert.ok(told()[0].body.includes(line), line);
  // Still refused: no second Issue, and nothing is given twice.
  await assert.rejects(sweep(world), /could not be posted/);
  assert.equal(told().length, 1);
  assert.equal(world.find(402).events.filter((e) => e.event === 'labeled').length, 1);
  // A new hand-off is refused too: it is added to the same Issue, once.
  world.state.issues.push(issue(404, '担当: role:ux\n着手の条件: なし'));
  await assert.rejects(sweep(world), /could not be posted/);
  await assert.rejects(sweep(world), /could not be posted/);
  assert.equal(told().length, 1);
  assert.deepEqual(world.find(404).labels, ['backlog', 'role:ux']);
  const added = told()[0].comments.filter((c) => c.body.includes('`WAKE role:ux #404`'));
  assert.equal(added.length, 1);
  assert.equal(told()[0].comments.some((c) => c.body.includes('`WAKE role:impl #402`')), false);
  // The fake refuses with a 502, not with the lock: no setting is asked for.
  assert.ok(!told()[0].body.includes('WAKE_TOKEN') && told()[0].body.includes('設定を変える必要はありません'));
  assert.ok(!added[0].body.includes('WAKE_TOKEN'));
  // Once wakes can be posted, the unfinished hand-offs are completed.
  world.state.failWakes = 0;
  await sweep(world);
  assert.deepEqual(world.state.wakes.sort(), ['1: WAKE role:design #403', '1: WAKE role:impl #400', '1: WAKE role:impl #402', '1: WAKE role:ux #404']);
  assert.deepEqual([world.find(402).labels, world.find(403).labels, world.find(404).labels], [['role:impl'], ['role:design'], ['role:ux']]);
  assert.equal(red.comments.filter((c) => /必須検査が通っていません/.test(c.body)).length, 1);
});

test('a wake refused by the lock asks for WAKE_TOKEN', async () => {
  const world = fakeGitHub({ issues: [issue(410, '担当: role:impl\n着手の条件: なし')] });
  world.gh.wake = async () => {
    throw new Error('POST /issues/1/comments -> 403 {"message":"Unable to create comment because issue is locked."}');
  };
  await assert.rejects(sweep(world), /could not be posted/);
  const told = world.state.issues.find((i) => i.title === '受け渡しの仕組みが、起動の合図を書けません');
  assert.ok(told.body.includes('WAKE_TOKEN') && told.body.includes('`WAKE role:impl #410`'));
  assert.ok(told.body.includes('ロックを外すことはありません'));
});

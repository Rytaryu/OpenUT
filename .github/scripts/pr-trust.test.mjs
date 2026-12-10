import assert from 'node:assert/strict';
import test from 'node:test';
import { DOCS_BOT_ID, isDocsAppPr, isTrustedPr, touchedPaths } from './pr-trust.mjs';

const REPO = 'Rytaryu/OpenUT';
const docsPr = () => ({
  user: { login: 'openut-docs[bot]', id: DOCS_BOT_ID, type: 'Bot' },
  head: { repo: { full_name: REPO } }, base: { repo: { full_name: REPO } },
});

test('the formal documentation App is limited to its identity, repository and complete path scope', () => {
  const pr = docsPr();
  assert.equal(isDocsAppPr(pr, REPO), true);
  assert.equal(isTrustedPr(pr, REPO, ['README.md', 'docs/guide/start.md']), true);
  for (const paths of [[], ['README.md', 'src/main.rs'], ['docs/guidebook.md'],
    ['docs/project/STATUS.md'], ['docs/guide/../outside.md'], ['docs/guide/'], [undefined], ['README.md\0']]) {
    assert.equal(isTrustedPr(pr, REPO, paths), false);
  }
  assert.equal(isTrustedPr(pr, REPO, null), false);
});

test('a matching login cannot replace the Bot type and numeric identity', () => {
  for (const change of [
    (pr) => { pr.user.id++; },
    (pr) => { pr.user.id = String(DOCS_BOT_ID); },
    (pr) => { pr.user.type = 'User'; },
    (pr) => { delete pr.user.type; },
    (pr) => { pr.user.login = 'another-docs[bot]'; },
  ]) {
    const pr = docsPr(); change(pr);
    assert.equal(isDocsAppPr(pr, REPO), false);
    assert.equal(isTrustedPr(pr, REPO, ['README.md']), false);
  }
});

test('forks, another base repository and use of the App in another repository are excluded', () => {
  for (const field of ['head', 'base']) {
    const pr = docsPr(); pr[field].repo.full_name = 'outside/OpenUT';
    assert.equal(isDocsAppPr(pr, REPO), false);
    assert.equal(isTrustedPr(pr, REPO, ['README.md']), false);
  }
  const elsewhere = docsPr();
  elsewhere.head.repo.full_name = elsewhere.base.repo.full_name = 'Rytaryu/Other';
  assert.equal(isDocsAppPr(elsewhere, 'Rytaryu/Other'), false);
});

test('renames cannot hide a changed path outside the App boundary', () => {
  const moved = touchedPaths([{ filename: 'docs/guide/copied.md', previous_filename: 'src/main.rs' }]);
  assert.deepEqual(moved, ['docs/guide/copied.md', 'src/main.rs']);
  assert.equal(isTrustedPr(docsPr(), REPO, moved), false);
  assert.equal(isTrustedPr(docsPr(), REPO,
    touchedPaths([{ filename: 'docs/guide/new.md', previous_filename: 'docs/guide/old.md' }])), true);
});

test('the existing owner path remains independent of documentation scope', () => {
  const pr = docsPr(); pr.user = { login: 'Rytaryu' };
  assert.equal(isTrustedPr(pr, REPO, ['src/main.rs']), true);
  pr.head.repo.full_name = 'outside/OpenUT';
  assert.equal(isTrustedPr(pr, REPO, ['src/main.rs']), false);
});

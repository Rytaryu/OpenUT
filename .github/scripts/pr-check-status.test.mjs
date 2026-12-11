import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { probe, safeGitHubClient } from './pr-check-status.mjs';
import { DOCS_BOT_ID } from './pr-trust.mjs';
import { BUILD_JOBS, CI_JOBS, CODEQL_JOBS, CODEQL_LANGUAGES, CODEQL_PATH } from './pr-checks.mjs';

const REPO = 'owner/openut';
const SHA = 'a'.repeat(40);
const BASE = 'b'.repeat(40);
const MERGE = 'c'.repeat(40);
const CHANGED = 'd'.repeat(40);
const START = '2026-12-09T03:00:00Z';
const AFTER = '2026-12-09T03:02:00Z';

function fixture(number = 809) {
  const pr = {
    number,
    state: 'open',
    draft: false,
    user: { login: 'owner' },
    head: { sha: SHA, repo: { full_name: REPO } },
    base: { ref: 'main', sha: BASE, repo: { full_name: REPO } },
    merge_commit_sha: MERGE,
  };
  const run = (id, extra = {}) => ({
    id, head_sha: SHA, status: 'completed', conclusion: 'success',
    created_at: START, run_started_at: START, run_attempt: 1, event: 'pull_request', ...extra,
  });
  const jobs = (names) => names.map((name, id) => ({
    id: id + 100, name, head_sha: SHA, status: 'completed', conclusion: 'success',
  }));
  const calls = [];
  const lines = [];
  let pullReads = 0;
  const world = { pr, calls, lines, repo: REPO, changeAfterRead: null, beforeRead: null,
    files: [{ filename: 'README.md' }], fileReads: 0, afterFileRead: null, fileApiError: null,
    alerts: [], apiError: null };
  const gh = {
    get: async (path) => {
      calls.push(['GET', path]);
      if (path === `/pulls/${number}`) {
        pullReads++;
        if (pullReads > 1) world.changeAfterRead?.(pr);
        world.beforeRead?.(pr, pullReads);
        return { ok: true, status: 200, data: structuredClone(pr) };
      }
      if (path === `/commits/${MERGE}`) {
        return { ok: true, status: 200, data: { parents: [{ sha: BASE }, { sha: SHA }] } };
      }
      throw new Error('Unexpected synthetic GET');
    },
    list: async (path) => {
      calls.push(['GET', path]);
      if (path === `/pulls/${number}/files`) {
        if (world.fileApiError) throw world.fileApiError;
        const files = structuredClone(world.files);
        world.fileReads++;
        world.afterFileRead?.(world.fileReads, pr);
        return files;
      }
      if (world.apiError && path.startsWith('/code-scanning/')) throw world.apiError;
      if (path.startsWith('/actions/workflows/ci.yml/runs?')) return [run(1)];
      if (path.startsWith('/actions/workflows/build.yml/runs?')) return [run(2)];
      if (path.startsWith('/actions/runs?')) return [run(3, { event: 'dynamic', path: CODEQL_PATH })];
      if (path === '/actions/runs/1/jobs?filter=all') return jobs(CI_JOBS);
      if (path === '/actions/runs/2/jobs?filter=all') return jobs(BUILD_JOBS);
      if (path === '/actions/runs/3/jobs?filter=all') return jobs(CODEQL_JOBS);
      if (path.startsWith(`/commits/${SHA}/check-runs?`)) return [{
        id: 10, name: 'CodeQL', head_sha: SHA, app: { slug: 'github-advanced-security' },
        status: 'completed', conclusion: 'success',
      }];
      if (path.startsWith('/code-scanning/analyses?')) {
        const ref = new URL(`https://api.github.com${path}`).searchParams.get('ref');
        return ref === `refs/pull/${number}/head` ? CODEQL_LANGUAGES.map((language, index) => ({
          id: index + 1, ref, commit_sha: SHA, created_at: AFTER, tool: { name: 'CodeQL' },
          category: `/language:${language}`, error: '',
        })) : [];
      }
      if (path.startsWith('/code-scanning/alerts?')) return structuredClone(world.alerts);
      throw new Error('Unexpected synthetic list');
    },
  };
  world.gh = gh;
  world.check = () => probe({ gh, repo: world.repo, numbers: [number], log: (line) => lines.push(line) });
  world.results = () => lines.map((line) => JSON.parse(line));
  return world;
}

function docsFixture() {
  const world = fixture(844);
  world.repo = 'Rytaryu/OpenUT';
  world.pr.user = { login: 'openut-docs[bot]', type: 'Bot', id: DOCS_BOT_ID };
  world.pr.head.repo.full_name = world.pr.base.repo.full_name = world.repo;
  world.pr.changed_files = 1;
  return world;
}

test('the formal documentation App receives the same six read-only check groups after full scope checks', async () => {
  const world = docsFixture();
  world.files = [{ filename: 'docs/guide/new.md', status: 'renamed', previous_filename: 'docs/guide/old.md' }];
  await world.check();
  const result = world.results().find((item) => item.number === 844);
  assert.equal(result.state, 'success');
  assert.equal(result.head, SHA);
  assert.equal(result.evidence.length, 6);
  assert.ok(result.evidence.every((item) => item.state === 'success'));
  assert.equal(world.fileReads, 2);
  assert.ok(world.calls.every(([method]) => method === 'GET'));
});

test('a matching Bot login, outside paths and forks never read security evidence', async () => {
  for (const change of [
    (world) => { world.pr.user.id++; },
    (world) => { world.pr.user.id = String(DOCS_BOT_ID); },
    (world) => { world.pr.user.type = 'User'; },
    (world) => { world.pr.head.repo.full_name = 'outside/fork'; },
    (world) => { world.pr.base.repo.full_name = 'Rytaryu/Other'; },
    (world) => { world.files = [{ filename: 'src/main.rs' }]; },
    (world) => { world.files = [{ filename: 'docs/guide/moved.md', previous_filename: 'src/main.rs' }]; },
  ]) {
    const world = docsFixture(); change(world);
    await world.check();
    assert.ok(world.results().every((item) => item.state !== 'success'));
    assert.equal(world.calls.some(([, path]) => path.startsWith('/code-scanning/')), false);
  }
});

test('incomplete or unreadable documentation file lists never publish success', async () => {
  for (const change of [
    (world) => { world.pr.changed_files = 2; },
    (world) => { delete world.pr.changed_files; },
    (world) => { world.files = []; },
    (world) => { world.files = [{ previous_filename: 'README.md' }]; },
    (world) => {
      world.pr.changed_files = 2;
      world.files = [{ filename: 'README.md' }, { filename: 'README.md' }];
    },
    (world) => { world.files = [{ filename: 'docs/guide/new.md', status: 'renamed' }]; },
    (world) => { world.files = [{ filename: 'docs/guide/new.md', status: 'renamed', previous_filename: '' }]; },
    (world) => { world.files = [null]; },
    (world) => { world.fileApiError = Object.assign(new Error('synthetic-private-response'), { status: 403 }); },
  ]) {
    const world = docsFixture(); change(world);
    await world.check();
    assert.ok(world.results().every((item) => item.state !== 'success'));
    assert.equal(world.calls.some(([, path]) => path.startsWith('/code-scanning/')), false);
    assert.doesNotMatch(world.lines.join('\n'), /synthetic-private-response/);
  }
});

test('documentation path and identity checks are repeated across the check snapshot', async () => {
  for (const change of [
    (world) => { world.changeAfterRead = (pr) => { pr.user.id++; }; },
    (world) => { world.changeAfterRead = (pr) => { pr.head.sha = CHANGED; }; },
    (world) => { world.afterFileRead = (reads) => { if (reads === 1) world.files = [{ filename: 'src/main.rs' }]; }; },
    (world) => { world.afterFileRead = (reads, pr) => { if (reads === 2) pr.base.sha = CHANGED; }; },
  ]) {
    const world = docsFixture(); change(world);
    await world.check();
    const result = world.results().find((item) => item.number === 844);
    assert.equal(result.state, 'pending');
    assert.equal(result.reason, 'snapshot-changed');
  }
});

test('an out-of-scope file on a later API page excludes the documentation PR', async () => {
  const repo = 'Rytaryu/OpenUT';
  const world = docsFixture();
  world.pr.changed_files = 101;
  const pages = [];
  const lines = [];
  let securityReads = 0;
  const gh = safeGitHubClient({ repo, token: 'synthetic-token', fetchImpl: async (url, init) => {
    assert.equal(init.method, 'GET');
    const target = new URL(url);
    let data;
    if (target.pathname.endsWith('/pulls/844')) data = world.pr;
    else if (target.pathname.endsWith('/pulls/844/files')) {
      const page = Number(target.searchParams.get('page'));
      pages.push(page);
      data = page === 1 ? Array.from({ length: 100 }, (_, index) => ({ filename: `docs/guide/${index}.md` }))
        : [{ filename: 'src/main.rs' }];
    } else { securityReads++; throw new Error('Unexpected security read'); }
    return new Response(JSON.stringify(data), { status: 200 });
  } });
  await probe({ gh, repo, numbers: [844], log: (line) => lines.push(JSON.parse(line)) });
  assert.deepEqual(pages, [1, 2]);
  assert.equal(securityReads, 0);
  assert.ok(lines.every((result) => result.state !== 'success'));
});

test('the read-only probe verifies a stable current head without changing labels or merging', async () => {
  const world = fixture();
  await world.check();
  const result = world.results().find((item) => item.number === world.pr.number);
  assert.equal(result.head, SHA);
  assert.equal(result.base, BASE);
  assert.equal(result.state, 'success');
  assert.equal(result.evidence.length, 6);
  assert.ok(result.evidence.every((item) => item.state === 'success'));
  assert.ok(world.calls.every(([method]) => method === 'GET'));
  assert.equal(world.calls.filter(([, path]) => path === '/pulls/809').length, 2);
});

test('the probe never publishes success after the target head or base changes during reads', async () => {
  for (const field of ['head', 'base']) {
    const world = fixture();
    world.changeAfterRead = (pr) => { pr[field].sha = CHANGED; };
    await world.check();
    const result = world.results().find((item) => item.number === world.pr.number);
    assert.equal(result.state, 'pending', field);
    assert.match(JSON.stringify(result), /snapshot-changed/);
  }
});

test('owner, repository, open and draft checks happen before reading security evidence', async () => {
  for (const change of [
    (pr) => { pr.user.login = 'someone-else'; },
    (pr) => { pr.head.repo.full_name = 'someone-else/openut'; },
    (pr) => { pr.base.repo.full_name = 'owner/another-repo'; },
    (pr) => { pr.state = 'closed'; },
    (pr) => { pr.draft = true; },
  ]) {
    const world = fixture();
    change(world.pr);
    await world.check();
    assert.ok(world.results().every((item) => item.state !== 'success'));
    assert.equal(world.calls.some(([, path]) => path.startsWith('/code-scanning/')), false);
  }
});

test('a PR changed to draft or closed during the check is never reported as ready', async () => {
  for (const change of [(pr) => { pr.draft = true; }, (pr) => { pr.state = 'closed'; }]) {
    const world = fixture();
    world.changeAfterRead = change;
    await world.check();
    assert.ok(world.results().every((item) => item.state !== 'success'));
  }
});

test('an API failure stays pending and exposes only a fixed reason and HTTP status', async () => {
  const world = fixture();
  world.apiError = Object.assign(new Error('private response token=synthetic-secret https://private.invalid'), {
    httpStatus: 403,
  });
  await world.check();
  const result = world.results().find((item) => item.number === world.pr.number);
  assert.equal(result.state, 'pending');
  assert.match(JSON.stringify(result), /403/);
  assert.doesNotMatch(world.lines.join('\n'), /private|synthetic-secret|https:/);
});

test('a security finding fails the probe without printing alert payloads or locations', async () => {
  const world = fixture();
  world.alerts = [{ number: 7, state: 'open',
    most_recent_instance: { location: { path: 'private-source-name.rs' },
      message: { text: 'synthetic confidential message' } } }];
  await world.check();
  assert.equal(world.results().find((item) => item.number === world.pr.number).state, 'failure');
  assert.doesNotMatch(world.lines.join('\n'), /private-source|confidential|most_recent_instance|location/);
});

test('the network client exposes only read operations and paginates within the repository', async () => {
  const calls = [];
  const client = safeGitHubClient({ repo: REPO, token: 'synthetic-token', fetchImpl: async (url, init) => {
    calls.push({ url: String(url), init });
    const page = Number(new URL(url).searchParams.get('page'));
    return new Response(JSON.stringify({ jobs: page === 1 ? Array.from({ length: 100 }, (_, id) => ({ id })) : [{ id: 100 }] }),
      { status: 200 });
  } });
  assert.equal(client.call, undefined);
  assert.equal(client.must, undefined);
  const result = await client.list('/actions/runs/1/jobs?filter=all');
  assert.equal(result.length, 101);
  assert.equal(calls.length, 2);
  for (const { url, init } of calls) {
    assert.equal(new URL(url).origin, 'https://api.github.com');
    assert.ok(new URL(url).pathname.startsWith('/repos/owner/openut/'));
    assert.equal(init.method, 'GET');
    assert.equal(new URL(url).searchParams.get('per_page'), '100');
  }
});

test('the client does not forward credentials to an absolute or parent path', async () => {
  let fetched = 0;
  const client = safeGitHubClient({ repo: REPO, token: 'synthetic-token', fetchImpl: async () => {
    fetched++;
    throw new Error('Unexpected fetch');
  } });
  for (const path of ['https://outside.invalid/path', '//outside.invalid/path', '/../another-repo/pulls/1']) {
    await assert.rejects(client.list(path));
  }
  assert.equal(fetched, 0);
});

test('HTTP and malformed list errors never include response payloads', async () => {
  for (const [status, body] of [[403, { message: 'synthetic-private-token' }], [200, { message: 'synthetic-private-token' }]]) {
    const client = safeGitHubClient({ repo: REPO, token: 'synthetic-token', fetchImpl: async () => (
      new Response(JSON.stringify(body), { status })
    ) });
    await assert.rejects(client.list('/code-scanning/analyses'), (error) => {
      assert.doesNotMatch(error.message, /synthetic-private-token|synthetic-token/);
      return true;
    });
  }
});

test('the diagnostic workflow has only read permissions and only checks trusted PRs', () => {
  const workflow = readFileSync(new URL('../workflows/pr-check-status.yml', import.meta.url), 'utf8');
  // Product PRs need a rerunnable diagnostic even if the connector cannot
  // read Code Scanning or dispatch workflows directly.
  const trigger = workflow.split('  pull_request:')[1].split('  workflow_dispatch:')[0];
  assert.match(trigger, /types: \[opened, synchronize, reopened, ready_for_review\]/);
  assert.doesNotMatch(trigger, /paths(?:-ignore)?:/);
  assert.doesNotMatch(workflow, /run: node \.github\/scripts\/handoff\.mjs|DRY_RUN|EVENTS_URL/);
  const permissions = workflow.match(/^permissions:\n((?:[ \t]+[^\n]+\n)+)/m)?.[1];
  assert.ok(permissions);
  assert.deepEqual(permissions.trim().split('\n').map((line) => line.trim()).sort(), [
    'actions: read', 'checks: read', 'contents: read', 'pull-requests: read', 'security-events: read',
  ]);
  assert.doesNotMatch(workflow, /^\s*id-token:|^\s*[\w-]+:\s*write\b/m);
  assert.doesNotMatch(workflow, /pull_request_target|\$\{\{\s*secrets\./);
  assert.match(workflow, /github\.event\.pull_request\.user\.login == github\.repository_owner/);
  assert.match(workflow, /github\.event\.pull_request\.head\.repo\.full_name == github\.repository/);
  assert.match(workflow, /github\.event\.pull_request\.base\.repo\.full_name == github\.repository/);
  assert.match(workflow, /github\.repository == 'Rytaryu\/OpenUT'/);
  assert.match(workflow, /github\.event\.pull_request\.user\.login == 'openut-docs\[bot\]'/);
  assert.match(workflow, /github\.event\.pull_request\.user\.type == 'Bot'/);
  assert.match(workflow, new RegExp(`github\\.event\\.pull_request\\.user\\.id == ${DOCS_BOT_ID}\\b`));
  assert.match(workflow, /persist-credentials: false/);
  assert.match(workflow, /sparse-checkout: \.github\/scripts/);
  assert.match(workflow, /CURRENT_PR: \$\{\{ github\.event\.pull_request\.number \}\}/);
  assert.match(workflow, /PROBE_COMMIT: \$\{\{ steps\.reader\.outputs\.sha \}\}/);
  assert.match(workflow, /id: reader\n\s*run: echo "sha=\$\(git rev-parse HEAD\)" >> "\$GITHUB_OUTPUT"/);
  assert.match(workflow, /run: node \.github\/scripts\/pr-check-status\.mjs/);
  const source = readFileSync(new URL('./pr-check-status.mjs', import.meta.url), 'utf8');
  assert.doesNotMatch(source, /import[^\n]+['"][^'"]*handoff\.mjs['"]/);
});

test('App candidate code cannot choose the reader that verifies its own file scope', () => {
  const workflow = readFileSync(new URL('../workflows/pr-check-status.yml', import.meta.url), 'utf8');
  const expression = workflow.match(/^\s*ref: \$\{\{ (.+) \}\}$/m)?.[1];
  assert.ok(expression);
  // This checkout expression uses only property access, equality and boolean
  // operators, which have the same result for these fixed GitHub contexts.
  const readerRef = new Function('github', `return (${expression});`);
  for (const [login, expected] of [['Rytaryu', SHA], ['openut-docs[bot]', 'main'], ['outside', 'main'], [undefined, 'main']]) {
    const context = { repository_owner: 'Rytaryu', event: { repository: { default_branch: 'main' },
      pull_request: { user: { login }, head: { sha: SHA } } } };
    assert.equal(readerRef(context), expected, String(login));
  }
});

function runCli(extraEnv = {}, docs = false) {
  const script = fileURLToPath(new URL('./pr-check-status.mjs', import.meta.url));
  const repo = docs ? 'Rytaryu/OpenUT' : REPO;
  // Supply a complete read-only API in the child process. Invalid CLI input
  // must fail before any read; valid input cannot reach the network either.
  const harness = `
    import { pathToFileURL } from 'node:url';
    const sha = ${JSON.stringify(SHA)};
    const base = ${JSON.stringify(BASE)};
    const start = ${JSON.stringify(START)};
    const after = ${JSON.stringify(AFTER)};
    const repo = ${JSON.stringify(repo)};
    const docs = ${JSON.stringify(docs)};
    const ciJobs = ${JSON.stringify(CI_JOBS)};
    const buildJobs = ${JSON.stringify(BUILD_JOBS)};
    const codeqlJobs = ${JSON.stringify(CODEQL_JOBS)};
    const languages = ${JSON.stringify(CODEQL_LANGUAGES)};
    const codeqlPath = ${JSON.stringify(CODEQL_PATH)};
    const run = (id, extra = {}) => ({ id, head_sha: sha, created_at: start,
      run_started_at: start, status: 'completed', conclusion: 'success',
      event: 'pull_request', run_attempt: 1, ...extra });
    const jobs = (names) => names.map((name) => ({ name, head_sha: sha,
      status: 'completed', conclusion: 'success' }));
    const pr = (number, extra = {}) => ({ number, state: 'open', draft: false,
      user: { login: repo.split('/')[0] }, head: { sha, repo: { full_name: repo } },
      base: { ref: 'main', sha: base, repo: { full_name: repo } }, ...extra });
    const documentationPr = (number) => pr(number, { changed_files: 1,
      user: { login: 'openut-docs[bot]', id: ${DOCS_BOT_ID}, type: 'Bot' } });
    globalThis.fetch = async (url, init) => {
      if (init.method !== 'GET') throw new Error('Unexpected synthetic mutation');
      const target = new URL(url);
      const path = target.pathname.replace('/repos/' + repo, '');
      let data;
      const number = /^\\/pulls\\/(\\d+)$/.exec(path)?.[1];
      if (number) data = docs && [844, 845].includes(Number(number)) ? documentationPr(Number(number)) : pr(Number(number));
      else if (path === '/pulls') data = [pr(809), pr(1), pr(810, { draft: true }),
        pr(812, { user: { login: 'outside' } }),
        pr(813, { head: { sha, repo: { full_name: 'outside/fork' } } }),
        ...(docs ? [documentationPr(844), documentationPr(845),
          pr(846, { user: { login: 'openut-docs[bot]', id: ${DOCS_BOT_ID} + 1, type: 'Bot' } })] : [])];
      else if (path === '/pulls/844/files') data = [{ filename: 'README.md' }];
      else if (path === '/pulls/845/files') data = [{ filename: 'src/main.rs' }];
      else if (path === '/actions/workflows/ci.yml/runs') data = { workflow_runs: [run(1)] };
      else if (path === '/actions/workflows/build.yml/runs') data = { workflow_runs: [run(2)] };
      else if (path === '/actions/runs') data = { workflow_runs: [run(3, { event: 'dynamic', path: codeqlPath })] };
      else if (path === '/actions/runs/1/jobs') data = { jobs: jobs(ciJobs) };
      else if (path === '/actions/runs/2/jobs') data = { jobs: jobs(buildJobs) };
      else if (path === '/actions/runs/3/jobs') data = { jobs: jobs(codeqlJobs) };
      else if (path === '/commits/' + sha + '/check-runs') data = { check_runs: [{ id: 10,
        name: 'CodeQL', head_sha: sha, app: { slug: 'github-advanced-security' },
        status: 'completed', conclusion: 'success' }] };
      else if (path === '/code-scanning/analyses') {
        const ref = target.searchParams.get('ref');
        data = languages.map((language, index) => ({ id: index + 1, ref,
          commit_sha: sha, created_at: after, tool: { name: 'CodeQL' },
          category: '/language:' + language, error: '' }));
      } else if (path === '/code-scanning/alerts') data = [];
      else throw new Error('Unexpected synthetic endpoint');
      return new Response(JSON.stringify(data), { status: 200 });
    };
    process.argv[1] = ${JSON.stringify(script)};
    await import(pathToFileURL(process.argv[1]).href);
  `;
  return execFileSync(process.execPath, ['--input-type=module', '-e', harness], {
    encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'],
    env: { ...process.env, GITHUB_REPOSITORY: repo, GITHUB_TOKEN: 'synthetic-token',
      TARGET_PRS: '809', CURRENT_PR: '', PROBE_COMMIT: SHA, ...extraEnv },
  });
}

test('the CLI adds its own PR, deduplicates targets and labels the reader source commit', () => {
  const lines = runCli({ TARGET_PRS: '809,809', CURRENT_PR: '811' }).trim().split('\n').map(JSON.parse);
  assert.deepEqual(lines.map((item) => item.number), [809, 811]);
  assert.ok(lines.every((item) => item.state === 'success' && item.source === SHA));
  assert.doesNotMatch(JSON.stringify(lines), /synthetic-token|authorization/);
  const unknownSource = runCli({ PROBE_COMMIT: 'synthetic-private-value' }).trim().split('\n').map(JSON.parse);
  assert.ok(unknownSource.every((item) => !Object.hasOwn(item, 'source')));
  assert.doesNotMatch(JSON.stringify(unknownSource), /synthetic-private/);
});

test('the CLI rejects malformed, unsafe and former wake PR targets before API reads', () => {
  for (const env of [
    { TARGET_PRS: '809;bad' }, { TARGET_PRS: '1' }, { TARGET_PRS: '-1' },
    { TARGET_PRS: '9007199254740992' }, { CURRENT_PR: '811;bad' },
  ]) {
    assert.throws(() => runCli(env), (error) => {
      assert.notEqual(error.status, 0);
      assert.doesNotMatch(String(error.stderr), /synthetic-token|Unexpected synthetic/);
      return true;
    });
  }
});

test('all-open diagnostics discover eligible owner PRs and preserve the current PR target', () => {
  const lines = runCli({ TARGET_PRS: 'all-open', CURRENT_PR: '811' }).trim().split('\n').map(JSON.parse);
  assert.deepEqual(lines.map((item) => item.number), [809, 811]);
  assert.ok(lines.every((item) => item.state === 'success' && item.source === SHA));
});

test('all-open diagnostics include the formal docs App while rejecting its out-of-scope PR and an impostor', () => {
  const lines = runCli({ TARGET_PRS: 'all-open' }, true).trim().split('\n').map(JSON.parse);
  assert.deepEqual(lines.map((item) => item.number), [809, 844, 845]);
  assert.ok(lines.filter((item) => [809, 844].includes(item.number))
    .every((item) => item.state === 'success' && item.evidence.length === 6 && item.source === SHA));
  assert.equal(lines.find((item) => item.number === 845).state, 'pending');
  assert.doesNotMatch(JSON.stringify(lines), /synthetic-token|authorization/);
});


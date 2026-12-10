// Read-only, trusted-PR diagnostics. This job has no write/OIDC permissions and
// deliberately never imports the privileged handoff runner.
import { pathToFileURL } from 'node:url';
import { readPrChecks } from './pr-checks.mjs';
import { isDocsAppPr, isTrustedPr, touchedPaths } from './pr-trust.mjs';

const fullSha = (value) => typeof value === 'string' && /^[0-9a-f]{40}$/.test(value);
const validRepo = (value) => typeof value === 'string' && /^[\w.-]+\/[\w.-]+$/.test(value)
  && value.split('/').every((part) => part !== '.' && part !== '..');
const httpStatus = (error) => {
  const value = error?.httpStatus ?? error?.status;
  return Number.isInteger(value) && value >= 100 && value <= 599 ? value : undefined;
};
const fixedError = (status) => Object.assign(new Error('GitHub read unavailable'),
  httpStatus({ status }) === undefined ? {} : { httpStatus: status });

export function safeGitHubClient({ repo, token, fetchImpl = fetch }) {
  if (!validRepo(repo)) throw new Error('Invalid repository');
  const prefix = `/repos/${repo}/`;
  const urlFor = (path) => {
    if (typeof path !== 'string' || !path.startsWith('/') || path.startsWith('//')) throw fixedError();
    let decoded;
    try { decoded = decodeURIComponent(path.split('?')[0]); } catch { throw fixedError(); }
    if (decoded.includes('\\') || decoded.split('/').some((part) => part === '.' || part === '..')) throw fixedError();
    const url = new URL(`https://api.github.com/repos/${repo}${path}`);
    if (url.origin !== 'https://api.github.com' || !url.pathname.startsWith(prefix)) throw fixedError();
    return url;
  };
  const get = async (path) => {
    const url = urlFor(path);
    let response;
    try {
      response = await fetchImpl(url, { method: 'GET', redirect: 'error',
        headers: { authorization: `Bearer ${token}`, accept: 'application/vnd.github+json',
          'x-github-api-version': '2022-11-28' }, signal: AbortSignal.timeout(20_000) });
    } catch { throw fixedError(); }
    if (!response.ok) return { ok: false, status: response.status, data: null };
    try { return { ok: true, status: response.status, data: await response.json() }; }
    catch { throw fixedError(response.status); }
  };
  const list = async (path) => {
    // Validate before constructing the query so even malformed caller input
    // cannot move a credential-bearing request to another origin/repository.
    const url = urlFor(path);
    const result = [];
    for (let page = 1; ; page++) {
      url.searchParams.set('per_page', '100');
      url.searchParams.set('page', String(page));
      const relative = url.pathname.slice(`/repos/${repo}`.length) + url.search;
      const response = await get(relative);
      if (!response.ok) throw fixedError(response.status);
      const data = response.data;
      const items = Array.isArray(data) ? data : data?.check_runs ?? data?.workflow_runs ?? data?.jobs;
      if (!Array.isArray(items)) throw fixedError(response.status);
      result.push(...items);
      if (items.length < 100) return result;
    }
  };
  return { get, list };
}

function eligible(pr, repo) {
  return pr?.state === 'open' && pr.draft === false
    && (pr.user?.login === repo.split('/')[0] || isDocsAppPr(pr, repo))
    && pr.head?.repo?.full_name === repo && pr.base?.repo?.full_name === repo
    && fullSha(pr.head.sha) && fullSha(pr.base.sha);
}

async function docsPaths(gh, pr, repo) {
  if (!isDocsAppPr(pr, repo)) return [];
  const files = await gh.list(`/pulls/${pr.number}/files`);
  if (!Array.isArray(files) || !Number.isSafeInteger(pr.changed_files) || pr.changed_files < 1
      || files.length !== pr.changed_files || files.some((file) => !file
        || typeof file.filename !== 'string' || file.filename === ''
        || (file.previous_filename !== undefined && typeof file.previous_filename !== 'string'))) {
    throw fixedError();
  }
  return touchedPaths(files).sort();
}

const names = new Set(['CI', 'Windows build', 'CodeQL analysis', 'CodeQL result',
  'CodeQL upload', 'CodeQL alerts', 'CodeQL 未実行']);
const states = new Set(['success', 'failure', 'pending']);
function safeEvidence(evidence) {
  return evidence.filter((item) => names.has(item.name) && states.has(item.state)).map((item) => ({
    name: item.name, state: item.state,
    ...(typeof item.reason === 'string' && /^[a-z][a-z-]+$/.test(item.reason) ? { reason: item.reason } : {}),
    ...(httpStatus(item) === undefined ? {} : { httpStatus: httpStatus(item) }),
    ...(Number.isSafeInteger(item.run) && item.run > 0 ? { run: item.run } : {}),
    ...(Number.isSafeInteger(item.attempt) && item.attempt > 0 ? { attempt: item.attempt } : {}),
    ...(['head', 'merge'].includes(item.refMode) ? { refMode: item.refMode } : {}),
  }));
}

export async function probe({ gh, repo, numbers, log = console.log, sourceSha }) {
  if (!validRepo(repo) || !Array.isArray(numbers) || numbers.some((number) => !Number.isSafeInteger(number)
    || number <= 1)) throw new Error('Invalid probe target');
  const results = [];
  for (const number of [...new Set(numbers)]) {
    let result = { number, state: 'pending', reason: 'target-ineligible' };
    try {
      const before = await gh.get(`/pulls/${number}`);
      if (!before.ok) throw fixedError(before.status);
      const pr = before.data;
      if (eligible(pr, repo)) {
        const paths = await docsPaths(gh, pr, repo);
        if (isTrustedPr(pr, repo, paths)) {
          const checks = await readPrChecks(gh, pr);
          const finalPaths = await docsPaths(gh, pr, repo);
          const after = await gh.get(`/pulls/${number}`);
          if (!after.ok) throw fixedError(after.status);
          result = { number, head: pr.head.sha, base: pr.base.sha,
            state: checks.state, evidence: safeEvidence(checks.evidence) };
          if (!eligible(after.data, repo) || !isTrustedPr(after.data, repo, finalPaths)
              || after.data.head.sha !== pr.head.sha || after.data.base.sha !== pr.base.sha
              || after.data.base.ref !== pr.base.ref || after.data.changed_files !== pr.changed_files
              || JSON.stringify(paths) !== JSON.stringify(finalPaths)) {
            result.state = 'pending';
            result.reason = 'snapshot-changed';
          }
        }
      }
    } catch (error) {
      result = { number, state: 'pending', reason: 'api-unreadable',
        ...(httpStatus(error) === undefined ? {} : { httpStatus: httpStatus(error) }) };
    }
    if (fullSha(sourceSha)) result.source = sourceSha;
    results.push(result);
    log(JSON.stringify(result));
  }
  return results;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const raw = (process.env.TARGET_PRS ?? 'all-open').trim();
  const current = process.env.CURRENT_PR;
  const explicit = raw === 'all-open' ? null : raw.split(/[\s,]+/).filter(Boolean);
  if ((current && !/^\d+$/.test(current)) || (explicit && (!explicit.length
      || explicit.some((value) => !/^\d+$/.test(value))))) throw new Error('Invalid probe targets');
  const repo = process.env.GITHUB_REPOSITORY;
  const gh = safeGitHubClient({ repo, token: process.env.GITHUB_TOKEN });
  const targets = explicit?.map(Number) ?? (await gh.list('/pulls?state=open'))
    .filter((pr) => pr.number > 1 && eligible(pr, repo)).map((pr) => pr.number);
  if (current) targets.push(Number(current));
  await probe({ gh, repo, numbers: targets, sourceSha: process.env.PROBE_COMMIT });
}

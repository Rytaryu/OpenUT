// Read-only verification of the latest PR commit. This runs from the default
// branch, never from the PR, and treats absent or unreadable evidence as pending.
export const CODEQL_PATH = 'dynamic/github-code-scanning/codeql';
export const CI_JOBS = ['verify (ubuntu-latest)', 'verify (windows-latest)', 'hand-off scripts',
  'release checksum (ubuntu-latest)', 'release checksum (windows-latest)'];
export const BUILD_JOBS = ['build (windows-latest)'];
export const CODEQL_JOBS = ['Analyze (actions)', 'Analyze (javascript-typescript)', 'Analyze (rust)'];
export const CODEQL_LANGUAGES = ['actions', 'javascript-typescript', 'rust'];

const failed = (value) => ['failure', 'timed_out', 'startup_failure', 'action_required'].includes(value);
const time = (value) => Number.isFinite(Date.parse(value)) ? Date.parse(value) : 0;
export function newestRun(runs) {
  return [...runs].sort((a, b) => time(b.run_started_at ?? b.created_at) - time(a.run_started_at ?? a.created_at)
    || time(b.created_at) - time(a.created_at) || (b.id ?? 0) - (a.id ?? 0))[0] ?? null;
}

export function workflowState(run, jobs, required) {
  if (!run) return 'pending';
  if (run.status === 'completed' && failed(run.conclusion)) return 'failure';
  if (run.status !== 'completed' || run.conclusion !== 'success') return 'pending';
  // A failed-jobs-only retry omits previously successful jobs from its attempt.
  // Read all jobs in this one workflow run and let the newest execution of
  // each required job decide; a new skipped/cancelled job never inherits green.
  const all = required.map((name) => jobs.filter((job) => job.name === name
    && (job.run_id === undefined || job.run_id === run.id)
    && (job.head_sha === undefined || job.head_sha === run.head_sha))
    .sort((a, b) => (b.id ?? 0) - (a.id ?? 0) || (b.run_attempt ?? 0) - (a.run_attempt ?? 0))[0]);
  if (all.some((job) => job?.status === 'completed' && failed(job.conclusion))) return 'failure';
  return all.every((job) => job?.status === 'completed' && job.conclusion === 'success') ? 'success' : 'pending';
}

export function analysisState(analyses, { sha, ref, startedAt }) {
  const eligible = analyses.filter((analysis) => analysis.tool?.name === 'CodeQL'
    && analysis.ref === ref && analysis.commit_sha === sha
    && time(analysis.created_at) >= time(startedAt));
  const newest = new Map();
  for (const analysis of eligible.sort((a, b) => time(b.created_at) - time(a.created_at) || b.id - a.id)) {
    const language = CODEQL_LANGUAGES.find((name) => analysis.category?.endsWith(`/language:${name}`));
    if (language && !newest.has(language)) newest.set(language, analysis);
  }
  if ([...newest.values()].some((analysis) => typeof analysis.error === 'string' && analysis.error.trim())) return 'failure';
  return CODEQL_LANGUAGES.every((language) => newest.get(language)?.error === '') ? 'success' : 'pending';
}

export function codeqlCheckState(checks, sha) {
  const check = [...checks].filter((item) => item.name === 'CodeQL' && item.head_sha === sha
    && item.app?.slug === 'github-advanced-security')
    .sort((a, b) => (b.id ?? 0) - (a.id ?? 0))[0];
  if (check?.status === 'completed' && failed(check.conclusion)) return 'failure';
  return check?.status === 'completed' && check.conclusion === 'success' ? 'success' : 'pending';
}

const fullSha = (sha) => typeof sha === 'string' && /^[0-9a-f]{40}$/.test(sha);
const statusOf = (error) => {
  const value = error?.httpStatus ?? error?.status;
  return Number.isInteger(value) && value >= 100 && value <= 599 ? value : undefined;
};
const unreadable = (name, error) => ({ name, state: 'pending', reason: 'api-unreadable',
  ...(statusOf(error) === undefined ? {} : { httpStatus: statusOf(error) }) });
const runDetails = (run) => ({
  ...(Number.isSafeInteger(run?.id) && run.id > 0 ? { run: run.id } : {}),
  attempt: Number.isSafeInteger(run?.run_attempt) && run.run_attempt > 0 ? run.run_attempt : 1,
});

function workflowReason(run, jobs, names, state) {
  if (!run) return 'workflow-missing';
  if (state === 'success') return 'workflow-verified';
  if (state === 'failure') return 'workflow-failed';
  if (run.status !== 'completed') return 'workflow-incomplete';
  if (run.conclusion !== 'success') return 'workflow-not-successful';
  const newest = names.map((name) => jobs.filter((job) => job.name === name
    && (job.run_id === undefined || job.run_id === run.id)
    && (job.head_sha === undefined || job.head_sha === run.head_sha))
    .sort((a, b) => (b.id ?? 0) - (a.id ?? 0))[0]);
  return newest.some((job) => !job) ? 'job-missing' : 'job-not-successful';
}

function analysisEvidence(analyses, options) {
  const eligible = analyses.filter((item) => item.tool?.name === 'CodeQL'
    && item.ref === options.ref && item.commit_sha === options.sha
    && time(item.created_at) >= time(options.startedAt));
  const state = analysisState(analyses, options);
  return { state, reason: state === 'success' ? 'analysis-verified'
    : state === 'failure' ? 'analysis-error'
      : eligible.length ? 'analysis-incomplete' : 'current-analysis-missing',
  present: eligible.length > 0 };
}

/** Returns fixed reason codes and numeric HTTP statuses, never API error or alert data. */
export async function readPrChecks(gh, pr, { ciWorkflow = 'ci.yml', buildWorkflow = 'build.yml', main = 'main' } = {}) {
  const sha = pr.head.sha;
  const headRef = `refs/pull/${pr.number}/head`;
  const mergeRef = `refs/pull/${pr.number}/merge`;
  const evidence = [];
  let apiComplete = true;
  const read = async (name, operation) => {
    try { const value = await operation(); evidence.push({ name, ...value }); return value; }
    catch (error) { apiComplete = false; const value = unreadable(name, error); evidence.push(value); return value; }
  };
  const list = async (path) => {
    const items = await gh.list(path);
    if (!Array.isArray(items)) throw new Error('Invalid list response');
    return items;
  };
  // A missing ref is expected when default setup uses the other PR ref form.
  const optionalAnalyses = async (ref) => {
    try { return await list(`/code-scanning/analyses?ref=${encodeURIComponent(ref)}&tool_name=CodeQL`); }
    catch (error) { if (statusOf(error) === 404) return []; throw error; }
  };
  for (const [name, workflow, required] of [
    ['CI', ciWorkflow, CI_JOBS], ['Windows build', buildWorkflow, BUILD_JOBS],
  ]) {
    await read(name, async () => {
      const runs = await list(`/actions/workflows/${workflow}/runs?head_sha=${sha}`);
      const run = newestRun(runs.filter((item) => item.head_sha === sha && item.event !== 'schedule'
        && ['pull_request', 'workflow_dispatch'].includes(item.event)));
      const jobs = run ? await list(`/actions/runs/${run.id}/jobs?filter=all`) : [];
      const state = workflowState(run, jobs, required);
      return { state, reason: workflowReason(run, jobs, required, state), ...runDetails(run) };
    });
  }
  let run;
  await read('CodeQL analysis', async () => {
    const allRuns = await list(`/actions/runs?head_sha=${sha}`);
    run = newestRun(allRuns.filter((item) => item.head_sha === sha && item.path === CODEQL_PATH
      && item.event === 'dynamic'));
    const jobs = run ? await list(`/actions/runs/${run.id}/jobs?filter=all`) : [];
    const state = workflowState(run, jobs, CODEQL_JOBS);
    return { state, reason: workflowReason(run, jobs, CODEQL_JOBS, state), ...runDetails(run) };
  });
  await read('CodeQL result', async () => {
    const state = codeqlCheckState(await list(`/commits/${sha}/check-runs?filter=latest`), sha);
    return { state, reason: state === 'success' ? 'check-verified' : state === 'failure' ? 'check-failed' : 'check-incomplete' };
  });
  let selectedRef = headRef;
  let refMode = 'head';
  await read('CodeQL upload', async () => {
    // Default setup uploads the current head ref. Only fall back when this
    // exact snapshot has no analyses; never join languages from two snapshots.
    const options = { sha, ref: headRef, startedAt: run?.created_at };
    const head = analysisEvidence(await optionalAnalyses(headRef), options);
    if (head.present) return { state: head.state, reason: head.reason, refMode };
    if (!fullSha(pr.merge_commit_sha)) return { state: 'pending', reason: 'merge-commit-missing', refMode };
    const merge = await gh.get(`/commits/${pr.merge_commit_sha}`);
    if (!merge.ok) {
      apiComplete = false;
      return unreadable('CodeQL upload', { httpStatus: merge.status });
    }
    if (merge.data.parents?.length !== 2 || merge.data.parents[0].sha !== pr.base.sha
        || merge.data.parents[1].sha !== sha) return { state: 'pending', reason: 'merge-parent-mismatch', refMode };
    selectedRef = mergeRef;
    refMode = 'merge';
    const candidate = analysisEvidence(await optionalAnalyses(mergeRef),
      { sha: pr.merge_commit_sha, ref: mergeRef, startedAt: run?.created_at });
    return { state: candidate.state, reason: candidate.reason, refMode };
  });
  await read('CodeQL alerts', async () => {
    const alerts = await list(`/code-scanning/alerts?state=open&ref=${encodeURIComponent(selectedRef)}&tool_name=CodeQL`);
    return { state: alerts.length ? 'failure' : 'success', reason: alerts.length ? 'open-alerts' : 'alerts-clear', refMode };
  });
  // Retargeting a stacked PR with GITHUB_TOKEN does not necessarily start
  // default-setup CodeQL. Once both ordinary workflows have succeeded, an
  // absent run needs an author action, not indefinite silent polling. Do this
  // only after every API read succeeded; unreadable evidence remains pending.
  if (!run && apiComplete && pr.base.ref === main && evidence.slice(0, 2).every((item) => item.state === 'success')) {
    Object.assign(evidence[2], { name: 'CodeQL 未実行', state: 'failure', reason: 'codeql-not-started' });
  }
  const state = evidence.some((item) => item.state === 'failure') ? 'failure'
    : evidence.length === 6 && evidence.every((item) => item.state === 'success') ? 'success' : 'pending';
  return { state, evidence };
}

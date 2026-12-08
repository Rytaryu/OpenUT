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

export function analysisState(analyses, { sha, mergeSha, ref, startedAt }) {
  const eligible = analyses.filter((analysis) => analysis.tool?.name === 'CodeQL'
    && analysis.ref === ref && [sha, mergeSha].filter(Boolean).includes(analysis.commit_sha)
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

/** Returns only fixed reason codes and trusted Actions URLs, never alert data. */
export async function readPrChecks(gh, pr, { ciWorkflow = 'ci.yml', buildWorkflow = 'build.yml', main = 'main' } = {}) {
  const sha = pr.head.sha;
  const ref = `refs/pull/${pr.number}/merge`;
  const evidence = [];
  try {
    for (const [name, workflow, required] of [
      ['CI', ciWorkflow, CI_JOBS], ['Windows build', buildWorkflow, BUILD_JOBS],
    ]) {
      const runs = await gh.list(`/actions/workflows/${workflow}/runs?head_sha=${sha}`);
      const run = newestRun(runs.filter((item) => item.head_sha === sha && item.event !== 'schedule'
        && ['pull_request', 'workflow_dispatch'].includes(item.event)));
      const jobs = run ? await gh.list(`/actions/runs/${run.id}/jobs?filter=all`) : [];
      evidence.push({ name, state: workflowState(run, jobs, required), run: run?.id, attempt: run?.run_attempt ?? 1 });
    }
    const allRuns = await gh.list(`/actions/runs?head_sha=${sha}`);
    const run = newestRun(allRuns.filter((item) => item.head_sha === sha && item.path === CODEQL_PATH
      && item.event === 'dynamic'));
    const jobs = run ? await gh.list(`/actions/runs/${run.id}/jobs?filter=all`) : [];
    evidence.push({ name: 'CodeQL analysis', state: workflowState(run, jobs, CODEQL_JOBS),
      run: run?.id, attempt: run?.run_attempt ?? 1 });
    const checks = await gh.list(`/commits/${sha}/check-runs?filter=latest`);
    evidence.push({ name: 'CodeQL result', state: codeqlCheckState(checks, sha) });
    // Default setup can record SARIF against the synthetic PR merge commit.
    // Accept it only when both parents still match this PR's current head/base.
    let mergeSha = null;
    if (/^[0-9a-f]{40}$/.test(pr.merge_commit_sha ?? '')) {
      const merge = await gh.get(`/commits/${pr.merge_commit_sha}`);
      if (merge.ok && merge.data.parents?.length === 2 && merge.data.parents[0].sha === pr.base.sha
          && merge.data.parents[1].sha === sha) mergeSha = pr.merge_commit_sha;
    }
    const analyses = await gh.list(`/code-scanning/analyses?ref=${encodeURIComponent(ref)}&tool_name=CodeQL`);
    evidence.push({ name: 'CodeQL upload', state: analysisState(analyses,
      // A failed-jobs-only retry may reuse successful language analyses from
      // the same run, but a newly created run needs its own fresh uploads.
      { sha, mergeSha, ref, startedAt: run?.created_at }) });
    const alerts = await gh.list(`/code-scanning/alerts?state=open&ref=${encodeURIComponent(ref)}&tool_name=CodeQL`);
    if (!Array.isArray(alerts)) throw new Error('Invalid CodeQL alert response');
    evidence.push({ name: 'CodeQL alerts', state: alerts.length ? 'failure' : 'success' });
    // Retargeting a stacked PR with GITHUB_TOKEN does not necessarily start
    // default-setup CodeQL. Once both ordinary workflows have succeeded, an
    // absent run needs an author action, not indefinite silent polling. Do this
    // only after every API read succeeded; unreadable evidence remains pending.
    if (!run && pr.base.ref === main && evidence.slice(0, 2).every((item) => item.state === 'success')) {
      Object.assign(evidence[2], { name: 'CodeQL 未実行', state: 'failure', reason: 'codeql-not-started' });
    }
  } catch {
    evidence.push({ name: 'GitHub API', state: 'pending' });
  }
  const state = evidence.some((item) => item.state === 'failure') ? 'failure'
    : evidence.length === 6 && evidence.every((item) => item.state === 'success') ? 'success' : 'pending';
  return { state, evidence };
}

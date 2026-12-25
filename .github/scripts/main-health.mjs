// Main checks must cover the current tip. Windows build may reuse a proven
// ancestor's package after documentation-only changes because of its path filters.
const BOT = 'github-actions[bot]';
const MAIN_EVENTS = new Set(['push', 'schedule', 'workflow_dispatch']);
const failed = (conclusion) => ['failure', 'timed_out', 'startup_failure', 'action_required'].includes(conclusion);
const time = (value) => Number.isFinite(Date.parse(value)) ? Date.parse(value) : 0;
const attempt = (run) => Number.isSafeInteger(run?.run_attempt) && run.run_attempt > 0 ? run.run_attempt : 1;
const runId = (run) => Number.isSafeInteger(run?.id) && run.id > 0;
const record = (workflow, run) => `<!-- handoff:main-failed ${encodeURIComponent(workflow)} ${run.id} ${attempt(run)} -->`;
const notification = (workflow, run) => `<!-- handoff:main-notified ${encodeURIComponent(workflow)} ${run.id} ${attempt(run)} -->`;

function retryClaimRef(failure, sha, main) {
  const run = failure.run;
  const prior = failure.priorSuccess;
  if (typeof failure.workflow !== 'string' || !failure.workflow || Buffer.byteLength(failure.workflow) > 255
      || !/^[\da-f]{40}$/.test(sha ?? '') || !runId(run) || !runId(prior)
      || run.head_sha !== sha || prior.head_sha !== sha || prior.id >= run.id
      || run.head_branch !== main || prior.head_branch !== main
      || run.event !== 'schedule' || run.status !== 'completed' || run.run_attempt !== 1
      || run.conclusion !== 'startup_failure' || prior.status !== 'completed' || prior.conclusion !== 'success') return null;
  const workflow = Buffer.from(failure.workflow).toString('base64url');
  return `refs/heads/automation/main-retry/${workflow}/${run.id}-attempt-1`;
}

const matchesClaim = (claim, ref, sha) => claim?.ref === ref
  && claim.object?.type === 'commit' && claim.object.sha === sha;
const errorStatus = (error) => Number.isInteger(error?.status) && error.status >= 100 && error.status <= 599
  ? error.status : 'unknown';

async function claimMainRetry(gh, failure, sha, main, log) {
  const ref = retryClaimRef(failure, sha, main);
  if (!ref) { log('Main CI retry claim rejected: invalid snapshot'); return false; }
  try {
    // Creating a ref is atomic, unlike listing Issues or observing a run's
    // eventually updated attempt. Only the successful creator owns this retry.
    const created = await gh.call('POST', '/git/refs', { ref, sha });
    if (!created.ok) throw Object.assign(new Error('Retry claim was not created'), { status: created.status });
    if (created.status === 201 && matchesClaim(created.data, ref, sha)) return true;
    log('Main CI retry claim rejected: creation response did not verify the exact ref and SHA');
  } catch (error) {
    if (errorStatus(error) === 422) {
      try {
        const existing = await gh.must('GET', `/git/ref/${ref.slice('refs/'.length)}`);
        log(`Main CI retry claim ${matchesClaim(existing, ref, sha) ? 'already exists' : 'has an unexpected ref or SHA'}`);
      } catch (readError) {
        log(`Main CI retry claim read failed (HTTP ${errorStatus(readError)})`);
      }
    } else {
      // A lost response may have created the ref. Never infer ownership or
      // retry this write; the normal incident path records the uncertainty.
      log(`Main CI retry claim creation failed (HTTP ${errorStatus(error)})`);
    }
  }
  // Claims intentionally remain: deleting one would permit stale-event replay.
  return false;
}

export function mainCheckState(runs, main, mainSha = null) {
  const eligible = runs.filter((run) => run.head_branch === main && MAIN_EVENTS.has(run.event) && runId(run)
      && (!mainSha || run.head_sha === mainSha))
    // Main's later-created run can cover newer branch history. Retrying an
    // older run still tests its original commit, even if it starts last.
    .sort((a, b) => time(b.created_at) - time(a.created_at) || b.id - a.id || attempt(b) - attempt(a));
  const latest = eligible[0];
  if (latest?.status === 'completed' && latest.conclusion === 'success') return { state: 'success', run: latest };
  const lastCompleted = eligible.find((run) => run.status === 'completed'
    && (run.conclusion === 'success' || failed(run.conclusion)));
  // A queued rerun, cancellation or skip cannot clear a known failure.
  if (lastCompleted && failed(lastCompleted.conclusion)) {
    // A typed startup failure on a periodic check of a known SHA is eligible
    // for one failed-job retry. Ordinary failures and timeouts need investigation.
    const priorSuccess = mainSha && lastCompleted === latest && latest.event === 'schedule'
      && latest.run_attempt === 1 && latest.conclusion === 'startup_failure'
      ? eligible.slice(1).find((run) => run.id < latest.id && run.status === 'completed' && run.conclusion === 'success')
      : undefined;
    return { state: 'failure', run: lastCompleted, ...(priorSuccess && { priorSuccess }) };
  }
  return { state: 'pending', run: latest ?? null };
}

function documentationPath(path) {
  // UI icons, sounds and texts are built into the executable, despite their docs path.
  return typeof path === 'string' && !/^docs\/design\/ui\/(?:icons|sound|text)\//.test(path)
    && (/^docs\/.+/.test(path) || /^[^/]+\.md$/i.test(path));
}

async function canReuseWindowsBuild(gh, previousSha, sha) {
  if (!/^[\da-f]{40}$/i.test(previousSha)) return false;
  try {
    const comparison = await gh.must('GET', `/compare/${previousSha}...${sha}`);
    const files = comparison?.files;
    // GitHub exposes at most 300 changed files on the first compare page.
    // A capped or absent list cannot prove that all paths are documentation.
    return comparison?.status === 'ahead' && comparison.merge_base_commit?.sha === previousSha
      && Array.isArray(files) && files.length < 300 && files.every((file) =>
        documentationPath(file?.filename)
        && (file?.status !== 'renamed' && file?.previous_filename === undefined
          || documentationPath(file?.previous_filename)));
  } catch {
    return false;
  }
}

export async function readMainHealth(gh, { main, ciWorkflow = 'ci.yml', buildWorkflow = 'build.yml' }) {
  const workflows = [{ name: 'CI', workflow: ciWorkflow, currentTip: true },
    ...(buildWorkflow ? [{ name: 'Windows build', workflow: buildWorkflow, currentTip: false }] : [])];
  let sha = null;
  try {
    const tip = await gh.must('GET', `/commits/${encodeURIComponent(main)}`);
    if (/^[\da-f]{40}$/i.test(tip?.sha)) sha = tip.sha;
  } catch {
    // Unreadable tip means neither merge nor recovery can be verified.
  }
  let needsCiRun = false;
  let needsBuildRun = false;
  const checks = [];
  for (const { currentTip, ...item } of workflows) {
    try {
      if (!sha) throw new Error('Main SHA unavailable');
      const filter = currentTip ? `&head_sha=${sha}` : '';
      const runs = await gh.list(`/actions/workflows/${encodeURIComponent(item.workflow)}/runs?branch=${encodeURIComponent(main)}${filter}`);
      if (!Array.isArray(runs)) throw new Error('Invalid workflow response');
      let check = mainCheckState(runs, main, sha);
      if (currentTip) {
        needsCiRun = runs.length === 0;
      } else if (!check.run) {
        const previous = mainCheckState(runs, main);
        if (previous.state === 'success' && await canReuseWindowsBuild(gh, previous.run.head_sha, sha)) {
          check = previous;
        } else {
          needsBuildRun = true;
        }
      }
      checks.push({ ...item, ...check });
    } catch {
      checks.push({ ...item, state: 'pending', run: null });
    }
  }
  const failures = checks.filter((check) => check.state === 'failure');
  return { state: failures.length ? 'failure' : checks.every((check) => check.state === 'success') ? 'success' : 'pending',
    sha, needsCiRun, needsBuildRun, checks, failures };
}

export function isMainIncident(issue) {
  return !issue.pull_request && issue.user?.login === BOT
    && /<!-- handoff:(?:main-health|red-main [1-9]\d*|main-failed [^\s]+ [1-9]\d* [1-9]\d*) -->/.test(issue.body ?? '');
}

function failureRecords(issue, comments, ciWorkflow) {
  const texts = [issue.body ?? '', ...comments.filter((comment) => comment.user?.login === BOT).map((comment) => comment.body ?? '')];
  const records = [];
  for (const text of texts) {
    for (const match of text.matchAll(/<!-- handoff:main-failed ([^\s]+) ([1-9]\d*) ([1-9]\d*) -->/g)) {
      let workflow;
      try { workflow = decodeURIComponent(match[1]); } catch { continue; }
      const id = Number(match[2]);
      const runAttempt = Number(match[3]);
      if (Number.isSafeInteger(id) && Number.isSafeInteger(runAttempt)) records.push({ workflow, id, attempt: runAttempt });
    }
    // Compatibility with the incident body emitted before build monitoring.
    for (const match of text.matchAll(/<!-- handoff:red-main ([1-9]\d*) -->/g)) {
      const id = Number(match[1]);
      if (Number.isSafeInteger(id)) records.push({ workflow: ciWorkflow, id, attempt: 1 });
    }
  }
  return records;
}

export function mainIncidentRecovered(issue, comments, health, { ciWorkflow = 'ci.yml' } = {}) {
  if (!isMainIncident(issue) || health.state !== 'success') return false;
  const records = failureRecords(issue, comments, ciWorkflow);
  return records.length > 0 && records.every((failure) => {
    const check = health.checks.find((item) => item.workflow === failure.workflow);
    return check?.state === 'success' && (check.run.id > failure.id
      || (check.run.id === failure.id && attempt(check.run) > failure.attempt));
  });
}

function directiveTargets(body, expression, closingIssues, nativeClosures) {
  // Reuse handoff's Markdown parser, rather than maintaining a second fence/
  // indentation parser. Only complete directive lines become closing syntax
  // in this temporary string; the PR itself never receives closing keywords.
  const translated = (body ?? '').replace(expression, 'Closes #$1');
  return new Set([...closingIssues(translated)].filter((number) => !nativeClosures.has(number)));
}

// This exception only admits a candidate to the normal approval/check/hold/
// mergeability checks. It never authorizes merging by itself. A repair must
// not close its incident on merge: GitHub's native auto-close runs separately
// from handoff, before the new main checks can establish recovery.
export function isMainRepair(pr, incidents, { main, repo, closingIssues, closingIssuesIncludingCode }) {
  const owner = repo.split('/')[0];
  if (typeof closingIssues !== 'function' || typeof closingIssuesIncludingCode !== 'function') return false;
  if (pr.draft || pr.user?.login !== owner || pr.base?.ref !== main || pr.head?.repo?.full_name !== repo) return false;
  const active = new Set(incidents.filter((issue) => issue.state === 'open' && isMainIncident(issue)).map((issue) => issue.number));
  const nativeClosures = new Set(closingIssuesIncludingCode(pr.body));
  if ([...nativeClosures].some((number) => active.has(number))) return false;
  const targets = directiveTargets(pr.body, /^修復対象[:：][ \t]*#([1-9]\d*)[ \t]*\r?$/gm, closingIssues, nativeClosures);
  const references = directiveTargets(pr.body, /^Refs[ \t]+#([1-9]\d*)[ \t]*\r?$/gm, closingIssues, nativeClosures);
  return [...targets].some((number) => active.has(number) && references.has(number));
}

/** One open incident covers CI and build failures, including later failed runs.
 * Callback setRole/wake retain handoff's existing labeling and delivery rules.
 * Returned protectedIssueNumbers must be excluded from generic PR auto-close.
 */
export async function syncMainIncidents(gh, {
  health, repo, main, sign, setRole, wake, log = () => {}, ciWorkflow = 'ci.yml',
}) {
  const issues = (await gh.list('/issues?state=all&sort=created&direction=desc')).filter(isMainIncident);
  const openIncidents = issues.filter((issue) => issue.state === 'open');
  const protectedIssueNumbers = new Set(openIncidents.map((issue) => issue.number));
  if (health.state === 'failure') {
    const retry = health.failures.length === 1 ? health.failures[0] : null;
    if (retry?.workflow === ciWorkflow && retry.priorSuccess && openIncidents.length === 0
        && !issues.some((issue) => failureRecords(issue, [], ciWorkflow).some((old) =>
          old.workflow === retry.workflow && old.id === retry.run.id))) {
      const { id, head_sha: sha, run_attempt: runAttempt, conclusion } = retry.run;
      const evidence = `${retry.workflow} run ${id} attempt ${runAttempt} ${sha} (${conclusion}, same-SHA success ${retry.priorSuccess.id})`;
      if (await claimMainRetry(gh, retry, health.sha, main, log)) {
        try {
          await gh.must('POST', `/actions/runs/${id}/rerun-failed-jobs`);
          log(`Main CI failed jobs retry requested: ${evidence}`);
          return { openIncidents, protectedIssueNumbers, mergeBlocked: true };
        } catch (error) {
          log(`Main CI failed jobs retry request failed: ${evidence} (HTTP ${errorStatus(error)})`);
        }
      }
    }
    let incident = [...openIncidents].sort((a, b) => a.number - b.number)[0];
    // A failure deliberately closed by a human is not recreated for that run.
    const unreported = health.failures.filter((failure) => !issues.some((issue) => issue.state === 'closed'
      && failureRecords(issue, [], ciWorkflow).some((old) => old.workflow === failure.workflow
        && old.id === failure.run.id && old.attempt === attempt(failure.run))));
    if (!incident && unreported.length) {
      const details = unreported.map((failure) => `${failure.name}: https://github.com/${repo}/actions/runs/${failure.run.id}`).join('\n');
      const markers = unreported.map((failure) => record(failure.workflow, failure.run)).join('\n');
      incident = await gh.must('POST', '/issues', {
        title: `${main} の CI または Windows build が失敗している`,
        labels: ['bug', 'ci', 'role:impl'],
        body: `${main} の検査が失敗しています。\n\n${details}\n\n実装担当は原因を調査し、修復PRの本文に「修復対象: #<このIssueの番号>」と「Refs #<このIssueの番号>」をそれぞれ独立した行で書いてください。コードブロックには入れず、このIssueをマージ時に閉じるキーワードは書かないでください。通常のレビューと最新コミットの必須検査が通った修復PRだけは、ほかのPRを停止したままマージできます。修復後のmainのCIとWindows buildで回復を確認してから、このIssueを閉じます。\n\n${sign}\n<!-- handoff:main-health -->\n${markers}`,
      });
      openIncidents.push(incident);
      protectedIssueNumbers.add(incident.number);
    }
    if (incident) {
      const comments = await gh.list(`/issues/${incident.number}/comments`);
      const done = health.failures.every((failure) => comments.some((comment) => comment.user?.login === BOT
        && ((comment.body ?? '').includes(notification(failure.workflow, failure.run))
          || ((incident.body ?? '').includes(`<!-- handoff:red-main ${failure.run.id} -->`)
            && (comment.body ?? '').includes(`<!-- handoff:woke ${incident.number} -->`)))));
      if (!done) {
        await setRole(incident.number, incident.labels.map((label) => typeof label === 'string' ? label : label.name), 'role:impl');
        if (await wake('role:impl', incident.number)) {
          const details = health.failures.map((failure) => `${failure.name}: https://github.com/${repo}/actions/runs/${failure.run.id}`).join('\n');
          const markers = health.failures.flatMap((failure) => [record(failure.workflow, failure.run), notification(failure.workflow, failure.run)]).join('\n');
          await gh.must('POST', `/issues/${incident.number}/comments`, {
            body: `実装担当に検査の失敗を渡しました。\n\n${details}\n\n${sign}\n${markers}`,
          });
        }
      }
      log(`#${incident.number}: main checks failed; normal merges paused`);
    }
  } else if (health.state === 'success') {
    for (const incident of openIncidents) {
      const comments = await gh.list(`/issues/${incident.number}/comments`);
      if (!mainIncidentRecovered(incident, comments, health, { ciWorkflow })) continue;
      await gh.must('POST', `/issues/${incident.number}/comments`, {
        body: `${main} の CI と Windows build が成功し、回復を確認したので閉じます。\n\n${sign}`,
      });
      await setRole(incident.number, incident.labels.map((label) => typeof label === 'string' ? label : label.name), null);
      await gh.must('PATCH', `/issues/${incident.number}`, { state: 'closed', state_reason: 'completed' });
      incident.state = 'closed';
      log(`#${incident.number}: main checks recovered`);
    }
  }
  const remaining = openIncidents.filter((issue) => issue.state === 'open');
  // A newer-started retry can succeed on an older ancestor without recovering
  // the run recorded in an open incident. Its green result cannot unblock
  // ordinary merges until every recorded failure has actually recovered.
  return { openIncidents: remaining, protectedIssueNumbers,
    mergeBlocked: health.state !== 'success' || remaining.length > 0 };
}

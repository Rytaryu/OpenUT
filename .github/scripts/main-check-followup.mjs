// A main check explicitly dispatches a new sweep: workflow_run delivery alone
// cannot sustain an arbitrarily long sequence of bot merges. The source run is
// only a wake-up hint; handoff must still read every existing merge gate.
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';

const MAIN_EVENTS = new Set(['push', 'schedule', 'workflow_dispatch']);
const WORKFLOWS = new Set(['.github/workflows/ci.yml', '.github/workflows/build.yml']);
const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const fullSha = (sha) => typeof sha === 'string' && /^[a-f0-9]{40}$/.test(sha);
const positiveId = (value) => /^[1-9]\d*$/.test(String(value)) && Number.isSafeInteger(Number(value));
const transient = (error) => error?.status === undefined || [408, 429, 500, 502, 503, 504].includes(error.status);

function sourceInput({ repo, main, runId, runAttempt, sha }) {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo ?? '') || !main
      || !positiveId(runId) || !positiveId(runAttempt) || !fullSha(sha)) {
    throw new Error('Invalid main-check follow-up source');
  }
  return { repo, main, runId: Number(runId), runAttempt: Number(runAttempt), sha };
}

async function retry(operation, { sleep, log, deadline, now = Date.now }) {
  for (let n = 1; ; n++) {
    if (deadline !== undefined && now() >= deadline) throw new Error('Main-check follow-up timed out');
    try { return await operation(); } catch (error) {
      // Never print API bodies, which can contain private diagnostic details.
      const status = Number.isInteger(error?.status) ? error.status : 'network';
      log(`Main-check follow-up API attempt ${n}/3 failed (HTTP ${status})`);
      if (!transient(error) || n === 3) throw new Error(`Main-check follow-up API unavailable (HTTP ${status})`);
      await sleep(n * 1000);
    }
  }
}

async function readSource(gh, source, options) {
  const run = await retry(() => gh.must('GET', `/actions/runs/${source.runId}`), options);
  // Only runs of the trusted main workflows may request this special wait.
  // PR events, fork runs, a different rerun attempt, and user-supplied claims
  // about success cannot authorize a sweep or impersonate a completed check.
  if (run?.id !== source.runId || run.run_attempt !== source.runAttempt
      || run.repository?.full_name !== source.repo || run.head_repository?.full_name !== source.repo
      || !WORKFLOWS.has(run.path) || !MAIN_EVENTS.has(run.event)
      || run.head_branch !== source.main || run.head_sha !== source.sha) {
    options.log(`Main-check follow-up ignored: source run ${source.runId} does not match`);
    return null;
  }
  const tip = await retry(() => gh.must('GET', `/commits/${encodeURIComponent(source.main)}`), options);
  if (!fullSha(tip?.sha)) throw new Error('Main-check follow-up could not verify the current main SHA');
  if (tip.sha !== source.sha) {
    options.log(`Main-check follow-up ignored: source run ${source.runId} is for an old main SHA`);
    return null;
  }
  return run;
}

export async function notifyMainCheck({ gh, repo, main = 'main', runId, runAttempt, sha,
  eventName, ref, sleep = pause, log = console.log }) {
  const source = sourceInput({ repo, main, runId, runAttempt, sha });
  if (!MAIN_EVENTS.has(eventName) || ref !== `refs/heads/${main}`) return false;
  const options = { sleep, log };
  const run = await readSource(gh, source, options);
  if (!run || run.event !== eventName) return false;
  // A lost dispatch response can produce at most three duplicate sweeps.
  // Existing serialized, idempotent sweeps prevent duplicate merges. There is
  // no self-dispatch and no new CI/build run just for a notification.
  await retry(() => gh.must('POST', '/actions/workflows/handoff.yml/dispatches', {
    ref: main,
    inputs: { source_run_id: String(source.runId), source_run_attempt: String(source.runAttempt), source_sha: sha },
  }), options);
  log(`Main-check follow-up dispatched: run ${source.runId} attempt ${source.runAttempt} ${sha}`);
  return true;
}

export async function waitForMainCheck({ gh, repo, main = 'main', runId, runAttempt, sha,
  sleep = pause, log = console.log, now = Date.now }) {
  if ([runId, runAttempt, sha].every((value) => value === undefined || value === '')) return true;
  const source = sourceInput({ repo, main, runId, runAttempt, sha });
  const options = { sleep, log, now, deadline: now() + 90_000 };
  // The notifier dispatches before its own workflow can be marked completed.
  // Re-read that exact run and main tip for up to 87 seconds, without treating
  // a running workflow, stale SHA, timeout or API failure as a green check.
  for (let n = 0; n < 30; n++) {
    const run = await readSource(gh, source, options);
    if (!run) return false;
    if (now() >= options.deadline) throw new Error('Main-check follow-up timed out');
    if (run.status === 'completed') {
      log(`Main-check source completed: run ${source.runId} attempt ${source.runAttempt} ${run.conclusion}`);
      // Failure and cancellation still require the existing health/repair
      // logic. Completion is permission to reevaluate, never to merge.
      return true;
    }
    if (!['queued', 'in_progress', 'waiting', 'pending', 'requested'].includes(run.status)) {
      throw new Error('Main-check follow-up source has an unknown status');
    }
    if (n < 29) await sleep(3000);
  }
  throw new Error(`Main-check follow-up timed out waiting for run ${source.runId}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const { createClient } = await import('./handoff.mjs');
    const { GITHUB_TOKEN, REPO, GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GITHUB_SHA, GITHUB_EVENT_NAME, GITHUB_REF } = process.env;
    if (!GITHUB_TOKEN) throw new Error('GITHUB_TOKEN is required');
    await notifyMainCheck({
      gh: createClient({ repo: REPO, token: GITHUB_TOKEN,
        fetchImpl: (url, options) => fetch(url, { ...options, signal: AbortSignal.timeout(10_000) }) }),
      repo: REPO, runId: GITHUB_RUN_ID, runAttempt: GITHUB_RUN_ATTEMPT,
      sha: GITHUB_SHA, eventName: GITHUB_EVENT_NAME, ref: GITHUB_REF,
    });
  } catch (error) {
    console.error(`::warning::${error.message}`);
    process.exitCode = 1;
  }
}

// Keep the executable entry separate from the pure follow-up helpers imported
// by handoff: importing the executable from handoff would create an async cycle.
import { createClient } from './handoff.mjs';
import { notifyMainCheck } from './main-check-followup.mjs';

try {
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

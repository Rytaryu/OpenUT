import { spawnSync } from 'node:child_process';
import { readdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const testDirectories = ['.github/scripts', 'tools/handoff-events'];
const previewTest = '.github/scripts/capture-egui.test.mjs';
const checksumTest = '.github/scripts/release-checksum.test.mjs';

// Discover new tests by default. These exclusions describe optional work and
// the checksum job that CI already runs on both Linux and Windows.
export function selectScriptTests(root, profile = 'local') {
  if (!['local', 'ci'].includes(profile)) throw new Error(`Unknown script test profile: ${profile}`);
  const files = testDirectories.flatMap((directory) => readdirSync(join(root, directory))
    .filter((name) => name.endsWith('.test.mjs'))
    .map((name) => `${directory}/${name}`))
    .filter((file) => file !== previewTest && (profile !== 'ci' || file !== checksumTest))
    .sort();
  if (files.length === 0) throw new Error('No required script tests found');
  return files;
}

function main(args) {
  const profile = args.length === 0 ? 'local'
    : args.length === 2 && args[0] === '--profile' ? args[1] : null;
  if (!profile) throw new Error('Usage: node .github/scripts/check-script-tests.mjs [--profile local|ci]');
  const root = fileURLToPath(new URL('../../', import.meta.url));
  const files = selectScriptTests(root, profile);
  console.log(`Running ${files.length} required script test files (${profile})`);
  const result = spawnSync(process.execPath, ['--test', ...files], { cwd: root, stdio: 'inherit' });
  if (result.error) throw result.error;
  process.exitCode = result.status ?? 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}

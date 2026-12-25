import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';

const repository = fileURLToPath(new URL('../../', import.meta.url));
// Embedded by src/update/provenance.rs. Earlier releases have it at the same path.
const trustedRootPath = 'src/update/provenance/trusted_root.json';

export function isReleaseVersion(version) {
  if (typeof version !== 'string') return false;
  const match = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/.exec(version);
  return !!match && (!match[4] || match[4].split('.').every(value =>
    !/^[0-9]+$/.test(value) || value === '0' || !value.startsWith('0')));
}

// Every 0.x.y version is a beta and 1.0.0 is the first stable release (RELEASE.md, section 2).
// GitHub marks betas and any suffixed version as a pre-release.
export function isPrerelease(version) {
  if (!isReleaseVersion(version)) throw new Error('the package version must be SemVer without build metadata');
  return version.startsWith('0.') || version.includes('-');
}

// SemVer precedence for the versions that isReleaseVersion accepts.
export function compareVersions(left, right) {
  const parts = version => {
    const [core, ...suffix] = version.split('-');
    return [core.split('.'), suffix.length ? suffix.join('-').split('.') : null];
  };
  const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  const [[leftCore, leftSuffix], [rightCore, rightSuffix]] = [parts(left), parts(right)];
  for (const [index, value] of leftCore.entries()) {
    if (value !== rightCore[index]) return order(Number(value), Number(rightCore[index]));
  }
  if (!leftSuffix || !rightSuffix) return order(!leftSuffix, !rightSuffix);
  for (let index = 0; index < Math.min(leftSuffix.length, rightSuffix.length); index += 1) {
    const [a, b] = [leftSuffix[index], rightSuffix[index]];
    if (a === b) continue;
    const [aNumeric, bNumeric] = [a, b].map(value => /^[0-9]+$/.test(value));
    if (aNumeric !== bNumeric) return aNumeric ? -1 : 1;
    return aNumeric ? order(Number(a), Number(b)) : order(a, b);
  }
  return order(leftSuffix.length, rightSuffix.length);
}

// Shared by release candidates and untagged development installer smoke tests.
// Release authorization remains in prepareRelease, not in this pure derivation.
export function installerMetadata(version) {
  if (!isReleaseVersion(version)) throw new Error('the package version must be SemVer without build metadata');
  const core = version.split('-')[0];
  if (core.split('.').some(component => Number(component) > 65535)) {
    throw new Error('VersionInfoVersion components must be at most 65535');
  }
  const outputBaseName = `OpenUT-${version}-windows-x64-setup`;
  return {
    version,
    prerelease: isPrerelease(version),
    folder: `OpenUT-${version}`,
    installer: `${outputBaseName}.exe`,
    output_base_name: outputBaseName,
    version_info_version: `${core}.0`,
  };
}

export function changelogSection(source, version) {
  const lines = source.replaceAll('\r\n', '\n').split('\n');
  const starts = lines.flatMap((line, index) => line === `## ${version}` ? [index] : []);
  if (starts.length !== 1) throw new Error('CHANGELOG.md must have exactly one heading for the release');
  const start = starts[0];
  const later = lines.findIndex((line, index) => index > start && line.startsWith('## '));
  return lines.slice(start, later < 0 ? lines.length : later).join('\n').trimEnd() + '\n';
}

export function verifiedList(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)
      || !Array.isArray(value.firmware) || !value.firmware.length
      || value.firmware.some(item => typeof item !== 'string' || !item.trim()
        || /[\u0000-\u001f\u007f]/.test(item.trim()))) {
    throw new Error('release/verified.toml must list at least one checked firmware version');
  }
  if (value.tested !== undefined && (!value.tested || typeof value.tested !== 'object'
      || Array.isArray(value.tested) || Object.values(value.tested).some(item => typeof item !== 'string'))) {
    throw new Error('release/verified.toml tested values must be strings');
  }
  return {
    firmware: value.firmware.map(item => item.trim()),
    tested: Object.fromEntries(['vive_hub', 'steamvr', 'headset']
      .map(name => [name, value.tested?.[name]?.trim() ?? ''])),
  };
}

export function prepareRelease({ tag, version, mainAncestor, changelog, verified }) {
  const metadata = installerMetadata(version);
  if (tag !== `v${version}`) throw new Error('the release tag differs from the package version');
  if (mainAncestor !== true) throw new Error('the release commit is not in main history');
  const section = changelogSection(changelog, version);
  const checked = verifiedList(verified);
  return {
    tag,
    ...metadata,
    changelog: section,
    ...checked,
  };
}

export function validateVersionOutput(source, version) {
  const normalized = source.replaceAll('\r\n', '\n');
  const lines = (normalized.endsWith('\n') ? normalized.slice(0, -1) : normalized).split('\n');
  if (lines.length !== 4 || lines[0] !== `OpenUT ${version}` || lines[2] !== '種類 リリース') {
    throw new Error('--version must contain four release lines with the matching version');
  }
  return lines.join('\n') + '\n';
}

export function validateChecksum(source, filename) {
  const name = typeof filename === 'string' && /^OpenUT-(.+)-windows-x64-setup\.exe$/.exec(filename);
  if (!name || !isReleaseVersion(name[1]) || installerMetadata(name[1]).installer !== filename) {
    throw new Error('the checksum must name a release installer without a directory');
  }
  // GNU checksums use a space followed by a text (space) or binary (*) marker.
  const match = typeof source === 'string' && /^([0-9a-fA-F]{64}) ([ *])([^\r\n]+)(?:\r?\n)?$/.exec(source);
  if (!match || match[0] !== source || match[3] !== filename) {
    throw new Error('the checksum must contain 64 hexadecimal digits, a GNU mode marker and the installer basename');
  }
  return `${match[1].toLowerCase()} ${match[2]}${filename}\n`;
}

export function verifyInstallerChecksum(path, filename) {
  const normalized = validateChecksum(readFileSync(path, 'utf8'), filename);
  // Buffer input hashes the binary bytes without platform text-mode conversion.
  const actual = createHash('sha256').update(readFileSync(resolve(dirname(path), filename))).digest('hex');
  if (normalized.slice(0, 64) !== actual) throw new Error('the checksum differs from the installer bytes');
  // Keep binary markers so sha256sum --check does not select text mode on Windows.
  // Failed verification leaves the original checksum available for diagnosis.
  writeFileSync(path, normalized);
}

// `gh attestation trusted-root` prints one root per line. This one has the log
// that attestations of public repositories use; the other is for private ones.
export function publicTrustedRoot(lines) {
  const roots = lines.split(/\r?\n/).filter(line => line.trim()).map(line => JSON.parse(line))
    .filter(root => root.tlogs?.some(log => log.baseUrl === 'https://rekor.sigstore.dev'));
  if (roots.length !== 1) throw new Error('gh must print exactly one trusted root with the public transparency log');
  return roots[0];
}

export function checkTrustedRoot(embedded, lines) {
  if (!isDeepStrictEqual(JSON.parse(embedded), publicTrustedRoot(lines))) {
    throw new Error(`${trustedRootPath} is outdated: first merge a pull request that replaces the trusted root`);
  }
}

export function attestationArguments(plan, trustedRoot) {
  if (plan.tag !== `v${plan.version}`) throw new Error('invalid release plan');
  return ['attestation', 'verify', plan.installer, '--repo', 'Rytaryu/OpenUT',
    '--signer-workflow', 'Rytaryu/OpenUT/.github/workflows/release.yml',
    '--source-ref', `refs/tags/${plan.tag}`, '--bundle', `${plan.installer}.sigstore.json`,
    ...(trustedRoot ? ['--custom-trusted-root', trustedRoot] : [])];
}

// Exit code 31 of `installer verify`: just after signing, the runner's clock
// can be slightly behind the transparency log's.
export function confirmWithRetry(run, wait) {
  for (let attempt = 1; ; attempt += 1) {
    const code = run();
    if (code === 0) return;
    if (code !== 31 || attempt === 3) throw new Error(`OpenUT did not confirm the attestation: exit ${code}`);
    wait(10_000);
  }
}

// Releases before `version`, grouped by the root they embedded. Tags without one
// (they do not verify provenance) are left out.
export function earlierTrustedRoots(version, tags) {
  const groups = new Map();
  for (const { tag, root } of tags) {
    const earlier = tag.slice(1);
    if (root === null || !tag.startsWith('v') || !isReleaseVersion(earlier)
        || compareVersions(earlier, version) >= 0) continue;
    const line = JSON.stringify(JSON.parse(root));
    groups.set(line, [...(groups.get(line) ?? []), earlier]);
  }
  return [...groups].map(([root, versions]) => ({ root, versions }));
}

// The newest earlier release that cannot update to this one, or null.
export function manualUpdateThrough(groups, confirms) {
  return groups.filter(({ root }) => !confirms(root)).flatMap(({ versions }) => versions)
    .sort(compareVersions).at(-1) ?? null;
}

export function releaseNotes(plan, header, versionOutput, checksum) {
  if (plan.installer !== installerMetadata(plan.version).installer) throw new Error('invalid release plan');
  // These inputs still gate publication even though they are not printed in the notes.
  validateVersionOutput(versionOutput, plan.version);
  validateChecksum(checksum, plan.installer);
  const through = plan.manual_update_through;
  if (through !== null && !isReleaseVersion(through)) throw new Error('updates from earlier releases were not checked');
  let template = header.replaceAll('\r\n', '\n');
  // The first line tells users of earlier releases to install by hand (release.md 16.8).
  const manualUpdate = /^.*\{manual_update_through\}.*\n\n/;
  if (!manualUpdate.test(template) || !template.includes('{changelog}')) {
    throw new Error('the release notes template is missing');
  }
  if (through === null) template = template.replace(manualUpdate, '');
  // CHANGELOG groups releases at H2; release notes omit that heading and promote
  // its subsections so changes and known issues match the published release layout.
  const changes = changelogSection(plan.changelog, plan.version).split('\n').slice(1).join('\n')
    .trim().replace(/^(#{3,6}) /gm, (_, hashes) => `${hashes.slice(1)} `);
  const cell = value => value.replaceAll('|', '&#124;').replace(/\r\n|[\r\n]/g, ' ');
  const values = {
    version: plan.version,
    manual_update_through: through,
    changelog: changes,
    firmware: cell(plan.firmware.join('、')),
    ...Object.fromEntries(['vive_hub', 'steamvr', 'headset']
      .map(name => [name, cell(plan.tested[name] || '記載なし')])),
  };
  // The first release has no installed version to update.
  if (plan.version === '0.1.0') template = template.replace(/^## 更新方法\n[\s\S]*?(?=^## )/m, '');
  return template.replace(/\{(version|manual_update_through|changelog|firmware|vive_hub|steamvr|headset)\}/g,
    (_, name) => values[name]).trimEnd() + '\n';
}

export function draftArguments(plan, notes) {
  if (plan.tag !== `v${plan.version}`
      || plan.installer !== installerMetadata(plan.version).installer) {
    throw new Error('invalid release plan');
  }
  return ['release', 'create', plan.tag, '--draft', '--verify-tag', '--title', `OpenUT ${plan.tag}`,
    '--notes-file', notes, plan.installer, `${plan.installer}.sha256`, `${plan.installer}.sigstore.json`,
    ...(isPrerelease(plan.version) ? ['--prerelease'] : [])];
}

export function parseVerifiedFile(path) {
  // Python's standard TOML parser validates the entire file, including tables
  // the application does not read. No npm dependency or hand-written TOML parser.
  try {
    const python = process.platform === 'win32' ? 'python' : 'python3';
    const output = execFileSync(python, ['-c',
      'import json,sys,tomllib; print(json.dumps(tomllib.load(open(sys.argv[1],"rb"))))', path],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    return JSON.parse(output);
  } catch {
    throw new Error('release/verified.toml is not readable TOML');
  }
}

function preflight(tag, output) {
  const metadata = JSON.parse(execFileSync('cargo',
    ['metadata', '--no-deps', '--format-version', '1'], { cwd: repository, encoding: 'utf8' }));
  const packages = metadata.packages.filter(pkg => pkg.name === 'openut');
  if (packages.length !== 1) throw new Error('cargo metadata must contain one openut package');
  const ancestor = spawnSync('git', ['merge-base', '--is-ancestor', 'HEAD', 'origin/main'],
    { cwd: repository, stdio: 'ignore' });
  if (ancestor.error || ![0, 1].includes(ancestor.status)) throw new Error('could not check main history');
  const plan = prepareRelease({
    tag,
    version: packages[0].version,
    mainAncestor: ancestor.status === 0,
    changelog: readFileSync(resolve(repository, 'CHANGELOG.md'), 'utf8'),
    verified: parseVerifiedFile(resolve(repository, 'release/verified.toml')),
  });
  writePlan(plan, output);
}

function checkEmbeddedRoot() {
  const lines = execFileSync('gh', ['attestation', 'trusted-root'],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
  checkTrustedRoot(readFileSync(resolve(repository, trustedRootPath), 'utf8'), lines);
}

// The same function as the application's update, in the executable being released.
function confirmWithApplication(plan, application) {
  confirmWithRetry(() => {
    const result = spawnSync(resolve(application), ['installer', 'verify', plan.installer,
      `${plan.installer}.sigstore.json`, plan.version], { encoding: 'utf8' });
    if (result.error) throw result.error;
    process.stdout.write(result.stdout);
    return result.status;
  }, milliseconds => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, milliseconds));
}

// Never stops the release: stopping would not repair the earlier versions.
function checkEarlierReleases(planPath, plan) {
  const git = (...args) => execFileSync('git', args, { cwd: repository, encoding: 'utf8' });
  const tags = git('tag', '--list', 'v*', '--merged', 'origin/main').split(/\r?\n/).filter(Boolean)
    .map(tag => ({
      tag,
      root: git('ls-tree', `refs/tags/${tag}`, '--', trustedRootPath)
        ? git('show', `refs/tags/${tag}:${trustedRootPath}`) : null,
    }));
  const rootFile = resolve(dirname(planPath), 'earlier-trusted-root.jsonl');
  const confirms = root => {
    writeFileSync(rootFile, root + '\n');
    const result = spawnSync('gh', attestationArguments(plan, rootFile), { stdio: 'inherit' });
    if (result.error) throw result.error;
    return result.status === 0;
  };
  const groups = earlierTrustedRoots(plan.version, tags);
  let through = null;
  // Without this control, a broken check would tell every user to install by hand.
  const current = JSON.stringify(JSON.parse(readFileSync(resolve(repository, trustedRootPath), 'utf8')));
  if (groups.length && !confirms(current)) {
    console.log('::warning::Could not check whether earlier releases can update to this one');
  } else {
    through = manualUpdateThrough(groups, confirms);
    if (through !== null) {
      console.log(`::warning::OpenUT ${through} and earlier cannot confirm this release; the notes ask their users to install it by hand`);
    }
  }
  writeFileSync(planPath, JSON.stringify({ ...plan, manual_update_through: through }, null, 2) + '\n');
}

function writePlan(plan, output) {
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, JSON.stringify(plan, null, 2) + '\n');
  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(process.env.GITHUB_OUTPUT,
      ['version', 'prerelease', 'folder', 'installer', 'output_base_name', 'version_info_version']
        .map(key => `${key}=${plan[key]}\n`).join(''));
  }
}

export function main(args) {
  const [command, ...rest] = args;
  if (command === 'metadata' && rest.length === 2) return writePlan(installerMetadata(rest[0]), rest[1]);
  if (command === 'preflight' && rest.length === 2) return preflight(...rest);
  if (command === 'trusted-root' && rest.length === 0) return checkEmbeddedRoot();
  const arities = { version: 2, checksum: 2, attestation: 1, application: 2, 'earlier-releases': 1, notes: 5, draft: 2 };
  if (!Object.hasOwn(arities, command) || rest.length !== arities[command]) {
    throw new Error(`usage: release-check.mjs ${['metadata', 'preflight', 'trusted-root', ...Object.keys(arities)].join('|')} <arguments>`);
  }
  const plan = rest[0] && JSON.parse(readFileSync(rest[0], 'utf8'));
  if (command === 'version' && rest.length === 2) {
    validateVersionOutput(readFileSync(rest[1], 'utf8'), plan.version);
  } else if (command === 'checksum' && rest.length === 2) {
    verifyInstallerChecksum(rest[1], plan.installer);
  } else if (command === 'attestation') {
    execFileSync('gh', attestationArguments(plan), { stdio: 'inherit' });
  } else if (command === 'application') {
    confirmWithApplication(plan, rest[1]);
  } else if (command === 'earlier-releases') {
    checkEarlierReleases(rest[0], plan);
  } else if (command === 'notes' && rest.length === 5) {
    writeFileSync(rest[4], releaseNotes(plan, readFileSync(rest[3], 'utf8'),
      readFileSync(rest[1], 'utf8'), readFileSync(rest[2], 'utf8')));
  } else if (command === 'draft' && rest.length === 2) {
    execFileSync('gh', draftArguments(plan, rest[1]), { stdio: 'inherit' });
  }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  main(process.argv.slice(2));
}

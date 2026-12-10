import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const repository = fileURLToPath(new URL('../../', import.meta.url));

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

export function releaseNotes(plan, header, versionOutput, checksum) {
  if (plan.installer !== installerMetadata(plan.version).installer) throw new Error('invalid release plan');
  // These inputs still gate publication even though they are not printed in the notes.
  validateVersionOutput(versionOutput, plan.version);
  validateChecksum(checksum, plan.installer);
  if (!header.trim() || !header.includes('{changelog}')) throw new Error('the release notes template is missing');
  // CHANGELOG groups releases at H2; release notes omit that heading and promote
  // its subsections so changes and known issues match the published release layout.
  const changes = changelogSection(plan.changelog, plan.version).split('\n').slice(1).join('\n')
    .trim().replace(/^(#{3,6}) /gm, (_, hashes) => `${hashes.slice(1)} `);
  const cell = value => value.replaceAll('|', '&#124;').replace(/\r\n|[\r\n]/g, ' ');
  const values = {
    version: plan.version,
    changelog: changes,
    firmware: cell(plan.firmware.join('、')),
    ...Object.fromEntries(['vive_hub', 'steamvr', 'headset']
      .map(name => [name, cell(plan.tested[name] || '記載なし')])),
  };
  let template = header.replaceAll('\r\n', '\n');
  // The first release has no installed version to update.
  if (plan.version === '0.1.0') template = template.replace(/^## 更新方法\n[\s\S]*?(?=^## )/m, '');
  return template.replace(/\{(version|changelog|firmware|vive_hub|steamvr|headset)\}/g,
    (_, name) => values[name]).trimEnd() + '\n';
}

export function draftArguments(plan, notes) {
  if (plan.tag !== `v${plan.version}`
      || plan.installer !== installerMetadata(plan.version).installer) {
    throw new Error('invalid release plan');
  }
  return ['release', 'create', plan.tag, '--draft', '--verify-tag', '--title', `OpenUT ${plan.version}`,
    '--notes-file', notes, plan.installer, `${plan.installer}.sha256`, ...(isPrerelease(plan.version) ? ['--prerelease'] : [])];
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
  const arities = { version: 2, checksum: 2, notes: 5, draft: 2 };
  if (!Object.hasOwn(arities, command) || rest.length !== arities[command]) {
    throw new Error('usage: release-check.mjs metadata|preflight|version|checksum|notes|draft <arguments>');
  }
  const plan = rest[0] && JSON.parse(readFileSync(rest[0], 'utf8'));
  if (command === 'version' && rest.length === 2) {
    validateVersionOutput(readFileSync(rest[1], 'utf8'), plan.version);
  } else if (command === 'checksum' && rest.length === 2) {
    verifyInstallerChecksum(rest[1], plan.installer);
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

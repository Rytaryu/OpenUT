import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

const repository = new URL('../../', import.meta.url);
const upstreamNotices = new URL('../../licenses/ui-probe/', import.meta.url);
const eguiPackages = ['ecolor', 'eframe', 'egui', 'egui-winit', 'egui_glow', 'emath', 'epaint'];
const accesskitPackages = [
  'accesskit-0.25.2',
  'accesskit_consumer-0.39.2',
  'accesskit_windows-0.35.2',
  'accesskit_winit-0.34.2',
];
const sigstorePackages = ['bundle', 'crypto', 'merkle', 'rekor', 'trust-root', 'tsa', 'types', 'verify'];
const generatedBindings = new Set(['gl_generator-0.14.0', 'khronos_api-3.1.0']);
const fallbackGroups = new Map([
  ...eguiPackages.map(crate => [crate + '-0.37.0', 'egui-0.37.0']),
  ...accesskitPackages.map(crate => [crate, 'accesskit-0.25.2']),
  ...sigstorePackages.map(name => [`sigstore-${name}-0.18.0`, 'sigstore-0.18.0']),
  ['cms-0.2.3', 'cms-0.2.3'],
  ...['profiling-1.0.18', ...generatedBindings].map(crate => [crate, crate]),
]);
const additionalLicenses = new Map([
  ['fontdue-0.9.5', [
    ['licenses/rust-lang/libm', 'LICENSE-LIBM'],
    ['licenses/xi-editor/xi-unicode', 'LICENSE-XI-UNICODE'],
  ]],
  ['tracing-core-0.1.36', [['src/spin/LICENSE', 'LICENSE-SPIN']]],
]);

function noticeFiles(directory) {
  return readdirSync(directory, { withFileTypes: true })
    .filter(file => file.isFile()
      && /^(licen[cs]e|copying|notice|copyright|unlicense)([._-]|$)/i.test(file.name))
    .map(file => file.name);
}

function within(directory, file) {
  const path = relative(directory, file);
  return path !== '' && path !== '..' && !path.startsWith('..' + sep) && !isAbsolute(path);
}

function readCargoMetadata(manifest) {
  const json = execFileSync('cargo', [
    'metadata', '--format-version', '1', '--no-deps', '--offline', '--manifest-path', manifest,
  ], { cwd: repository, encoding: 'utf8' });
  return JSON.parse(json);
}

export function packageLicenses(buildMessages, targetDir, destination, metadataFor = readCargoMetadata) {
  const crates = new Map();
  const gitCrates = new Map();
  for (const line of buildMessages.split(/\r?\n/)) {
    if (!line.startsWith('{')) continue;
    const message = JSON.parse(line);
    if (message.reason !== 'compiler-artifact') continue;
    const registry = message.package_id.startsWith('registry+');
    const git = message.package_id.startsWith('git+');
    if (!registry && !git) continue;
    const directory = dirname(message.manifest_path);
    let crate = basename(directory);
    if (git) {
      // Query the built checkout directly to include feature-specific dependencies.
      const manifest = resolve(message.manifest_path);
      if (!gitCrates.has(manifest)) {
        const pkg = metadataFor(manifest).packages.find(pkg => resolve(pkg.manifest_path) === manifest);
        gitCrates.set(manifest, pkg && `${pkg.name}-${pkg.version}`);
      }
      crate = gitCrates.get(manifest);
    }
    if (!crate || !/^[\w][\w.+-]*$/.test(crate)) {
      throw new Error(`Cannot identify the license directory for ${message.package_id}`);
    }
    if (generatedBindings.has(crate) || message.filenames.some(file => within(targetDir, file))) {
      if (crates.has(crate) && crates.get(crate) !== directory) {
        throw new Error(`Multiple sources share the license directory ${crate}`);
      }
      crates.set(crate, directory);
    }
  }
  if (![...crates.keys()].some(crate => /^winit-\d/.test(crate))) {
    throw new Error('winit is missing from the Windows application build messages');
  }

  for (const [crate, directory] of crates) {
    const fallbackGroup = fallbackGroups.get(crate);
    const files = noticeFiles(directory)
      .filter(file => !(crate === 'self_cell-1.3.0' && file === 'LICENSE-GPLv2'))
      .filter(file => statSync(join(directory, file)).size > 0)
      .map(file => [join(directory, file), file]);
    if (!files.length && fallbackGroup) {
      const source = new URL(fallbackGroup + '/', upstreamNotices);
      const fallback = crate === 'accesskit_winit-0.34.2'
        ? ['LICENSE-APACHE']
        : noticeFiles(source);
      files.push(...fallback.map(file => [new URL(file, source), file]));
    }
    if (!files.length) throw new Error(`No license text found for ${crate}`);
    if (crate === 'winit-0.30.13') {
      files.push([new URL('winit-0.30.13/LICENSE-W3C', upstreamNotices), 'LICENSE-W3C']);
    }
    for (const [path, name] of additionalLicenses.get(crate) ?? []) {
      files.push([join(directory, path), name]);
    }
    const folder = join(destination, crate);
    mkdirSync(folder, { recursive: true });
    for (const [source, name] of files) {
      if (statSync(source).size === 0) throw new Error(`Empty license text for ${crate}: ${name}`);
      copyFileSync(source, join(folder, name));
    }
  }
  return crates.size;
}

export function packageReleaseLicenses(buildMessages, targetDir, destination, rustDocs) {
  const count = packageLicenses(buildMessages, targetDir, join(destination, 'third-party'));
  for (const [source, name] of [
    ['LICENSE', 'LICENSE'],
    ['licenses/OpenVR-SDK.txt', 'OpenVR-SDK.txt'],
    ['licenses/openvr_sys.txt', 'openvr_sys.txt'],
  ]) {
    copyFileSync(new URL(source, repository), join(destination, name));
  }
  const rustDestination = join(destination, 'rust');
  mkdirSync(rustDestination, { recursive: true });
  for (const [source, name] of [
    ['COPYRIGHT-library.html', 'COPYRIGHT-library.html'],
    ['licenses/Apache-2.0.txt', 'Apache-2.0.txt'],
    ['licenses/MIT.txt', 'MIT.txt'],
  ]) {
    copyFileSync(join(rustDocs, source), join(rustDestination, name));
  }
  return count;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [targetDir, destination, rustDocs, ...messages] = process.argv.slice(2);
  if (!targetDir || !destination || !rustDocs || !messages.length) {
    throw new Error('Usage: package-licenses.mjs <release-dir> <licenses-dir> <rust-docs> <build.jsonl>...');
  }
  const input = messages.map(path => readFileSync(path, 'utf8')).join('\n');
  const count = packageReleaseLicenses(input, resolve(targetDir), destination, rustDocs);
  console.log(`Collected license texts for ${count} crates in the Windows build`);
}

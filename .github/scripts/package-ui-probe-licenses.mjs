import { copyFileSync, mkdirSync, readFileSync, readdirSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

const upstreamNotices = new URL('../../licenses/ui-probe/', import.meta.url);
const eguiPackages = ['ecolor', 'eframe', 'egui', 'egui-winit', 'egui_glow', 'emath', 'epaint'];
const generatedBindings = new Set(['gl_generator-0.14.0', 'khronos_api-3.1.0']);
const fallbackGroups = new Map([
  ...eguiPackages.map(crate => [crate + '-0.37.0', 'egui-0.37.0']),
  ...['accesskit-0.25.2', 'profiling-1.0.18', ...generatedBindings].map(crate => [crate, crate]),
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

export function packageLicenses(buildMessages, targetDir, destination) {
  const crates = new Map();
  for (const line of buildMessages.split(/\r?\n/)) {
    if (!line.startsWith('{')) continue;
    const message = JSON.parse(line);
    if (message.reason !== 'compiler-artifact' || !message.package_id.startsWith('registry+')) continue;
    const directory = dirname(message.manifest_path);
    const crate = basename(directory);
    if (generatedBindings.has(crate) || message.filenames.some(file => within(targetDir, file))) {
      crates.set(crate, directory);
    }
  }
  if (![...crates.keys()].some(crate => /^winit-\d/.test(crate))) {
    throw new Error('winit is missing from the Windows UI probe build messages');
  }

  for (const [crate, directory] of crates) {
    const fallbackGroup = fallbackGroups.get(crate);
    const files = noticeFiles(directory)
      .filter(file => !(crate === 'self_cell-1.3.0' && file === 'LICENSE-GPLv2'))
      .map(file => [join(directory, file), file]);
    if (!files.length && fallbackGroup) {
      const source = new URL(fallbackGroup + '/', upstreamNotices);
      files.push(...noticeFiles(source).map(file => [new URL(file, source), file]));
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
    for (const [source, name] of files) copyFileSync(source, join(folder, name));
  }
  return crates.size;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [messages, targetDir, destination] = process.argv.slice(2);
  const count = packageLicenses(readFileSync(messages, 'utf8'), resolve(targetDir), destination);
  console.log(`Collected notices for ${count} crates in the Windows UI probe build`);
}

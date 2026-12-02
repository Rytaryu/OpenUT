import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { packageLicenses } from './package-licenses.mjs';

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'openut-package-licenses-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const target = join(root, 'target', 'x86_64-pc-windows-msvc', 'release');
  const destination = join(root, 'dist', 'licenses');
  const messages = [];
  const packages = [];

  function addArtifact(directory, packageId, license) {
    const source = join(root, directory);
    mkdirSync(source, { recursive: true });
    if (license !== undefined) writeFileSync(join(source, 'LICENSE'), license);
    const manifestPath = join(source, 'Cargo.toml');
    messages.push(JSON.stringify({
      reason: 'compiler-artifact',
      package_id: packageId,
      manifest_path: manifestPath,
      filenames: [join(target, 'deps', `${directory}.rlib`)],
    }));
    return manifestPath;
  }

  addArtifact('winit-1.0.0', 'registry+https://example.invalid#winit@1.0.0', 'winit notice');

  function addGit(directory, name, license) {
    const version = '1.0.0';
    const manifestPath = addArtifact(directory, `git+https://example.invalid/${name}#${version}`, license);
    packages.push({ name, version, manifest_path: manifestPath });
  }

  function collect() {
    return packageLicenses(messages.join('\n'), target, destination, () => ({ packages }));
  }

  return { addGit, collect, destination };
}

test('packages Git dependencies with equal versions under their Cargo crate names', t => {
  const { addGit, collect, destination } = fixture(t);
  addGit('checkout-first', 'first', 'first notice');
  addGit('checkout-second', 'second', 'second notice');

  assert.equal(collect(), 3);
  assert.deepEqual(readdirSync(destination).sort(), ['first-1.0.0', 'second-1.0.0', 'winit-1.0.0']);
  assert.equal(readFileSync(join(destination, 'first-1.0.0', 'LICENSE'), 'utf8'), 'first notice');
  assert.equal(readFileSync(join(destination, 'second-1.0.0', 'LICENSE'), 'utf8'), 'second notice');
  assert.equal(readFileSync(join(destination, 'winit-1.0.0', 'LICENSE'), 'utf8'), 'winit notice');
});

test('fails when a Git dependency has no license text', t => {
  const { addGit, collect } = fixture(t);
  addGit('checkout-first', 'first');

  assert.throws(collect, /No license text found for first-1\.0\.0/);
});

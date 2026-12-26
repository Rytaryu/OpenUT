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

  function addRegistry(crate) {
    addArtifact(crate, `registry+https://example.invalid#${crate}`);
  }

  function collect() {
    return packageLicenses(messages.join('\n'), target, destination, () => ({ packages }));
  }

  return { addGit, addRegistry, collect, destination };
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

test('supplies the Sigstore and cms license texts that their registry archives lack', t => {
  const { addRegistry, collect, destination } = fixture(t);
  const sigstore = ['bundle', 'crypto', 'merkle', 'rekor', 'trust-root', 'tsa', 'types', 'verify']
    .map(name => `sigstore-${name}-0.18.0`);
  for (const crate of [...sigstore, 'cms-0.2.3']) addRegistry(crate);

  assert.equal(collect(), 10);
  for (const crate of sigstore) {
    assert.deepEqual(readdirSync(join(destination, crate)), ['LICENSE']);
    assert.match(readFileSync(join(destination, crate, 'LICENSE'), 'utf8'), /Apache License\s+Version 2\.0/);
  }
  assert.deepEqual(readdirSync(join(destination, 'cms-0.2.3')).sort(), ['LICENSE-APACHE', 'LICENSE-MIT']);
});

test('a new Sigstore version needs its license text reviewed again', t => {
  const { addRegistry, collect } = fixture(t);
  addRegistry('sigstore-verify-0.18.1');

  assert.throws(collect, /No license text found for sigstore-verify-0\.18\.1/);
});

import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { packageLicenses } from './package-ui-probe-licenses.mjs';

function fixture(t) {
  const directory = mkdtempSync(join(tmpdir(), 'openut-probe-notices-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const target = join(directory, 'target', 'x86_64-pc-windows-msvc', 'release');
  const destination = join(directory, 'dist', 'licenses');
  const messages = [];
  function add(crate, files, output = target, source = 'registry+https://example.invalid') {
    const root = join(directory, 'registry', crate);
    mkdirSync(root, { recursive: true });
    for (const [path, content] of Object.entries(files)) {
      const file = join(root, path);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, content);
    }
    messages.push(JSON.stringify({
      reason: 'compiler-artifact',
      package_id: source + '#' + crate,
      manifest_path: join(root, 'Cargo.toml'),
      filenames: [join(output, 'deps', crate + '.rlib')],
    }));
  }
  return { add, directory, destination, collect: () => packageLicenses(messages.join('\n'), target, destination) };
}

test('collects Windows licenses, nested notices, and pinned fallback texts', t => {
  const { add, collect, destination, directory } = fixture(t);
  const host = join(directory, 'target', 'release');
  add('winit-0.30.13', { LICENSE: 'winit license' });
  add('windows-sys-0.61.2', { 'license-mit': 'Windows bindings' });
  add('tracing-core-0.1.36', { LICENSE: 'tracing', 'src/spin/LICENSE': 'spin' });
  add('self_cell-1.3.0', { 'LICENSE-APACHE': 'Apache', 'LICENSE-GPLv2': 'GPL' });
  add('egui_glow-0.37.0', {});
  add('accesskit_consumer-0.39.2', {});
  add('accesskit_windows-0.35.2', {});
  add('accesskit_winit-0.34.2', {});
  add('khronos_api-3.1.0', {}, host);
  add('host-tool-1.0.0', {}, host);
  add('openut-0.0.0', {}, undefined, 'path+file:///repo');

  assert.equal(collect(), 9);
  assert.equal(readFileSync(join(destination, 'winit-0.30.13', 'LICENSE'), 'utf8'), 'winit license');
  assert.ok(existsSync(join(destination, 'winit-0.30.13', 'LICENSE-W3C')));
  assert.equal(readFileSync(join(destination, 'windows-sys-0.61.2', 'license-mit'), 'utf8'), 'Windows bindings');
  assert.equal(readFileSync(join(destination, 'tracing-core-0.1.36', 'LICENSE-SPIN'), 'utf8'), 'spin');
  assert.ok(existsSync(join(destination, 'egui_glow-0.37.0', 'LICENSE-MIT')));
  assert.ok(existsSync(join(destination, 'accesskit_consumer-0.39.2', 'LICENSE-MIT')));
  assert.ok(existsSync(join(destination, 'accesskit_windows-0.35.2', 'LICENSE-APACHE')));
  assert.ok(existsSync(join(destination, 'accesskit_winit-0.34.2', 'LICENSE-APACHE')));
  assert.ok(!existsSync(join(destination, 'accesskit_winit-0.34.2', 'LICENSE-MIT')));
  assert.ok(existsSync(join(destination, 'khronos_api-3.1.0', 'LICENSE-WGL.txt')));
  assert.ok(existsSync(join(destination, 'khronos_api-3.1.0', 'LICENSE-EGL.txt')));
  assert.ok(existsSync(join(destination, 'self_cell-1.3.0', 'LICENSE-APACHE')));
  assert.ok(!existsSync(join(destination, 'self_cell-1.3.0', 'LICENSE-GPLv2')));
  assert.ok(!existsSync(join(destination, 'host-tool-1.0.0')));
});

test('fails when the Windows dependency data or a license text is missing', t => {
  const { add, collect } = fixture(t);
  assert.throws(collect, /winit is missing/);
  add('winit-0.30.13', { LICENSE: 'winit license' });
  add('unknown-1.0.0', { LICENSE: '' });
  assert.throws(collect, /No license text found for unknown-1.0.0/);
});

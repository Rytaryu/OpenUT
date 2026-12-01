import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('./trial-package.sh', import.meta.url));
const readme = fileURLToPath(new URL('../trial-package/README-TRIAL.txt', import.meta.url));
const markerSource = fileURLToPath(
  new URL('../../crates/openut-command/src/unverified/mod.rs', import.meta.url),
);
const MARKER = 'OPENUT-UNVERIFIED-COMMANDS-BUILD';
const realGrep = spawnSync('bash', ['-c', 'command -v grep'], { encoding: 'utf8' }).stdout.trim();

// A stand-in for grep: exits with 2 when its arguments contain the text in
// FAKE_GREP_FAIL_ON, and runs the real grep otherwise.
const fakeGrep = `#!/usr/bin/env bash
if [ -n "\${FAKE_GREP_FAIL_ON:-}" ]; then
  case " $* " in
    *"$FAKE_GREP_FAIL_ON"*) echo "grep: simulated read error" >&2; exit 2 ;;
  esac
fi
exec "${realGrep}" "$@"
`;

function put(root, path, content) {
  const full = join(root, path);
  mkdirSync(dirname(full), { recursive: true });
  writeFileSync(full, content);
}

// Builds a miniature repository and build output.
function fixture({ appRefersToMarker, trialHasMarker, defaultHasMarker = false, constant = MARKER }) {
  const root = mkdtempSync(join(tmpdir(), 'openut-trial-'));
  put(
    root,
    'crates/openut-command/src/unverified/mod.rs',
    readFileSync(markerSource, 'utf8').replace(`"${MARKER}"`, `"${constant}"`),
  );
  put(root, '.github/trial-package/README-TRIAL.txt', readFileSync(readme));
  put(
    root,
    'src/run.rs',
    appRefersToMarker
      ? 'fn start() { let marker = openut_command::TRIAL_BUILD_MARKER; }\n'
      : 'fn start() {}\n',
  );
  put(root, 'dist/openut.exe', Buffer.from('MZ\0\0default build\0'));
  put(root, 'dist/openut-dongle.exe', Buffer.from('MZ\0\0dongle\0'));
  put(
    root,
    'dist/openut/bin/win64/driver_openut.dll',
    Buffer.from(defaultHasMarker ? `MZ\0\0driver\0${MARKER}\0` : 'MZ\0\0driver\0'),
  );
  put(
    root,
    'target/release/openut.exe',
    Buffer.from(trialHasMarker ? `MZ\0\0trial build\0${MARKER}　\0` : 'MZ\0\0trial build\0'),
  );
  put(root, 'bin/grep', fakeGrep);
  chmodSync(join(root, 'bin/grep'), 0o755);
  return root;
}

function run(root, failOn = '') {
  const output = join(root, 'github-output.txt');
  writeFileSync(output, '');
  const result = spawnSync('bash', [script, 'dist', 'target/release/openut.exe', 'dist-trial'], {
    cwd: root,
    encoding: 'utf8',
    env: {
      ...process.env,
      PATH: `${join(root, 'bin')}:${process.env.PATH}`,
      GITHUB_OUTPUT: output,
      FAKE_GREP_FAIL_ON: failOn,
    },
  });
  return { ...result, output: readFileSync(output, 'utf8') };
}

function withFixture(options, body) {
  const root = fixture(options);
  try {
    body(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('the code defines the marker the script searches for', () => {
  assert.ok(readFileSync(markerSource, 'utf8').includes(`"${MARKER}"`));
  assert.ok(readFileSync(script, 'utf8').includes(`marker='${MARKER}'`));
});

test('no trial package while the application does not refer to the marker', () => {
  withFixture({ appRefersToMarker: false, trialHasMarker: false }, (root) => {
    const result = run(root);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.equal(result.output, 'trial_package=false\n');
    assert.match(result.stdout, /The default package does not contain the trial build marker\./);
    assert.match(result.stdout, /::warning::/);
    assert.equal(existsSync(join(root, 'dist-trial')), false);
  });
});

test('assembles the trial package when the trial executable holds the marker', () => {
  withFixture({ appRefersToMarker: true, trialHasMarker: true }, (root) => {
    const result = run(root);
    assert.equal(result.status, 0, result.stdout + result.stderr);
    assert.equal(result.output, 'trial_package=true\n');
    assert.match(result.stdout, /The trial executable contains the trial build marker\./);
    assert.deepEqual(
      readFileSync(join(root, 'dist-trial/openut.exe')),
      readFileSync(join(root, 'target/release/openut.exe')),
    );
    assert.deepEqual(
      readFileSync(join(root, 'dist-trial/openut-dongle.exe')),
      readFileSync(join(root, 'dist/openut-dongle.exe')),
    );
    assert.ok(existsSync(join(root, 'dist-trial/openut/bin/win64/driver_openut.dll')));
    assert.ok(existsSync(join(root, 'dist-trial/README-TRIAL.txt')));
    // The default package keeps its own executable and gets no trial note.
    assert.ok(readFileSync(join(root, 'dist/openut.exe')).includes('default build'));
    assert.equal(existsSync(join(root, 'dist/README-TRIAL.txt')), false);
  });
});

test('fails when a file of the default package contains the marker', () => {
  withFixture(
    { appRefersToMarker: true, trialHasMarker: true, defaultHasMarker: true },
    (root) => {
      const result = run(root);
      assert.equal(result.status, 1);
      assert.match(result.stdout, /::error::The default package contains the trial build marker/);
      assert.match(result.stdout, /driver_openut\.dll/);
      assert.equal(result.output, '');
      assert.equal(existsSync(join(root, 'dist-trial')), false);
    },
  );
});

test('fails when the application refers to the marker but the trial executable lacks it', () => {
  withFixture({ appRefersToMarker: true, trialHasMarker: false }, (root) => {
    const result = run(root);
    assert.equal(result.status, 1);
    assert.match(result.stdout, /::error::The trial executable does not contain/);
    assert.equal(result.output, '');
    assert.equal(existsSync(join(root, 'dist-trial')), false);
  });
});

test('fails when the search of the default package cannot complete', () => {
  withFixture({ appRefersToMarker: true, trialHasMarker: true }, (root) => {
    const result = run(root, '-rlaF');
    assert.equal(result.status, 1);
    assert.match(result.stdout, /::error::The search of the default package failed \(grep exited with 2\)/);
    assert.doesNotMatch(result.stdout, /does not contain the trial build marker/);
    assert.equal(result.output, '');
    assert.equal(existsSync(join(root, 'dist-trial')), false);
  });
});

test('fails when the search of the application source cannot complete', () => {
  for (const trialHasMarker of [true, false]) {
    withFixture({ appRefersToMarker: trialHasMarker, trialHasMarker }, (root) => {
      const result = run(root, 'TRIAL_BUILD_MARKER');
      assert.equal(result.status, 1);
      assert.match(result.stdout, /::error::The search of the application source \(src\) failed/);
      assert.doesNotMatch(result.stdout, /::warning::/);
      assert.equal(result.output, '');
      assert.equal(existsSync(join(root, 'dist-trial')), false);
    });
  }
});

test('fails when the search of the trial executable cannot complete', () => {
  withFixture({ appRefersToMarker: true, trialHasMarker: true }, (root) => {
    const result = run(root, 'target/release/openut.exe');
    assert.equal(result.status, 1);
    assert.match(result.stdout, /::error::The search of the trial executable failed/);
    assert.equal(result.output, '');
    assert.equal(existsSync(join(root, 'dist-trial')), false);
  });
});

test('fails when the code no longer defines the marker the script searches for', () => {
  withFixture(
    { appRefersToMarker: true, trialHasMarker: true, constant: 'OPENUT-OTHER-MARKER' },
    (root) => {
      const result = run(root);
      assert.equal(result.status, 1);
      assert.match(result.stdout, /::error::.*does not define the marker/);
      assert.equal(result.output, '');
    },
  );
});

test('the release collector covers application, driver, and trial-only dependencies', () => {
  withFixture({ appRefersToMarker: true, trialHasMarker: true }, (root) => {
    const collector = fileURLToPath(new URL('./package-licenses.mjs', import.meta.url));
    const repository = fileURLToPath(new URL('../../', import.meta.url));
    const target = join(root, 'target', 'release');
    const rustDocs = join(root, 'rust-docs');
    const rustLicenses = ['COPYRIGHT-library.html', 'licenses/Apache-2.0.txt', 'licenses/MIT.txt'];
    for (const license of rustLicenses) put(rustDocs, license, 'Mock Rust notice ' + license);

    function buildMessage(log, crate) {
      const crateDir = join(root, 'registry', crate);
      put(crateDir, 'LICENSE', crate + ' license text');
      put(root, log, JSON.stringify({
        reason: 'compiler-artifact',
        package_id: 'registry+https://example.invalid#' + crate,
        manifest_path: join(crateDir, 'Cargo.toml'),
        filenames: [join(target, 'deps', crate + '.rlib')],
      }));
    }
    function collect(destination, ...logs) {
      const result = spawnSync(process.execPath, [
        collector, target, destination, rustDocs, ...logs,
      ], { cwd: root, encoding: 'utf8' });
      assert.equal(result.status, 0, result.stdout + result.stderr);
    }
    buildMessage('bins.jsonl', 'winit-0.30.13');
    buildMessage('driver.jsonl', 'synthetic-driver-crate-1.0.0');
    buildMessage('trial-extra.jsonl', 'synthetic-trial-crate-1.0.0');
    put(root, 'trial.jsonl', [
      readFileSync(join(root, 'bins.jsonl'), 'utf8'),
      readFileSync(join(root, 'trial-extra.jsonl'), 'utf8'),
    ].join('\n'));

    collect('dist/licenses', 'bins.jsonl', 'driver.jsonl');
    const assembled = run(root);
    assert.equal(assembled.status, 0, assembled.stdout + assembled.stderr);
    collect('dist-trial/licenses', 'trial.jsonl');

    for (const output of ['dist', 'dist-trial']) {
      const licenseDir = join(root, output, 'licenses');
      for (const [name, source] of [
        ['LICENSE', 'LICENSE'],
        ['OpenVR-SDK.txt', 'licenses/OpenVR-SDK.txt'],
        ['openvr_sys.txt', 'licenses/openvr_sys.txt'],
      ]) {
        assert.deepEqual(readFileSync(join(licenseDir, name)), readFileSync(join(repository, source)));
      }
      for (const license of rustLicenses) {
        assert.equal(
          readFileSync(join(licenseDir, 'rust', license.split('/').at(-1)), 'utf8'),
          'Mock Rust notice ' + license,
        );
      }
      assert.equal(
        readFileSync(join(licenseDir, 'third-party', 'synthetic-driver-crate-1.0.0', 'LICENSE'), 'utf8'),
        'synthetic-driver-crate-1.0.0 license text',
      );
    }
    const extra = 'licenses/third-party/synthetic-trial-crate-1.0.0/LICENSE';
    assert.ok(existsSync(join(root, 'dist-trial', extra)));
    assert.ok(!existsSync(join(root, 'dist', extra)));
  });
});

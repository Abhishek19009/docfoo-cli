import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, readdir, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { parseChecksums, releaseCreateArgs, safeName, sha256, validateVersion, verifyChecksums, verifyReleasePair } from './distribution.mjs';

const digest = 'a'.repeat(64);
const root = new URL('../', import.meta.url);

test('public documentation has no machine paths, private repository links or em dashes', async () => {
  const directory = new URL('distribution/public/', root);
  const files = (await readdir(directory)).filter(name => name.endsWith('.md'));
  for (const file of [...files.map(name => `distribution/public/${name}`), 'distribution/release-notes.md']) {
    const text = await readFile(new URL(file, root), 'utf8');
    assert.doesNotMatch(text, /\u2014/, `${file}: use plain punctuation`);
    assert.doesNotMatch(text, /pi-clipboard|[A-Za-z]:\\Users\\|\/home\/abhik|docfoo-cli-source/i, `${file}: contains local or private details`);
  }
});

test('release notes and download names match the current version', async () => {
  const manifest = await readFile(new URL('Cargo.toml', root), 'utf8');
  const version = /^version = "([^"]+)"$/m.exec(manifest)[1];
  const notes = await readFile(new URL('distribution/release-notes.md', root), 'utf8');
  assert.equal(notes, await readFile(new URL(`docs/releases/v${version}.md`, root), 'utf8'));
  assert.ok(notes.startsWith(`# v${version}\n`));
  const readme = await readFile(new URL('distribution/public/README.md', root), 'utf8');
  for (const suffix of ['windows-x64.zip', 'linux-x64.tar.gz']) {
    for (const text of [notes, readme]) assert.ok(text.includes(`docfoo-cli-${version}-${suffix}`));
  }
});
test('release titles use only the version tag for stable and prerelease versions', () => {
  const config = { product: 'DocFoo CLI', publicRepository: 'owner/releases', branch: 'main' };
  for (const version of ['0.1.0', '0.1.1', '1.2.3', '2.0.0-rc.1']) {
    const args = releaseCreateArgs(config, { version, notes: 'notes.md', artifacts: 'dist' }, ['app.zip']);
    assert.equal(args[2], `v${version}`);
    assert.equal(args[args.indexOf('--title') + 1], `v${version}`);
    assert.ok(!args.some(arg => arg.includes(config.product)));
    assert.ok(args.includes('--draft'));
    assert.equal(args.includes('--prerelease'), version.includes('-'));
    assert.equal(args.at(-1), path.join('dist', 'app.zip'));
  }
});
test('versions reject shell/path input and accept stable/prerelease versions', () => {
  for (const version of ['0.1.0', '1.2.3-rc.1']) assert.equal(validateVersion(version), version);
  for (const version of ['v1.2.3', '01.2.3', '../1.2.3', '1.2.3;echo', '', undefined]) assert.throws(() => validateVersion(version));
});
test('asset/tag names cannot traverse paths', () => {
  assert.equal(safeName('docfoo-cli-0.1.5-windows-x64.zip'), 'docfoo-cli-0.1.5-windows-x64.zip');
  for (const name of ['../secret', '/secret', 'C:\\secret', 'a/b', 'a..b', '-flag', 'a b']) assert.throws(() => safeName(name));
});
test('checksum parser is strict, portable and rejects duplicate/path targets', () => {
  assert.equal(parseChecksums(`${digest}  app.zip\r\n`).get('app.zip'), digest);
  for (const text of [`${digest}  ../secret`, `${digest}  a\n${digest}  a`, 'abc  a', `${digest} *a`]) assert.throws(() => parseChecksums(text));
});
async function fixture(callback) {
  const directory = await mkdtemp(path.join(tmpdir(), 'distribution-test-'));
  try { await callback(directory); } finally { await rm(directory, { recursive: true, force: true }); }
}
test('sidecars verify bytes and detect corruption or missing checksums', () => fixture(async directory => {
  await writeFile(path.join(directory, 'app.zip'), 'artifact');
  const hash = await sha256(path.join(directory, 'app.zip'));
  await writeFile(path.join(directory, 'app.zip.sha256'), `${hash}  app.zip\n`);
  assert.equal((await verifyChecksums(directory, ['app.zip', 'app.zip.sha256'])).get('app.zip'), hash);
  await assert.rejects(verifyChecksums(directory, ['app.zip']), /No checksum/);
  await writeFile(path.join(directory, 'app.zip'), 'tampered');
  await assert.rejects(verifyChecksums(directory, ['app.zip', 'app.zip.sha256']), /mismatch/);
}));
test('manifest rejects unlisted targets and incorrect sidecar naming', () => fixture(async directory => {
  await writeFile(path.join(directory, 'app.zip'), 'artifact');
  await writeFile(path.join(directory, 'SHA256SUMS.txt'), `${digest}  secret.zip\n`);
  await assert.rejects(verifyChecksums(directory, ['app.zip', 'SHA256SUMS.txt']), /Unexpected/);
  await writeFile(path.join(directory, 'app.zip.sha256'), `${digest}  other.zip\n`);
  await assert.rejects(verifyChecksums(directory, ['app.zip', 'app.zip.sha256']), /sidecar mismatch/);
}));
test('pinned model digests work without accepting unchecked assets', () => fixture(async directory => {
  await writeFile(path.join(directory, 'model.onnx'), 'model');
  const hash = await sha256(path.join(directory, 'model.onnx'));
  await verifyChecksums(directory, ['model.onnx'], { 'model.onnx': hash });
  await assert.rejects(verifyChecksums(directory, ['model.onnx'], { 'model.onnx': digest }), /mismatch/);
}));
function releasePair() {
  const source = { tag_name: 'v1.0.0', name: 'Version 1', body: 'Original notes.', draft: false, prerelease: false, assets: [{ name: 'app.zip', size: 8, digest: `sha256:${digest}` }] };
  const destination = structuredClone(source);
  destination.body += '\nMigration context.';
  return { source, destination };
}
test('retirement requires an identical published counterpart with original notes', async () => {
  const { source, destination } = releasePair();
  assert.deepEqual(await verifyReleasePair(source, destination), source.assets);
});
test('retirement rejects absent counterparts, different tags and drafts', async () => {
  const { source, destination } = releasePair();
  await assert.rejects(verifyReleasePair(source, null), /Missing public/);
  await assert.rejects(verifyReleasePair(source, { ...destination, tag_name: 'v2.0.0' }), /Missing public/);
  await assert.rejects(verifyReleasePair({ ...source, draft: true }, destination), /draft/);
  await assert.rejects(verifyReleasePair(source, { ...destination, draft: true }), /draft/);
});
test('retirement rejects changed prerelease status, title or original notes', async () => {
  const { source, destination } = releasePair();
  await assert.rejects(verifyReleasePair(source, { ...destination, prerelease: true }), /Prerelease/);
  await assert.rejects(verifyReleasePair(source, { ...destination, name: 'Different' }), /notes mismatch/);
  await assert.rejects(verifyReleasePair(source, { ...destination, body: 'Lost notes' }), /notes mismatch/);
});
test('retirement rejects missing, renamed, resized, extra and duplicate assets', async () => {
  const { source, destination } = releasePair();
  await assert.rejects(verifyReleasePair(source, { ...destination, assets: [] }), /count/);
  for (const change of [{ name: 'other.zip' }, { size: 9 }]) {
    await assert.rejects(verifyReleasePair(source, { ...destination, assets: [{ ...destination.assets[0], ...change }] }), /name\/size/);
  }
  await assert.rejects(verifyReleasePair(source, { ...destination, assets: [...destination.assets, { name: 'extra.zip', size: 1, digest: `sha256:${digest}` }] }), /count/);
  await assert.rejects(verifyReleasePair(source, { ...destination, assets: [...destination.assets, ...destination.assets] }), /Duplicate/);
});
test('retirement cannot accept unverified, invalid or different SHA-256 digests', async () => {
  const { source, destination } = releasePair();
  for (const hash of [null, 'unchecked', `sha256:${'b'.repeat(64)}`]) {
    await assert.rejects(verifyReleasePair(source, { ...destination, assets: [{ ...destination.assets[0], digest: hash }] }), /digest|SHA-256/);
  }
});
test('retirement supports verified download/hash fallback for missing API digests', async () => {
  const { source, destination } = releasePair();
  source.assets[0].digest = null;
  destination.assets[0].digest = null;
  const roles = [];
  const verified = await verifyReleasePair(source, destination, async (role, release, asset) => {
    roles.push(role);
    assert.equal(release.tag_name, 'v1.0.0');
    assert.equal(asset.name, 'app.zip');
    return `sha256:${digest}`;
  });
  assert.deepEqual(roles, ['source', 'public']);
  assert.equal(verified[0].digest, `sha256:${digest}`);
});

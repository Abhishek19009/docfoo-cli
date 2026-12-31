#!/usr/bin/env node
// Shared by both products. Only explicit public files and binary assets cross repos.
import { createHash } from 'node:crypto';
import { createReadStream, existsSync } from 'node:fs';
import { copyFile, lstat, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const root = fileURLToPath(new URL('../', import.meta.url));
const VERSION = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:[0-9A-Za-z-]+\.)*[0-9A-Za-z-]+)?$/;
export function validateVersion(version) {
  if (!VERSION.test(version)) throw new Error('Version must be X.Y.Z or X.Y.Z-prerelease, without a v prefix.');
  return version;
}
export function safeName(name) {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name) || name.includes('..')) throw new Error(`Unsafe asset/tag name: ${name}`);
  return name;
}
export function parseChecksums(text) {
  const entries = new Map();
  for (const line of text.trim().split(/\r?\n/)) {
    const match = /^([a-fA-F0-9]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)$/.exec(line);
    if (!match) throw new Error('Invalid SHA-256 checksum line.');
    const name = safeName(match[2]);
    if (entries.has(name)) throw new Error(`Duplicate checksum: ${name}`);
    entries.set(name, match[1].toLowerCase());
  }
  return entries;
}
export async function sha256(file) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest('hex');
}
async function regular(file) {
  const stat = await lstat(file);
  if (!stat.isFile() || stat.isSymbolicLink()) throw new Error(`Not a regular file: ${file}`);
  return stat;
}
export async function verifyChecksums(directory, names, pins = {}) {
  const expected = new Map();
  for (const name of names) {
    safeName(name);
    await regular(path.join(directory, name));
    if (name === 'SHA256SUMS.txt' || name.endsWith('.sha256')) {
      const entries = parseChecksums(await readFile(path.join(directory, name), 'utf8'));
      if (name.endsWith('.sha256') && (entries.size !== 1 || !entries.has(name.slice(0, -7)))) throw new Error(`Checksum sidecar mismatch: ${name}`);
      for (const [asset, hash] of entries) {
        if (!names.includes(asset) || expected.has(asset)) throw new Error(`Unexpected/duplicate checksum target: ${asset}`);
        expected.set(asset, hash);
      }
    }
  }
  const hashes = new Map();
  for (const name of names) {
    const hash = await sha256(path.join(directory, name));
    hashes.set(name, hash);
    if (name === 'SHA256SUMS.txt' || name.endsWith('.sha256')) continue;
    const checksum = expected.get(name) ?? pins[name];
    if (!checksum) throw new Error(`No checksum or pinned digest for ${name}`);
    if (hash !== checksum) throw new Error(`SHA-256 mismatch: ${name}`);
  }
  return hashes;
}
export async function verifyReleasePair(source, destination, resolveDigest = async (_role, _release, asset) => asset.digest) {
  const tag = safeName(source.tag_name);
  if (!destination || destination.tag_name !== tag) throw new Error(`Missing public counterpart: ${tag}`);
  if (source.draft || destination.draft) throw new Error(`Refusing to retire a draft or use a public draft: ${tag}`);
  if (source.prerelease !== destination.prerelease) throw new Error(`Prerelease status mismatch: ${tag}`);
  if (destination.name !== (source.name || tag) || !(destination.body ?? '').startsWith(source.body ?? '')) throw new Error(`Public title/original notes mismatch: ${tag}`);
  for (const release of [source, destination]) {
    if (new Set(release.assets.map(asset => safeName(asset.name))).size !== release.assets.length) throw new Error(`Duplicate asset name: ${tag}`);
  }
  if (source.assets.length !== destination.assets.length) throw new Error(`Asset count mismatch: ${tag}`);
  const verified = [];
  for (const asset of source.assets) {
    const counterpart = destination.assets.find(item => item.name === asset.name);
    if (!counterpart || !Number.isSafeInteger(asset.size) || asset.size < 1 || counterpart.size !== asset.size) throw new Error(`Asset name/size mismatch: ${tag}/${asset.name}`);
    const a = await resolveDigest('source', source, asset);
    const b = await resolveDigest('public', destination, counterpart);
    if (![a, b].every(digest => typeof digest === 'string' && /^sha256:[a-f0-9]{64}$/i.test(digest))) throw new Error(`Missing/invalid verified digest: ${tag}/${asset.name}`);
    if (a.toLowerCase() !== b.toLowerCase()) throw new Error(`Public SHA-256 mismatch: ${tag}/${asset.name}`);
    verified.push({ name: asset.name, size: asset.size, digest: a.toLowerCase() });
  }
  return verified;
}
function run(program, args, cwd = root, token) {
  const env = token ? { ...process.env, GH_TOKEN: token } : process.env;
  const result = spawnSync(program, args, { cwd, env, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${program} failed: ${result.stderr?.trim() || result.stdout?.trim()}`);
  return result.stdout.trim();
}
function gh(args) { return run('gh', args); }
function api(endpoint, token) { return JSON.parse(run('gh', ['api', endpoint, '-H', 'Cache-Control: no-cache'], root, token)); }
function releases(repo) { return JSON.parse(gh(['api', `repos/${repo}/releases`, '-H', 'Cache-Control: no-cache', '--paginate', '--slurp'])).flat(); }
function releaseByTag(repo, tag, allowMissing = false) {
  try {
    // Resolve the exact release, including drafts whose Git tag is not created yet.
    // Paginated release lists can briefly lag immediately after mutations.
    const view = JSON.parse(gh(['release', 'view', tag, '--repo', repo, '--json', 'apiUrl']));
    return api(view.apiUrl);
  } catch (error) {
    if (allowMissing && /release not found|HTTP 404/.test(error.message)) return null;
    throw error;
  }
}
async function config() {
  const c = JSON.parse(await readFile(path.join(root, 'distribution/release.json'), 'utf8'));
  for (const key of ['sourceRepository', 'publicRepository']) {
    if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(c[key])) throw new Error(`Invalid ${key}`);
  }
  if (c.sourceRepository === c.publicRepository || c.branch !== 'main') throw new Error('Require separate repositories with main as default.');
  for (const name of c.publicFiles) {
    if (!/^(README\.md|LICENSE|SECURITY\.md|SUPPORT\.md|install\.(sh|ps1))$/.test(name)) throw new Error(`Public file is not permitted: ${name}`);
  }
  if (new Set(c.publicFiles).size !== c.publicFiles.length) throw new Error('Duplicate public file.');
  return c;
}
async function productVersion(c) {
  const content = await readFile(path.join(root, c.versionFile), 'utf8');
  const version = c.versionFormat === 'json' ? JSON.parse(content).version : /^version = "([^"]+)"$/m.exec(content)?.[1];
  return validateVersion(version ?? '');
}
async function check(c) {
  const directory = path.join(root, 'distribution/public');
  const actual = (await readdir(directory)).sort();
  if (JSON.stringify(actual) !== JSON.stringify([...c.publicFiles].sort())) throw new Error('Public directory differs from its explicit allowlist.');
  for (const name of actual) await regular(path.join(directory, name));
  if (await readFile(path.join(root, 'LICENSE'), 'utf8') !== await readFile(path.join(directory, 'LICENSE'), 'utf8')) throw new Error('Public/source LICENSE mismatch.');
  for (const name of c.publicFiles.filter(n => n.startsWith('install.'))) {
    if (await readFile(path.join(root, name), 'utf8') !== await readFile(path.join(directory, name), 'utf8')) throw new Error(`Public bootstrap out of sync: ${name}`);
  }
  await productVersion(c);
  console.log(`Checked ${c.product}: public allowlist, license, bootstraps and version.`);
}
function repositories(c) {
  for (const [repo, visibility] of [[c.sourceRepository, 'private'], [c.publicRepository, 'public']]) {
    const info = api(`repos/${repo}`, repo === c.sourceRepository ? process.env.SOURCE_READ_TOKEN : undefined);
    if (info.full_name.toLowerCase() !== repo.toLowerCase() || info.visibility !== visibility || info.default_branch !== c.branch) throw new Error(`Repository visibility/name/branch mismatch: ${repo}`);
  }
}
async function sync(c) {
  await check(c);
  repositories(c);
  const temporary = await mkdtemp(path.join(tmpdir(), 'public-docs-'));
  const checkout = path.join(temporary, 'repo');
  try {
    gh(['repo', 'clone', c.publicRepository, checkout, '--', '--depth=1', '--branch', c.branch]);
    const tracked = run('git', ['ls-files'], checkout).split(/\r?\n/).filter(Boolean);
    if (tracked.some(name => !c.publicFiles.includes(name))) throw new Error('Public repository has files outside the allowlist; refusing to modify it.');
    for (const name of c.publicFiles) await copyFile(path.join(root, 'distribution/public', name), path.join(checkout, name));
    run('git', ['add', '--', ...c.publicFiles], checkout);
    if (!run('git', ['diff', '--cached', '--name-only'], checkout)) { console.log('Public files already synchronized.'); return; }
    run('git', ['commit', '-m', `Update ${c.product} documentation`], checkout);
    run('git', ['push', 'origin', `HEAD:${c.branch}`], checkout);
    console.log(`Synchronized ${c.publicRepository} (${c.publicFiles.length} allowlisted files).`);
  } finally { await rm(temporary, { recursive: true, force: true }); }
}
async function verify(c, version, directory) {
  validateVersion(version);
  const names = c.artifacts.map(name => safeName(name.replaceAll('{version}', version)));
  const actual = (await readdir(directory)).sort();
  if (JSON.stringify(actual) !== JSON.stringify([...names].sort())) throw new Error(`Artifact directory must contain exactly: ${names.join(', ')}`);
  await verifyChecksums(directory, names);
  console.log(`Verified ${names.length} allowlisted release files.`);
  return names;
}
async function remoteHashes(repo, release, localDirectory, names, hashes) {
  const assets = release.assets;
  if (assets.length !== names.length || assets.some(a => !names.includes(a.name))) throw new Error(`Remote asset allowlist mismatch for ${release.tag_name}`);
  const temporary = await mkdtemp(path.join(tmpdir(), 'release-verify-'));
  try {
    for (const asset of assets) {
      if (asset.size !== (await regular(path.join(localDirectory, asset.name))).size) throw new Error(`Remote size mismatch: ${asset.name}`);
      const expected = `sha256:${hashes.get(asset.name)}`;
      if (asset.digest) {
        if (asset.digest !== expected) throw new Error(`Remote digest mismatch: ${asset.name}`);
      } else {
        gh(['release', 'download', release.tag_name, '--repo', repo, '--pattern', asset.name, '--dir', temporary]);
        if (await sha256(path.join(temporary, asset.name)) !== hashes.get(asset.name)) throw new Error(`Remote checksum mismatch: ${asset.name}`);
      }
    }
  } finally { await rm(temporary, { recursive: true, force: true }); }
}
async function preflight(c, options) {
  await check(c);
  validateVersion(options.version);
  if (options.version !== await productVersion(c)) throw new Error('Requested version does not match source manifest. Bump and commit the version first.');
  if (!options.notes) throw new Error('A reviewed --notes file is required.');
  const notes = await readFile(options.notes, 'utf8');
  if (!notes.trim() || /\bTODO\b|\bREPLACE_ME\b/.test(notes)) throw new Error('Write curated release notes; placeholders are not allowed.');
}
export function releaseCreateArgs(c, options, names) {
  const tag = `v${validateVersion(options.version)}`;
  const args = ['release', 'create', tag, '--repo', c.publicRepository, '--target', c.branch, '--title', tag, '--notes-file', path.resolve(options.notes), '--draft'];
  if (options.version.includes('-')) args.push('--prerelease');
  args.push(...names.map(name => path.join(options.artifacts, name)));
  return args;
}
async function publish(c, options) {
  await preflight(c, options);
  repositories(c);
  const names = await verify(c, options.version, options.artifacts);
  const tag = `v${options.version}`;
  if (releaseByTag(c.publicRepository, tag, true)) throw new Error(`Release ${tag} already exists; refusing to overwrite or replace it.`);
  gh(releaseCreateArgs(c, options, names));
  const release = releaseByTag(c.publicRepository, tag);
  if (!release?.draft) throw new Error('Expected a draft release.');
  await remoteHashes(c.publicRepository, release, options.artifacts, names, await verifyChecksums(options.artifacts, names));
  console.log(`Verified draft: https://github.com/${c.publicRepository}/releases. Review and publish when ready.`);
}
async function migrate(c) {
  await check(c);
  repositories(c);
  const source = releases(c.sourceRepository).sort((a, b) => a.created_at.localeCompare(b.created_at));
  if (!source.length) { console.log('No private releases to migrate; public releases and original backups are untouched.'); return; }
  const backup = path.join(root, '.deployment-cache');
  await mkdir(backup, { recursive: true });
  await writeFile(path.join(backup, 'original-releases.json'), JSON.stringify(source, null, 2) + '\n');
  for (const original of source) {
    const tag = safeName(original.tag_name);
    if (original.draft) throw new Error(`Refusing to expose a source draft: ${tag}`);
    const names = original.assets.map(a => safeName(a.name));
    const directory = path.join(backup, tag);
    await mkdir(directory, { recursive: true });
    for (const name of names) {
      if (!existsSync(path.join(directory, name))) gh(['release', 'download', tag, '--repo', c.sourceRepository, '--pattern', name, '--dir', directory]);
    }
    const hashes = await verifyChecksums(directory, names, c.migrationPins);
    await remoteHashes(c.sourceRepository, original, directory, names, hashes);
    let destination = releaseByTag(c.publicRepository, tag, true);
    if (!destination) {
      const notesPath = path.join(backup, `${tag}-notes.md`);
      let notes = original.body ?? '';
      notes += `\n\n---\nHistorical release migrated without rebuilding. Originally published ${original.published_at}. Assets and SHA-256 checksums are unchanged; this is not a build of the current source branch. GitHub's automatic source archives contain public documentation/bootstraps, not application source.\n`;
      if (c.publicFiles.includes('install.sh')) notes += `\nCurrent installer bootstraps use the main branch: https://github.com/${c.publicRepository}/blob/main/README.md. Historical /master/ installer links above are obsolete.\n`;
      await writeFile(notesPath, notes);
      const args = ['release', 'create', tag, '--repo', c.publicRepository, '--target', c.branch, '--title', original.name || tag, '--notes-file', notesPath, '--draft'];
      if (original.prerelease) args.push('--prerelease');
      gh(args);
      destination = releaseByTag(c.publicRepository, tag);
    }
    // Resume interrupted drafts without clobbering any already uploaded asset.
    for (const name of names.filter(n => !destination.assets.some(a => a.name === n))) {
      if (!destination.draft) throw new Error(`Published release is incomplete: ${tag}`);
      gh(['release', 'upload', tag, path.join(directory, name), '--repo', c.publicRepository]);
    }
    destination = api(`repos/${c.publicRepository}/releases/${destination.id}`);
    await remoteHashes(c.publicRepository, destination, directory, names, hashes);
    if (destination.draft) gh(['release', 'edit', tag, '--repo', c.publicRepository, '--draft=false', '--latest=false']);
    console.log(`Migrated and verified ${tag}: ${names.length} unchanged assets.`);
  }
  const latest = api(`repos/${c.sourceRepository}/releases/latest`);
  gh(['release', 'edit', latest.tag_name, '--repo', c.publicRepository, '--latest']);
  console.log(`Latest release preserved: ${latest.tag_name}. Original private releases and local backup remain intact.`);
}
async function retirePrivate(c, apply) {
  await check(c);
  repositories(c);
  const source = releases(c.sourceRepository);
  if (!source.length) { console.log('Private repository already has no GitHub Releases; nothing to retire.'); return; }
  const publicReleases = releases(c.publicRepository);
  const privateTags = () => api(`repos/${c.sourceRepository}/git/matching-refs/tags/`).map(ref => ({ ref: ref.ref, sha: ref.object.sha })).sort((a, b) => a.ref.localeCompare(b.ref));
  const originalTags = privateTags();
  const resolveDigest = async (role, release, asset) => {
    if (asset.digest != null) return asset.digest;
    const directory = await mkdtemp(path.join(tmpdir(), 'retire-verify-'));
    try {
      const repo = role === 'source' ? c.sourceRepository : c.publicRepository;
      gh(['release', 'download', release.tag_name, '--repo', repo, '--pattern', asset.name, '--dir', directory]);
      await regular(path.join(directory, asset.name));
      return `sha256:${await sha256(path.join(directory, asset.name))}`;
    } finally { await rm(directory, { recursive: true, force: true }); }
  };
  const plan = [];
  // Verify the entire inventory before permitting any deletion.
  for (const original of source) {
    const destination = publicReleases.find(release => release.tag_name === original.tag_name);
    const assets = await verifyReleasePair(original, destination, resolveDigest);
    if (![original.id, destination.id].every(id => Number.isSafeInteger(id) && id > 0)) throw new Error(`Invalid release ID: ${original.tag_name}`);
    plan.push({ source: original, destination, assets });
    console.log(`Verified public counterpart ${original.tag_name}: ${assets.length} identical assets.`);
  }
  const backup = path.join(root, '.deployment-cache');
  await mkdir(backup, { recursive: true });
  const reportPath = path.join(backup, `private-retirement-${Date.now()}.json`);
  const report = { sourceRepository: c.sourceRepository, publicRepository: c.publicRepository, apply: !!apply, verifiedAt: new Date().toISOString(), originalTags, plan, retired: [] };
  await writeFile(reportPath, JSON.stringify(report, null, 2) + '\n');
  if (!apply) { console.log(`Dry run: ${plan.length} private Releases can be retired. Repeat with --apply after approval. Audit: ${reportPath}`); return; }
  for (const entry of plan) {
    // Recheck live data to detect changes since planning, then delete by exact
    // private release ID (never a public release, Git ref or a reused tag).
    const original = api(`repos/${c.sourceRepository}/releases/${entry.source.id}`);
    const destination = api(`repos/${c.publicRepository}/releases/${entry.destination.id}`);
    if (original.id !== entry.source.id || destination.id !== entry.destination.id) throw new Error('Release identity changed during cleanup.');
    await verifyReleasePair(original, destination, resolveDigest);
    gh(['api', `repos/${c.sourceRepository}/releases/${entry.source.id}`, '--method', 'DELETE']);
    report.retired.push({ id: original.id, tag: original.tag_name, retiredAt: new Date().toISOString() });
    await writeFile(reportPath, JSON.stringify(report, null, 2) + '\n');
    console.log(`Retired private Release ${original.tag_name}; public assets and source Git tag kept.`);
  }
  if (JSON.stringify(privateTags()) !== JSON.stringify(originalTags)) throw new Error('Source Git tags changed during cleanup; inspect the audit report.');
  if (releases(c.sourceRepository).length) throw new Error('Private release list is not empty; inspect for concurrent changes or retry verification.');
  console.log(`Private GitHub Releases: 0. Source tags/history and local backups retained. Audit: ${reportPath}`);
}
async function main() {
  const [command, ...args] = process.argv.slice(2);
  const options = {};
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--apply') { options.apply = true; continue; }
    if (!['--version', '--artifacts', '--notes'].includes(args[i]) || !args[i + 1]) throw new Error('Use --version, --artifacts and --notes with values, or retire-private --apply.');
    options[args[i].slice(2)] = args[++i];
  }
  if (options.apply && command !== 'retire-private') throw new Error('--apply is only valid with retire-private.');
  if (options.artifacts) options.artifacts = path.resolve(options.artifacts);
  const c = await config();
  switch (command) {
    case 'check': return check(c);
    case 'sync': return sync(c);
    case 'preflight': return preflight(c, options);
    case 'verify': return verify(c, options.version, options.artifacts ?? '');
    case 'publish': return publish(c, options);
    case 'migrate': return migrate(c);
    case 'retire-private': return retirePrivate(c, options.apply);
    default: throw new Error('Usage: node scripts/distribution.mjs check|preflight|sync|verify|publish|migrate|retire-private [--version X.Y.Z --artifacts DIR --notes FILE] [--apply for retire-private only]');
  }
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
}

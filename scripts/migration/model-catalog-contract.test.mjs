import test from 'node:test'
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { readFile, writeFile, mkdir, mkdtemp, readdir, lstat, realpath, rm, unlink, symlink, utimes } from 'node:fs/promises'
import { dirname, resolve, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { SOURCE_PATH, GENERATOR_PATH, OUTPUT_PATHS, sortJson, sha256 } from './generate-model-catalog.mjs'

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..')
const originalSource = await readFile(resolve(ROOT, SOURCE_PATH))
const originalGenerator = await readFile(resolve(ROOT, GENERATOR_PATH))
const temporaryParent = resolve(ROOT, '.local-data/model-catalog-tests')
await mkdir(temporaryParent, { recursive: true })
const gitEnv = { ...process.env, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: process.platform === 'win32' ? 'NUL' : '/dev/null' }
function git(root, ...args) {
  const result = spawnSync('git', ['-C', root, '-c', 'user.name=Catalog fixture',
    '-c', 'user.email=catalog-fixture@example.invalid', ...args], { env: gitEnv, encoding: 'utf8', timeout: 10000 })
  assert.equal(result.status, 0, result.stderr)
  return result.stdout.trim()
}
function fixturePath(root, name) {
  const path = resolve(root, name)
  assert.ok(relative(root, path) && !relative(root, path).startsWith(`..${sep}`))
  return path
}
async function removeFixtureFile(root, name) {
  const path = fixturePath(root, name)
  assert.equal(await realpath(dirname(path)), dirname(path))
  await unlink(path)
}
async function fixture(t) {
  const root = await mkdtemp(resolve(temporaryParent, 'fixture-'))
  t.after(async () => {
    const actual = await realpath(root)
    assert.equal(dirname(actual), await realpath(temporaryParent))
    assert.ok(actual.split(sep).at(-1).startsWith('fixture-'))
    await rm(actual, { recursive: true })
  })
  await mkdir(dirname(resolve(root, SOURCE_PATH)), { recursive: true })
  await mkdir(dirname(resolve(root, GENERATOR_PATH)), { recursive: true })
  await writeFile(resolve(root, SOURCE_PATH), originalSource)
  await writeFile(resolve(root, GENERATOR_PATH), originalGenerator)
  await symlink(resolve(ROOT, 'node_modules'), resolve(root, 'node_modules'), 'dir')
  git(root, '-c', 'init.defaultBranch=main', 'init', '--quiet')
  git(root, 'add', '--', SOURCE_PATH)
  git(root, 'commit', '--quiet', '-m', 'Synthetic model source fixture')
  return root
}
function command(root, args = [], options = {}) {
  return spawnSync(process.execPath, ['--experimental-strip-types', ...options.nodeArgs ?? [],
    resolve(root, GENERATOR_PATH), ...args], {
    cwd: options.cwd ?? root, env: { ...gitEnv, ...options.env },
    encoding: 'utf8', timeout: 25000, maxBuffer: 2 * 1024 * 1024,
  })
}
function succeeds(result) { assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`) }
async function generate(root) { succeeds(command(root)); return JSON.parse(await readFile(resolve(root, OUTPUT_PATHS[0]), 'utf8')) }
async function snapshot(root, prefix = '') {
  const result = {}
  for (const entry of await readdir(resolve(root, prefix), { withFileTypes: true })) {
    const name = prefix ? `${prefix}/${entry.name}` : entry.name
    const path = resolve(root, name)
    const stat = await lstat(path, { bigint: true })
    if (entry.isSymbolicLink()) result[name] = { type: 'symlink', mtime: String(stat.mtimeNs) }
    else if (entry.isDirectory()) Object.assign(result, await snapshot(root, name))
    else result[name] = { bytes: sha256(await readFile(path)), mtime: String(stat.mtimeNs) }
  }
  return result
}
async function commitSource(root, text) {
  await writeFile(resolve(root, SOURCE_PATH), text)
  git(root, 'add', '--', SOURCE_PATH)
  git(root, 'commit', '--quiet', '-m', 'Synthetic reviewed source change')
}

test('catalog-json-v1 sorts objects by UTF-16 while retaining arrays and optional false', () => {
  assert.equal(JSON.stringify(sortJson({ '\ufb33': 1, '😀': 2, a: [false, 'z', 'a'] })), '{"a":[false,"z","a"],"😀":2,"דּ":1}')
  assert.notDeepEqual(sortJson({ a: false }), sortJson({}))
  for (const value of [undefined, NaN, Infinity, 0.1, 1n, () => 1, Symbol('x'), new Date(), '\ud800']) {
    assert.throws(() => sortJson(value))
  }
  const cycle = {}; cycle.self = cycle
  assert.throws(() => sortJson(cycle))
  assert.throws(() => sortJson(new Array(1)))
  assert.throws(() => sortJson(Object.defineProperty({}, 'x', { get: () => 1 })))
  assert.throws(() => sortJson(Object.assign([], { hidden: true })))
  const hidden = Object.defineProperty({}, 'x', { value: 1 })
  assert.throws(() => sortJson(hidden))
})

test('generated models, five adapter groups and derived sizes match controlled source semantics', async (t) => {
  const root = await fixture(t)
  const catalog = await generate(root)
  const { data, provenance, payloadSha256, catalogVersion } = catalog
  assert.equal(data.models.length, 51)
  assert.equal(data.imageGenerationSizes.length, 24)
  assert.deepEqual(data.modelKinds, ['image', 'video', 'chat', 'audio'])
  assert.deepEqual(data.adapterIds, ['openai', 'openai-sub2api', 'apimart', 'volcengine', 'minimax'])
  assert.equal(data.providers.length, 5)
  assert.deepEqual(data.providers[2], { adapterId: 'apimart', builtinModelKeys: [], catalogProviderId: 'apimart', kindsWithBuiltinModels: [] })
  assert.deepEqual(Object.keys(data.defaultModelKeys), ['chat', 'image'])
  assert.equal(data.models[0].key, 'openai:gpt-image-2.5-flare')
  assert.equal(data.models[1].remoteModelId, 'gpt-image-2.5-flare-2026-09-08')
  const image = data.models.find((m) => m.key === 'openai:gpt-image-2')
  assert.equal(image.imageSizing.options[0].value, 'auto')
  assert.equal(image.imageSizing.defaultSize, '1024x1024')
  assert.ok(!image.imageSizing.supportedSizes.includes('720x1280'))
  assert.equal(image.imageSizing.uiNormalizations.find((x) => x.requestedSize === '720x1280').normalizedSize, '2160x3840')
  assert.equal(image.supportsAutomaticImageSize, true)
  assert.ok(!Object.hasOwn(data.models.find((m) => m.key === 'openai:gpt-image-1'), 'supportsAutomaticImageSize'))
  assert.ok(!data.models.some((m) => m.key === 'openai:gpt-image-2.5'))
  assert.deepEqual(data.unknownImageSizing.supportedSizes, ['1024x1024'])
  assert.ok(!data.unknownImageSizing.supportedSizes.includes('auto'))
  assert.equal(provenance.sourceCommit, git(root, 'log', '-1', '--format=%H', '--', SOURCE_PATH))
  assert.equal(provenance.sourceBlobOid, git(root, 'rev-parse', `${provenance.sourceCommit}:${SOURCE_PATH}`))
  assert.equal(provenance.sourceSha256, sha256(originalSource))
  assert.equal(provenance.generatorSha256, sha256(originalGenerator))
  assert.equal(payloadSha256, sha256(Buffer.from(JSON.stringify(sortJson(data)))))
  assert.equal(catalogVersion, `catalog-v1:sha256:${payloadSha256}`)
  const raw = await readFile(resolve(root, OUTPUT_PATHS[0]))
  const rust = await readFile(resolve(root, OUTPUT_PATHS[1]), 'utf8')
  assert.ok(rust.includes(`MODEL_CATALOG_FILE_SHA256: &str = "${sha256(raw)}"`))
  assert.ok(!rust.includes('GPT Image'))
  const semantic = JSON.parse(await readFile(resolve(root, OUTPUT_PATHS[2]), 'utf8'))
  assert.equal(semantic.lookupCases.find((c) => c.modelKey === 'catalog-fixture:gpt-image-2' && c.adapterId === 'openai').expectedKey, 'openai:gpt-image-2')
  assert.equal(semantic.lookupCases.find((c) => c.modelKey === 'catalog-fixture:gpt-image-2' && c.adapterId === 'minimax').expectedKey, null)
  assert.deepEqual(semantic.remoteLookupCases.find((c) => c.remoteModelId === 'gpt-image-2').expectedKeys, ['openai:gpt-image-2', 'openai-sub2api:gpt-image-2'])
  assert.equal(semantic.inferKindCases.find((c) => c.remoteModelId === 'image-video-voice').expectedKind, 'audio')
  assert.equal(semantic.inferKindCases.find((c) => c.remoteModelId === 'image-video').expectedKind, 'video')
  const chat = semantic.imageSizingCases.find((c) => c.modelKey === 'openai:gpt-5.6-sol')
  assert.deepEqual(chat.supportedSizes, [])
  assert.equal(chat.options[0].value, '1024x1024')
  assert.equal(semantic.configuredModelCases[0].expected.enabled, true)
  assert.equal(semantic.configuredModelCases[0].expected.source, 'builtin')
  assert.equal(semantic.primaryModelKeyCases[0].expectedKey, null)
  assert.equal(semantic.isImageGenerationSizeCases.find((c) => c.input === 1024).expected, false)
  const forbidden = ['hasApiKey', 'secretRef', 'baseUrl', 'supportedOperations', 'available', 'enabled']
  for (const name of forbidden) assert.ok(!JSON.stringify(data).includes(`"${name}"`))
})

test('check is byte deterministic, read-only and independent of CWD/timezone/locale/source mtime/unrelated HEAD', async (t) => {
  const root = await fixture(t)
  await generate(root)
  const before = await snapshot(root)
  succeeds(command(root, ['--check'], { cwd: resolve(root, 'src/shared/domain'), env: { TZ: 'Pacific/Honolulu', LANG: 'zh_CN.UTF-8' } }))
  assert.deepEqual(await snapshot(root), before)
  await utimes(resolve(root, SOURCE_PATH), new Date(100000), new Date(100000))
  succeeds(command(root, ['--check']))
  await writeFile(resolve(root, 'unrelated.txt'), 'synthetic unrelated commit\n')
  git(root, 'add', '--', 'unrelated.txt'); git(root, 'commit', '--quiet', '-m', 'Unrelated native work fixture')
  const second = await snapshot(root)
  succeeds(command(root, ['--check']))
  assert.deepEqual(await snapshot(root), second)
  const bytesBefore = await Promise.all(OUTPUT_PATHS.map((p) => readFile(resolve(root, p))))
  await generate(root)
  const bytesAfter = await Promise.all(OUTPUT_PATHS.map((p) => readFile(resolve(root, p))))
  assert.deepEqual(bytesAfter, bytesBefore)
})

test('missing output, including missing parent directories, is not created by check', async (t) => {
  const root = await fixture(t)
  const before = await snapshot(root)
  assert.equal(command(root, ['--check']).status, 1)
  assert.deepEqual(await snapshot(root), before)
  await generate(root)
  for (const path of OUTPUT_PATHS) {
    const saved = await readFile(resolve(root, path))
    await removeFixtureFile(root, path)
    const snap = await snapshot(root)
    assert.equal(command(root, ['--check']).status, 1)
    assert.deepEqual(await snapshot(root), snap)
    await writeFile(resolve(root, path), saved)
  }
})

test('each of three output files and forged internal provenance/hash fail closed', async (t) => {
  const root = await fixture(t)
  await generate(root)
  for (const path of OUTPUT_PATHS) {
    const saved = await readFile(resolve(root, path))
    await writeFile(resolve(root, path), Buffer.concat([saved, Buffer.from(' ')]))
    assert.equal(command(root, ['--check']).status, 1)
    await writeFile(resolve(root, path), saved)
  }
  const file = resolve(root, OUTPUT_PATHS[0])
  const saved = await readFile(file)
  for (const mutate of [
    (v) => v.data.models.pop(), (v) => v.data.models.reverse(),
    (v) => { v.data.models[0].supportsAutomaticImageSize = false },
    (v) => { v.data.models[0].imageSizeMappings.reverse() },
    (v) => { delete v.data.defaultModelKeys.image },
    (v) => { v.data.models[1].key = v.data.models[0].key },
    (v) => { v.provenance.sourceCommit = '0'.repeat(40) },
    (v) => { v.provenance.sourceBlobOid = '0'.repeat(40) },
    (v) => { v.provenance.sourcePath = '../models.ts' },
    (v) => { v.provenance.sourceSha256 = '0'.repeat(64) },
  ]) {
    const value = JSON.parse(saved)
    mutate(value)
    value.payloadSha256 = sha256(Buffer.from(JSON.stringify(sortJson(value.data))))
    value.catalogVersion = `catalog-v1:sha256:${value.payloadSha256}`
    await writeFile(file, `${JSON.stringify(sortJson(value), null, 2)}\n`)
    assert.equal(command(root, ['--check']).status, 1)
    await writeFile(file, saved)
  }
})

test('dirty or staged model source is rejected before evaluation and artifacts are untouched', async (t) => {
  const root = await fixture(t)
  await generate(root)
  await writeFile(resolve(root, SOURCE_PATH), `${originalSource}\n// uncommitted fixture\n`)
  const snap = await snapshot(root)
  assert.equal(command(root, ['--check']).status, 2)
  assert.deepEqual(await snapshot(root), snap)
  git(root, 'add', '--', SOURCE_PATH)
  assert.equal(command(root, ['--check']).status, 2)
  await writeFile(resolve(root, SOURCE_PATH), originalSource)
  assert.equal(command(root, ['--check']).status, 2)
})

test('new legitimate source commit changes provenance, fails stale check and can regenerate', async (t) => {
  const root = await fixture(t)
  const first = await generate(root)
  await commitSource(root, `${originalSource}\n// reviewed fixture-only comment\n`)
  assert.equal(command(root, ['--check']).status, 1)
  const second = await generate(root)
  assert.equal(first.catalogVersion, second.catalogVersion)
  assert.notEqual(first.provenance.sourceSha256, second.provenance.sourceSha256)
  succeeds(command(root, ['--check']))
})

test('source and output symlinks are rejected without following or replacing them', async (t) => {
  const root = await fixture(t)
  await generate(root)
  await removeFixtureFile(root, SOURCE_PATH)
  await symlink(resolve(ROOT, SOURCE_PATH), resolve(root, SOURCE_PATH))
  assert.equal(command(root, ['--check']).status, 2)
  await removeFixtureFile(root, SOURCE_PATH)
  await writeFile(resolve(root, SOURCE_PATH), originalSource)
  const destination = resolve(root, 'synthetic-target.txt')
  await writeFile(destination, 'must remain unchanged')
  await removeFixtureFile(root, OUTPUT_PATHS[0])
  await symlink(destination, resolve(root, OUTPUT_PATHS[0]))
  assert.equal(command(root).status, 2)
  assert.equal(await readFile(destination, 'utf8'), 'must remain unchanged')
})

test('non-Git source cannot claim controlled provenance', async (t) => {
  const root = await fixture(t)
  const gitPath = resolve(root, '.git')
  assert.equal(dirname(await realpath(gitPath)), await realpath(root))
  await rm(gitPath, { recursive: true })
  // The fixture is nested in the real repo: ls-files/path lookup still cannot identify this fixture as the tracked source.
  assert.equal(command(root, ['--check']).status, 2)
})

test('committed unknown fields, exports, imports, getters, globals, calls and syntax are rejected', async (t) => {
  const changes = [
    ['field', (s) => s.replace("badge: '推荐',", "badge: '推荐', futureCapability: true,")],
    ['type field', (s) => s.replace('  badge?: string', '  futureCapability?: boolean\n  badge?: string')],
    ['export', (s) => `${s}\nexport const NEW_CAPABILITY = true\n`],
    ['import', (s) => `import 'node:fs'\n${s}`],
    ['getter', (s) => s.replace("badge: '推荐',", "get badge() { return '推荐' },")],
    ['global', (s) => s.replace("return 'chat'", "return process.env.MODEL_KIND")],
    ['call', (s) => s.replace("remoteModelId.toLowerCase()", "remoteModelId.toUpperCase()")],
    ['syntax', (s) => `${s}\nthrow new Error('unreviewed')\n`],
    ['union', (s) => s.replace("export type ModelKind = 'image' | 'video' | 'chat' | 'audio'", 'export type ModelKind = string')],
  ]
  for (const [name, change] of changes) {
    await t.test(name, async (subtest) => {
      const root = await fixture(subtest)
      await commitSource(root, change(originalSource.toString()))
      const before = await snapshot(root)
      assert.equal(command(root, ['--check']).status, 2)
      assert.deepEqual(await snapshot(root), before)
    })
  }
})

test('model ordering and absent versus false are source-derived, not hand-maintained tables', async (t) => {
  const root = await fixture(t)
  const first = await generate(root)
  const changed = originalSource.toString().replace("['', '-2026-09-08']", "['-2026-09-08', '']")
    .replace("remoteModelId: 'gpt-image-1.5',", "remoteModelId: 'gpt-image-1.5', supportsAutomaticImageSize: false,")
  await commitSource(root, changed)
  assert.equal(command(root, ['--check']).status, 1)
  const second = await generate(root)
  assert.notEqual(first.catalogVersion, second.catalogVersion)
  assert.equal(second.data.models[0].remoteModelId, 'gpt-image-2.5-flare-2026-09-08')
  assert.equal(second.data.models.find((m) => m.remoteModelId === 'gpt-image-1.5').supportsAutomaticImageSize, false)
  succeeds(command(root, ['--check']))
})

test('dependency/version precondition failure refuses to generate', async (t) => {
  const root = await fixture(t)
  await removeFixtureFile(root, 'node_modules')
  await mkdir(resolve(root, 'node_modules/typescript'), { recursive: true })
  await writeFile(resolve(root, 'node_modules/typescript/package.json'), '{"name":"typescript","version":"0.0.0"}')
  const before = await snapshot(root)
  assert.equal(command(root).status, 3)
  assert.deepEqual(await snapshot(root), before)
})

test('check executes with common network clients denied in both main and evaluation worker', async (t) => {
  const root = await fixture(t)
  await generate(root)
  const guard = resolve(root, 'deny-network.mjs')
  await writeFile(guard, `import http from 'node:http';import https from 'node:https';import net from 'node:net';
import tls from 'node:tls';import dns from 'node:dns';import dgram from 'node:dgram';
const deny=()=>{throw new Error('NETWORK_FORBIDDEN_IN_CATALOG_TEST')};
for(const m of [http,https]){m.request=deny;m.get=deny}net.connect=deny;net.createConnection=deny;
net.Socket.prototype.connect=deny;tls.connect=deny;dns.lookup=deny;dns.resolve=deny;
dgram.createSocket=deny;globalThis.fetch=deny;globalThis.WebSocket=deny;\n`)
  const before = await snapshot(root)
  succeeds(command(root, ['--check'], { nodeArgs: ['--import', guard] }))
  assert.deepEqual(await snapshot(root), before)
})

test('original source and original project configuration remain unchanged', async () => {
  assert.deepEqual(await readFile(resolve(ROOT, SOURCE_PATH)), originalSource)
  assert.equal(git(ROOT, 'status', '--short', '--', SOURCE_PATH, 'package.json', 'pnpm-lock.yaml'), '')
})

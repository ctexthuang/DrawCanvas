#!/usr/bin/env node
// Development-only generation from reviewed repository code. This is not a JS sandbox.
import { createHash, randomUUID } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import { readFile, lstat, mkdir, writeFile, rename, unlink } from 'node:fs/promises'
import { createRequire, stripTypeScriptTypes } from 'node:module'
import { dirname, resolve, relative, sep, isAbsolute } from 'node:path'
import { fileURLToPath } from 'node:url'

export const SOURCE_PATH = 'src/shared/domain/models.ts'
export const GENERATOR_PATH = 'scripts/migration/generate-model-catalog.mjs'
export const OUTPUT_PATHS = [
  'crates/drawcanvas-core/data/model-catalog.json',
  'crates/drawcanvas-core/data/model-catalog.expected.rs',
  'crates/drawcanvas-core/tests/fixtures/model-catalog-semantics.json',
]
const TOOLCHAIN = { node: '22.23.2', typescript: '7.0.2', vite: '8.2.1' }
const HERE = fileURLToPath(import.meta.url)
const ROOT = resolve(dirname(HERE), '../..')
const EXPORTS = [
  'BUILTIN_PROVIDER_MODELS', 'DEFAULT_CHAT_MODEL_KEY', 'DEFAULT_IMAGE_MODEL_KEY',
  'IMAGE_GENERATION_SIZES', 'createConfiguredModel', 'createProviderModelKey',
  'defaultImageGenerationSizeForModel', 'findBuiltinModelByKey', 'findBuiltinModelsByRemoteId',
  'imageGenerationSizeOptionsForModel', 'inferModelKind', 'isImageGenerationSize',
  'isImageGenerationSizeSupported', 'normalizeImageGenerationSize', 'primaryModelKey',
]
const MODEL_FIELDS = ['key', 'providerId', 'remoteModelId', 'displayName', 'kind', 'description',
  'badge', 'supportsAutomaticImageSize', 'imageSizeMappings']
const TYPES = ['ModelKind', 'ProviderAdapterId', 'ProviderModelSource', 'DiscoveredProviderModel',
  'ImageGenerationSize', 'ImageGenerationAspectRatio', 'ImageGenerationResolutionTier',
  'ImageGenerationSizeMapping', 'ImageGenerationSizeOption', 'ProviderModelDefinition',
  'ConfiguredProviderModel', 'ModelRoute', 'ModelRoutes', 'OpenAiModelCatalogEntry']
const FUNCTIONS = [...EXPORTS.filter((x) => /^[a-z]/u.test(x)), 'imageSizeMapping',
  'createOpenAiProviderModels', 'imageGenerationSizeLabel', 'imageResolutionTierLabel', 'imageSizeRatio']
const CONSTANTS = ['IMAGE_GENERATION_SIZES', 'DEFAULT_IMAGE_MODEL_KEY', 'DEFAULT_CHAT_MODEL_KEY',
  'GPT_IMAGE_2_SIZE_MAPPINGS', 'OPENAI_MODEL_CATALOG', 'BUILTIN_PROVIDER_MODELS', 'IMAGE_GENERATION_SIZE_SET']
const ALLOWED_NODES = new Set(('ArrayExpression ArrayPattern ArrowFunctionExpression AssignmentPattern BinaryExpression '
  + 'BlockStatement CallExpression ChainExpression ConditionalExpression ExportNamedDeclaration FunctionDeclaration Identifier '
  + 'IfStatement Literal LogicalExpression MemberExpression NewExpression ObjectExpression ParenthesizedExpression Program '
  + 'Property ReturnStatement SpreadElement SwitchCase SwitchStatement TSAsExpression TSBooleanKeyword TSIndexedAccessType '
  + 'TSIntersectionType TSLiteralType TSNumberKeyword TSPropertySignature TSStringKeyword TSTypeAliasDeclaration '
  + 'TSTypeAnnotation TSTypeLiteral TSTypeParameterInstantiation TSTypePredicate TSTypeQuery TSTypeReference TSUndefinedKeyword '
  + 'TSUnionType TSUnknownKeyword TemplateElement TemplateLiteral UnaryExpression VariableDeclaration VariableDeclarator').split(' '))
const METHODS = new Set(['map', 'flatMap', 'find', 'filter', 'reduce', 'some', 'has', 'test',
  'indexOf', 'slice', 'split', 'toLowerCase', 'abs', 'log'])
const GLOBALS = new Set(['Set', 'Math', 'Number', 'Boolean', 'undefined'])

export class CatalogError extends Error {
  constructor(code, category, path = SOURCE_PATH) {
    super(`${category}: ${path}`)
    this.name = 'CatalogError'
    this.code = code
    this.category = category
  }
}
function requireThat(ok, category, path = SOURCE_PATH) {
  if (!ok) throw new CatalogError(2, category, path)
}
export function sha256(bytes) { return createHash('sha256').update(bytes).digest('hex') }

// catalog-json-v1 is deliberately not a general RFC 8785 canonicalizer.
export function sortJson(value, ancestors = new Set()) {
  if (typeof value === 'string') { requireThat(value.isWellFormed(), 'INVALID_UNICODE'); return value }
  if (value === null || typeof value === 'boolean') return value
  if (typeof value === 'number') {
    requireThat(Number.isSafeInteger(value), 'NON_JSON_INTEGER')
    return value
  }
  requireThat(typeof value === 'object' && !ancestors.has(value), 'NON_JSON_VALUE')
  const next = new Set(ancestors).add(value)
  if (Array.isArray(value)) {
    requireThat(Object.keys(value).length === value.length
      && Reflect.ownKeys(value).length === value.length + 1, 'SPARSE_OR_EXTENDED_ARRAY')
    return Array.from({ length: value.length }, (_, index) => {
      const d = Object.getOwnPropertyDescriptor(value, String(index))
      requireThat(d && Object.hasOwn(d, 'value'), 'JSON_ACCESSOR')
      return sortJson(d.value, next)
    })
  }
  requireThat(Object.getPrototypeOf(value) === Object.prototype, 'NON_PLAIN_OBJECT')
  requireThat(Reflect.ownKeys(value).length === Object.keys(value).length
    && Reflect.ownKeys(value).every((key) => typeof key === 'string'), 'JSON_HIDDEN_OR_SYMBOL')
  return Object.fromEntries(Object.keys(value).sort().map((key) => {
    const d = Object.getOwnPropertyDescriptor(value, key)
    requireThat(d.enumerable && Object.hasOwn(d, 'value'), 'JSON_ACCESSOR')
    return [key, sortJson(d.value, next)]
  }))
}
function jsonBytes(value) { return Buffer.from(`${JSON.stringify(sortJson(value), null, 2)}\n`) }
function exactKeys(object, allowed, required = allowed) {
  requireThat(object && Object.getPrototypeOf(object) === Object.prototype, 'OBJECT_REQUIRED')
  requireThat(Object.keys(object).every((k) => allowed.includes(k))
    && required.every((k) => Object.hasOwn(object, k)), 'UNKNOWN_OR_MISSING_FIELD')
  sortJson(object)
}
function strings(values, max = 1000) {
  requireThat(Array.isArray(values) && values.length > 0 && values.length <= max
    && values.every((v) => typeof v === 'string' && v.length > 0)
    && new Set(values).size === values.length, 'STRING_LIST_REQUIRED')
}
async function noSymlinks(root, path, allowMissing = false) {
  const full = resolve(root, path)
  requireThat(relative(root, full) && !relative(root, full).startsWith(`..${sep}`)
    && !isAbsolute(relative(root, full)), 'PATH_ESCAPE', path)
  let current = root
  for (const part of relative(root, full).split(sep)) {
    current = resolve(current, part)
    try { requireThat(!(await lstat(current)).isSymbolicLink(), 'SYMLINK_REJECTED', path) }
    catch (error) { if (allowMissing && error.code === 'ENOENT') return full; throw error }
  }
  return full
}
function git(root, args, binary = false) {
  const result = spawnSync('git', ['-C', root, ...args], {
    encoding: binary ? undefined : 'utf8', maxBuffer: 2 * 1024 * 1024,
    timeout: 10000, env: { PATH: process.env.PATH, LC_ALL: 'C', GIT_OPTIONAL_LOCKS: '0',
      GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: process.platform === 'win32' ? 'NUL' : '/dev/null' },
  })
  requireThat(result.status === 0 && !result.error, 'GIT_SOURCE_UNAVAILABLE')
  return binary ? result.stdout : result.stdout.trim()
}
async function verifySource(root) {
  const sourceFile = await noSymlinks(root, SOURCE_PATH)
  const raw = await readFile(sourceFile)
  requireThat(raw.length > 0 && raw.length <= 256 * 1024, 'SOURCE_SIZE')
  const sourceCommit = git(root, ['log', '-1', '--format=%H', '--', SOURCE_PATH])
  requireThat(/^[a-f0-9]{40}$/u.test(sourceCommit), 'SOURCE_COMMIT')
  const sourceBlobOid = git(root, ['rev-parse', `${sourceCommit}:${SOURCE_PATH}`])
  requireThat(/^[a-f0-9]{40}$/u.test(sourceBlobOid), 'SOURCE_BLOB')
  const blob = git(root, ['cat-file', 'blob', sourceBlobOid], true)
  requireThat(raw.equals(blob), 'SOURCE_BYTES_DIRTY')
  const index = git(root, ['ls-files', '--stage', '--', SOURCE_PATH])
  requireThat(index === `100644 ${sourceBlobOid} 0\t${SOURCE_PATH}`, 'SOURCE_INDEX_DIRTY')
  return { raw, sourceCommit, sourceBlobOid, sourceSha256: sha256(raw) }
}
async function toolchain(root) {
  if (process.versions.node !== TOOLCHAIN.node) throw new CatalogError(3, 'NODE_VERSION', GENERATOR_PATH)
  const require = createRequire(resolve(root, GENERATOR_PATH))
  for (const name of ['typescript', 'vite']) {
    let version
    try { version = JSON.parse(await readFile(require.resolve(`${name}/package.json`), 'utf8')).version }
    catch { throw new CatalogError(3, 'DEPENDENCY_MISSING', name) }
    if (version !== TOOLCHAIN[name]) throw new CatalogError(3, 'DEPENDENCY_VERSION', name)
  }
  return { ...TOOLCHAIN }
}
function walk(node, visitor, parent, field) {
  if (!node || typeof node !== 'object') return
  if (typeof node.type === 'string') visitor(node, parent, field)
  for (const [key, value] of Object.entries(node)) {
    if (Array.isArray(value)) value.forEach((child) => walk(child, visitor, node, key))
    else if (value && typeof value === 'object') walk(value, visitor, node, key)
  }
}
function bindingNames(pattern) {
  if (!pattern) return []
  if (pattern.type === 'Identifier') return [pattern.name]
  if (pattern.type === 'AssignmentPattern') return bindingNames(pattern.left)
  if (pattern.type === 'ArrayPattern') return pattern.elements.flatMap(bindingNames)
  throw new CatalogError(2, 'UNSUPPORTED_BINDING')
}
export function inspectSource(program) {
  const aliases = new Map()
  const names = new Set(GLOBALS)
  for (const item of program.body) {
    const d = item.type === 'ExportNamedDeclaration' ? item.declaration : item
    requireThat(d && !item.source && (!item.specifiers || item.specifiers.length === 0), 'UNSUPPORTED_EXPORT')
    if (d.type === 'TSTypeAliasDeclaration') {
      requireThat(TYPES.includes(d.id.name), 'UNKNOWN_TYPE')
      aliases.set(d.id.name, d.typeAnnotation)
    } else if (d.type === 'FunctionDeclaration') {
      requireThat(FUNCTIONS.includes(d.id.name) && !d.async && !d.generator, 'UNKNOWN_FUNCTION')
      names.add(d.id.name)
    } else if (d.type === 'VariableDeclaration') {
      requireThat(d.kind === 'const', 'MUTABLE_TOP_LEVEL')
      for (const v of d.declarations) {
        requireThat(v.id.type === 'Identifier' && CONSTANTS.includes(v.id.name), 'UNKNOWN_CONSTANT')
        names.add(v.id.name)
      }
    } else requireThat(false, 'UNSUPPORTED_TOP_LEVEL')
  }
  requireThat(aliases.size === TYPES.length, 'TYPE_SURFACE_CHANGED')
  walk(program, (n) => {
    requireThat(ALLOWED_NODES.has(n.type), 'UNSUPPORTED_SYNTAX')
    if (n.type === 'FunctionDeclaration' || n.type === 'ArrowFunctionExpression') {
      requireThat(!n.async && !n.generator, 'ASYNC_SOURCE')
      n.params.flatMap(bindingNames).forEach((name) => { requireThat(!GLOBALS.has(name), 'GLOBAL_SHADOW'); names.add(name) })
    }
    if (n.type === 'VariableDeclarator') bindingNames(n.id).forEach((name) => {
      requireThat(!GLOBALS.has(name), 'GLOBAL_SHADOW'); names.add(name)
    })
  })
  const runtimeWalk = (node, parent, field) => {
    if (!node || typeof node !== 'object') return
    if (node.type?.startsWith('TS') && node.type !== 'TSAsExpression') {
      if (node.type === 'TSTypeAliasDeclaration') return
      return
    }
    if (node.type === 'Identifier') {
      const property = parent?.type === 'Property' && field === 'key' && !parent.computed && !parent.shorthand
      const member = parent?.type === 'MemberExpression' && field === 'property' && !parent.computed
      requireThat(property || member || names.has(node.name), 'UNKNOWN_GLOBAL')
    }
    if (node.type === 'Property') requireThat(node.kind === 'init' && !node.method && !node.computed, 'IMPURE_PROPERTY')
    if (node.type === 'MemberExpression') {
      requireThat(!['constructor', '__proto__', 'prototype'].includes(node.property.name ?? node.property.value), 'UNSAFE_MEMBER')
      if (node.computed) requireThat((node.property.type === 'Literal' && node.property.value === 0)
        || (node.property.type === 'Identifier' && node.property.name === 'kind'), 'COMPUTED_MEMBER')
    }
    if (node.type === 'CallExpression' || node.type === 'NewExpression') {
      const c = node.callee
      if (node.type === 'NewExpression') requireThat(c.type === 'Identifier' && c.name === 'Set', 'IMPURE_CONSTRUCTOR')
      else if (c.type === 'Identifier') requireThat(FUNCTIONS.includes(c.name) || c.name === 'Boolean', 'UNKNOWN_CALL')
      else requireThat(c.type === 'MemberExpression' && !c.computed && METHODS.has(c.property.name), 'UNKNOWN_CALL')
    }
    for (const [key, value] of Object.entries(node)) {
      if (key === 'typeAnnotation' || key === 'typeParameters' || key === 'returnType') continue
      if (Array.isArray(value)) value.forEach((v) => runtimeWalk(v, node, key))
      else if (value && typeof value === 'object') runtimeWalk(value, node, key)
    }
  }
  runtimeWalk(program)
  const literalUnion = (name) => {
    const union = aliases.get(name)
    requireThat(union?.type === 'TSUnionType' && union.types.every((x) => x.type === 'TSLiteralType'
      && typeof x.literal.value === 'string'), 'UNSUPPORTED_UNION')
    const values = union.types.map((x) => x.literal.value); strings(values, 64); return values
  }
  for (const [type, expected] of [
    ['ProviderModelDefinition', MODEL_FIELDS], ['ImageGenerationSizeMapping', ['value', 'aspectRatio', 'tier']],
    ['ImageGenerationSizeOption', ['value', 'label']], ['ConfiguredProviderModel', ['enabled', 'available', 'source']],
    ['DiscoveredProviderModel', ['remoteModelId', 'displayName', 'kind', 'description']], ['ModelRoute', ['modelKeys']],
  ]) {
    const fields = []
    walk(aliases.get(type), (n) => { if (n.type === 'TSPropertySignature') fields.push(n.key.name) })
    requireThat(fields.length === expected.length && fields.every((x) => expected.includes(x)), 'TYPE_FIELDS_CHANGED')
  }
  return {
    modelKinds: literalUnion('ModelKind'), adapterIds: literalUnion('ProviderAdapterId'),
    imageGenerationAspectRatios: literalUnion('ImageGenerationAspectRatio'),
    imageGenerationResolutionTiers: literalUnion('ImageGenerationResolutionTier'),
  }
}
function imageSizing(module, key, adapterId, sizes) {
  const options = module.imageGenerationSizeOptionsForModel(key, adapterId)
  requireThat(Array.isArray(options) && options.length > 0 && options.length <= 64, 'SIZE_OPTIONS')
  for (const option of options) {
    exactKeys(option, ['value', 'label'])
    requireThat(sizes.includes(option.value) && typeof option.label === 'string', 'SIZE_OPTION_VALUE')
  }
  const result = {
    options, defaultSize: module.defaultImageGenerationSizeForModel(key, adapterId),
    supportedSizes: sizes.filter((size) => module.isImageGenerationSizeSupported(key, size, adapterId)),
    uiNormalizations: sizes.map((requestedSize) => ({ requestedSize,
      normalizedSize: module.normalizeImageGenerationSize(key, requestedSize, adapterId) })),
  }
  requireThat(sizes.includes(result.defaultSize) && result.uiNormalizations.every((v) => sizes.includes(v.normalizedSize)), 'SIZE_RESULT')
  return sortJson(result)
}
export function projectCatalog(module, enums) {
  requireThat(JSON.stringify(Object.keys(module).sort()) === JSON.stringify([...EXPORTS].sort()), 'EXPORT_SURFACE_CHANGED')
  const sizes = module.IMAGE_GENERATION_SIZES
  strings(sizes, 64)
  const models = module.BUILTIN_PROVIDER_MODELS
  requireThat(Array.isArray(models) && models.length > 0 && models.length <= 1000, 'MODEL_LIST')
  const seen = new Set()
  const copied = models.map((model) => {
    exactKeys(model, MODEL_FIELDS, MODEL_FIELDS.slice(0, 6))
    requireThat(MODEL_FIELDS.slice(0, 6).every((key) => typeof model[key] === 'string' && model[key].length > 0), 'MODEL_STRING')
    requireThat(enums.modelKinds.includes(model.kind) && enums.adapterIds.includes(model.providerId)
      && model.key === `${model.providerId}:${model.remoteModelId}`
      && model.key === module.createProviderModelKey(model.providerId, model.remoteModelId)
      && !seen.has(model.key), 'MODEL_IDENTITY')
    seen.add(model.key)
    if (Object.hasOwn(model, 'badge')) requireThat(typeof model.badge === 'string', 'MODEL_BADGE')
    if (Object.hasOwn(model, 'supportsAutomaticImageSize')) requireThat(typeof model.supportsAutomaticImageSize === 'boolean', 'MODEL_AUTO_SIZE')
    if (Object.hasOwn(model, 'imageSizeMappings')) {
      requireThat(Array.isArray(model.imageSizeMappings) && model.imageSizeMappings.length > 0 && model.imageSizeMappings.length <= 64, 'SIZE_MAPPINGS')
      for (const mapping of model.imageSizeMappings) {
        exactKeys(mapping, ['value', 'aspectRatio', 'tier'])
        requireThat(mapping.value !== 'auto' && sizes.includes(mapping.value)
          && enums.imageGenerationAspectRatios.includes(mapping.aspectRatio)
          && enums.imageGenerationResolutionTiers.includes(mapping.tier), 'SIZE_MAPPING_VALUE')
      }
    }
    const value = { ...model }
    if (model.kind === 'image') {
      value.imageSizing = imageSizing(module, model.key, model.providerId, sizes)
      requireThat(JSON.stringify(value.imageSizing) === JSON.stringify(imageSizing(module, model.key, undefined, sizes)), 'ADAPTER_SIZE_DIVERGENCE')
    }
    return value
  })
  const defaultModelKeys = { image: module.DEFAULT_IMAGE_MODEL_KEY, chat: module.DEFAULT_CHAT_MODEL_KEY }
  for (const [kind, key] of Object.entries(defaultModelKeys)) requireThat(models.some((m) => m.key === key && m.kind === kind), 'DEFAULT_MODEL')
  const unknownKey = 'catalog-fixture:no-builtin-image'
  requireThat(!module.findBuiltinModelByKey(unknownKey), 'FIXTURE_COLLISION')
  const unknownImageSizing = imageSizing(module, unknownKey, undefined, sizes)
  for (const adapter of enums.adapterIds) requireThat(JSON.stringify(unknownImageSizing)
    === JSON.stringify(imageSizing(module, unknownKey, adapter, sizes)), 'UNKNOWN_SIZE_DIVERGENCE')
  const data = {
    ...enums, imageGenerationSizes: [...sizes], defaultModelKeys, models: copied, unknownImageSizing,
    providers: enums.adapterIds.map((adapterId) => {
      const group = models.filter((m) => m.providerId === adapterId)
      return { catalogProviderId: adapterId, adapterId,
        kindsWithBuiltinModels: enums.modelKinds.filter((kind) => group.some((m) => m.kind === kind)),
        builtinModelKeys: group.map((m) => m.key) }
    }),
  }
  const lookupCases = []
  for (const model of models) {
    for (const key of [model.key, `catalog-fixture:${model.remoteModelId}`, model.remoteModelId, `:${model.remoteModelId}`]) {
      for (const adapterId of [undefined, ...enums.adapterIds]) {
        const c = { modelKey: key, expectedKey: module.findBuiltinModelByKey(key, adapterId)?.key ?? null }
        if (adapterId !== undefined) c.adapterId = adapterId
        lookupCases.push(c)
      }
    }
  }
  const remotes = [...new Set(models.map((m) => m.remoteModelId))]
  const inferenceInputs = [...new Set([...remotes, ...remotes.map((x) => x.toUpperCase()),
    'image-video-voice', 'image-video', 'CATALOG-UNMATCHED-ID'])]
  const imageSizingCases = [...models.map((m) => ({ modelKey: m.key, adapterId: m.providerId })),
    ...models.map((m) => ({ modelKey: m.key })), { modelKey: unknownKey },
    ...enums.adapterIds.map((adapterId) => ({ modelKey: unknownKey, adapterId }))].map((c) => ({
    ...c, ...imageSizing(module, c.modelKey, c.adapterId, sizes),
    missingNormalizedSize: module.normalizeImageGenerationSize(c.modelKey, undefined, c.adapterId),
  }))
  for (const adapterId of [undefined, ...enums.adapterIds]) {
    lookupCases.push({ modelKey: unknownKey, ...(adapterId === undefined ? {} : { adapterId }),
      expectedKey: module.findBuiltinModelByKey(unknownKey, adapterId)?.key ?? null })
  }
  const semantics = {
    providerModelKeyCases: [['fixture-provider', models[0].remoteModelId],
      ['fixture-provider', 'remote:with:colon'], ['', 'Voice-CASE'], ['fixture-provider', '']]
      .map(([providerId, remoteModelId]) => ({ providerId, remoteModelId,
        expectedKey: module.createProviderModelKey(providerId, remoteModelId) })),
    lookupCases,
    remoteLookupCases: [...remotes, 'catalog-fixture-missing'].map((remoteModelId) => ({ remoteModelId,
      expectedKeys: module.findBuiltinModelsByRemoteId(remoteModelId).map((m) => m.key) })),
    inferKindCases: inferenceInputs.map((remoteModelId) => ({ remoteModelId, expectedKind: module.inferModelKind(remoteModelId) })),
    configuredModelCases: [undefined, 'builtin', 'discovered', 'manual'].map((source) => ({
      ...(source === undefined ? {} : { source }), templateKey: models[0].key,
      expected: module.createConfiguredModel(models[0], source),
    })),
    primaryModelKeyCases: enums.modelKinds.flatMap((kind) => [[], [models[0].key, models[1].key], [models[1].key, models[0].key]].map((keys) => ({
      kind, modelKeys: keys, expectedKey: module.primaryModelKey({ [kind]: { modelKeys: keys } }, kind) ?? null,
    }))),
    missingRouteCases: enums.modelKinds.map((kind) => ({ kind, expectedKey: module.primaryModelKey({}, kind) ?? null })),
    isImageGenerationSizeCases: [...sizes, '', '1x1', 1024, null, false].map((input) => ({ input, expected: module.isImageGenerationSize(input) })),
    imageSizingCases,
  }
  return { data: sortJson(data), semantics: sortJson(semantics) }
}
async function evaluate(root) {
  const versions = await toolchain(root)
  const proof = await verifySource(root)
  const require = createRequire(resolve(root, GENERATOR_PATH))
  const { parseSync } = await import(require.resolve('vite'))
  const text = new TextDecoder('utf-8', { fatal: true }).decode(proof.raw)
  const parsed = parseSync(SOURCE_PATH, text, { lang: 'ts' })
  requireThat(parsed.errors.length === 0, 'SOURCE_PARSE')
  const enums = inspectSource(parsed.program)
  const javascript = stripTypeScriptTypes(text, { mode: 'strip' })
  const module = await import(`data:text/javascript;base64,${Buffer.from(javascript).toString('base64')}`)
  const projection = projectCatalog(module, enums)
  const after = await verifySource(root)
  requireThat(after.sourceSha256 === proof.sourceSha256, 'SOURCE_CHANGED_DURING_EVALUATION')
  return { ...projection, sourceCommit: proof.sourceCommit, sourceBlobOid: proof.sourceBlobOid,
    sourceSha256: proof.sourceSha256, toolchain: versions }
}
export async function buildArtifacts(root = ROOT) {
  await toolchain(root)
  const generatorFile = await noSymlinks(root, GENERATOR_PATH)
  const generatorRaw = await readFile(generatorFile)
  // Keep explicit test preloads (e.g. deny-network instrumentation), never the test runner or -e.
  const workerFlags = []
  for (let i = 0; i < process.execArgv.length; i += 1) {
    const flag = process.execArgv[i]
    if (['--experimental-strip-types', '--no-warnings'].includes(flag)) workerFlags.push(flag)
    else if (flag === '--import' && process.execArgv[i + 1]) workerFlags.push(flag, process.execArgv[++i])
    else if (flag.startsWith('--import=')) workerFlags.push(flag)
  }
  const child = spawnSync(process.execPath, [...workerFlags, generatorFile, '--internal-worker'], {
    cwd: root, timeout: 15000, maxBuffer: 4 * 1024 * 1024,
    env: { PATH: process.env.PATH, LC_ALL: 'C', TZ: 'UTC', GIT_OPTIONAL_LOCKS: '0',
      ...(process.platform === 'win32' ? { SystemRoot: process.env.SystemRoot } : {}) }, encoding: 'utf8',
  })
  if (child.status !== 0 || child.error) {
    const code = [2, 3].includes(child.status) ? child.status : 2
    throw new CatalogError(code, 'SOURCE_EVALUATION_FAILED')
  }
  let projection
  try { projection = JSON.parse(child.stdout) } catch { throw new CatalogError(2, 'WORKER_RESULT') }
  const current = await verifySource(root)
  requireThat(current.sourceSha256 === projection.sourceSha256
    && generatorRaw.equals(await readFile(generatorFile)), 'SOURCE_CHANGED_DURING_GENERATION')
  const payloadSha256 = sha256(Buffer.from(JSON.stringify(sortJson(projection.data))))
  const catalogVersion = `catalog-v1:sha256:${payloadSha256}`
  const generatorSha256 = sha256(generatorRaw)
  const catalog = { schemaVersion: 1, catalogVersion, payloadSha256, data: projection.data,
    provenance: { sourcePath: SOURCE_PATH, sourceCommit: projection.sourceCommit,
      sourceBlobOid: projection.sourceBlobOid, sourceSha256: projection.sourceSha256,
      projectionVersion: 1, generatorPath: GENERATOR_PATH, generatorSha256, toolchain: projection.toolchain } }
  const catalogBytes = jsonBytes(catalog)
  requireThat(catalogBytes.length <= 1024 * 1024, 'CATALOG_TOO_LARGE')
  const semanticsBytes = jsonBytes({ schemaVersion: 1, catalogVersion,
    sourceSha256: projection.sourceSha256, ...projection.semantics })
  const constants = {
    MODEL_CATALOG_SOURCE_COMMIT: projection.sourceCommit,
    MODEL_CATALOG_SOURCE_BLOB_OID: projection.sourceBlobOid,
    MODEL_CATALOG_SOURCE_SHA256: projection.sourceSha256,
    MODEL_CATALOG_GENERATOR_SHA256: generatorSha256,
    MODEL_CATALOG_VERSION: catalogVersion,
    MODEL_CATALOG_PAYLOAD_SHA256: payloadSha256,
    MODEL_CATALOG_FILE_SHA256: sha256(catalogBytes),
    MODEL_CATALOG_SEMANTICS_SHA256: sha256(semanticsBytes),
  }
  const rust = '// Generated by scripts/migration/generate-model-catalog.mjs; do not edit.\n'
    + 'pub const MODEL_CATALOG_SCHEMA_VERSION: u32 = 1;\n'
    + Object.entries(constants).map(([key, value]) => `pub const ${key}: &str = ${JSON.stringify(value)};\n`).join('')
  return new Map([[OUTPUT_PATHS[0], catalogBytes], [OUTPUT_PATHS[1], Buffer.from(rust)], [OUTPUT_PATHS[2], semanticsBytes]])
}
async function publish(root, artifacts, check) {
  const paths = await Promise.all(OUTPUT_PATHS.map((p) => noSymlinks(root, p, true)))
  if (check) {
    const differences = []
    for (let index = 0; index < OUTPUT_PATHS.length; index += 1) {
      let existing
      try { existing = await readFile(paths[index]) }
      catch (error) { if (error.code !== 'ENOENT') throw error }
      if (!existing?.equals(artifacts.get(OUTPUT_PATHS[index]))) differences.push(OUTPUT_PATHS[index])
    }
    if (differences.length) throw new CatalogError(1, 'ARTIFACT_MISSING_OR_STALE', differences.join(', '))
    return
  }
  for (let index = 0; index < OUTPUT_PATHS.length; index += 1) {
    const target = paths[index]
    await mkdir(dirname(target), { recursive: true })
    await noSymlinks(root, OUTPUT_PATHS[index]) .catch((error) => { if (error.code !== 'ENOENT') throw error })
    const temporary = resolve(dirname(target), `.${target.split(sep).at(-1)}.${randomUUID()}.tmp`)
    requireThat(dirname(temporary) === dirname(target), 'TEMP_PATH_ESCAPE', OUTPUT_PATHS[index])
    try { await writeFile(temporary, artifacts.get(OUTPUT_PATHS[index]), { flag: 'wx', mode: 0o644 }); await rename(temporary, target) }
    finally { try { await unlink(temporary) } catch (error) { if (error.code !== 'ENOENT') throw error } }
  }
}
export async function runCatalog(root = ROOT, check = false) {
  const artifacts = await buildArtifacts(root)
  await publish(root, artifacts, check)
  return artifacts
}
async function main() {
  const args = process.argv.slice(2)
  if (args.length === 1 && args[0] === '--internal-worker') {
    process.stdout.write(JSON.stringify(await evaluate(ROOT)))
    return
  }
  if (args.length > 1 || (args.length === 1 && args[0] !== '--check')) throw new CatalogError(2, 'USAGE', GENERATOR_PATH)
  await runCatalog(ROOT, args[0] === '--check')
  process.stdout.write(`model-catalog ${args[0] === '--check' ? 'check' : 'generate'}: OK\n`)
}
if (process.argv[1] && resolve(process.argv[1]) === HERE) {
  try { await main() }
  catch (error) {
    const known = error instanceof CatalogError
    process.stderr.write(`${known ? error.message : 'CATALOG_IO_OR_RUNTIME_ERROR'}\n`)
    process.exitCode = known ? error.code : 2
  }
}

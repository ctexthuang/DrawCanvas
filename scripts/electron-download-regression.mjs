import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { prepareElectronZip } from '../.github/scripts/prepare-electron-zip.mjs'

const rootDirectory = await mkdtemp(join(tmpdir(), 'drawcanvas-electron-download-test-'))
const bytes = Buffer.from('Isolated Electron archive fixture')
const checksum = createHash('sha256').update(bytes).digest('hex')
const options = { version: '43.3.0', arch: 'x64', checksum, rootDirectory }
const requestError = (status) => Object.assign(new Error('Simulated HTTP error'), { code: 22, stdout: String(status) })
const require = createRequire(import.meta.url)
const previousZipDirectory = process.env.DRAW_CANVAS_ELECTRON_ZIP_DIR
const configPath = require.resolve('../forge.config.cjs')
try {
  for (const failure of [requestError(618), requestError(503), Object.assign(new Error('Timeout'), { code: 28 })]) {
    const urls = []
    const waits = []
    const prepared = await prepareElectronZip(options, {
      download: async (url, destination) => {
        urls.push(url)
        if (urls.length === 1) {
          await writeFile(destination, 'An incomplete failed download')
          throw failure
        }
        await assert.rejects(readFile(destination), { code: 'ENOENT' })
        await writeFile(destination, bytes)
      },
      wait: async (milliseconds) => { waits.push(milliseconds) },
    })
    assert.equal(urls.length, 2)
    assert.notEqual(urls[0], urls[1], 'Each retry must obtain a fresh GitHub redirect')
    for (const value of urls) {
      const url = new URL(value)
      assert.equal(url.origin, 'https://github.com')
      assert.equal(url.pathname, '/electron/electron/releases/download/v43.3.0/electron-v43.3.0-darwin-x64.zip')
      assert.ok(url.searchParams.has('drawcanvas_download'))
    }
    assert.deepEqual(waits, [2_000])
    assert.deepEqual(await readFile(prepared.destination), bytes)
    assert.deepEqual(await readdir(prepared.directory), [prepared.fileName])
    process.env.DRAW_CANVAS_ELECTRON_ZIP_DIR = prepared.directory
    delete require.cache[configPath]
    assert.equal(require(configPath).packagerConfig.electronZipDir, prepared.directory)
    await rm(prepared.directory, { recursive: true })
  }
  console.log('PASS: expired JWT, HTTP 503 and timeouts retry fresh original URLs; partial files are removed; Forge consumes the verified ZIP')

  let attempts = 0
  await assert.rejects(prepareElectronZip(options, {
    download: async () => { attempts += 1; throw requestError(618) }, wait: async () => {},
  }))
  assert.equal(attempts, 3, 'Retries must be bounded')
  for (const failure of [requestError(404), Object.assign(new Error('Certificate rejected'), { code: 60 })]) {
    attempts = 0
    await assert.rejects(prepareElectronZip(options, {
      download: async () => { attempts += 1; throw failure }, wait: async () => {},
    }))
    assert.equal(attempts, 1, 'Permanent errors must not retry or weaken TLS checks')
  }
  await assert.rejects(prepareElectronZip(options, {
    download: async (_url, destination) => writeFile(destination, 'Corrupt ZIP'),
  }), /SHA-256 mismatch/)
  for (const patch of [{ checksum: undefined }, { arch: '../x64' }, { version: '../43.3.0' }]) {
    await assert.rejects(prepareElectronZip({ ...options, ...patch }, {
      download: async () => { assert.fail('Invalid input must fail before a network request') },
    }))
  }
  assert.deepEqual(await readdir(rootDirectory), [], 'Failed attempts must not leave reusable files or directories')
  console.log('PASS: bounded retries, permanent failures, checksum rejection, target validation and cleanup')

  const { load } = require('js-yaml')
  const workflow = load(await readFile(new URL('../.github/workflows/release.yml', import.meta.url), 'utf8'))
  const steps = workflow.jobs['build-macos'].steps
  const install = steps.find((step) => step.name === 'Install dependencies')
  const prepare = steps.findIndex((step) => step.name === 'Prepare verified Electron ZIP')
  const make = steps.findIndex((step) => step.name === 'Make macOS installer')
  assert.ok(prepare > steps.indexOf(install) && prepare < make)
  assert.equal(steps[prepare].run, 'node .github/scripts/prepare-electron-zip.mjs "${{ matrix.arch }}"')
  assert.deepEqual(workflow.jobs['build-macos'].strategy.matrix.include.map(({ arch }) => arch), ['arm64', 'x64'])
  const { version } = require('electron/package.json')
  const checksums = require('electron/checksums.json')
  for (const arch of ['arm64', 'x64']) assert.match(checksums[`electron-v${version}-darwin-${arch}.zip`], /^[a-f0-9]{64}$/)
  console.log('PASS: both macOS jobs prepare the exact installed Electron version with bundled official checksums before packaging')
} finally {
  if (previousZipDirectory === undefined) delete process.env.DRAW_CANVAS_ELECTRON_ZIP_DIR
  else process.env.DRAW_CANVAS_ELECTRON_ZIP_DIR = previousZipDirectory
  delete require.cache[configPath]
  await rm(rootDirectory, { recursive: true, force: true })
}

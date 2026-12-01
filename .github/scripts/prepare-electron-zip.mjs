import { execFile } from 'node:child_process'
import { createHash, randomUUID } from 'node:crypto'
import { createReadStream } from 'node:fs'
import { appendFile, mkdtemp, rename, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { promisify } from 'node:util'

const execFileAsync = promisify(execFile)
const retryableStatuses = new Set([408, 425, 429, 500, 502, 503, 504, 618])
const retryableCurlCodes = new Set([5, 6, 7, 18, 28, 35, 52, 55, 56, 92])

async function downloadWithCurl(url, destination) {
  await execFileAsync('curl', [
    '--fail', '--location', '--silent', '--show-error',
    '--proto', '=https', '--proto-redir', '=https',
    '--connect-timeout', '30', '--max-time', '300',
    '--header', 'Cache-Control: no-cache', '--header', 'Pragma: no-cache',
    '--output', destination, '--write-out', '%{http_code}', url,
  ], { timeout: 310_000, maxBuffer: 64 * 1024 })
}

function isRetryableDownloadError(error) {
  const status = Number(error?.stdout?.trim())
  return (error?.code === 22 && retryableStatuses.has(status)) || retryableCurlCodes.has(error?.code)
}

export async function prepareElectronZip(
  { version, arch, checksum, rootDirectory },
  { download = downloadWithCurl, wait = delay } = {},
) {
  if (!/^\d+\.\d+\.\d+$/.test(version) || !['arm64', 'x64'].includes(arch)) {
    throw new Error('Electron version or macOS architecture is invalid')
  }
  if (typeof checksum !== 'string' || !/^[a-f0-9]{64}$/i.test(checksum)) {
    throw new Error('The installed Electron package has no valid checksum for this target')
  }
  const directory = await mkdtemp(join(rootDirectory, 'drawcanvas-electron-'))
  const fileName = `electron-v${version}-darwin-${arch}.zip`
  const destination = join(directory, fileName)
  const partial = `${destination}.partial`
  let completed = false
  try {
    for (let attempt = 1; attempt <= 3; attempt += 1) {
      // Retry the original release URL, never an expired signed redirect.
      const url = new URL(`https://github.com/electron/electron/releases/download/v${version}/${fileName}`)
      url.searchParams.set('drawcanvas_download', randomUUID())
      try {
        await download(url.toString(), partial)
      } catch (error) {
        await rm(partial, { force: true })
        if (attempt === 3 || !isRetryableDownloadError(error)) throw error
        console.warn(`Electron download failed; requesting a fresh release URL (${attempt}/3)`)
        await wait(attempt * 2_000)
        continue
      }
      const hash = createHash('sha256')
      for await (const chunk of createReadStream(partial)) hash.update(chunk)
      if (hash.digest('hex') !== checksum.toLowerCase()) {
        throw new Error(`Electron SHA-256 mismatch: ${fileName}`)
      }
      await rename(partial, destination)
      completed = true
      return { directory, fileName, destination }
    }
  } finally {
    if (!completed) await rm(directory, { recursive: true, force: true })
  }
}

async function main() {
  const arch = process.argv[2]
  const require = createRequire(import.meta.url)
  const { version } = require('electron/package.json')
  const checksums = require('electron/checksums.json')
  const rootDirectory = resolve(process.env.RUNNER_TEMP || tmpdir())
  if (/[\r\n]/.test(rootDirectory)) throw new Error('Invalid runner temporary directory')
  const prepared = await prepareElectronZip({
    version, arch, rootDirectory,
    checksum: checksums[`electron-v${version}-darwin-${arch}.zip`],
  })
  if (process.env.GITHUB_ENV) {
    await appendFile(process.env.GITHUB_ENV, `DRAW_CANVAS_ELECTRON_ZIP_DIR=${prepared.directory}\n`, 'utf8')
  }
  console.log(`Verified ${prepared.fileName} against the installed Electron package SHA-256`)
  console.log(`DRAW_CANVAS_ELECTRON_ZIP_DIR=${prepared.directory}`)
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main()
}

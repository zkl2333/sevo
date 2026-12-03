import { spawnSync } from 'node:child_process'
import process from 'node:process'

const isWindows = process.platform === 'win32'
const isMac = process.platform === 'darwin'

const cargoResult = spawnSync(
  'cargo',
  ['build', '--release', '--bin', 'sevo-mcp', '--manifest-path', 'src-tauri/Cargo.toml'],
  { stdio: 'inherit', shell: isWindows },
)
if (cargoResult.status !== 0) {
  process.exit(cargoResult.status ?? 1)
}

const bundleConfig = isMac
  ? 'src-tauri/tauri.bundle.macos.conf.json'
  : 'src-tauri/tauri.bundle.conf.json'

const extraArgs = process.argv.slice(2)
const tauriBin = isWindows ? 'pnpm.cmd' : 'pnpm'
const tauriResult = spawnSync(
  tauriBin,
  ['exec', 'tauri', 'build', '--config', bundleConfig, ...extraArgs],
  { stdio: 'inherit', shell: isWindows },
)
process.exit(tauriResult.status ?? 1)

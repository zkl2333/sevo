import { spawnSync } from 'node:child_process'
import process from 'node:process'

const isWindows = process.platform === 'win32'
const isMac = process.platform === 'darwin'

// 与 tauri-build 默认的 MACOSX_DEPLOYMENT_TARGET=10.13 及 tauri/custom-protocol 对齐，避免本机打包二次全量重编
const buildEnv = {
  ...process.env,
  ...(isMac && !process.env.MACOSX_DEPLOYMENT_TARGET
    ? { MACOSX_DEPLOYMENT_TARGET: '10.13' }
    : {}),
}

const cargoResult = spawnSync(
  'cargo',
  [
    'build',
    '--release',
    '--bin',
    'sevo-mcp',
    '--features',
    'tauri/custom-protocol',
    '--manifest-path',
    'src-tauri/Cargo.toml',
  ],
  { stdio: 'inherit', shell: isWindows, env: buildEnv },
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
  { stdio: 'inherit', shell: isWindows, env: buildEnv },
)
process.exit(tauriResult.status ?? 1)

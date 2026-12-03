import {
  AlertTriangle,
  CheckCircle2,
  Download,
  Loader2,
  RefreshCw,
  RotateCw,
  ShieldCheck,
} from 'lucide-react'
import { Button } from './ui/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { Switch } from './ui/switch'
import { MarkdownViewer } from './MarkdownViewer'
import type { UpdateStateSnapshot } from '../types'

interface UpdateModalProps {
  open: boolean
  state: UpdateStateSnapshot
  onClose: () => void
  onCheck: () => void
  onDownload: () => void
  onInstall: (stopBusyTasks?: boolean) => void
  onSnooze: () => void
  onUpdatePrefs: (prefs: { autoDownload?: boolean; autoInstall?: boolean }) => void
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
}

function formatTime(epochMs: number | null): string {
  if (!epochMs) return '尚未检查'
  return new Date(epochMs).toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  })
}

export function UpdateModal({
  open,
  state,
  onClose,
  onCheck,
  onDownload,
  onInstall,
  onSnooze,
  onUpdatePrefs,
}: UpdateModalProps) {
  const { phase } = state
  const isReady = phase === 'ready'
  const isAvailable = phase === 'available'
  const isDownloading = phase === 'downloading'
  const isChecking = phase === 'checking'
  const isInstalling = phase === 'installing'
  const isError = phase === 'error'
  const isCurrent = phase === 'current'

  const percent =
    state.totalBytes && state.totalBytes > 0
      ? Math.min(100, Math.round((state.downloadedBytes / state.totalBytes) * 100))
      : null

  const title = isInstalling
    ? `正在升级至 v${state.version}…`
    : isReady
      ? `v${state.version} 已准备就绪`
      : isDownloading
        ? `正在后台下载 v${state.version}`
        : isAvailable
          ? `发现新版本 v${state.version}`
          : isChecking
            ? '正在检查更新…'
            : isError
              ? '检查或下载更新遇到问题'
              : isCurrent
                ? '当前已是最新版本'
                : '软件更新'

  const subtitle =
    (isReady || isAvailable || isDownloading || isInstalling) && state.version
      ? `v${state.currentVersion} → v${state.version}`
      : `当前版本 v${state.currentVersion} · 上次检查：${formatTime(state.checkedAt)}`

  return (
    <Dialog open={open} onClose={() => !isInstalling && onClose()} size="md">
      <DialogTitle>{title}</DialogTitle>
      <DialogDescription>{subtitle}</DialogDescription>

      <DialogBody className="space-y-4">
        {/* 就绪说明 */}
        {isReady && (
          <div className="flex items-start gap-2.5 rounded-xl border border-emerald-200/70 bg-emerald-500/[0.06] px-3.5 py-2.5 text-[12.5px] leading-relaxed text-emerald-900 dark:border-emerald-800/60 dark:text-emerald-200">
            <ShieldCheck className="mt-0.5 size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.8} />
            <div className="space-y-1">
              <p>
                更新包已下载并通过 Ed25519 签名校验。点击下方即可零等待重启生效；继续使用也会在退出 Sevo 或托盘闲置后自动无感完成升级。
              </p>
              {state.isDevBuild && (
                <p className="text-[11.5px] opacity-80">
                  当前为本地开发构建（dev），仅演示状态流转；正式安装包会执行原子替换与静默重启。
                </p>
              )}
            </div>
          </div>
        )}

        {/* 任务护栏提醒 */}
        {isReady && state.busyBlocked && (
          <div className="flex items-start gap-2.5 rounded-xl border border-amber-200/80 bg-amber-500/[0.08] px-3.5 py-2.5 text-[12.5px] leading-relaxed text-amber-900 dark:border-amber-800/70 dark:text-amber-200">
            <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" strokeWidth={1.8} />
            <span>
              后台整理或提炼任务正在运行中，为避免中断写入已暂缓自动重启。你可以等本轮完成后自动升级，或立即停止后台任务并更新。
            </span>
          </div>
        )}

        {/* 后台下载进度 */}
        {isDownloading && (
          <div className="space-y-2 rounded-xl border border-border/70 bg-muted/30 px-3.5 py-3">
            <div className="flex items-center justify-between text-xs text-muted-foreground">
              <span className="inline-flex items-center gap-1.5 text-foreground">
                <Loader2 className="size-3.5 animate-spin text-muted-foreground" strokeWidth={1.8} />
                <span>正在后台静默下载并验签…</span>
              </span>
              <span className="tabular-nums font-mono text-[11px]">
                {percent !== null
                  ? `${percent}% (${formatBytes(state.downloadedBytes)} / ${formatBytes(state.totalBytes ?? 0)})`
                  : formatBytes(state.downloadedBytes)}
              </span>
            </div>
            <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
              <div
                className="h-full rounded-full bg-primary transition-[width] duration-200"
                style={{ width: `${percent ?? 28}%` }}
              />
            </div>
            <p className="text-[11.5px] text-muted-foreground">
              可以随时关闭此窗口，下载会在后台继续，不会打断当前操作。
            </p>
          </div>
        )}

        {/* 检查中 */}
        {isChecking && (
          <div className="flex items-center gap-2 text-[13px] text-muted-foreground">
            <Loader2 className="size-4 animate-spin" strokeWidth={1.8} />
            <span>正在连接发布源核对最新版本…</span>
          </div>
        )}

        {/* 已是最新 */}
        {isCurrent && (
          <div className="flex items-center gap-2.5 rounded-xl border border-border/70 bg-muted/25 px-3.5 py-2.5 text-[12.5px] text-muted-foreground">
            <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" strokeWidth={1.8} />
            <span>你的 Sevo 已是最新版本，后台会按 4 小时节奏静默巡检。</span>
          </div>
        )}

        {/* 分类错误与原始详情折叠 */}
        {isError && (
          <div className="space-y-2 rounded-xl border border-red-200/70 bg-red-500/[0.06] px-3.5 py-3 text-[12.5px] text-red-900 dark:border-red-900/70 dark:text-red-200">
            <p className="leading-relaxed">
              {state.errorMessage || '检查或下载更新失败，请稍后重试。'}
            </p>
            {state.errorDetail && (
              <details className="text-[11.5px] opacity-85">
                <summary className="cursor-pointer select-none font-medium">查看技术细节</summary>
                <pre className="mt-1.5 max-h-28 overflow-auto rounded-lg bg-black/5 p-2 font-mono text-[11px] whitespace-pre-wrap break-all dark:bg-white/5">
                  {state.errorDetail}
                </pre>
              </details>
            )}
          </div>
        )}

        {/* 版本说明 */}
        {(isReady || isAvailable || isDownloading) && state.body.trim() && (
          <div className="max-h-56 overflow-y-auto rounded-xl border border-zinc-200/60 bg-zinc-900/[0.025] px-4 py-3 dark:border-zinc-800/60 dark:bg-white/[0.04]">
            <MarkdownViewer
              content={state.body.trim()}
              className="text-[12.5px] [&_blockquote]:my-2.5 [&_h3]:mt-0 [&_h3]:mb-2 [&_h3]:text-[13.5px] [&_p]:my-2 [&_pre]:py-2.5 [&_ul]:my-2"
            />
          </div>
        )}

        {/* 无感升级偏好开关 */}
        <div className="space-y-2.5 rounded-xl border border-border/70 bg-muted/20 px-3.5 py-3">
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="text-[12.5px] font-medium text-foreground">后台自动预下载并验签</div>
              <div className="text-[11.5px] text-muted-foreground">
                发现新版本后静默下载，点重启时零等待生效
              </div>
            </div>
            <Switch
              checked={state.autoDownload}
              disabled={isInstalling}
              onCheckedChange={(checked) => onUpdatePrefs({ autoDownload: checked })}
            />
          </div>
          <div className="flex items-center justify-between gap-3 border-t border-border/50 pt-2.5">
            <div className="min-w-0">
              <div className="text-[12.5px] font-medium text-foreground">
                托盘闲置 / 退出时全自动无感升级
              </div>
              <div className="text-[11.5px] text-muted-foreground">
                升级前自动备份数据库，无后台任务时静默替换（异常版本自动熔断跳过）
              </div>
            </div>
            <Switch
              checked={state.autoInstall}
              disabled={isInstalling}
              onCheckedChange={(checked) => onUpdatePrefs({ autoInstall: checked })}
            />
          </div>
        </div>
      </DialogBody>

      <DialogActions>
        {isReady || isAvailable ? (
          <Button variant="ghost" disabled={isInstalling} onClick={onSnooze}>
            稍后再说 (24h)
          </Button>
        ) : (
          <Button variant="ghost" disabled={isInstalling} onClick={onClose}>
            {isDownloading || isChecking ? '后台继续' : '关闭'}
          </Button>
        )}

        {isReady && (
          <Button
            variant="default"
            disabled={isInstalling || state.isDevBuild}
            onClick={() => onInstall(state.busyBlocked)}
          >
            {isInstalling ? (
              <RefreshCw className="size-3.5 animate-spin" strokeWidth={1.8} />
            ) : (
              <RotateCw className="size-3.5" strokeWidth={1.8} />
            )}
            <span>
              {isInstalling
                ? '正在升级…'
                : state.busyBlocked
                  ? '停止后台任务并更新'
                  : '立即重启并更新'}
            </span>
          </Button>
        )}

        {isAvailable && (
          <Button variant="default" onClick={onDownload}>
            <Download className="size-3.5" strokeWidth={1.8} />
            <span>后台下载更新</span>
          </Button>
        )}

        {(isError || isCurrent || phase === 'idle') && (
          <Button variant="default" disabled={isChecking} onClick={onCheck}>
            <RefreshCw className={`size-3.5 ${isChecking ? 'animate-spin' : ''}`} strokeWidth={1.8} />
            <span>{isError ? '重新检查' : '立即检查'}</span>
          </Button>
        )}
      </DialogActions>
    </Dialog>
  )
}

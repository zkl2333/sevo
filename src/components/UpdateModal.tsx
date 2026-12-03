import { Download, Loader2, RefreshCw } from 'lucide-react'
import { Button } from './ui/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './ui/dialog'
import { MarkdownViewer } from './MarkdownViewer'

export interface AvailableUpdateView {
  version: string
  currentVersion: string
  date?: string
  body?: string
}

interface UpdateModalProps {
  open: boolean
  update: AvailableUpdateView | null
  installing: boolean
  downloadedBytes: number
  totalBytes: number | null
  onClose: () => void
  onInstall: () => void
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
}

export function UpdateModal({
  open,
  update,
  installing,
  downloadedBytes,
  totalBytes,
  onClose,
  onInstall,
}: UpdateModalProps) {
  const percent =
    totalBytes && totalBytes > 0
      ? Math.min(100, Math.round((downloadedBytes / totalBytes) * 100))
      : null

  return (
    <Dialog open={open && Boolean(update)} onClose={() => !installing && onClose()} size="md">
      <DialogTitle>发现新版本 v{update?.version}</DialogTitle>
      <DialogDescription>
        当前版本 v{update?.currentVersion}，更新包已通过 Ed25519 签名校验，下载完成后将自动重启应用。
      </DialogDescription>

      <DialogBody className="space-y-4">
        {update?.body?.trim() && (
          <div className="max-h-64 overflow-y-auto rounded-xl border border-zinc-200/60 dark:border-zinc-800/60 bg-zinc-900/[0.025] dark:bg-white/[0.04] px-4 py-3">
            <MarkdownViewer
              content={update.body.trim()}
              className="text-[12.5px] [&_h3]:mt-0 [&_h3]:mb-2 [&_h3]:text-[13.5px] [&_p]:my-2 [&_ul]:my-2 [&_blockquote]:my-2.5 [&_pre]:py-2.5"
            />
          </div>
        )}

        {installing && (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between text-xs text-zinc-600 dark:text-zinc-400">
              <span className="inline-flex items-center gap-1.5">
                <Loader2 className="size-3.5 animate-spin text-zinc-500 dark:text-zinc-400" strokeWidth={1.8} />
                <span>正在下载并校验更新包…</span>
              </span>
              <span className="tabular-nums font-mono text-[11px] text-zinc-500 dark:text-zinc-400">
                {percent !== null
                  ? `${percent}% (${formatBytes(downloadedBytes)} / ${formatBytes(totalBytes ?? 0)})`
                  : formatBytes(downloadedBytes)}
              </span>
            </div>
            <div className="h-1.5 w-full overflow-hidden rounded-full bg-zinc-200/80 dark:bg-zinc-800/80">
              <div
                className="h-full rounded-full bg-zinc-800 transition-[width] duration-200"
                style={{ width: `${percent ?? 35}%` }}
              />
            </div>
          </div>
        )}
      </DialogBody>

      <DialogActions>
        <Button variant="ghost" disabled={installing} onClick={onClose}>
          稍后再说
        </Button>
        <Button variant="default" disabled={installing} onClick={onInstall}>
          {installing ? (
            <RefreshCw className="size-3.5 animate-spin" strokeWidth={1.8} />
          ) : (
            <Download className="size-3.5" strokeWidth={1.8} />
          )}
          <span>{installing ? '安装中…' : '立即下载并重启'}</span>
        </Button>
      </DialogActions>
    </Dialog>
  )
}

import { Download, Loader2, RefreshCw } from 'lucide-react'
import { Button } from './catalyst/button'
import {
  Dialog,
  DialogActions,
  DialogBody,
  DialogDescription,
  DialogTitle,
} from './catalyst/dialog'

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
          <div className="max-h-56 overflow-y-auto rounded-xl bg-zinc-900/[0.03] px-3.5 py-3 text-xs leading-5 text-zinc-700">
            <pre className="whitespace-pre-wrap break-words font-sans">{update.body.trim()}</pre>
          </div>
        )}

        {installing && (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between text-xs text-zinc-600">
              <span className="inline-flex items-center gap-1.5">
                <Loader2 className="size-3.5 animate-spin text-zinc-500" strokeWidth={1.8} />
                <span>正在下载并校验更新包…</span>
              </span>
              <span className="tabular-nums font-mono text-[11px] text-zinc-500">
                {percent !== null
                  ? `${percent}% (${formatBytes(downloadedBytes)} / ${formatBytes(totalBytes ?? 0)})`
                  : formatBytes(downloadedBytes)}
              </span>
            </div>
            <div className="h-1.5 w-full overflow-hidden rounded-full bg-zinc-200/80">
              <div
                className="h-full rounded-full bg-zinc-800 transition-[width] duration-200"
                style={{ width: `${percent ?? 35}%` }}
              />
            </div>
          </div>
        )}
      </DialogBody>

      <DialogActions>
        <Button plain disabled={installing} onClick={onClose}>
          稍后再说
        </Button>
        <Button color="dark/zinc" disabled={installing} onClick={onInstall}>
          {installing ? (
            <RefreshCw data-slot="icon" className="animate-spin" strokeWidth={1.8} />
          ) : (
            <Download data-slot="icon" strokeWidth={1.8} />
          )}
          <span>{installing ? '安装中…' : '立即下载并重启'}</span>
        </Button>
      </DialogActions>
    </Dialog>
  )
}

import { useEffect, useRef } from 'react'
import { Loader2, Sparkles, Square } from 'lucide-react'
import type { CurateProgressEvent } from '../types'

interface CurateStreamBannerProps {
  active: boolean
  progress: CurateProgressEvent | null
  streamText: string
  cancelling?: boolean
  onCancel?: () => void
}

function phaseLabel(phase: string): string {
  switch (phase) {
    case 'connecting':
      return '连接本机引擎'
    case 'streaming':
      return '正在流式生成'
    case 'parsing':
      return '正在校验并落盘提案'
    case 'cancelling':
      return '正在中止执行'
    default:
      return '总编分析中'
  }
}

export function CurateStreamBanner({
  active,
  progress,
  streamText,
  cancelling = false,
  onCancel,
}: CurateStreamBannerProps) {
  const scrollRef = useRef<HTMLPreElement | null>(null)

  useEffect(() => {
    const el = scrollRef.current
    if (el) {
      el.scrollTop = el.scrollHeight
    }
  }, [streamText])

  if (!active) return null

  const tailText = streamText.length > 1800 ? streamText.slice(-1800) : streamText
  const charCount = progress?.totalChars ?? streamText.length

  return (
    <section className="space-y-2.5 rounded-xl border border-border bg-muted p-3.5 shadow-[0_1px_2px_rgba(15,23,42,0.03)]">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Loader2 className="size-3.5 shrink-0 animate-spin text-muted-foreground" strokeWidth={1.9} />
          <span className="text-xs font-medium text-foreground">
            {progress?.message || phaseLabel(progress?.phase ?? 'starting')}
          </span>
          {progress?.engine && (
            <span className="inline-flex items-center gap-1 rounded-md border border-border bg-card px-1.5 py-0.5 font-mono text-[10.5px] text-muted-foreground">
              <Sparkles className="size-2.5 text-amber-500 dark:text-amber-400" strokeWidth={1.9} />
              {progress.engine}
            </span>
          )}
          {charCount > 0 && (
            <span className="text-[11px] tabular-nums text-muted-foreground">已接收 {charCount} 字</span>
          )}
        </div>

        {onCancel && (
          <button
            type="button"
            disabled={cancelling}
            onClick={onCancel}
            className="inline-flex h-7 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:border-red-500/30 hover:bg-red-500/10 hover:text-red-600 dark:hover:text-red-400 disabled:opacity-45"
          >
            <Square className="size-3 fill-current" strokeWidth={1.5} />
            <span>{cancelling ? '取消中…' : '取消'}</span>
          </button>
        )}
      </div>

      {tailText.trim().length > 0 && (
        <pre
          ref={scrollRef}
          className="max-h-36 overflow-y-auto rounded-lg border border-border bg-card px-3 py-2 font-mono text-[11px] leading-5 whitespace-pre-wrap break-words text-muted-foreground"
        >
          {tailText}
        </pre>
      )}
    </section>
  )
}

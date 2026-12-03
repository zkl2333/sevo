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
    <section className="rounded-xl border border-zinc-200/85 dark:border-zinc-800/85 bg-zinc-50/90 dark:bg-zinc-800/90 p-3.5 shadow-[0_1px_2px_rgba(15,23,42,0.03)] space-y-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Loader2 className="size-3.5 shrink-0 animate-spin text-zinc-600 dark:text-zinc-400" strokeWidth={1.9} />
          <span className="text-xs font-medium text-zinc-900 dark:text-zinc-100">
            {progress?.message || phaseLabel(progress?.phase ?? 'starting')}
          </span>
          {progress?.engine && (
            <span className="inline-flex items-center gap-1 rounded-md bg-white dark:bg-zinc-900 px-1.5 py-0.5 font-mono text-[10.5px] text-zinc-500 dark:text-zinc-400 ring-1 ring-zinc-200/80">
              <Sparkles className="size-2.5 text-amber-500 dark:text-amber-400" strokeWidth={1.9} />
              {progress.engine}
            </span>
          )}
          {charCount > 0 && (
            <span className="text-[11px] tabular-nums text-zinc-400 dark:text-zinc-500">已接收 {charCount} 字</span>
          )}
        </div>

        {onCancel && (
          <button
            type="button"
            disabled={cancelling}
            onClick={onCancel}
            className="inline-flex h-7 shrink-0 items-center gap-1 rounded-md border border-zinc-200/90 dark:border-zinc-800/90 bg-white dark:bg-zinc-900 px-2.5 text-xs font-medium text-zinc-600 dark:text-zinc-400 transition-colors hover:border-red-200 dark:hover:border-red-900 hover:bg-red-50 dark:hover:bg-red-950/50 hover:text-red-700 dark:hover:text-red-400 disabled:opacity-45"
          >
            <Square className="size-3 fill-current" strokeWidth={1.5} />
            <span>{cancelling ? '取消中…' : '取消'}</span>
          </button>
        )}
      </div>

      {tailText.trim().length > 0 && (
        <pre
          ref={scrollRef}
          className="max-h-36 overflow-y-auto rounded-lg border border-zinc-200/70 dark:border-zinc-800/70 bg-white dark:bg-zinc-900 px-3 py-2 font-mono text-[11px] leading-5 whitespace-pre-wrap break-words text-zinc-600 dark:text-zinc-400"
        >
          {tailText}
        </pre>
      )}
    </section>
  )
}

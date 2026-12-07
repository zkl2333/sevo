import { useEffect, useState } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { isTauriRuntime } from '../api'

export function isMacOverlayTitleBar(): boolean {
  if (!isTauriRuntime() || typeof navigator === 'undefined') return false
  return /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent)
}

export function WindowTitleBar() {
  const [maximized, setMaximized] = useState(false)
  const inTauri = isTauriRuntime()
  const useMacOverlayBar = isMacOverlayTitleBar()

  useEffect(() => {
    if (!inTauri || useMacOverlayBar) return

    let active = true
    let unlisten: (() => void) | undefined
    let resizeTimer: number | undefined

    const syncMaximized = async () => {
      try {
        const next = await getCurrentWindow().isMaximized()
        if (active) {
          setMaximized((prev) => (prev === next ? prev : next))
        }
      } catch {
        // 忽略非桌面环境或窗口初始化瞬间的查询异常
      }
    }

    void syncMaximized()

    getCurrentWindow()
      .onResized(() => {
        if (resizeTimer !== undefined) {
          window.clearTimeout(resizeTimer)
        }
        resizeTimer = window.setTimeout(() => {
          resizeTimer = undefined
          void syncMaximized()
        }, 120)
      })
      .then((fn) => {
        if (active) {
          unlisten = fn
        } else {
          fn()
        }
      })
      .catch(() => {})

    return () => {
      active = false
      if (resizeTimer !== undefined) {
        window.clearTimeout(resizeTimer)
      }
      unlisten?.()
    }
  }, [inTauri, useMacOverlayBar])

  const handleToggleMaximize = () => {
    if (!inTauri) return
    void getCurrentWindow()
      .toggleMaximize()
      .then(() => getCurrentWindow().isMaximized())
      .then((next) => setMaximized((prev) => (prev === next ? prev : next)))
      .catch(() => {})
  }

  const handleMinimize = () => {
    if (!inTauri) return
    void getCurrentWindow()
      .minimize()
      .catch(() => {})
  }

  const handleClose = () => {
    if (!inTauri) return
    void getCurrentWindow()
      .close()
      .catch(() => {})
  }

  if (!inTauri || useMacOverlayBar) {
    return null
  }

  return (
    <header className="flex h-8 shrink-0 select-none items-center justify-between bg-sidebar">
      <div data-tauri-drag-region className="h-full min-w-0 flex-1" />

      <div className="flex h-full shrink-0 items-center">
        <button
          type="button"
          onClick={handleMinimize}
          aria-label="最小化"
          title="最小化"
          className="inline-flex h-8 w-11 cursor-pointer items-center justify-center text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground"
        >
          <svg className="size-3" viewBox="0 0 12 12" fill="none" aria-hidden="true">
            <path d="M2 6h8" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
          </svg>
        </button>

        <button
          type="button"
          onClick={handleToggleMaximize}
          aria-label={maximized ? '还原' : '最大化'}
          title={maximized ? '还原' : '最大化'}
          className="inline-flex h-8 w-11 cursor-pointer items-center justify-center text-muted-foreground transition-[background-color,color] duration-150 hover:bg-accent hover:text-foreground"
        >
          {maximized ? (
            <svg className="size-3" viewBox="0 0 12 12" fill="none" aria-hidden="true">
              <path
                d="M4 3.5V2.25c0-.41.34-.75.75-.75h5c.41 0 .75.34.75.75v5c0 .41-.34.75-.75.75H8.5"
                stroke="currentColor"
                strokeWidth="1.1"
                strokeLinecap="round"
              />
              <rect
                x="1.5"
                y="3.5"
                width="7"
                height="7"
                rx="0.75"
                stroke="currentColor"
                strokeWidth="1.1"
              />
            </svg>
          ) : (
            <svg className="size-3" viewBox="0 0 12 12" fill="none" aria-hidden="true">
              <rect
                x="2"
                y="2"
                width="8"
                height="8"
                rx="0.75"
                stroke="currentColor"
                strokeWidth="1.15"
              />
            </svg>
          )}
        </button>

        <button
          type="button"
          onClick={handleClose}
          aria-label="关闭"
          title="关闭"
          className="inline-flex h-8 w-11 cursor-pointer items-center justify-center text-muted-foreground transition-[background-color,color] duration-150 hover:bg-red-500 hover:text-white active:bg-red-600"
        >
          <svg className="size-3" viewBox="0 0 12 12" fill="none" aria-hidden="true">
            <path
              d="M2.75 2.75l6.5 6.5M9.25 2.75l-6.5 6.5"
              stroke="currentColor"
              strokeWidth="1.2"
              strokeLinecap="round"
            />
          </svg>
        </button>
      </div>
    </header>
  )
}

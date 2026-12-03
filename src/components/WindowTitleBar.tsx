import { useEffect, useState } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { isTauriRuntime } from '../api'
import appIcon from '../assets/app-icon.png'

export function WindowTitleBar() {
  const [maximized, setMaximized] = useState(false)
  const inTauri = isTauriRuntime()
  const isMacOS =
    typeof navigator !== 'undefined' &&
    /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent)
  const useMacOverlayBar = inTauri && isMacOS

  useEffect(() => {
    if (!inTauri || useMacOverlayBar) return

    let active = true
    let unlisten: (() => void) | undefined

    const syncMaximized = async () => {
      try {
        const next = await getCurrentWindow().isMaximized()
        if (active) setMaximized(next)
      } catch {
        // 忽略非桌面环境或窗口初始化瞬间的查询异常
      }
    }

    void syncMaximized()

    getCurrentWindow()
      .onResized(() => {
        void syncMaximized()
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
      unlisten?.()
    }
  }, [inTauri, useMacOverlayBar])

  const handleToggleMaximize = () => {
    if (!inTauri) return
    void getCurrentWindow()
      .toggleMaximize()
      .then(() => getCurrentWindow().isMaximized())
      .then((next) => setMaximized(next))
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

  return (
    <header className="flex h-9 shrink-0 select-none items-center justify-between border-b border-zinc-950/[0.08] bg-zinc-100/90 dark:bg-zinc-800/90">
      <div
        data-tauri-drag-region
        className={`flex h-full min-w-0 flex-1 items-center gap-2 pr-4 ${
          useMacOverlayBar ? 'pl-[78px]' : 'pl-3.5'
        }`}
      >
        <img
          src={appIcon}
          alt=""
          aria-hidden="true"
          draggable={false}
          className="pointer-events-none size-5 shrink-0 select-none object-contain drop-shadow-[0_1px_1.5px_rgba(24,24,27,0.12)]"
        />
        <span className="pointer-events-none truncate text-xs font-semibold tracking-tight text-zinc-800 dark:text-zinc-200">
          Sevo
        </span>
        {!inTauri && (
          <span className="pointer-events-none rounded bg-zinc-200/80 dark:bg-zinc-800/80 px-1.5 py-0.5 text-[10px] font-medium text-zinc-600 dark:text-zinc-400">
            预览
          </span>
        )}
      </div>

      {!useMacOverlayBar && (
        <div className="flex h-full shrink-0 items-center">
          <button
            type="button"
            onClick={handleMinimize}
            aria-label="最小化"
            title="最小化"
            className="inline-flex h-9 w-11 items-center justify-center text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-200/80 dark:hover:bg-zinc-800/80 hover:text-zinc-950 dark:hover:text-zinc-50 active:bg-zinc-300/70 dark:active:bg-zinc-700/70"
          >
            <svg className="size-3.5" viewBox="0 0 12 12" fill="none" aria-hidden="true">
              <path d="M2 6h8" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
            </svg>
          </button>

          <button
            type="button"
            onClick={handleToggleMaximize}
            aria-label={maximized ? '还原' : '最大化'}
            title={maximized ? '还原' : '最大化'}
            className="inline-flex h-9 w-11 items-center justify-center text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-zinc-200/80 dark:hover:bg-zinc-800/80 hover:text-zinc-950 dark:hover:text-zinc-50 active:bg-zinc-300/70 dark:active:bg-zinc-700/70"
          >
            {maximized ? (
              <svg className="size-3.5" viewBox="0 0 12 12" fill="none" aria-hidden="true">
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
              <svg className="size-3.5" viewBox="0 0 12 12" fill="none" aria-hidden="true">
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
            className="inline-flex h-9 w-11 items-center justify-center text-zinc-600 dark:text-zinc-400 transition-[background-color,color] duration-150 hover:bg-red-500 hover:text-white active:bg-red-600"
          >
            <svg className="size-3.5" viewBox="0 0 12 12" fill="none" aria-hidden="true">
              <path
                d="M2.75 2.75l6.5 6.5M9.25 2.75l-6.5 6.5"
                stroke="currentColor"
                strokeWidth="1.2"
                strokeLinecap="round"
              />
            </svg>
          </button>
        </div>
      )}
    </header>
  )
}

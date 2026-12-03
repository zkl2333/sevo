import { useCallback, useEffect, useMemo, useState } from 'react'
import { getVersion } from '@tauri-apps/api/app'
import { listen } from '@tauri-apps/api/event'
import { api, isTauriRuntime } from '../api'
import type { UpdateStateSnapshot } from '../types'
import type { ToastTone } from './useToast'

const INITIAL_UPDATE_STATE: UpdateStateSnapshot = {
  currentVersion: '0.3.5',
  supported: true,
  isDevBuild: false,
  phase: 'idle',
  version: '',
  date: '',
  body: '',
  downloadedBytes: 0,
  totalBytes: null,
  autoDownload: true,
  autoInstall: true,
  checkedAt: null,
  attemptedAt: null,
  failures: 0,
  snoozedVersion: '',
  snoozedUntil: 0,
  skippedVersions: [],
  busyBlocked: false,
  errorReason: '',
  errorMessage: '',
  errorDetail: '',
  lastBackupPath: '',
}

export function useUpdater(showToast: (message: string, tone?: ToastTone) => void) {
  const [state, setState] = useState<UpdateStateSnapshot>(INITIAL_UPDATE_STATE)
  const [updateModalOpen, setUpdateModalOpen] = useState(false)
  const [nowMs, setNowMs] = useState(() => Date.now())

  // 每 60 秒刷新当前时间戳，用于评估 24h 稍后提醒是否到期
  useEffect(() => {
    const id = window.setInterval(() => setNowMs(Date.now()), 60_000)
    return () => window.clearInterval(id)
  }, [])

  // 订阅 Rust 侧推送的更新状态机快照并完成首帧初始化
  useEffect(() => {
    let active = true
    let unlistenState: (() => void) | undefined
    let unlistenCheck: (() => void) | undefined

    void api
      .getUpdateState()
      .then((snap) => {
        if (active) setState(snap)
      })
      .catch(() => {})

    if (isTauriRuntime()) {
      void getVersion()
        .then((ver) => {
          if (active) {
            setState((prev) => ({ ...prev, currentVersion: ver }))
          }
        })
        .catch(() => {})

      void listen<UpdateStateSnapshot>('sevo:update-state', (ev) => {
        if (active && ev.payload) {
          setState(ev.payload)
        }
      })
        .then((fn) => {
          unlistenState = fn
        })
        .catch(() => {})

      void listen<string>('sevo:check-update', () => {
        if (!active) return
        setUpdateModalOpen(true)
        void api
          .checkForUpdates(true)
          .then((snap) => {
            if (active) setState(snap)
          })
          .catch(() => {})
      })
        .then((fn) => {
          unlistenCheck = fn
        })
        .catch(() => {})
    }

    return () => {
      active = false
      unlistenState?.()
      unlistenCheck?.()
    }
  }, [])

  // 网络恢复时，若之前停留在网络错误态则静默补检一次
  useEffect(() => {
    const onOnline = () => {
      if (isTauriRuntime() && state.phase === 'error' && state.errorReason === 'network') {
        void api
          .checkForUpdates(false)
          .then((snap) => setState(snap))
          .catch(() => {})
      }
    }
    window.addEventListener('online', onOnline)
    return () => window.removeEventListener('online', onOnline)
  }, [state.phase, state.errorReason])

  const openUpdateCenter = useCallback(
    async (triggerCheck = false) => {
      setUpdateModalOpen(true)
      if (!isTauriRuntime()) {
        if (triggerCheck) {
          showToast('当前为浏览器预览模式，正式桌面安装包支持无感自动升级', 'info')
        }
        return
      }
      if (
        triggerCheck &&
        state.phase !== 'ready' &&
        state.phase !== 'downloading' &&
        state.phase !== 'installing'
      ) {
        try {
          const snap = await api.checkForUpdates(true)
          setState(snap)
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err)
          showToast(`检查更新失败：${msg}`, 'error')
        }
      }
    },
    [state.phase, showToast]
  )

  const checkForUpdates = useCallback(
    async (manual = true) => {
      if (!isTauriRuntime()) {
        if (manual) {
          showToast('当前为浏览器预览模式，正式桌面安装包支持无感自动升级', 'info')
        }
        return
      }
      try {
        const snap = await api.checkForUpdates(manual)
        setState(snap)
      } catch (err) {
        if (manual) {
          const msg = err instanceof Error ? err.message : String(err)
          showToast(`检查更新失败：${msg}`, 'error')
        }
      }
    },
    [showToast]
  )

  const downloadUpdate = useCallback(async () => {
    try {
      const snap = await api.downloadUpdate()
      setState(snap)
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      showToast(`下载更新失败：${msg}`, 'error')
    }
  }, [showToast])

  const installUpdate = useCallback(
    async (stopBusyTasks = false) => {
      try {
        const snap = await api.installUpdateNow(stopBusyTasks)
        setState(snap)
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err)
        showToast(msg, 'error')
      }
    },
    [showToast]
  )

  const snoozeUpdate = useCallback(async () => {
    try {
      const snap = await api.snoozeUpdate()
      setState(snap)
    } catch {
      // ignore
    }
    setUpdateModalOpen(false)
  }, [])

  const setPreferences = useCallback(
    async (prefs: { autoDownload?: boolean; autoInstall?: boolean }) => {
      try {
        const snap = await api.setUpdatePreferences(prefs)
        setState(snap)
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err)
        showToast(`保存更新设置失败：${msg}`, 'error')
      }
    },
    [showToast]
  )

  const isSnoozed = useMemo(() => {
    return (
      Boolean(state.version) &&
      state.snoozedVersion === state.version &&
      state.snoozedUntil > nowMs
    )
  }, [state.version, state.snoozedVersion, state.snoozedUntil, nowMs])

  const shouldShowReminder = useMemo(() => {
    if (isSnoozed) return false
    return state.phase === 'ready' || state.phase === 'available'
  }, [isSnoozed, state.phase])

  return {
    state,
    appVersion: state.currentVersion,
    checkingUpdate: state.phase === 'checking',
    shouldShowReminder,
    updateModalOpen,
    setUpdateModalOpen,
    openUpdateCenter,
    checkForUpdates,
    downloadUpdate,
    installUpdate,
    snoozeUpdate,
    setPreferences,
  }
}

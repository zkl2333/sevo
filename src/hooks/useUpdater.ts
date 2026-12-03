import { useCallback, useEffect, useRef, useState } from 'react'
import { getVersion } from '@tauri-apps/api/app'
import { listen } from '@tauri-apps/api/event'
import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { isTauriRuntime } from '../api'
import type { AvailableUpdateView } from '../components/UpdateModal'
import type { ToastTone } from './useToast'

export function useUpdater(showToast: (message: string, tone?: ToastTone) => void) {
  const [appVersion, setAppVersion] = useState('0.3.4')
  const [checkingUpdate, setCheckingUpdate] = useState(false)
  const [availableUpdate, setAvailableUpdate] = useState<AvailableUpdateView | null>(null)
  const [updateModalOpen, setUpdateModalOpen] = useState(false)
  const [installingUpdate, setInstallingUpdate] = useState(false)
  const [updateDownloadedBytes, setUpdateDownloadedBytes] = useState(0)
  const [updateTotalBytes, setUpdateTotalBytes] = useState<number | null>(null)

  const pendingUpdateRef = useRef<Update | null>(null)
  const checkingUpdateRef = useRef(false)
  const startupUpdateCheckedRef = useRef(false)

  const checkForUpdates = useCallback(
    async (silent = false) => {
      if (!isTauriRuntime()) {
        if (!silent) {
          showToast('当前为浏览器预览模式，桌面端安装包支持一键检查更新', 'info')
        }
        return
      }
      if (checkingUpdateRef.current) return
      checkingUpdateRef.current = true
      setCheckingUpdate(true)
      try {
        const update = await check()
        if (update) {
          pendingUpdateRef.current = update
          setAvailableUpdate({
            version: update.version,
            currentVersion: update.currentVersion,
            date: update.date,
            body: update.body,
          })
          if (!silent) {
            setUpdateModalOpen(true)
          } else {
            showToast(`发现新版本 v${update.version}，点击左下角即可更新`, 'info')
          }
        } else if (!silent) {
          showToast(`当前已是最新版本 (v${appVersion})`, 'success')
        }
      } catch (err) {
        if (!silent) {
          const msg = err instanceof Error ? err.message : String(err)
          showToast(`检查更新失败：${msg}`, 'error')
        }
      } finally {
        checkingUpdateRef.current = false
        setCheckingUpdate(false)
      }
    },
    [appVersion, showToast]
  )

  const installUpdate = useCallback(async () => {
    const update = pendingUpdateRef.current
    if (!update || installingUpdate) return
    setInstallingUpdate(true)
    setUpdateDownloadedBytes(0)
    setUpdateTotalBytes(null)
    try {
      let downloaded = 0
      await update.downloadAndInstall((event) => {
        if (event.event === 'Started') {
          setUpdateTotalBytes(event.data.contentLength ?? null)
        } else if (event.event === 'Progress') {
          downloaded += event.data.chunkLength
          setUpdateDownloadedBytes(downloaded)
        }
      })
      showToast('更新包安装完成，正在重启 Sevo…', 'success')
      await relaunch()
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      showToast(`下载或安装更新失败：${msg}`, 'error')
      setInstallingUpdate(false)
    }
  }, [installingUpdate, showToast])

  useEffect(() => {
    let unlistenUpdate: (() => void) | undefined
    if (isTauriRuntime()) {
      void getVersion()
        .then((ver) => setAppVersion(ver))
        .catch(() => {})
      void listen<string>('sevo:check-update', () => {
        void checkForUpdates(false)
      })
        .then((fn) => {
          unlistenUpdate = fn
        })
        .catch(() => {})
    }
    return () => {
      unlistenUpdate?.()
    }
  }, [checkForUpdates])

  useEffect(() => {
    if (!isTauriRuntime() || startupUpdateCheckedRef.current) return
    startupUpdateCheckedRef.current = true
    const timer = window.setTimeout(() => {
      void checkForUpdates(true)
    }, 4500)
    return () => window.clearTimeout(timer)
  }, [checkForUpdates])

  return {
    appVersion,
    checkingUpdate,
    availableUpdate,
    updateModalOpen,
    setUpdateModalOpen,
    installingUpdate,
    updateDownloadedBytes,
    updateTotalBytes,
    checkForUpdates,
    installUpdate,
  }
}

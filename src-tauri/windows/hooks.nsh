; Sevo NSIS installer hooks (Windows)
; Resolves file lock errors when AI clients (Claude Code / Codex / Cursor / etc.)
; are actively running sevo-mcp.exe from $INSTDIR during manual or silent upgrades.
; Note: Never use /REBOOTOK here — /REBOOTOK sets NSIS RebootFlag=true and forces
; the installer finish page to prompt for a Windows reboot. Stale sevo-mcp.exe.old
; files are cleaned up automatically when Sevo.exe or sevo-mcp.exe starts.

!macro NSIS_HOOK_PREINSTALL
  DetailPrint "Preparing sevo-mcp.exe for upgrade..."
  Delete "$INSTDIR\sevo-mcp.exe.old"
  IfFileExists "$INSTDIR\sevo-mcp.exe" 0 sevo_mcp_preinstall_done
    ; 1. Try direct delete first (succeeds immediately if idle)
    Delete "$INSTDIR\sevo-mcp.exe"
    IfFileExists "$INSTDIR\sevo-mcp.exe" 0 sevo_mcp_preinstall_done
      ; 2. Windows allows renaming a running .exe in-place so active AI MCP sessions stay alive
      Rename "$INSTDIR\sevo-mcp.exe" "$INSTDIR\sevo-mcp.exe.old"
      IfFileExists "$INSTDIR\sevo-mcp.exe" 0 sevo_mcp_preinstall_done
        ; 3. Fallback: if rename also failed (e.g. previous .old still locked), force stop sevo-mcp.exe
        DetailPrint "Stopping locked sevo-mcp.exe processes..."
        nsExec::Exec 'taskkill /F /IM sevo-mcp.exe'
        Sleep 500
        Delete "$INSTDIR\sevo-mcp.exe"
        Delete "$INSTDIR\sevo-mcp.exe.old"
  sevo_mcp_preinstall_done:
  SetRebootFlag false
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DetailPrint "Stopping sevo-mcp.exe before uninstall..."
  nsExec::Exec 'taskkill /F /IM sevo-mcp.exe'
  Sleep 300
  Delete "$INSTDIR\sevo-mcp.exe.old"
  Delete "$INSTDIR\sevo-mcp.exe"
  SetRebootFlag false
!macroend

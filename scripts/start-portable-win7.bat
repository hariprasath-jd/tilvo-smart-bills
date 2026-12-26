@echo off
REM ============================================================================
REM Tilvo Smart Bills - Portable Fallback Launcher for Windows 7 SP1 (No WebView2 needed)
REM Starts pos_server.exe locally and opens Chrome 109 / Firefox 115 ESR in app mode.
REM ============================================================================
setlocal
set POS_PORT=8088
set POS_DB_PATH=%~dp0data\retail_pos.db
set POS_FRONTEND_DIR=%~dp0frontend

start "Tilvo Smart Bills Server" /MIN "%~dp0pos_server.exe"
timeout /t 2 /nobreak >nul

set CHROME="%ProgramFiles%\Google\Chrome\Application\chrome.exe"
set CHROME86="%ProgramFiles(x86)%\Google\Chrome\Application\chrome.exe"

if exist %CHROME% (
    start "" %CHROME% --app=http://127.0.0.1:%POS_PORT%
) else if exist %CHROME86% (
    start "" %CHROME86% --app=http://127.0.0.1:%POS_PORT%
) else (
    start "" http://127.0.0.1:%POS_PORT%
)
endlocal

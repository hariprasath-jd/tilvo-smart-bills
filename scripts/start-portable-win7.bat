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
set EDGE="%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe"
set EDGE64="%ProgramFiles%\Microsoft\Edge\Application\msedge.exe"
set PROFILE=%~dp0data\app-profile
if not exist "%PROFILE%\Default" mkdir "%PROFILE%\Default"
set APP_FLAGS=--app=http://127.0.0.1:%POS_PORT% --user-data-dir="%PROFILE%" --no-first-run --no-default-browser-check --disable-infobars --disable-session-crashed-bubble --hide-crash-restore-bubble --disable-features=Translate,TranslateUI,AutofillServerCommunication,OptimizationHints,MediaRouter --disable-extensions --disable-sync --disable-notifications --disable-background-networking --disable-component-update --disable-save-password-bubble --disable-pinch --overscroll-history-navigation=0 --window-size=1366,840

if exist %CHROME% (
    start "" %CHROME% %APP_FLAGS%
) else if exist %CHROME86% (
    start "" %CHROME86% %APP_FLAGS%
) else if exist %EDGE% (
    start "" %EDGE% %APP_FLAGS%
) else if exist %EDGE64% (
    start "" %EDGE64% %APP_FLAGS%
) else (
    start "" http://127.0.0.1:%POS_PORT%
)
endlocal

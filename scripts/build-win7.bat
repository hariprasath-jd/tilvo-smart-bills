@echo off
REM ============================================================================
REM Tilvo Smart Bills - Windows 7 SP1 Build Script (Rust 1.77.2 + Tauri v1)
REM Run this on Windows 7 SP1 / 10 / 11 with Visual Studio C++ Build Tools.
REM ============================================================================
setlocal

echo [1/4] Checking Rust 1.77.2 toolchain (last Tier-1 Windows 7 release)...
rustup toolchain list | findstr /C:"1.77.2" >nul
if errorlevel 1 (
    echo Installing Rust 1.77.2 (x86_64-pc-windows-msvc)...
    rustup toolchain install 1.77.2-x86_64-pc-windows-msvc --profile minimal
    if errorlevel 1 exit /b 1
)

echo [2/4] Running core unit tests on Rust 1.77.2...
cargo +1.77.2 test --workspace
if errorlevel 1 exit /b 1

echo [3/4] Building standalone browser-mode server (pos_server.exe)...
cargo +1.77.2 build --release -p pos_server
if errorlevel 1 exit /b 1

echo [4/4] Building native Tauri v1 desktop installer (.exe / NSIS)...
where cargo-tauri >nul 2>&1
if errorlevel 1 (
    echo Installing tauri-cli v1.6...
    cargo +1.77.2 install tauri-cli --version "^1.6" --locked
    if errorlevel 1 exit /b 1
)

copy /Y rust-toolchain.win7.toml src-tauri\rust-toolchain.toml >nul
pushd src-tauri
cargo +1.77.2 tauri build
set BUILD_ERR=%ERRORLEVEL%
del /Q rust-toolchain.toml >nul 2>&1
popd
if not "%BUILD_ERR%"=="0" exit /b %BUILD_ERR%

echo.
echo Build succeeded!
echo   Tauri Desktop App: src-tauri\target\release\tilvo-smart-bills.exe
echo   NSIS Installer:    src-tauri\target\release\bundle\nsis\
echo   Portable Server:   target\release\pos_server.exe
echo.
echo NOTE FOR OFFLINE WINDOWS 7 SP1 PCs:
echo   If the shop PC has no internet, download WebView2 Fixed Version 109.0.1518.140
echo   (last WebView2 supporting Win7) and configure webviewInstallMode="fixedVersion"
echo   in src-tauri\tauri.conf.json before rebuilding.
endlocal

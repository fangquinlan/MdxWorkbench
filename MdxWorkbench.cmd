@echo off
chcp 65001 >nul
cd /d "%~dp0"
if not exist "MdxWorkbench.exe" (
    echo MdxWorkbench.exe is missing. Build it using README.md.
    pause
    exit /b 1
)
"MdxWorkbench.exe" %*
exit /b %errorlevel%

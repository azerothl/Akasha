@echo off
setlocal

echo Installation d'Akasha
echo.
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\setup.ps1" %*
set "akashaInstallExitCode=%ERRORLEVEL%"

if not "%akashaInstallExitCode%"=="0" (
    echo.
    echo L'installation a echoue avec le code %akashaInstallExitCode%.
    echo Consultez le message PowerShell ci-dessus.
)

echo.
if "%~1"=="" pause
exit /b %akashaInstallExitCode%

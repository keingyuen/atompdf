@echo off
setlocal
chcp 65001 >nul
set "INSTALL_DIR=%LOCALAPPDATA%\Programs\AtomPDF"
set "START_MENU_LNK=%APPDATA%\Microsoft\Windows\Start Menu\Programs\AtomPDF.lnk"

echo Uninstalling AtomPDF...
taskkill /F /IM AtomPDF.exe >nul 2>&1
if exist "%START_MENU_LNK%" del /F /Q "%START_MENU_LNK%"
if exist "%INSTALL_DIR%" rmdir /S /Q "%INSTALL_DIR%"

powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\AtomPDF.exe' -Recurse -Force -ErrorAction SilentlyContinue;" ^
  "Remove-Item 'HKCU:\Software\Classes\Applications\AtomPDF.exe' -Recurse -Force -ErrorAction SilentlyContinue;" ^
  "Remove-Item 'HKCU:\Software\Classes\AtomPDF.Document' -Recurse -Force -ErrorAction SilentlyContinue;" ^
  "Remove-Item 'HKCU:\Software\AtomPDF' -Recurse -Force -ErrorAction SilentlyContinue;" ^
  "Remove-ItemProperty 'HKCU:\Software\RegisteredApplications' -Name 'AtomPDF' -ErrorAction SilentlyContinue;" ^
  "Remove-ItemProperty 'HKCU:\Software\Classes\.pdf\OpenWithProgids' -Name 'AtomPDF.Document' -ErrorAction SilentlyContinue;" ^
  "Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\OpenWithProgids' -Name 'AtomPDF.Document' -ErrorAction SilentlyContinue;"

echo Done. AtomPDF has been removed.
pause

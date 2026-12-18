@echo off
setlocal
chcp 65001 >nul
set "SRC_DIR=%~dp0"
set "INSTALL_DIR=%LOCALAPPDATA%\Programs\AtomPDF"
set "EXE_PATH=%INSTALL_DIR%\AtomPDF.exe"
set "START_MENU_LNK=%APPDATA%\Microsoft\Windows\Start Menu\Programs\AtomPDF.lnk"

echo [1/3] Copying AtomPDF files to "%INSTALL_DIR%"...
if not exist "%INSTALL_DIR%" mkdir "%INSTALL_DIR%"
copy /Y "%SRC_DIR%AtomPDF.exe" "%INSTALL_DIR%\AtomPDF.exe" >nul
copy /Y "%SRC_DIR%pdfium.dll" "%INSTALL_DIR%\pdfium.dll" >nul
if not exist "%EXE_PATH%" (
    echo ERROR: Failed to copy AtomPDF.exe
    pause
    exit /b 1
)

echo [2/3] Creating Start Menu shortcut and registering .pdf Open With...
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$exe = '%EXE_PATH%'; $dir = '%INSTALL_DIR%'; $lnk = '%START_MENU_LNK%';" ^
  "$wsh = New-Object -ComObject WScript.Shell; $sc = $wsh.CreateShortcut($lnk);" ^
  "$sc.TargetPath = $exe; $sc.WorkingDirectory = $dir; $sc.IconLocation = \"$exe,0\";" ^
  "$sc.Description = 'AtomPDF - Fast native 120Hz PDF reader & annotator'; $sc.Save();" ^
  "$cmd = \"`\"$exe`\" `\"%%1`\"\"; $icon = \"$exe,0\";" ^
  "New-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\AtomPDF.exe' -Force | Out-Null;" ^
  "Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\AtomPDF.exe' '(Default)' $exe;" ^
  "Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\AtomPDF.exe' 'Path' $dir;" ^
  "New-Item 'HKCU:\Software\Classes\Applications\AtomPDF.exe\shell\open\command' -Force | Out-Null;" ^
  "New-Item 'HKCU:\Software\Classes\Applications\AtomPDF.exe\DefaultIcon' -Force | Out-Null;" ^
  "New-Item 'HKCU:\Software\Classes\Applications\AtomPDF.exe\SupportedTypes' -Force | Out-Null;" ^
  "Set-ItemProperty 'HKCU:\Software\Classes\Applications\AtomPDF.exe' 'FriendlyAppName' 'AtomPDF';" ^
  "Set-ItemProperty 'HKCU:\Software\Classes\Applications\AtomPDF.exe\DefaultIcon' '(Default)' $icon;" ^
  "Set-ItemProperty 'HKCU:\Software\Classes\Applications\AtomPDF.exe\shell\open\command' '(Default)' $cmd;" ^
  "New-ItemProperty 'HKCU:\Software\Classes\Applications\AtomPDF.exe\SupportedTypes' '.pdf' -Value '' -PropertyType String -Force | Out-Null;" ^
  "New-Item 'HKCU:\Software\Classes\AtomPDF.Document\DefaultIcon' -Force | Out-Null;" ^
  "New-Item 'HKCU:\Software\Classes\AtomPDF.Document\shell\open\command' -Force | Out-Null;" ^
  "Set-ItemProperty 'HKCU:\Software\Classes\AtomPDF.Document' '(Default)' 'AtomPDF Document';" ^
  "Set-ItemProperty 'HKCU:\Software\Classes\AtomPDF.Document\DefaultIcon' '(Default)' $icon;" ^
  "Set-ItemProperty 'HKCU:\Software\Classes\AtomPDF.Document\shell\open\command' '(Default)' $cmd;" ^
  "New-Item 'HKCU:\Software\Classes\.pdf\OpenWithProgids' -Force | Out-Null;" ^
  "New-ItemProperty 'HKCU:\Software\Classes\.pdf\OpenWithProgids' 'AtomPDF.Document' -Value ([byte[]]@()) -PropertyType Binary -Force | Out-Null;" ^
  "New-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\OpenWithProgids' -Force | Out-Null;" ^
  "New-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pdf\OpenWithProgids' 'AtomPDF.Document' -Value ([byte[]]@()) -PropertyType Binary -Force | Out-Null;" ^
  "New-Item 'HKCU:\Software\AtomPDF\Capabilities\FileAssociations' -Force | Out-Null;" ^
  "Set-ItemProperty 'HKCU:\Software\AtomPDF\Capabilities' 'ApplicationName' 'AtomPDF';" ^
  "Set-ItemProperty 'HKCU:\Software\AtomPDF\Capabilities' 'ApplicationDescription' 'Fast native 120Hz PDF reader & annotator';" ^
  "Set-ItemProperty 'HKCU:\Software\AtomPDF\Capabilities' 'ApplicationIcon' $icon;" ^
  "Set-ItemProperty 'HKCU:\Software\AtomPDF\Capabilities\FileAssociations' '.pdf' 'AtomPDF.Document';" ^
  "New-Item 'HKCU:\Software\RegisteredApplications' -Force | Out-Null;" ^
  "Set-ItemProperty 'HKCU:\Software\RegisteredApplications' 'AtomPDF' 'Software\AtomPDF\Capabilities';"

echo [3/3] Opening Windows Default Apps settings...
start "" "ms-settings:defaultapps?registeredAppUser=AtomPDF"
echo.
echo AtomPDF installed successfully to "%INSTALL_DIR%".
echo You can set AtomPDF as default for .pdf in the Settings window that just opened.
pause

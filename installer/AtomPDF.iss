; AtomPDF Windows Installer Script (Inno Setup 6)
; Builds dist\AtomPDF-Setup.exe — installs to Program Files (or user dir), creates Start Menu & Desktop shortcuts,
; and registers AtomPDF as a Windows PDF handler (Open With + Default Apps).

#define MyAppName "AtomPDF"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "AtomPDF"
#define MyAppExeName "AtomPDF.exe"
#define MyAppAssocExt ".pdf"
#define MyAppAssocKey "AtomPDF.Document"
#define MyAppAssocName "PDF Document"

[Setup]
AppId={{7F4D2A19-8B53-4E21-9A6C-31D8E7F4A201}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
AllowNoIcons=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesAssociations=yes
OutputDir=..\dist
OutputBaseFilename=AtomPDF-Setup
SetupIconFile=..\assets\atompdf.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "associatepdf"; Description: "Register AtomPDF to open .pdf files (Open With / Default Apps)"; GroupDescription: "File Associations:"
Name: "associateepub"; Description: "Register AtomPDF to open .epub e-books (Open With / Default Apps)"; GroupDescription: "File Associations:"

[Files]
Source: "..\target\release\AtomPDF.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\pdfium.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\third_party\pdfium\LICENSE"; DestDir: "{app}\licenses"; DestName: "PDFIUM-LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; ProgID for AtomPDF PDF Document
Root: HKA; Subkey: "Software\Classes\{#MyAppAssocKey}"; ValueType: string; ValueName: ""; ValueData: "{#MyAppAssocName}"; Flags: uninsdeletekey; Tasks: associatepdf
Root: HKA; Subkey: "Software\Classes\{#MyAppAssocKey}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: associatepdf
Root: HKA; Subkey: "Software\Classes\{#MyAppAssocKey}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associatepdf

; Register under .pdf OpenWithProgids so AtomPDF appears in Explorer "Open with" and Windows Default Apps
Root: HKA; Subkey: "Software\Classes\{#MyAppAssocExt}\OpenWithProgids"; ValueType: string; ValueName: "{#MyAppAssocKey}"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatepdf

; Optional EPUB ProgID & OpenWith registration
Root: HKA; Subkey: "Software\Classes\AtomPDF.EPUB"; ValueType: string; ValueName: ""; ValueData: "EPUB E-Book"; Flags: uninsdeletekey; Tasks: associateepub
Root: HKA; Subkey: "Software\Classes\AtomPDF.EPUB\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: associateepub
Root: HKA; Subkey: "Software\Classes\AtomPDF.EPUB\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associateepub
Root: HKA; Subkey: "Software\Classes\.epub\OpenWithProgids"; ValueType: string; ValueName: "AtomPDF.EPUB"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associateepub

; Windows 10/11 RegisteredApplications + Capabilities for Settings -> Default Apps
Root: HKA; Subkey: "Software\AtomPDF\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#MyAppName}"; Flags: uninsdeletekey; Tasks: associatepdf or associateepub
Root: HKA; Subkey: "Software\AtomPDF\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Ultra-lightweight 120Hz smooth-scrolling native Windows PDF & EPUB reader"; Tasks: associatepdf or associateepub
Root: HKA; Subkey: "Software\AtomPDF\Capabilities\FileAssociations"; ValueType: string; ValueName: "{#MyAppAssocExt}"; ValueData: "{#MyAppAssocKey}"; Tasks: associatepdf
Root: HKA; Subkey: "Software\AtomPDF\Capabilities\FileAssociations"; ValueType: string; ValueName: ".epub"; ValueData: "AtomPDF.EPUB"; Tasks: associateepub
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#MyAppName}"; ValueData: "Software\AtomPDF\Capabilities"; Flags: uninsdeletevalue; Tasks: associatepdf or associateepub

; App Paths registration so `AtomPDF` can be launched from Win+R
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#MyAppExeName}"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#MyAppExeName}"; ValueType: string; ValueName: "Path"; ValueData: "{app}"

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

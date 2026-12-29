; Inno Setup 6 installer script for Prism (Windows x86_64)
; Build locally with:
;   "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" /DAppVersion=0.1.2 packaging\windows\prism.iss

#ifndef AppVersion
  #define AppVersion "0.1.2"
#endif

#ifndef SourceExe
  #define SourceExe "..\..\dist\prism-windows-x86_64.exe"
#endif

[Setup]
AppId={{8D6E4C2A-31F4-4B9E-9A7B-5C2F1E0D4201}
AppName=Prism
AppVersion={#AppVersion}
AppPublisher=Ritesh Kumar Singh (@neutron420)
AppPublisherURL=https://github.com/neutron420/prism
AppSupportURL=https://github.com/neutron420/prism/issues
AppUpdatesURL=https://github.com/neutron420/prism/releases
DefaultDirName={autopf}\Prism
DefaultGroupName=Prism
DisableProgramGroupPage=yes
; Per-user install by default (no Admin elevation prompt required).
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=Prism-Setup-{#AppVersion}
SetupIconFile=..\..\crates\app\assets\prism.ico
UninstallDisplayIcon={app}\prism.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
LicenseFile=..\..\LICENSE-MIT

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "prism.exe"; Flags: ignoreversion
Source: "..\..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Prism"; Filename: "{app}\prism.exe"; IconFilename: "{app}\prism.exe"
Name: "{autodesktop}\Prism"; Filename: "{app}\prism.exe"; IconFilename: "{app}\prism.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\prism.exe"; Description: "{cm:LaunchProgram,Prism}"; Flags: nowait postinstall skipifsilent

; User configuration, query history, known_hosts, and OS keyring secrets in
; %APPDATA%\neutron420\prism are intentionally preserved across upgrades and uninstalls.

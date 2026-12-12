; mbrowser Rust for Windows: per-user installer (no admin needed, so the built-in updater can
; replace the files later). Built by .github/workflows/rust-win.yml with ISCC /DMyBuild=<run number>.

#ifndef MyBuild
  #define MyBuild "0"
#endif
#define MyName "mbrowser"
#define Src "..\..\mbrowser-rust-windows"

[Setup]
AppId={{6F0C2B51-7E2B-4C8E-9A51-3D1B8E2F6A11}
AppName={#MyName}
AppVersion=0.9.{#MyBuild}
AppVerName={#MyName} (build {#MyBuild})
AppPublisher=flesheatingbug
AppPublisherURL=https://mbrowser.flesheatingbug.ovh
DefaultDirName={localappdata}\Programs\mbrowser
DefaultGroupName={#MyName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\..
OutputBaseFilename=mbrowser-rust-windows-x64-setup
SetupIconFile=..\white-m.ico
UninstallDisplayIcon={app}\mbrowser.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#Src}\mbrowser.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Src}\mbrowser_win.pdb"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Src}\app\*"; DestDir: "{app}\app"; Flags: ignoreversion recursesubdirs createallsubdirs

[InstallDelete]
; files a self-update leaves behind
Type: files; Name: "{app}\mbrowser.old.exe"
Type: filesandordirs; Name: "{app}\.update"

[Icons]
Name: "{autoprograms}\{#MyName}"; Filename: "{app}\mbrowser.exe"
Name: "{autodesktop}\{#MyName}"; Filename: "{app}\mbrowser.exe"; Tasks: desktopicon

[Registry]
; listed in Settings > Apps > Default apps, so it can be made the default browser
Root: HKCU; Subkey: "Software\Classes\mbrowserURL"; ValueType: string; ValueName: ""; ValueData: "mbrowser Web Page"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\mbrowserURL"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\mbrowserURL\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\mbrowser.exe,0"
Root: HKCU; Subkey: "Software\Classes\mbrowserURL\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\mbrowser.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser"; ValueType: string; ValueName: ""; ValueData: "{#MyName}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\mbrowser.exe,0"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\mbrowser.exe"""
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#MyName}"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A browser that syncs to your own server"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: "{app}\mbrowser.exe,0"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\Capabilities\URLAssociations"; ValueType: string; ValueName: "http"; ValueData: "mbrowserURL"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\Capabilities\URLAssociations"; ValueType: string; ValueName: "https"; ValueData: "mbrowserURL"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\Capabilities\FileAssociations"; ValueType: string; ValueName: ".html"; ValueData: "mbrowserURL"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\mbrowser\Capabilities\FileAssociations"; ValueType: string; ValueName: ".htm"; ValueData: "mbrowserURL"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "mbrowser"; ValueData: "Software\Clients\StartMenuInternet\mbrowser\Capabilities"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\mbrowser.exe"; Description: "{cm:LaunchProgram,{#MyName}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\mbrowser.old.exe"
Type: filesandordirs; Name: "{app}\.update"

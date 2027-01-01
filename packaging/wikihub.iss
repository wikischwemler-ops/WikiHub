; WikiHub - Installer (Inno Setup 6)
; Per-user installation without administrator rights.
; Build: tools\build_installer.bat

#ifndef AppVersion
  #define AppVersion "0.2.0"
#endif
#ifndef Program
  #define Program "..\target\release\wikihub.exe"
#endif

[Setup]
AppId={{E9189AF3-6ED9-4887-BD34-315EA0F4F7E9}
AppName=WikiHub
AppVersion={#AppVersion}
AppVerName=WikiHub {#AppVersion}
AppPublisher=wikischwemler-ops
DefaultDirName={localappdata}\Programs\WikiHub
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=WikiHub-Setup-{#AppVersion}
SetupIconFile=wikihub.ico
UninstallDisplayIcon={app}\WikiHub.exe
UninstallDisplayName=WikiHub
VersionInfoVersion={#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#Program}"; DestDir: "{app}"; DestName: "WikiHub.exe"; Flags: ignoreversion
Source: "wikihub.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\WikiHub"; Filename: "{app}\WikiHub.exe"
Name: "{autodesktop}\WikiHub"; Filename: "{app}\WikiHub.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\WikiHub.exe"; Description: "{cm:LaunchProgram,WikiHub}"; Flags: nowait postinstall skipifsilent
; Update started from WikiHub itself (silent): open the new version afterwards.
Filename: "{app}\WikiHub.exe"; Flags: nowait; Check: WizardSilent

[Registry]
; Written by WikiHub while it looks for updates in the background.
Root: HKCU; Subkey: "Software\WikiHub"; Flags: uninsdeletekey dontcreatekey
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "WikiHub"; ValueType: none; Flags: uninsdeletevalue dontcreatekey

[UninstallRun]
Filename: "{app}\WikiHub.exe"; Parameters: "--stop"; RunOnceId: "StopWatch"

[Code]
{ The part in the background would keep its file in use. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  if FileExists(ExpandConstant('{app}\wikihub.json')) then
    Exec(ExpandConstant('{app}\WikiHub.exe'), '--stop', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;

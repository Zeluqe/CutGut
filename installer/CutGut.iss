; CutGut installer (Inno Setup).
; Rebuild: cargo build --release --offline (in cutgut-gui), then
;   "C:\Users\<user>\AppData\Local\Programs\Inno Setup 6\ISCC.exe" CutGut.iss
; The AppId below is permanent: the in-app updater starts this setup in
; silent mode and relies on it replacing the previous install in place,
; Start-menu shortcut included (see src/update.rs: run_installer).

#define MyAppName "CutGut"
#define MyAppExeName "CutGut.exe"
#define MyAppVersion "0.2.2"
#define MyAppPublisher "Zeluqe"
#define MyAppURL "https://github.com/Zeluqe/CutGut"

[Setup]
AppId={{65AF1CC2-AAA4-48EB-A6FC-DEF515F39614}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\CutGut
DefaultGroupName=CutGut
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=CutGut-Setup-{#MyAppVersion}
SetupIconFile=..\cutgut-gui\assets\cutgut.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
UninstallDisplayIcon={app}\{#MyAppExeName}

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"

[CustomMessages]
en.CreateDesktopIcon=Create a &desktop shortcut
pl.CreateDesktopIcon=Utwórz skrót na &pulpicie

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\cutgut-gui\target\release\cutgut-gui.exe"; DestDir: "{app}"; DestName: "CutGut.exe"; Flags: ignoreversion
; Ships the current build's version marker so a fresh install is not
; offered a downgrade from GitHub. Bump it together with MyAppVersion.
Source: "..\local-version.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\CutGut"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\CutGut"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

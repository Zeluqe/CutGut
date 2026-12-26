; CutGut installer (Inno Setup).
; Rebuild: cargo build --release --offline (in cutgut-gui), then
;   "C:\Users\<user>\AppData\Local\Programs\Inno Setup 6\ISCC.exe" CutGut.iss
; The AppId below is permanent: the in-app updater starts this setup in
; silent mode and relies on it replacing the previous install in place,
; Start-menu shortcut included (see src/update.rs: run_installer).

#define MyAppName "CutGut"
#define MyAppExeName "CutGut.exe"
; build.ps1 passes the version from cutgut-gui/Cargo.toml as /DAppVersion.
#ifndef AppVersion
#define AppVersion "0.4.5"
#endif
#define MyAppVersion AppVersion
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
Source: "..\target\release\cutgut-gui.exe"; DestDir: "{app}"; DestName: "CutGut.exe"; Flags: ignoreversion
; Keep the application and third-party notices together in every installed copy.
Source: "..\LICENSE"; DestDir: "{app}\licenses"; DestName: "LICENSE"; Flags: ignoreversion
Source: "..\cutgut-gui\assets\Geist-OFL.txt"; DestDir: "{app}\licenses"; DestName: "Geist-OFL.txt"; Flags: ignoreversion
Source: "..\licenses\keyline-icons-MIT.txt"; DestDir: "{app}\licenses"; DestName: "keyline-icons-MIT.txt"; Flags: ignoreversion
Source: "..\cutgut-gui\assets\games\SOURCES.md"; DestDir: "{app}\licenses"; DestName: "SOURCES.md"; Flags: ignoreversion
; Built-in background media ships on disk next to the exe (posters,
; motion loops, picker thumbnails) instead of inside it, so the exe
; stays lean. The app falls back to a flat canvas if this folder is
; missing, so a bare CutGut.exe still runs.
Source: "..\cutgut-gui\assets\backgrounds\*"; DestDir: "{app}\assets\backgrounds"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\dist\ffmpeg-sdk\*"; DestDir: "{app}\ffmpeg-sdk"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\CutGut"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\CutGut"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
; The updater starts setup with /SILENT and exits this process. Do not add
; skipifsilent here: this post-install entry must launch the new build.
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall

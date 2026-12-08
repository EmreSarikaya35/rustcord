; Windows installer, built with Inno Setup 6 in the release workflow:
;   ISCC /DAppVersion=0.1.0 scripts\windows-setup.iss
; Installs for the current user only, into %LOCALAPPDATA%\Programs\rustcord,
; so it never asks for administrator rights. Writes dist\rustcord-windows-setup.exe.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
; Never change the AppId: it is how an update finds the installed copy.
AppId={{6B0C0F5E-6C1B-4E0B-9A54-7C1F5B0E7D21}
AppName=rustcord
AppVersion={#AppVersion}
AppPublisher=rustcord
AppPublisherURL=https://github.com/EmreSarikaya35/rustcord
SourceDir=..
OutputDir=dist
OutputBaseFilename=rustcord-windows-setup
SetupIconFile=assets\windows\rustcord.ico
LicenseFile=LICENSE
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\rustcord
DisableDirPage=yes
DefaultGroupName=rustcord
DisableProgramGroupPage=yes
UninstallDisplayName=rustcord
UninstallDisplayIcon={app}\rustcord.ico
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "target\release\rustcord.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "assets\windows\rustcord.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\rustcord"; Filename: "{app}\rustcord.exe"; IconFilename: "{app}\rustcord.ico"
Name: "{autodesktop}\rustcord"; Filename: "{app}\rustcord.exe"; IconFilename: "{app}\rustcord.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\rustcord.exe"; Description: "{cm:LaunchProgram,rustcord}"; Flags: nowait postinstall skipifsilent

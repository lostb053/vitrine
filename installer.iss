; Build with: ISCC.exe /DExe=<path to vitrine.exe> /DOut=<output folder> installer.iss
; The version comes from the program itself, which gets it from Cargo.toml.
#define Ver GetStringFileInfo(Exe, "ProductVersion")
#if Ver == ""
  #error The program has no version number.
#endif
[Setup]
AppId={{7B0E5C1B-6B0C-4C0B-9C53-2F1C6E0D4A77}
AppName=Vitrine
AppVersion={#Ver}
AppPublisher=Vitrine
DefaultDirName={localappdata}\Programs\Vitrine
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#Out}
OutputBaseFilename=Vitrine-Setup-{#Ver}
SetupIconFile=assets\icon.ico
UninstallDisplayIcon={app}\vitrine.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "vitrine.exe"; Flags: ignoreversion
[Icons]
Name: "{userprograms}\Vitrine"; Filename: "{app}\vitrine.exe"
Name: "{userdesktop}\Vitrine"; Filename: "{app}\vitrine.exe"; Tasks: desktop
[Tasks]
Name: desktop; Description: "Desktop shortcut"
[Run]
Filename: "{app}\vitrine.exe"; Description: "Open Vitrine"; Flags: postinstall nowait skipifsilent
; The library, watch history and player files in %LOCALAPPDATA%\Vitrine are deliberately left behind on uninstall.

; Build with: ISCC.exe /DExe=<path to vitrine.exe> /DOut=<output folder> /DCrt=<C++ runtime folder> installer.iss
; The version comes from the program itself, which gets it from Cargo.toml.
#define Ver GetStringFileInfo(Exe, "ProductVersion")
#if Ver == ""
  #error The program has no version number.
#endif
; Crt is the x64 "Microsoft.VC*.CRT" folder in Visual Studio's VC\Redist, the copy that may be passed on.
#ifndef Crt
  #error Pass /DCrt=<folder with the x64 C++ runtime>. CONTRIBUTING.md shows how to find it.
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
Source: "LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "assets\third-party.txt"; DestDir: "{app}"; DestName: "THIRD-PARTY-LICENCES.txt"; Flags: ignoreversion
; Microsoft's C++ runtime, which a fresh Windows may not have.
Source: "{#Crt}\msvcp140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Crt}\vcruntime140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Crt}\vcruntime140_1.dll"; DestDir: "{app}"; Flags: ignoreversion
[Icons]
Name: "{userprograms}\Vitrine"; Filename: "{app}\vitrine.exe"
Name: "{userdesktop}\Vitrine"; Filename: "{app}\vitrine.exe"; Tasks: desktop
[Tasks]
Name: desktop; Description: "Desktop shortcut"
[Run]
Filename: "{app}\vitrine.exe"; Description: "Open Vitrine"; Flags: postinstall nowait skipifsilent
; Vitrine updating itself: it closed for this, so open it again.
Filename: "{app}\vitrine.exe"; Flags: nowait; Check: SelfUpdate
; The library, watch history and player files in %LOCALAPPDATA%\Vitrine are deliberately left behind on uninstall.
[Code]
function SelfUpdate: Boolean;
var
  I: Integer;
begin
  Result := False;
  { 1.0.0 and older ask with the second one. }
  for I := 1 to ParamCount do
    if (CompareText(ParamStr(I), '/UPDATE=1') = 0) or (CompareText(ParamStr(I), '/RESTARTAPPLICATIONS') = 0) then Result := True;
end;

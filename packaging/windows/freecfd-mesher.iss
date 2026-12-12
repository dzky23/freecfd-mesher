; Inno Setup script for FreeCFD Mesher. Built by .github/workflows/build.yml:
;   iscc /DAppVersion=0.0.1-alpha /DSourceDir=..\..\dist\FreeCFD-Mesher packaging\windows\freecfd-mesher.iss

#ifndef AppVersion
  #define AppVersion "0.0.1-alpha"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\FreeCFD-Mesher"
#endif

[Setup]
AppId={{6C3B7E52-2F1A-4B8E-9C65-6F0E8A1D2B47}
AppName=FreeCFD Mesher
AppVersion={#AppVersion}
AppPublisher=FreeCFD contributors
AppPublisherURL=https://github.com/dzky23/freecfd-mesher
DefaultDirName={autopf}\FreeCFD Mesher
DefaultGroupName=FreeCFD Mesher
DisableProgramGroupPage=yes
LicenseFile={#SourceDir}\LICENSE.txt
OutputDir=..\..\dist
OutputBaseFilename=FreeCFD-Mesher-Setup-{#AppVersion}
SetupIconFile=..\..\crates\fcm-app\assets\icon.ico
UninstallDisplayIcon={app}\freecfd-mesher.exe
Compression=lzma2/max
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog
ChangesAssociations=yes
WizardStyle=modern

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addpath"; Description: "Add freecfd-mesh (command line) to PATH"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{group}\FreeCFD Mesher"; Filename: "{app}\freecfd-mesher.exe"
Name: "{group}\Examples"; Filename: "{app}\examples"
Name: "{autodesktop}\FreeCFD Mesher"; Filename: "{app}\freecfd-mesher.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.fcm.toml"; ValueType: string; ValueName: ""; ValueData: "FreeCFDMesher.Project"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\FreeCFDMesher.Project"; ValueType: string; ValueName: ""; ValueData: "FreeCFD Mesher project"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\FreeCFDMesher.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\freecfd-mesher.exe"" ""%1"""
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addpath; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\freecfd-mesher.exe"; Description: "{cm:LaunchProgram,FreeCFD Mesher}"; Flags: nowait postinstall skipifsilent

[Code]
function NeedsAddPath(Param: string): boolean;
var
  OrigPath: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OrigPath) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Param) + ';', ';' + Uppercase(OrigPath) + ';') = 0;
end;

; Build with: iscc /DAppVersion=0.1.0 /DSourceExe=C:\path\to\smolit.exe installer\smolit.iss

#ifndef AppVersion
  #error Pass the version with /DAppVersion=x.y.z
#endif
#ifndef SourceExe
  #define SourceExe "..\target\release\smolit.exe"
#endif

[Setup]
; Never change AppId: upgrades and winget use it to recognise the app.
AppId={{7B0E6C52-3B0D-4B0C-9A53-5D1F0B6E2A91}
AppName=smolit
AppVersion={#AppVersion}
AppPublisher=10Peppermill
AppPublisherURL=https://github.com/10Peppermill/smolit
AppSupportURL=https://github.com/10Peppermill/smolit/issues
UninstallDisplayName=smolit
UninstallDisplayIcon={app}\smolit.exe
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\smolit
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
; Per-user by default, so no admin needed. /ALLUSERS installs machine-wide.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
OutputDir=..\dist
OutputBaseFilename=smolit-{#AppVersion}-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: addtopath; Description: "Add smolit to PATH"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "smolit.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Code]
function EnvRoot: Integer;
begin
  if IsAdminInstallMode then Result := HKEY_LOCAL_MACHINE else Result := HKEY_CURRENT_USER;
end;

function EnvKey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

{ False if PATH exists but cannot be read, in which case it must not be written. }
function ReadPath(var Path: String): Boolean;
begin
  Path := '';
  Result := RegQueryStringValue(EnvRoot, EnvKey, 'Path', Path)
    or not RegValueExists(EnvRoot, EnvKey, 'Path');
end;

procedure AddToPath(Dir: String);
var
  Path: String;
begin
  if not ReadPath(Path) then
  begin
    Log('Could not read PATH; leaving it unchanged.');
    Exit;
  end;
  if Pos(';' + Lowercase(Dir) + ';', ';' + Lowercase(Path) + ';') > 0 then
    Exit;
  if (Path <> '') and (Path[Length(Path)] <> ';') then
    Path := Path + ';';
  if not RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Path + Dir) then
    Log('Could not write PATH.');
end;

procedure RemoveFromPath(Dir: String);
var
  Path: String;
  P: Integer;
begin
  if not ReadPath(Path) then
    Exit;
  { P indexes the padded string, so it is also where Dir starts in Path. }
  P := Pos(';' + Lowercase(Dir) + ';', ';' + Lowercase(Path) + ';');
  if P = 0 then
    Exit;
  if P > 1 then
    Delete(Path, P - 1, Length(Dir) + 1)
  else
    Delete(Path, 1, Length(Dir) + 1);
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Path);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddToPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;

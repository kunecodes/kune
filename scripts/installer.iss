; The Windows installer. Built by `bun scripts/release.ts pack`, which passes the defines.
; docs/crates/updater.md says what it shares with the app.

#define Id "codes.kune.Kune"

[Setup]
; Also the uninstall entry's key and the mutex, in crates/kune/src/installed.rs.
AppId={#Id}
AppMutex={#Id}
AppName=Kune
AppVersion={#Version}
AppVerName=Kune {#Version}
AppPublisher=Kune
AppPublisherURL=https://kune.codes
VersionInfoVersion={#FileVersion}
UninstallDisplayName=Kune
UninstallDisplayIcon={app}\kune.exe
; For this user only: the updater has to be able to write beside the app.
PrivilegesRequired=lowest
; The Kune that Setup starts would inherit it, and it blocks junctions: Codex's folder is one.
RedirectionGuard=no
DefaultDirName={autopf}\Kune
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
ArchitecturesAllowed={#Architecture}
ArchitecturesInstallIn64BitMode={#Architecture}
MinVersion=10.0
WizardStyle=modern dynamic
WizardSmallImageFile={#Images}\kune.png
WizardSmallImageFileDynamicDark={#Images}\kune.png
SetupIconFile={#Images}\kune.ico
Compression=lzma2/max
SolidCompression=yes
OutputDir={#Output}
OutputBaseFilename={#Name}

[Messages]
; The only page before installing.
WizardSelectTasks=Install Kune
SelectTasksDesc=Version {#Version}
SelectTasksLabel2=Installs just for you, no administrator rights needed

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Executable}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Kune"; Filename: "{app}\kune.exe"; AppUserModelID: "{#Id}"
Name: "{autodesktop}\Kune"; Filename: "{app}\kune.exe"; AppUserModelID: "{#Id}"; Tasks: desktopicon

[Registry]
; Made by the app, for notifications.
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\{#Id}"; Flags: dontcreatekey uninsdeletekey

[Run]
Filename: "{app}\kune.exe"; Description: "{cm:LaunchProgram,Kune}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\.kune-update"

[Code]
// An older Kune refuses the database of a newer one, so it wouldn't start.
function InitializeSetup: Boolean;
var
  Folder: String;
  Installed, Ours: Int64;
begin
  Result := True;
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#Id}_is1', 'InstallLocation', Folder)
    and GetPackedVersion(AddBackslash(Folder) + 'kune.exe', Installed)
    and StrToVersion('{#FileVersion}', Ours)
    and (ComparePackedVersion(Installed, Ours) > 0) then
  begin
    SuppressibleMsgBox('A newer version of Kune is already installed (' + VersionToStr(Installed) + ').', mbInformation, MB_OK, IDOK);
    Result := False;
  end;
end;

procedure InitializeWizard;
var
  Logo: TBitmapImage;
  Room, Size: Integer;
begin
  // Inno puts it right in the corner.
  Logo := WizardForm.WizardSmallBitmapImage;
  Room := Logo.Width;
  Size := Room * 2 div 3;
  Logo.SetBounds(Logo.Left + (Room - Size) div 2, Logo.Top + (Room - Size) div 2, Size, Size);
end;

procedure CurPageChanged(Page: Integer);
begin
  if Page = wpSelectTasks then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

procedure ForgetSecret(Name: String);
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\cmdkey.exe'), '/delete:' + Name, '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Home, Data: String;
begin
  Home := GetEnv('USERPROFILE');
  Data := AddBackslash(Home) + '.kune';
  if (Step <> usPostUninstall) or UninstallSilent or (Home = '') or not DirExists(Data) then
    exit;
  if MsgBox('Also delete your Kune data?' + #13#10#13#10
    + 'This deletes your threads, settings and worktrees, with any changes in them that aren''t committed:' + #13#10
    + Data, mbConfirmation, MB_YESNO or MB_DEFBUTTON2) <> IDYES then
    exit;
  DelTree(Data, True, True, True);
  // As `paths::keychain_service` and its users name them.
  ForgetSecret('device-key.codes.kune');
  ForgetSecret('refresh-token.codes.kune');
end;

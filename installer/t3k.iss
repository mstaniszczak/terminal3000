; The installer of the program, for Inno Setup 6.
;
; It is not compiled by itself. scripts\build-installer.ps1 gathers the files
; of the program in one folder and passes the name, the version and the paths
; in as definitions, so that the name of the product is written in one place
; of the source only.

#ifndef AppName
  #error AppName is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef AppMachineName
  #error AppMachineName is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef AppExe
  #error AppExe is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef AppVersion
  #error AppVersion is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef FileVersion
  #error FileVersion is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef AppUrl
  #error AppUrl is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef AppPublisher
  #error AppPublisher is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef StageDir
  #error StageDir is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef OutputDir
  #error OutputDir is not defined: build the installer with scripts\build-installer.ps1
#endif
#ifndef IconFile
  #error IconFile is not defined: build the installer with scripts\build-installer.ps1
#endif

; What Windows knows an installation by. It must never change: an installer
; with another value does not find the earlier version and installs a second
; program beside it. Only a trial build is given one of its own.
#ifndef AppGuid
  #define AppGuid "185BFB8E-A0FF-4FF7-8C13-B2DA1316047E"
#endif

; The command of the program without ".exe", as it is typed in a shell.
#define AppCommand Copy(AppExe, 1, Len(AppExe) - 4)

[Setup]
AppId={{{#AppGuid}}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}
AppUpdatesURL={#AppUrl}/releases
VersionInfoVersion={#FileVersion}
VersionInfoProductName={#AppName}
VersionInfoProductTextVersion={#AppVersion}
VersionInfoDescription={#AppName} Setup

; Without administrator rights the program goes to the user's own programs
; folder; the first page lets the user choose an installation for all users,
; which asks for those rights and goes to Program Files. Other users cannot
; write to either of these, which the libraries beside the program need. A
; folder that the user chooses instead is the user's to judge.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes

; The program is built for x64 only; Windows on Arm runs that too. ConPTY,
; which every pane needs, came with Windows 10 version 1809.
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763

; A running terminal holds its files open. Setup then names it and offers to
; close it; it is not started again, because its shells are gone anyway.
CloseApplications=yes
RestartApplications=no

; Other programs are told that PATH may have changed.
ChangesEnvironment=yes

WizardStyle=modern
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#AppMachineName}-{#AppVersion}-x64-setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "path"; Description: "Add the folder of the program to PATH, so that ""{#AppCommand}"" works as a command in every shell"; GroupDescription: "Command line:"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; The folder holds exactly what is installed.
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; A shortcut starts the first shell in the user's own folder, not in the
; folder of the program. The variable is left for Windows to fill in when the
; shortcut is used, so it is right for each user of an installation for all.
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "%USERPROFILE%"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; WorkingDir: "%USERPROFILE%"; Tasks: desktopicon

[Run]
; Through the shortcut, so that the program starts as the user who started
; Setup and in that user's own folder, also when Setup itself was elevated.
Filename: "{autoprograms}\{#AppName}.lnk"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: shellexec nowait postinstall skipifsilent

[UninstallDelete]
; What replacing the console host files beside a running terminal leaves.
Type: files; Name: "{app}\conpty.dll.*.old"
Type: files; Name: "{app}\OpenConsole.exe.*.old"

[Code]
const
  UserEnvironment = 'Environment';
  MachineEnvironment = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  { Under this name Setup keeps the folder whose PATH entry it added. }
  PathRecord = 'PathFolder';

var
  { Setup: the PATH entry of the folder is this installation's own.
    Uninstall: the folder whose PATH entry it is to take away, or nothing. }
  OwnsPathEntry: Boolean;
  RecordedFolder: String;

{ Where the PATH of this kind of installation is kept: the one of the machine
  for an installation for all users, else the user's own. }
function PathRoot: Integer;
begin
  if IsAdminInstallMode then
    Result := HKLM
  else
    Result := HKCU;
end;

function PathKey: String;
begin
#ifdef TrialPathKey
  { A trial build works on a key of its own and leaves the real PATH alone. }
  Result := '{#TrialPathKey}';
#else
  if IsAdminInstallMode then
    Result := MachineEnvironment
  else
    Result := UserEnvironment;
#endif
end;

{ Reads PATH. False means that there is a value which is not text; it is then
  left as it is. A missing value reads as empty. }
function ReadPath(var Value: String): Boolean;
begin
  Value := '';
  Result := True;
  if RegValueExists(PathRoot, PathKey, 'Path') then
    Result := RegQueryStringValue(PathRoot, PathKey, 'Path', Value);
end;

function SameFolder(const Entry, Folder: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(RemoveQuotes(Trim(Entry))),
    RemoveBackslashUnlessRoot(Folder)) = 0;
end;

{ Path without the entries that are Folder. Every other entry is kept as it
  is written. Found says whether there was one. }
function WithoutFolder(const Path, Folder: String; var Found: Boolean): String;
var
  Rest, Entry: String;
  At: Integer;
  First: Boolean;
begin
  Result := '';
  Found := False;
  First := True;
  Rest := Path;
  while True do
  begin
    At := Pos(';', Rest);
    if At = 0 then
      Entry := Rest
    else
      Entry := Copy(Rest, 1, At - 1);
    if SameFolder(Entry, Folder) then
      Found := True
    else
    begin
      if not First then
        Result := Result + ';';
      Result := Result + Entry;
      First := False;
    end;
    if At = 0 then
      Break;
    Rest := Copy(Rest, At + 1, Length(Rest));
  end;
end;

{ Folder is on PATH. A PATH that cannot be read counts as holding it, so that
  nothing is claimed that Setup will not add. }
function OnPath(const Folder: String): Boolean;
var
  Path: String;
  Found: Boolean;
begin
  Result := True;
  if ReadPath(Path) then
  begin
    WithoutFolder(Path, Folder, Found);
    Result := Found;
  end;
end;

function Inside(const Folder, Parent: String): Boolean;
var
  Start: String;
begin
  Start := AddBackslash(Parent);
  Result := CompareText(Copy(AddBackslash(Folder), 1, Length(Start)), Start) = 0;
end;

{ Why Folder cannot go on PATH, or nothing. The PATH of the machine is
  searched for every user and for services, so only a folder that ordinary
  users cannot write to goes there: one in Program Files. }
function PathRefusal(const Folder: String): String;
begin
  Result := '';
  if Pos(';', Folder) > 0 then
    Result := 'PATH cannot hold a folder with ";" in its name.'
  else if IsAdminInstallMode and not Inside(Folder, ExpandConstant('{commonpf}')) and
    not Inside(Folder, ExpandConstant('{commonpf32}')) then
    Result := 'for all users, only a folder in Program Files is added, because other users may be able to write to this one.';
end;

procedure AddToPath(const Folder: String);
var
  Path, Refusal: String;
  Found: Boolean;
begin
  Refusal := PathRefusal(Folder);
  if Refusal <> '' then
  begin
    SuppressibleMsgBox(Folder + ' was not added to PATH: ' + Refusal, mbError, MB_OK, IDOK);
    Exit;
  end;
  if not ReadPath(Path) then
  begin
    SuppressibleMsgBox(Folder + ' was not added to PATH: the PATH in the registry is not text.',
      mbError, MB_OK, IDOK);
    Exit;
  end;
  WithoutFolder(Path, Folder, Found);
  if Found then
    Exit;
  if (Path <> '') and (Path[Length(Path)] <> ';') then
    Path := Path + ';';
  if not RegWriteExpandStringValue(PathRoot, PathKey, 'Path', Path + Folder) then
    SuppressibleMsgBox(Folder + ' was not added to PATH: the registry could not be written.',
      mbError, MB_OK, IDOK);
end;

procedure RemoveFromPath(const Folder: String);
var
  Path, Shorter: String;
  Found: Boolean;
begin
  if not ReadPath(Path) then
    Exit;
  Shorter := WithoutFolder(Path, Folder, Found);
  if not Found then
    Exit;
  if (Shorter = '') and not IsAdminInstallMode then
    RegDeleteValue(PathRoot, PathKey, 'Path')
  else
    RegWriteExpandStringValue(PathRoot, PathKey, 'Path', Shorter);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Folder: String;
begin
  Folder := ExpandConstant('{app}');
  if CurStep = ssInstall then
    { Decided before anything is written. The entry is this installation's
      own when an earlier run of Setup added it for this folder, or when this
      run is about to: asked for, allowed and not there yet. An entry that was
      there before is the user's and stays when the program is removed. }
    OwnsPathEntry := SameFolder(GetPreviousData(PathRecord, ''), Folder) or
      (WizardIsTaskSelected('path') and (PathRefusal(Folder) = '') and not OnPath(Folder));
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('path') then
    AddToPath(Folder);
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  if OwnsPathEntry then
    SetPreviousData(PreviousDataKey, PathRecord, ExpandConstant('{app}'));
end;

{ Another program has the file open, as Windows has for a program that runs. }
function InUse(const FileName: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if not FileExists(FileName) then
    Exit;
  try
    Stream := TFileStream.Create(FileName, fmOpenReadWrite or fmShareExclusive);
    Stream.Free;
  except
    Result := True;
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  { A running program cannot be deleted, and the rest would go without it. }
  while InUse(ExpandConstant('{app}\{#AppExe}')) do
    if SuppressibleMsgBox('{#AppName} is running. Close all its windows, then choose Retry.',
      mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
    begin
      Result := False;
      Exit;
    end;
  { Read now: the place it is kept in goes with the installation. }
  RecordedFolder := '';
  RegQueryStringValue(HKA, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{{#AppGuid}}_is1',
    'Inno Setup CodeFile: ' + PathRecord, RecordedFolder);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and (RecordedFolder <> '') and
    SameFolder(RecordedFolder, ExpandConstant('{app}')) then
    RemoveFromPath(RecordedFolder);
end;

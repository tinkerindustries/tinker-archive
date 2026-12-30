; The installer of Tinker Archive for Windows (docs/design/packaging.md, section 3).
;
; packaging\release-windows.ps1 compiles it:
;
;   ISCC.exe /DVersion=0.1.0 /DNumbers=0.1.0.0 /DStage=<folder> /O<out> packaging\windows\setup.iss
;
; and adds /DSuffix=-dev.<commit> in a dry run, and /DSigned with /Stka=<command> when it signs.
;
; There is no [Registry] section, and there must not be one. Every association, menu entry and Path entry is written
; and removed by the app, with --integrate, so that there is one list of them and removing the app also takes out what
; was turned on in Settings.

#if Ver < 0x07000000
  #error This script needs Inno Setup 7. An older one must not compile it.
#endif
#ifndef Version
  #error /DVersion= is missing. release-windows.ps1 gives it.
#endif
#ifndef Numbers
  #error /DNumbers= is missing.
#endif
#ifndef Stage
  #error /DStage= is missing.
#endif
#ifndef Suffix
  #define Suffix ""
#endif

[Setup]
; Never changes (packaging.md, section 8).
AppId={{12F3EF01-88C1-44D8-8534-661A0C192308}
AppName=Tinker Archive
AppPublisher=The tinker-archive authors
AppVersion={#Version}
AppVerName=Tinker Archive {#Version}
VersionInfoVersion={#Numbers}
OutputBaseFilename=tinker-archive-{#Version}{#Suffix}-windows-x64-setup

; One kind of install, for one user, without administrator rights.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Tinker Archive
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763

; The choices are the only page before installing.
DisableWelcomePage=yes
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
; The registry says what is on, not what the last Setup was told: see TickWhatIsOn.
UsePreviousTasks=no
; Never `force`: it would cut off a running extraction.
CloseApplications=yes
RestartApplications=no
; The app tells Windows itself.
ChangesAssociations=no
ChangesEnvironment=no

Compression=lzma2/max
SolidCompression=yes

WizardStyle=modern dynamic windows11
SetupIconFile=..\icons\tinker-archive.ico
WizardImageFile=..\icons\installer-side-100.png,..\icons\installer-side-150.png,..\icons\installer-side-200.png
WizardImageFileDynamicDark=..\icons\installer-side-100.png,..\icons\installer-side-150.png,..\icons\installer-side-200.png
WizardSmallImageFile=..\icons\app-64.png,..\icons\app-128.png,..\icons\app-256.png
WizardSmallImageFileDynamicDark=..\icons\app-64.png,..\icons\app-128.png,..\icons\app-256.png
UninstallDisplayName=Tinker Archive
UninstallDisplayIcon={app}\tinker-archive.exe

#ifdef Signed
; Signs Setup and the uninstaller, and the copies of itself that Setup makes while it runs.
SignTool=tka
SignedUninstaller=yes
#endif

[Messages]
SetupWindowTitle=Set up %1
WizardSelectTasks=Choose what to add
SelectTasksDesc=All of it is off unless you tick it. Run Setup again to change it.
SelectTasksLabel2=Tinker Archive works without any of these. None of them changes which app opens your archives: Windows asks you about that itself.
WizardPreparing=Tinker Archive is open
PreparingDesc=It has to close before its files can be replaced.
ApplicationsFound=These programs are using files that Setup needs to replace. Setup can ask them to close. If one is still extracting, it asks you first.
CloseApplications=&Close them
DontCloseApplications=&Leave them open
FinishedHeadingLabel=Tinker Archive is installed
FinishedLabel=Start it from the Start menu, then open an archive or drop one on its window.
FinishedLabelNoIcons=Start it from the Start menu, then open an archive or drop one on its window.
UninstallAppFullTitle=Remove %1
ConfirmUninstall=Remove %1?%n%nYour archives, the files you extracted and your settings are not touched.

[Tasks]
; The names are those of --integrate.
Name: "open"; Description: "Offer Tinker Archive for opening archives"; GroupDescription: "Opening archives"; Flags: unchecked
Name: "here"; Description: "Extract here"; GroupDescription: "Right-click menu of archives"; Flags: unchecked
Name: "folder"; Description: "Extract to folder"; GroupDescription: "Right-click menu of archives"; Flags: unchecked
Name: "path"; Description: "Make the tka command available (adds it to PATH)"; GroupDescription: "Terminal"; Flags: unchecked

[Files]
; What the release script has put in place, which is also what the zip holds.
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Tinker Archive"; Filename: "{app}\tinker-archive.exe"

[Run]
; The finished page. Both boxes start empty, and a silent install runs neither.
Filename: "{app}\tinker-archive.exe"; Description: "Start Tinker Archive"; Flags: postinstall unchecked skipifsilent nowait
; Windows 11 has a page for the app; Windows 10 only the list.
Filename: "ms-settings:defaultapps?registeredAppUser=Tinker%20Archive"; Description: "Choose default apps in Windows Settings"; Flags: postinstall unchecked skipifsilent nowait shellexec; MinVersion: 10.0.22000; Check: WizardIsTaskSelected('open')
Filename: "ms-settings:defaultapps"; Description: "Choose default apps in Windows Settings"; Flags: postinstall unchecked skipifsilent nowait shellexec; OnlyBelowVersion: 10.0.22000; Check: WizardIsTaskSelected('open')

[UninstallRun]
; Before the files go: the app takes out what is its own.
Filename: "{app}\tinker-archive.exe"; Parameters: "--integrate none"; Flags: runhidden waituntilterminated; RunOnceId: "integrate"

[UninstallDelete]
; About writes the licences again whenever it is opened. settings.json stays: a zip copy uses the same one, and another
; install finds it.
Type: files; Name: "{userappdata}\Tinker Archive\licences.txt"
Type: dirifempty; Name: "{userappdata}\Tinker Archive"

[Code]
const
  Extensions = '.zip,.7z,.rar,.tar,.tgz,.gz,.001';
  ProgIds = 'TinkerArchive.Zip.1,TinkerArchive.SevenZip.1,TinkerArchive.Rar.1,TinkerArchive.Tar.1,TinkerArchive.Gzip.1';

{ Takes the first item off a list whose items end at Separator. }
function Next(var List: String; Separator: String): String;
var
  I: Integer;
begin
  I := Pos(Separator, List);
  if I = 0 then
  begin
    Result := List;
    List := '';
  end
  else
  begin
    Result := Copy(List, 1, I - 1);
    Delete(List, 1, I);
  end;
end;

{ Whether the command in the default value of Key, which starts with a program in quotes, is one of the copy that is,
  or will be, in Folder. }
function IsOurs(Key, Folder: String): Boolean;
var
  Command: String;
begin
  Result := False;
  if not RegQueryStringValue(HKCU, Key, '', Command) then
    exit;
  if Next(Command, '"') <> '' then
    exit;
  Result := CompareText(Next(Command, '"'), AddBackslash(Folder) + 'tinker-archive.exe') = 0;
end;

function OpenIsOn(Folder: String): Boolean;
var
  List: String;
begin
  Result := False;
  List := ProgIds;
  while (List <> '') and not Result do
    Result := IsOurs('Software\Classes\' + Next(List, ',') + '\shell\open\command', Folder);
end;

function CommandIsOn(Name, Folder: String): Boolean;
var
  List: String;
begin
  Result := False;
  List := Extensions;
  while (List <> '') and not Result do
    Result := IsOurs('Software\Classes\SystemFileAssociations\' + Next(List, ',') + '\shell\' + Name + '\command', Folder);
end;

function PathIsOn(Folder: String): Boolean;
var
  Path: String;
begin
  Result := False;
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    exit;
  while (Path <> '') and not Result do
    Result := CompareText(RemoveBackslashUnlessRoot(Next(Path, ';')), AddBackslash(Folder) + 'bin') = 0;
end;

function TasksWereGiven: Boolean;
var
  I: Integer;
  Given: String;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    Given := Uppercase(ParamStr(I));
    if (Pos('/TASKS=', Given) = 1) or (Pos('/MERGETASKS=', Given) = 1) then
      Result := True;
  end;
end;

{ The choices start as what is on now, which may have been changed in the app since the last Setup. So an upgrade
  keeps it, silent ones too. }
procedure TickWhatIsOn;
var
  Folder, Tasks: String;
begin
  if TasksWereGiven then
    exit;
  Folder := WizardDirValue;
  Tasks := '';
  if OpenIsOn(Folder) then
    Tasks := Tasks + 'open,';
  if CommandIsOn('TinkerArchive.ExtractHere', Folder) then
    Tasks := Tasks + 'here,';
  if CommandIsOn('TinkerArchive.ExtractToFolder', Folder) then
    Tasks := Tasks + 'folder,';
  if PathIsOn(Folder) then
    Tasks := Tasks + 'path,';
  if Tasks <> '' then
    WizardSelectTasks(Tasks);
end;

var
  Ticked: Boolean;

{ Setup makes the boxes only on its way to the choices page, which a silent install goes through as well. In
  InitializeWizard there are none yet, and WizardSelectTasks does nothing without saying so. Only the first time, so
  that coming back to the page keeps what the user chose.
  With no Ready page, the choices page is also the one that installs. }
procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID <> wpSelectTasks then
    exit;
  if not Ticked then
    TickWhatIsOn;
  Ticked := True;
  WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

{ The ticked choices, as --integrate takes them: exactly these on, the others off. }
function Choices: String;
var
  List, Task: String;
begin
  Result := '';
  List := 'open,here,folder,path';
  while List <> '' do
  begin
    Task := Next(List, ',');
    if WizardIsTaskSelected(Task) then
    begin
      if Result <> '' then
        Result := Result + ',';
      Result := Result + Task;
    end;
  end;
  if Result = '' then
    Result := 'none';
end;

{ Not an entry of [Run], which has no way to say that it failed. }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep <> ssPostInstall then
    exit;
  if not Exec(ExpandConstant('{app}\tinker-archive.exe'), '--integrate ' + Choices, '', SW_HIDE,
    ewWaitUntilTerminated, Code) or (Code <> 0) then
    SuppressibleMsgBox('Tinker Archive is installed, but its Explorer entries could not be written.', mbError,
      MB_OK, IDOK);
end;

{ Windows does not let a program that is running be opened for writing. Opening it changes nothing. }
function IsRunning(FileName: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if not FileExists(FileName) then
    exit;
  try
    Stream := TFileStream.Create(FileName, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := True;
  end;
end;

{ Asked before anything is removed. Not AppMutex, which would need code in both programs. }
function InitializeUninstall: Boolean;
begin
  Result := True;
  while IsRunning(ExpandConstant('{app}\tinker-archive.exe')) or IsRunning(ExpandConstant('{app}\bin\tka.exe')) do
  begin
    if UninstallSilent or (SuppressibleTaskDialogMsgBox('Tinker Archive or tka is still running.',
      'Close it or let it finish, then choose Try again. Nothing has been removed yet.', mbError,
      MB_RETRYCANCEL, ['Try again', 'Cancel'], 0, IDCANCEL) <> IDRETRY) then
    begin
      Result := False;
      exit;
    end;
  end;
end;

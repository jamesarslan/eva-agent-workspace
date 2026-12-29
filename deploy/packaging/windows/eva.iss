; Eva for Windows in one file: for the person who runs it, without an administrator.
; The release builds it with Inno Setup 6, which GitHub's Windows runners bring along:
;   ISCC /DVersion=1.2.3 /DBundle=<folder of the unpacked Windows bundle> eva.iss
; With /DSign and /Ssign=<command> it also signs the installer and its uninstaller.

#ifndef Version
  #error Give the version with /DVersion=1.2.3
#endif
#ifndef Bundle
  #error Give the folder of the unpacked Windows bundle with /DBundle=
#endif

[Setup]
AppId={{CFC9EE56-8BBE-4101-B766-DBB12B7E449A}
AppName=Eva
AppVersion={#Version}
AppPublisher=Eva contributors
AppPublisherURL=https://jamesarslan.github.io/eva-agent-workspace/
AppSupportURL=https://github.com/jamesarslan/eva-agent-workspace/issues
DefaultDirName={localappdata}\Programs\Eva
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; eva-tray ends the Eva in this folder, and only that one.
CloseApplications=no
ChangesEnvironment=yes
OutputBaseFilename=Eva-{#Version}-windows-x86_64-setup
SetupIconFile=..\..\..\brand\png\eva.ico
UninstallDisplayIcon={app}\eva.ico
UninstallDisplayName=Eva
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
#ifdef Sign
SignTool=sign
#endif

[Tasks]
Name: "autostart"; Description: "Start Eva when you sign in"
Name: "terminal"; Description: "Add eva to the terminal"

[InstallDelete]
; From here on the installer knows what it installed. install.ps1 kept its list here.
Type: files; Name: "{app}\.eva-installed-files"

[Files]
Source: "{#Bundle}\bin\eva-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bundle}\bin\eva.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bundle}\bin\eva-d.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bundle}\bin\wb.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bundle}\bin\eva-evals.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bundle}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bundle}\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\brand\png\eva.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\brand\png\eva-192.png"; DestDir: "{app}"; DestName: "eva.png"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Eva"; Filename: "{app}\eva-tray.exe"; IconFilename: "{app}\eva.ico"; AppUserModelID: "Eva.Workspace"

[Registry]
; Eva's name and icon on her notifications, and the page that a press on one opens.
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\Eva.Workspace"; ValueType: string; ValueName: "DisplayName"; ValueData: "Eva"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\Eva.Workspace"; ValueType: string; ValueName: "IconUri"; ValueData: "{app}\eva.png"
Root: HKCU; Subkey: "Software\Classes\eva"; ValueType: string; ValueName: ""; ValueData: "URL:Eva"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\eva"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\eva\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\eva-tray.exe"" --page ""%1"""
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Eva"; ValueData: """{app}\eva-tray.exe"" --no-open"; Tasks: autostart

[Run]
Filename: "{app}\eva-tray.exe"; Description: "Open Eva"; Flags: postinstall nowait skipifsilent

[UninstallRun]
; A scheduled task from "eva setup" would look for a program that is gone.
Filename: "{app}\eva.exe"; Parameters: "setup remove --yes"; Flags: runhidden; RunOnceId: "RemoveTask"
Filename: "{app}\eva-tray.exe"; Parameters: "--stop-in ""{app}"""; Flags: runhidden; RunOnceId: "StopEva"

[UninstallDelete]
Type: files; Name: "{app}\*.previous"
Type: dirifempty; Name: "{app}"

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  RunSwitchKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run';

{ The copy of eva-tray in the installer ends the Eva that is about to be replaced. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Locked: String;
begin
  Result := '';
  if DirExists(ExpandConstant('{app}')) then
  begin
    if not FileExists(ExpandConstant('{tmp}\eva-tray.exe')) then
      ExtractTemporaryFile('eva-tray.exe');
    if not Exec(ExpandConstant('{tmp}\eva-tray.exe'), '--stop-in "' + ExpandConstant('{app}') + '"', '', SW_HIDE, ewWaitUntilTerminated, Code) then
      Result := 'Setup could not check for running copies of Eva. Close Eva and run Setup again.'
    else if Code <> 0 then
    begin
      case Code of
        10: Locked := 'eva.exe';
        11: Locked := 'wb.exe';
        12: Locked := 'eva-evals.exe';
        13: Locked := 'eva-d.exe';
        14: Locked := 'eva-tray.exe';
      end;
      if Locked <> '' then
        Result := 'Windows blocked replacement of ' + Locked + '. Finish any open Eva commands, quit Eva beside the clock and retry. If this continues, check write access to ' + ExpandConstant('{app}') + '.'
      else if Code = 2 then
        Result := 'Setup could not check running programs or save how to restart Eva. Check access to Windows PowerShell and the temporary folder.'
      else
        Result := 'Eva is still running. Quit Eva from her icon beside the clock, then try again.';
    end;
    if Result <> '' then
    begin
      Log(Result);
      if WizardSilent then
        SuppressibleMsgBox(Result, mbError, MB_OK, IDOK);
    end;
  end;
end;

procedure AddToTerminal;
var
  Path: String;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Path := '';
  if Pos(';' + Lowercase(ExpandConstant('{app}')) + ';', ';' + Lowercase(Path) + ';') > 0 then
    Exit;
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then
    Path := Path + ';';
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path + ExpandConstant('{app}'));
end;

procedure RemoveFromTerminal;
var
  Path, Own: String;
  At: Integer;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Exit;
  Own := ';' + ExpandConstant('{app}');
  Path := ';' + Path + ';';
  At := Pos(Lowercase(Own) + ';', Lowercase(Path));
  if At = 0 then
    Exit;
  Delete(Path, At, Length(Own));
  if Length(Path) > 2 then
    Path := Copy(Path, 2, Length(Path) - 2)
  else
    Path := '';
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
end;

{ eva-tray wrote down how the replaced Eva was started. }
procedure StartAgain;
var
  Words: TArrayOfString;
  Code: Integer;
begin
  if LoadStringsFromFile(ExpandConstant('{tmp}\eva-was-running.txt'), Words) then
    if GetArrayLength(Words) > 0 then
      Exec(ExpandConstant('{app}\eva-tray.exe'), Words[0], '', SW_SHOWNORMAL, ewNoWait, Code);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('terminal') then
      AddToTerminal;
    StartAgain;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data, Start: String;
begin
  if CurUninstallStep = usUninstall then
    RemoveFromTerminal;
  if CurUninstallStep <> usPostUninstall then
    Exit;
  if RegQueryStringValue(HKCU, RunKey, 'Eva', Start) then
    if Pos(Lowercase(ExpandConstant('{app}')) + '\', Lowercase(Start)) > 0 then
    begin
      RegDeleteValue(HKCU, RunKey, 'Eva');
      RegDeleteValue(HKCU, RunSwitchKey, 'Eva');
    end;
  Data := GetEnv('EVA_HOME');
  if Data = '' then
    Data := AddBackslash(GetEnv('USERPROFILE')) + '.eva-runtime';
  if DirExists(Data) and not UninstallSilent then
    MsgBox('Eva is removed. Your chats and settings are still in ' + Data + '. Delete that folder if you no longer need them.', mbInformation, MB_OK);
end;

; CoolRS Windows installer. Build with scripts\build-installer.ps1

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

#define MyAppName "CoolRS"
#define MyAppPublisher "CoolRS"
#define MyAppURL "https://github.com/long978/CoolRS"
#define MyAppExeName "coolrs.exe"

[Setup]
AppId={{8F3C2A91-6B47-4E1D-9C55-2A7D0E4B91C6}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=CoolRS-Setup-{#MyAppVersion}
SetupIconFile=coolrs.ico
UninstallDisplayIcon={app}\coolrs.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
CloseApplicationsFilter=coolrs.exe,deepcoor.exe
RestartApplications=no
MinVersion=10.0
UsePreviousAppDir=yes
DirExistsWarning=no
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription=CoolRS Setup
VersionInfoProductName={#MyAppName}

[Languages]
Name: "chinesesimp"; MessagesFile: "ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\dist\coolrs\coolrs.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\FFMPEG-NOTICE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\GPL-3.0.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\FFMPEG-BUILD.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\PAWNIO-NOTICE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\LGPL-2.1.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\GPL-2.0.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\coolrs\PawnIO_setup.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "coolrs.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\coolrs.ico"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\coolrs.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/IM coolrs.exe /F"; Flags: runhidden; RunOnceId: "KillCoolRS"
Filename: "{sys}\taskkill.exe"; Parameters: "/IM deepcoor.exe /F"; Flags: runhidden; RunOnceId: "KillDeepcoor"

[Code]
procedure StopCoolRS;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM coolrs.exe /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM deepcoor.exe /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopCoolRS;
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopCoolRS;
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'CoolRS');
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Deepcoor');
  end;
end;

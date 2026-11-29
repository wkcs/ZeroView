#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef RepoRoot
  #define RepoRoot "..\.."
#endif
#ifndef BinaryPath
  #define BinaryPath "..\..\target\release\zeroview.exe"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "ZeroView-" + AppVersion + "-windows-x86_64-inno-setup"
#endif
#ifndef ArchAllowed
  #define ArchAllowed "x64compatible"
#endif
#ifndef ArchInstall64
  #define ArchInstall64 "x64compatible"
#endif

[Setup]
AppId={{9B73F5E4-6D2D-4C89-A8C1-4287F1E93A51}
AppName=ZeroView
AppVersion={#AppVersion}
AppVerName=ZeroView {#AppVersion}
AppPublisher=ZeroView Contributors
AppPublisherURL=https://github.com/zeroview/ZeroView
DefaultDirName={autopf}\ZeroView
DefaultGroupName=ZeroView
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed={#ArchAllowed}
ArchitecturesInstallIn64BitMode={#ArchInstall64}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile={#RepoRoot}\assets\icons\zeroview.ico
UninstallDisplayIcon={app}\zeroview.exe
UninstallDisplayName=ZeroView
ChangesAssociations=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "associate_md"; Description: "Associate .md, .markdown, .mkd, .mdown files with ZeroView"; GroupDescription: "File Associations"
Name: "context_menu"; Description: "Add 'Open with ZeroView' to Windows Explorer context menu for files and folders"; GroupDescription: "Explorer Integration"
Name: "add_to_path"; Description: "Add ZeroView installation directory to user PATH"; GroupDescription: "System Integration"; Flags: unchecked

[Files]
Source: "{#BinaryPath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\assets\icons\zeroview.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "{#RepoRoot}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\ARCHITECTURE.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\ZeroView"; Filename: "{app}\zeroview.exe"; IconFilename: "{app}\zeroview.exe"
Name: "{group}\{cm:UninstallProgram,ZeroView}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\ZeroView"; Filename: "{app}\zeroview.exe"; IconFilename: "{app}\zeroview.exe"; Tasks: desktopicon

[Registry]
; ProgID definition
Root: HKA; Subkey: "Software\Classes\ZeroView.MarkdownFile"; ValueType: string; ValueName: ""; ValueData: "Markdown Document"; Flags: uninsdeletekey; Tasks: associate_md
Root: HKA; Subkey: "Software\Classes\ZeroView.MarkdownFile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\zeroview.exe"",0"; Tasks: associate_md
Root: HKA; Subkey: "Software\Classes\ZeroView.MarkdownFile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\zeroview.exe"" ""%1"""; Tasks: associate_md

; Extensions & OpenWithProgids
Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "ZeroView.MarkdownFile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate_md
Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "ZeroView.MarkdownFile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate_md
Root: HKA; Subkey: "Software\Classes\.mkd\OpenWithProgids"; ValueType: string; ValueName: "ZeroView.MarkdownFile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate_md
Root: HKA; Subkey: "Software\Classes\.mdown\OpenWithProgids"; ValueType: string; ValueName: "ZeroView.MarkdownFile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate_md

; Registered Applications (Default Apps integration)
Root: HKA; Subkey: "Software\ZeroView\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "ZeroView"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\ZeroView\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "ZeroView Markdown Editor & Reader"
Root: HKA; Subkey: "Software\ZeroView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".md"; ValueData: "ZeroView.MarkdownFile"
Root: HKA; Subkey: "Software\ZeroView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".markdown"; ValueData: "ZeroView.MarkdownFile"
Root: HKA; Subkey: "Software\ZeroView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mkd"; ValueData: "ZeroView.MarkdownFile"
Root: HKA; Subkey: "Software\ZeroView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mdown"; ValueData: "ZeroView.MarkdownFile"
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "ZeroView"; ValueData: "Software\ZeroView\Capabilities"; Flags: uninsdeletevalue

; Optional Explorer context menu
Root: HKA; Subkey: "Software\Classes\*\shell\ZeroView"; ValueType: string; ValueName: ""; ValueData: "Open with ZeroView"; Flags: uninsdeletekey; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\*\shell\ZeroView"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\zeroview.exe"",0"; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\*\shell\ZeroView\command"; ValueType: string; ValueName: ""; ValueData: """{app}\zeroview.exe"" ""%1"""; Tasks: context_menu

; Folder / folder background / drive right-click entries
Root: HKA; Subkey: "Software\Classes\Directory\shell\ZeroView"; ValueType: string; ValueName: ""; ValueData: "Open with ZeroView"; Flags: uninsdeletekey; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Directory\shell\ZeroView"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\zeroview.exe"",0"; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Directory\shell\ZeroView\command"; ValueType: string; ValueName: ""; ValueData: """{app}\zeroview.exe"" ""%1"""; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\ZeroView"; ValueType: string; ValueName: ""; ValueData: "Open with ZeroView"; Flags: uninsdeletekey; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\ZeroView"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\zeroview.exe"",0"; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\ZeroView\command"; ValueType: string; ValueName: ""; ValueData: """{app}\zeroview.exe"" ""%V"""; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Drive\shell\ZeroView"; ValueType: string; ValueName: ""; ValueData: "Open with ZeroView"; Flags: uninsdeletekey; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Drive\shell\ZeroView"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\zeroview.exe"",0"; Tasks: context_menu
Root: HKA; Subkey: "Software\Classes\Drive\shell\ZeroView\command"; ValueType: string; ValueName: ""; ValueData: """{app}\zeroview.exe"" ""%1"""; Tasks: context_menu

[Code]
procedure AddToUserPath(const Dir: string);
var
  OldPath: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OldPath) then
    OldPath := '';
  if Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(OldPath) + ';') > 0 then
    Exit;
  if OldPath <> '' then
    OldPath := OldPath + ';' + Dir
  else
    OldPath := Dir;
  RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OldPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('add_to_path') then
    AddToUserPath(ExpandConstant('{app}'));
end;

[Run]
Filename: "{app}\zeroview.exe"; Description: "{cm:LaunchProgram,ZeroView}"; Flags: nowait postinstall skipifsilent

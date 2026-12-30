; Makes an installer from a built program, with Inno Setup 6:
; ISCC /DVersion=0.1.0 script\package-windows.iss
;
; It is not signed, so Windows warns when someone opens a downloaded one.

#ifndef Version
  #error Say which version this is: /DVersion=0.1.0
#endif
#define Id "app.podsight.desktop"
#define Address "https://github.com/recoded-dev/podsight"

[Setup]
; Windows recognizes an earlier version by this, so it can never change.
AppId={#Id}
AppName=PodSight
AppVersion={#Version}
AppPublisher=PodSight
AppPublisherURL={#Address}
AppSupportURL={#Address}/issues
; For one user, so nobody needs an administrator.
PrivilegesRequired=lowest
DefaultDirName={autopf}\PodSight
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile=..\assets\PodSight.ico
UninstallDisplayIcon={app}\PodSight.ico
WizardStyle=modern
OutputDir=..\target\package
OutputBaseFilename=podsight-windows-x86_64-setup

[Files]
Source: "..\target\release\podsight.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\PodSight.ico"; DestDir: "{app}"
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"

[Icons]
; The program gives itself the same ID. That is how the taskbar knows that a
; window belongs to this.
Name: "{autoprograms}\PodSight"; Filename: "{app}\podsight.exe"; IconFilename: "{app}\PodSight.ico"; AppUserModelID: "{#Id}"

[Run]
Filename: "{app}\podsight.exe"; Description: "{cm:LaunchProgram,PodSight}"; Flags: nowait postinstall skipifsilent

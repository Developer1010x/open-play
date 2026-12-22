; Inno Setup 6 script for the OpenPlay Windows installer.
;
; UNTESTED. Never run on a clean Windows 11 by a person. See docs/packaging.md.
;
; Not meant to be run by hand: packaging/windows/build-installer.ps1 stages the
; files and passes the defines below. The staged tree mirrors GStreamer's own
; layout (bin\, lib\gstreamer-1.0\, libexec\gstreamer-1.0\) on purpose, because
; GStreamer on Windows finds its plugins relative to its own DLL, so no
; launcher and no environment variables are needed.
;
;   /DAppVersion=0.1.0  /DStageDir=...  /DOutDir=...  /DOutputBase=...

#ifndef AppVersion
  #error AppVersion is not defined; run build-installer.ps1
#endif
#ifndef StageDir
  #error StageDir is not defined; run build-installer.ps1
#endif
#ifndef OutDir
  #define OutDir "."
#endif
#ifndef OutputBase
  #define OutputBase "OpenPlay-" + AppVersion + "-windows-x64-setup"
#endif

[Setup]
; A fixed AppId lets a newer installer upgrade in place. Never change it.
AppId={{B6C1E3A4-5D2F-4B7A-9E58-0F4D7A1C2E93}
AppName=OpenPlay
AppVersion={#AppVersion}
AppPublisher=OpenPlay contributors
AppPublisherURL=https://github.com/Developer1010x/open-play
AppSupportURL=https://github.com/Developer1010x/open-play/issues
DefaultDirName={autopf}\OpenPlay
DefaultGroupName=OpenPlay
DisableProgramGroupPage=yes
LicenseFile={#StageDir}\LICENSE.txt
OutputDir={#OutDir}
OutputBaseFilename={#OutputBase}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Admin by default (Program Files, firewall rule); the user can choose
; "only for me" in the dialog, which skips the firewall rule.
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
Compression=lzma2/normal
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=OpenPlay
UninstallDisplayIcon={app}\bin\openplay.exe
; Unsigned on purpose (see docs/packaging.md): no SignTool line.

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut for OpenPlay"; Flags: unchecked
Name: "firewall"; Description: "Allow OpenPlay through Windows Firewall on private networks (needed to receive)"; Check: IsAdminInstallMode

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{group}\OpenPlay"; Filename: "{app}\bin\openplay.exe"; WorkingDir: "{app}\bin"
Name: "{group}\OpenPlay Receiver"; Filename: "{app}\bin\openplay-receiver.exe"; WorkingDir: "{app}\bin"
Name: "{group}\Uninstall OpenPlay"; Filename: "{uninstallexe}"
Name: "{autodesktop}\OpenPlay"; Filename: "{app}\bin\openplay.exe"; WorkingDir: "{app}\bin"; Tasks: desktopicon

[Run]
; Program-based rules (any port) on the Private profile only, so port 7290 and
; mDNS work at home without opening anything on public Wi-Fi.
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""OpenPlay"" dir=in action=allow program=""{app}\bin\openplay.exe"" enable=yes profile=private"; Flags: runhidden; Tasks: firewall
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""OpenPlay Receiver"" dir=in action=allow program=""{app}\bin\openplay-receiver.exe"" enable=yes profile=private"; Flags: runhidden; Tasks: firewall
Filename: "{app}\bin\openplay.exe"; Description: "Start OpenPlay"; Flags: nowait postinstall skipifsilent unchecked

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""OpenPlay"""; Flags: runhidden; RunOnceId: "FwOpenPlay"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""OpenPlay Receiver"""; Flags: runhidden; RunOnceId: "FwOpenPlayReceiver"

; RustySend for Windows - standalone installer (Inno Setup 6)
#define AppName "RustySend"
#define AppVersion "1.0.0"
#define AppExe "RustySend.exe"

[Setup]
AppId={{6C3A9B5E-2F7D-4C8A-9E1B-5D2F7A8C4B61}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=ra_rear
AppPublisherURL=https://github.com/ra-rear
AppSupportURL=https://github.com/ra-rear/RustySend
AppUpdatesURL=https://github.com/ra-rear/RustySend
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=RustySend-Setup-{#AppVersion}
SetupIconFile=..\assets\rustysend.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=commandline dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} installer

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "firewall"; Description: "Allow RustySend through Windows Firewall (recommended)"; GroupDescription: "Network access:"

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\WebView2Loader.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\rustysend.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{group}\Uninstall {#AppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"

[Run]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""RustySend (TCP)"" dir=in action=allow program=""{app}\{#AppExe}"" protocol=tcp"; Flags: runhidden; Tasks: firewall; StatusMsg: "Adding firewall rule (TCP)..."
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""RustySend (UDP)"" dir=in action=allow program=""{app}\{#AppExe}"" protocol=udp"; Flags: runhidden; Tasks: firewall; StatusMsg: "Adding firewall rule (UDP)..."
Filename: "{app}\{#AppExe}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""RustySend (TCP)"""; Flags: runhidden; RunOnceId: "DelFwTcp"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""RustySend (UDP)"""; Flags: runhidden; RunOnceId: "DelFwUdp"

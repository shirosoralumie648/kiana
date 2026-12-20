; Per-user install. No shared product identifiers or file associations.
[Setup]
AppId={{74FF1803-51D6-4AE2-80ED-AE51A2C07A84}
AppName=Kiana IDE
AppVersion={#Version}
AppPublisher=Kiana contributors
DefaultDirName={localappdata}\Programs\Kiana IDE
DefaultGroupName=Kiana IDE
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\Kiana IDE.exe
SetupIconFile={#Stage}\Kiana.ico
Compression=lzma2/fast
SolidCompression=yes
WizardStyle=modern
CloseApplications=no

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Kiana IDE"; Filename: "{app}\Kiana IDE.exe"; IconFilename: "{app}\Kiana.ico"; AppUserModelID: "Kiana.IDE"

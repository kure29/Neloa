#define Bundle "..\build\windows\x64\runner\Release"

[Setup]
AppId=com.kure29.neloa.flutter
AppName=Neloa
AppVersion={#GetEnv("VERSION")}
AppPublisher=Neloa
DefaultDirName={localappdata}\Programs\Neloa Flutter
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\build\installers
OutputBaseFilename={#GetEnv("PACKAGE")}_x64-setup
SetupIconFile=..\windows\runner\resources\app_icon.ico
UninstallDisplayIcon={app}\neloa.exe
Compression=lzma2
SolidCompression=yes
DisableProgramGroupPage=yes

[Files]
Source: "{#Bundle}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\Neloa Flutter"; Filename: "{app}\neloa.exe"

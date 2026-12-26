; Ritmia - instalador Windows (Inno Setup 6)
; ---------------------------------------------------------------------------
; Instalacion por usuario, SIN administrador: PrivilegesRequired=lowest e
; instala en {localappdata}\Programs\Ritmia. Actualiza encima de la version
; anterior (mismo AppId) sin tocar los datos de usuario, que viven fuera de
; {app} (la app guarda su config en %APPDATA%\Ritmia o similar; el
; desinstalador tampoco los borra).
;
; Auto-actualizacion: la app descarga este setup de la release de GitHub,
; verifica su SHA-256 contra checksums.txt y lo ejecuta con
;   /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
; CloseApplications/RestartManager cierran Ritmia si esta abierta para poder
; reemplazar el .exe; no se relanza sola tras actualizar en silencio (la app
; que lanzo el setup decide si reiniciarse).
;
; Parametros (ISCC /D...): el CI pasa rutas absolutas.
;   MyAppVersion   version a mostrar (defecto 1.0.0)
;   MyBinaryPath   ruta a Ritmia.exe ya compilado
;   MyIconPath     ruta a icon.ico generado por scripts/generar-iconos.py
;                  (si no existe, el setup sale sin icono: fallback)
;   MyOutputDir    carpeta del setup resultante
; Ejemplo CI:
;   ISCC /DMyAppVersion=1.0.0 /DMyBinaryPath=C:\...\staging\Ritmia.exe ^
;        /DMyIconPath=C:\...\packaging\generated\icon.ico ^
;        /DMyOutputDir=C:\...\dist packaging\windows\ritmia.iss

#ifndef MyAppVersion
  #define MyAppVersion "1.0.0"
#endif
#ifndef MyBinaryPath
  #define MyBinaryPath "..\..\target\x86_64-pc-windows-msvc\release\Ritmia.exe"
#endif
#ifndef MyIconPath
  #define MyIconPath "..\generated\icon.ico"
#endif
#ifndef MyOutputDir
  #define MyOutputDir "..\..\dist"
#endif

#define MyAppName "Ritmia"
#define MyAppPublisher "SoyHckrcitoo"
#define MyAppURL "https://github.com/SoyHckrcitoo/Ritmia"
#define MyAppExeName "Ritmia.exe"

[Setup]
; AppId FIJO para siempre: es lo que hace que una version nueva actualice
; encima de la anterior en vez de instalarse como otra app. No cambiarlo.
AppId={{844A2C13-D514-4D63-AFF4-623092BA8A81}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
VersionInfoVersion={#MyAppVersion}
VersionInfoProductName={#MyAppName}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription=Instalador de Ritmia
; Por usuario, sin administrador.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
; Solo x64.
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Salida: nombre exacto del contrato de assets de la release.
OutputDir={#MyOutputDir}
OutputBaseFilename=Ritmia-Setup-Windows-x64
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
#if FileExists(MyIconPath)
SetupIconFile={#MyIconPath}
UninstallDisplayIcon={app}\icon.ico
#else
UninstallDisplayIcon={app}\{#MyAppExeName}
#endif
UninstallDisplayName={#MyAppName}
; Cerrar la app si esta abierta (actualizacion encima / auto-update).
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=no
; Nada de reiniciar Windows tras instalar/actualizar.
AlwaysRestart=no

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#MyBinaryPath}"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
#if FileExists(MyIconPath)
Source: "{#MyIconPath}"; DestDir: "{app}"; DestName: "icon.ico"; Flags: ignoreversion
#endif

[Icons]
#if FileExists(MyIconPath)
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\icon.ico"; WorkingDir: "{app}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\icon.ico"; WorkingDir: "{app}"; Tasks: desktopicon
#else
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon
#endif

[Run]
; Solo en instalacion interactiva: en /VERYSILENT no se ofrece ni se lanza
; (la auto-actualizacion relanza la app por su cuenta si quiere).
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Solo restos del propio instalador dentro de {app}. Los datos de usuario
; (config/progreso fuera de {app}) NO se borran a proposito.
Type: files; Name: "{app}\icon.ico"

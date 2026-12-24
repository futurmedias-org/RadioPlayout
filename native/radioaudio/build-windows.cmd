@echo off
rem Reconstruit radioaudio.dll (win-x64) avec MSVC et la depose dans
rem src\Client\Radio.Client.NativeAudio\runtimes\win-x64\native\ (binaire commite, voir README.md).
rem Demande les outils C++ de Visual Studio (2022 ou plus recent), trouves par vswhere.
rem CRT liee statiquement (/MT) : aucun redistribuable Visual C++ a installer sur le poste.
rem Construction reproductible (/Brepro) : meme source, meme binaire.
setlocal EnableExtensions

set "HERE=%~dp0"
set "OUT=%HERE%..\..\src\Client\Radio.Client.NativeAudio\runtimes\win-x64\native"
set "OBJ=%TEMP%\radioaudio-build-win-x64"
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"

if not exist "%VSWHERE%" (
  echo vswhere.exe introuvable : installer Visual Studio avec les outils C++.
  exit /b 1
)
set "VSDIR="
for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSDIR=%%i"
if not defined VSDIR (
  echo Outils C++ x64 de Visual Studio introuvables.
  exit /b 1
)

rem vcvars64 cherche lui-meme vswhere dans le PATH.
set "PATH=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer;%PATH%"
call "%VSDIR%\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1

if not exist "%OBJ%" mkdir "%OBJ%"
if not exist "%OUT%" mkdir "%OUT%"

cl /nologo /c /O2 /W3 /MT /Brepro /DNDEBUG /utf-8 /Fo"%OBJ%\radioaudio.obj" "%HERE%radioaudio.c"
if errorlevel 1 exit /b 1
link /nologo /DLL /Brepro /OPT:REF /OPT:ICF /OUT:"%OUT%\radioaudio.dll" /IMPLIB:"%OBJ%\radioaudio.lib" "%OBJ%\radioaudio.obj"
if errorlevel 1 exit /b 1

echo radioaudio.dll : %OUT%
endlocal

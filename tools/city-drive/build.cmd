@echo off
setlocal
if "%~2"=="" (echo Usage: build.cmd path-to-ViceHook-SDK output-directory & exit /b 2)
if not exist "%~2" mkdir "%~2"
pushd "%~2" || exit /b 1
lib /nologo /machine:x64 /def:"%~f1\ViceHook.def" /out:ViceHook.lib || exit /b 1
cl /nologo /std:c++17 /EHsc /O2 /MD /LD /I"%~f1\inc" "%~dp0city_drive.cpp" ViceHook.lib /link /OUT:VodkaCityDrive.asi
exit /b %errorlevel%

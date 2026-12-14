@echo off
setlocal DisableDelayedExpansion
rem Run with the bottle's cmd.exe. The manager owns the prefix and graphics DLLs.
if not "%~2"=="" goto usage
if /i "%~1"=="prepare" goto setup
if /i "%~1"=="play" goto setup
:usage
echo Usage: bottles.bat prepare ^| play
exit /b 2

:setup
set "ROOT=%~dp0.."
if not exist "%ROOT%\vodka.exe" goto incomplete
if not exist "%ROOT%\shader-replace\*.dxil" goto incomplete
if not defined LARP_GAME_EXE set "LARP_GAME_EXE=C:\game\game_scarlett_master.exe"
if not exist "%LARP_GAME_EXE%" goto missing
if not defined LOCALAPPDATA goto nodata
if not defined LARP_DATA_DIR set "LARP_DATA_DIR=%LOCALAPPDATA%\larp\data"
if not defined LARP_CACHE_DIR set "LARP_CACHE_DIR=%LOCALAPPDATA%\larp\cache"
if not exist "%LARP_DATA_DIR%" mkdir "%LARP_DATA_DIR%"
if not exist "%LARP_CACHE_DIR%" mkdir "%LARP_CACHE_DIR%"
if not exist "%LARP_CACHE_DIR%\." goto nodata
cd /d "%LARP_DATA_DIR%" || goto nodata
set "LARP_SHADER_REPLACE=%ROOT%\shader-replace"
if not defined VKD3D_CONFIG set "VKD3D_CONFIG=pipeline_library_app_cache"
if /i "%~1"=="prepare" goto prepare
"%ROOT%\vodka.exe" run "%LARP_GAME_EXE%" --execute --console series-s
exit /b %errorlevel%

:prepare
rem Append a dot so the final path separator cannot escape the closing quote.
for %%F in ("%LARP_GAME_EXE%") do set "GAME_DIR=%%~dpF."
"%ROOT%\vodka.exe" prepare-shaders "%GAME_DIR%" --prepare-mode full
exit /b %errorlevel%

:incomplete
echo Extract the complete Linux package with vodka.exe and shader-replace.
exit /b 1
:missing
echo Set LARP_GAME_EXE to the full Windows path of the game executable.
exit /b 1
:nodata
echo Check LOCALAPPDATA and the data and cache directories in this bottle.
exit /b 1

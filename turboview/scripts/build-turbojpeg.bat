@echo off
setlocal
rem Build libjpeg-turbo (turbojpeg-static.lib) with SIMD for TurboView.
rem Requires: Visual Studio Build Tools (C++ workload), CMake, Ninja, NASM, Rust.
rem Run from any directory; paths are resolved relative to this script.

for %%I in ("%~dp0..\..") do set "REPO=%%~fI"
if not exist "%REPO%\CMakeLists.txt" (
  echo [ERROR] libjpeg-turbo checkout not found at "%REPO%"
  exit /b 1
)

rem If cl.exe is already available (run from a Developer Command Prompt),
rem use the current environment; otherwise initialize it via vswhere + vcvars64.
where cl >nul 2>nul
if not errorlevel 1 goto check_tools

set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" (
  echo [ERROR] vswhere.exe not found. Install Visual Studio Build Tools with the "Desktop development with C++" workload.
  exit /b 1
)
set "VSPATH="
for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSPATH=%%i"
if not defined VSPATH (
  echo [ERROR] No Visual Studio installation with the MSVC x64 build tools was found.
  exit /b 1
)
call "%VSPATH%\VC\Auxiliary\Build\vcvars64.bat"
if errorlevel 1 (
  echo [ERROR] Failed to initialize the MSVC environment from "%VSPATH%".
  exit /b 1
)

:check_tools
where cmake >nul 2>nul
if errorlevel 1 (
  echo [ERROR] cmake not found in PATH. Install CMake or run from an environment that provides it.
  exit /b 1
)
where ninja >nul 2>nul
if errorlevel 1 (
  echo [ERROR] ninja not found in PATH. Install Ninja (Visual Studio's CMake component also ships it).
  exit /b 1
)
rem Use the vendored NASM when present so CI and fresh checkouts do not need a
rem global NASM installation; an installed NASM still works as fallback.
set "VENDORED_NASM=%REPO%\turboview\third-party\nasm\nasm-2.16.03"
if exist "%VENDORED_NASM%\nasm.exe" set "PATH=%VENDORED_NASM%;%PATH%"
where nasm >nul 2>nul
if errorlevel 1 (
  echo [ERROR] nasm not found in PATH. Install NASM (e.g. winget install NASM.NASM) or keep the vendored copy at "%VENDORED_NASM%".
  exit /b 1
)

cd /d "%REPO%"
cmake -G Ninja -S . -B build-turbo -DCMAKE_BUILD_TYPE=Release -DWITH_SIMD=ON -DWITH_TURBOJPEG=ON -DENABLE_SHARED=OFF -DENABLE_STATIC=ON -DWITH_CRT_DLL=OFF -DWITH_JAVA=OFF -DWITH_FUZZ=OFF -DWITH_TOOLS=OFF -DWITH_TESTS=OFF
if errorlevel 1 goto failed
cmake --build build-turbo --config Release --target turbojpeg-static -- -j4
if errorlevel 1 goto failed
echo TURBOJPEG_BUILD_OK
exit /b 0

:failed
echo TURBOJPEG_BUILD_FAILED
exit /b 1
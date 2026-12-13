@echo off
rem Cross-build the Windows ARM64 host from an x64 Windows machine.
rem Requires the MSVC ARM64 component, the aarch64 Rust target, LLVM clang and Bun.
setlocal
set "VSDEVCMD=C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat"
set "VSWHERE=C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
  for /f "usebackq delims=" %%I in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.ARM64 -property installationPath`) do (
    set "VSDEVCMD=%%I\Common7\Tools\VsDevCmd.bat"
  )
)
if not exist "%VSDEVCMD%" (
  echo VsDevCmd.bat with the MSVC ARM64 component not found 1>&2
  exit /b 1
)
call "%VSDEVCMD%" -arch=arm64 -host_arch=x64 >NUL
if errorlevel 1 exit /b 1
if exist "C:\Program Files\LLVM\bin\clang.exe" set "PATH=C:\Program Files\LLVM\bin;%PATH%"
if exist "%USERPROFILE%\.bun\bin\bun.exe" set "GPUIJS_BUN=%USERPROFILE%\.bun\bin\bun.exe"
cargo build --release --target aarch64-pc-windows-msvc

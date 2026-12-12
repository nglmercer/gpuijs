# Run from a native x64 PowerShell after cargo build --release. For ARM64, pass
# -Arch arm64 after `cargo build --release --target aarch64-pc-windows-msvc`.
# Stage and inspect the tarballs without publishing. x64 also installs them outside
# the checkout so the CLI must find the optional host through package resolution;
# ARM64 runtime validation requires Windows ARM64 hardware or a suitable runner.
param(
  [ValidateSet('x64', 'arm64')]
  [string]$Arch = 'x64'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Push-Location $root
try {
  if ($env:GPUIJS_HOST) { throw 'Unset GPUIJS_HOST to test package resolution' }
  if ((bun -e 'console.log(process.platform.concat(String.fromCharCode(45),process.arch))') -ne 'win32-x64') {
    throw 'Run the package check with Windows x64 Bun'
  }
  $stage = Join-Path $root 'target/windows-pack'
  New-Item -ItemType Directory -Force $stage | Out-Null
  $hostDir = "npm/win32-$Arch"
  $hostExe = if ($Arch -eq 'arm64') {
    'target/aarch64-pc-windows-msvc/release/gpuijs.exe'
  } else {
    'target/release/gpuijs.exe'
  }
  if (!(Test-Path $hostExe)) { throw "Build the Windows $Arch host first: missing $hostExe" }
  Copy-Item $hostExe $hostDir
  $core = Get-Content js/package.json -Raw | ConvertFrom-Json
  $binary = Get-Content "$hostDir/package.json" -Raw | ConvertFrom-Json
  $packageName = "@gpuijs/win32-$Arch"
  if ($core.optionalDependencies.$packageName -ne $binary.version) {
    throw 'Update the Windows package version and core optional dependency together'
  }
  function Pack-GpuijsPackage($dir, $required) {
    Copy-Item LICENSE $dir
    $packed = npm pack "./$dir" --json --pack-destination $stage | ConvertFrom-Json
    if ($LASTEXITCODE -or $required -notin $packed.files.path) {
      throw "Failed to pack $dir with $required"
    }
    return (Join-Path $stage $packed.filename)
  }
  function Assert-PeMachine($path, $machine, $label) {
    $bytes = [IO.File]::ReadAllBytes($path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3c)
    $actual = [BitConverter]::ToUInt16($bytes, $pe + 4)
    if ($actual -ne $machine) {
      throw "$label has PE machine 0x$($actual.ToString('x4')), expected 0x$($machine.ToString('x4'))"
    }
  }
  $binaryFile = Pack-GpuijsPackage $hostDir 'gpuijs.exe'
  $coreFile = Pack-GpuijsPackage 'js' 'bin/gpuijs.js'
  Assert-PeMachine (Join-Path $hostDir 'gpuijs.exe') ($(if ($Arch -eq 'arm64') { 0xaa64 } else { 0x8664 })) "$hostExe"

  if ($Arch -eq 'arm64') {
    Write-Host "ARM64 host package ready at $binaryFile"
    Write-Host 'ARM64 portable-app/runtime validation requires Windows ARM64 hardware or a suitable runner.'
    return
  }

  $app = Join-Path ([IO.Path]::GetTempPath()) "gpuijs smoke $([Guid]::NewGuid())"
  New-Item -ItemType Directory -Force $app | Out-Null
  Copy-Item scripts/windows-smoke/package.json $app
  Copy-Item -Recurse scripts/windows-smoke/src $app
  Copy-Item -Recurse scripts/windows-smoke/public $app
  Set-Location $app
  $manifest = Get-Content package.json -Raw | ConvertFrom-Json
  $manifest.dependencies | Add-Member -Force -NotePropertyName '@gpuijs/core' -NotePropertyValue ("file:" + $coreFile.Replace('\','/'))
  $manifest | Add-Member -NotePropertyName overrides -NotePropertyValue @{ '@gpuijs/win32-x64' = ("file:" + $binaryFile.Replace('\','/')) }
  [IO.File]::WriteAllText((Join-Path $PWD 'package.json'), ($manifest | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
  bun install
  if ($LASTEXITCODE) { throw 'Smoke app install failed' }
  bun node_modules/@gpuijs/core/bin/gpuijs.js build .
  if ($LASTEXITCODE) { throw 'Portable app build failed' }
  $portable = '.gpuijs/gpuijs-windows-smoke-windows-x64'
  if (!(Test-Path "$portable/Resources/app.exe") -or
      (Get-FileHash "$portable/bin/gpuijs-windows-smoke.exe").Hash -ne (Get-FileHash "$root/target/release/gpuijs.exe").Hash) {
    throw 'Packaged host or sidecar missing or incorrect'
  }
  Write-Host "Smoke app ready at $app"
} finally {
  Pop-Location
}

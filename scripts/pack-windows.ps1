# Run from a native x64 PowerShell after cargo build --release.
# Stage and inspect both tarballs without publishing. Install them outside the
# checkout so the CLI must find the optional host through package resolution.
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
  $hostDir = 'npm/win32-x64'
  Copy-Item 'target/release/gpuijs.exe' $hostDir
  $core = Get-Content js/package.json -Raw | ConvertFrom-Json
  $binary = Get-Content "$hostDir/package.json" -Raw | ConvertFrom-Json
  if ($core.optionalDependencies.'@gpuijs/win32-x64' -ne $binary.version) {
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
  $binaryFile = Pack-GpuijsPackage $hostDir 'gpuijs.exe'
  $coreFile = Pack-GpuijsPackage 'js' 'bin/gpuijs.js'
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

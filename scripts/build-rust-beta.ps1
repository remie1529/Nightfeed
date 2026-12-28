# Builds Nightfeed (Native Rust Beta) release exe, NSIS installer, and beta.yml for electron-updater.
param(
  [string]$Version = "3.0.0-beta.1"
)

$ErrorActionPreference = "Stop"
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

$repoRoot = Split-Path -Parent $PSScriptRoot
$rustDir  = Join-Path $repoRoot "nightfeed-rs"
$relDir   = Join-Path $repoRoot "release"
New-Item -ItemType Directory -Force -Path $relDir | Out-Null

Write-Host "[1/3] Building Nightfeed Rust release binary..."
Push-Location $rustDir
try {
  cargo build --release
  if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
} finally {
  Pop-Location
}

$exePath = Join-Path $rustDir "target\release\Nightfeed.exe"
if (!(Test-Path $exePath)) { throw "Missing $exePath" }

# Locate makensis.exe (PATH or electron-builder cache)
$makensis = (Get-Command makensis.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1)
if (-not $makensis) {
  $makensis = Get-ChildItem -Path "$env:LOCALAPPDATA\electron-builder\Cache\nsis" -Recurse -Filter "makensis.exe" -ErrorAction SilentlyContinue |
    Select-Object -ExpandProperty FullName -First 1
}
if (-not $makensis) { throw "makensis.exe not found. Run 'npm run dist' once or install NSIS." }

$nsiPath  = Join-Path $rustDir "installer\nightfeed-beta.nsi"
$iconPath = Join-Path $repoRoot "build\icon.ico"
$outName  = "Nightfeed-Setup-$Version.exe"
$outFile  = Join-Path $relDir $outName

Write-Host "[2/3] Packaging NSIS installer ($outName) using $makensis..."
& $makensis "/DVERSION=$Version" "/DEXE_PATH=$exePath" "/DICON_PATH=$iconPath" "/DOUT_FILE=$outFile" $nsiPath
if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
if (!(Test-Path $outFile)) { throw "Missing $outFile" }

Write-Host "[3/3] Generating release/beta.yml..."
$sha512Bytes = [System.Security.Cryptography.SHA512]::Create().ComputeHash([System.IO.File]::ReadAllBytes($outFile))
$sha512B64   = [System.Convert]::ToBase64String($sha512Bytes)
$size        = (Get-Item $outFile).Length
$releaseDate = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ss.fffZ")

$betaYml = @"
version: $Version
files:
  - url: $outName
    sha512: $sha512B64
    size: $size
path: $outName
sha512: $sha512B64
releaseDate: '$releaseDate'
"@

$betaYmlPath = Join-Path $relDir "beta.yml"
[System.IO.File]::WriteAllText($betaYmlPath, $betaYml, (New-Object System.Text.UTF8Encoding($false)))

Write-Host "Done!"
Write-Host "  Installer : $outFile ($size bytes)"
Write-Host "  Manifest  : $betaYmlPath"
Write-Host "  SHA-512   : $sha512B64"

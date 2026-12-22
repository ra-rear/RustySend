param([switch]$NoInstaller)
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

# GCC from WinLibs is needed by ring when building with the GNU toolchain.
$winlibs = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Filter "BrechtSanders.WinLibs*" -Directory -ErrorAction SilentlyContinue | Select-Object -First 1
if ($winlibs) {
    $gcc = Get-ChildItem $winlibs.FullName -Recurse -Filter "gcc.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($gcc) { $env:Path = "$($gcc.DirectoryName);$env:Path" }
}

Push-Location $root
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    Copy-Item "assets\WebView2Loader.dll" "target\release\" -Force

    if (-not $NoInstaller) {
        $iscc = @(
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
            "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
        ) | Where-Object { Test-Path $_ } | Select-Object -First 1
        if (-not $iscc) { throw "Inno Setup 6 (ISCC.exe) not found. Install it or pass -NoInstaller." }
        & $iscc "installer\RustySend.iss"
        if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed" }
        Write-Host "Installer written to dist\RustySend-Setup-1.0.0.exe"
    }
} finally {
    Pop-Location
}

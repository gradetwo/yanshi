# Yanshi one-line installer for Windows (x86_64-pc-windows-msvc)
#
# Usage:
#   irm https://raw.githubusercontent.com/gradetwo/yanshi/main/scripts/install.ps1 | iex
#
# Environment variables:
#   YANSHI_VERSION  Version tag to install (default: latest)
#   YANSHI_PREFIX   Install root (default: $env:LOCALAPPDATA\yanshi)
#   YANSHI_REPO     GitHub repo owner/name (default: gradetwo/yanshi)
#   YANSHI_DRY_RUN  Set to "1" to preview actions without downloading or writing

$ErrorActionPreference = "Stop"

$Repo = if ($env:YANSHI_REPO) { $env:YANSHI_REPO } else { "gradetwo/yanshi" }
$Version = if ($env:YANSHI_VERSION) { $env:YANSHI_VERSION } else { "latest" }
$Prefix = if ($env:YANSHI_PREFIX) { $env:YANSHI_PREFIX } else { Join-Path $env:LOCALAPPDATA "yanshi" }
$DryRun = ($env:YANSHI_DRY_RUN -eq "1")
$Target = "x86_64-pc-windows-msvc"

if ($Repo -notmatch '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$') {
    throw "Invalid YANSHI_REPO (expected owner/name): $Repo"
}

Write-Host "-> Checking release $Version on $Repo..."
if ($Version -eq "latest") {
    $Releases = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases?per_page=20" -Headers @{ "User-Agent" = "yanshi-installer" }
    $Release = $Releases | Where-Object { (-not $_.prerelease) -and (-not $_.draft) -and ($_.tag_name -like "v*") } | Select-Object -First 1
    if (-not $Release) {
        $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ "User-Agent" = "yanshi-installer" }
    }
} else {
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$Version" -Headers @{ "User-Agent" = "yanshi-installer" }
}
$PkgAsset = $Release.assets | Where-Object { $_.name -like "*-$Target.tar.gz" -or $_.name -like "*-$Target.zip" } | Select-Object -First 1
$SumsAsset = $Release.assets | Where-Object { $_.name -eq "SHA256SUMS" } | Select-Object -First 1

if (-not $PkgAsset -or -not $SumsAsset) {
    throw "No prebuilt archive found for $Target in release $($Release.tag_name)."
}

$Tag = $Release.tag_name
$BinDir = Join-Path $Prefix "bin"
$ShareDir = Join-Path $Prefix "share\yanshi\$Tag"

if ($DryRun) {
    Write-Host "[DRY RUN] Would download: $($PkgAsset.browser_download_url)"
    Write-Host "[DRY RUN] Would verify against: $($SumsAsset.browser_download_url)"
    Write-Host "[DRY RUN] Would unpack into: $ShareDir"
    Write-Host "[DRY RUN] Would install binaries into: $BinDir"
    return
}

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("yanshi-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TmpDir | Out-Null

try {
    $PkgPath = Join-Path $TmpDir $PkgAsset.name
    $SumsPath = Join-Path $TmpDir "SHA256SUMS"

    Write-Host "-> Downloading $($PkgAsset.name)..."
    Invoke-WebRequest -Uri $PkgAsset.browser_download_url -OutFile $PkgPath
    Invoke-WebRequest -Uri $SumsAsset.browser_download_url -OutFile $SumsPath

    $ExpectedLine = Get-Content $SumsPath | Where-Object { $_ -match [regex]::Escape($PkgAsset.name) } | Select-Object -First 1
    if (-not $ExpectedLine) {
        throw "SHA256SUMS does not contain an entry for $($PkgAsset.name)"
    }
    $ExpectedHash = ($ExpectedLine.Trim() -split '\s+')[0].ToLowerInvariant()
    $ActualHash = (Get-FileHash -Path $PkgPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($ActualHash -ne $ExpectedHash) {
        throw "SHA256 mismatch! expected=$ExpectedHash actual=$ActualHash"
    }
    Write-Host "-> SHA256 verified ($ActualHash)"

    $ExtractDir = Join-Path $TmpDir "extract"
    New-Item -ItemType Directory -Path $ExtractDir | Out-Null
    if ($PkgPath.EndsWith(".zip")) {
        Expand-Archive -Path $PkgPath -DestinationPath $ExtractDir -Force
    } else {
        tar -xzf $PkgPath -C $ExtractDir
    }

    $InnerRoot = Get-ChildItem -Path $ExtractDir -Directory | Select-Object -First 1
    $SourceRoot = if ($InnerRoot) { $InnerRoot.FullName } else { $ExtractDir }

    New-Item -ItemType Directory -Path $Prefix -Force | Out-Null
    Copy-Item -Path (Join-Path $SourceRoot "*") -Destination $Prefix -Recurse -Force

    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if ($UserPath -notlike "*$BinDir*") {
        $NewPath = if ($UserPath) { "$UserPath;$BinDir" } else { $BinDir }
        [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
        Write-Host "-> Added $BinDir to User PATH (restart terminal to pick up)."
    }

    Write-Host "Installed Yanshi $Tag to $Prefix"
    Write-Host "  yanshi-serve --root `"$HOME\paint`" --doc mydoc --bind 127.0.0.1:8080"
    Write-Host "  yanshi-mcp   --root `"$HOME\paint`" --doc mydoc"
} finally {
    Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
}

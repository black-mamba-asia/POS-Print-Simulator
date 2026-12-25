<#
.SYNOPSIS
    Builds POS Print Simulator and packs it as an .msix for the Microsoft Store.

.DESCRIPTION
    Run this on Windows, with Rust and the Windows SDK installed (the SDK
    brings makeappx.exe and signtool.exe; "App Development" in the Visual
    Studio installer, or the standalone Windows SDK, installs them).

    IdentityName and Publisher have to match what Partner Center shows under
    Product > Product identity, character for character:

        Package/Identity/Name        ->  -IdentityName
        Package/Identity/Publisher   ->  -Publisher    (looks like CN=XXXXXXXX-...)

    The package uploaded to the Store is left unsigned: Partner Center signs
    it. -SelfSign makes a throw-away certificate and signs a copy so the
    package can be installed on this machine for testing; such a package can
    not be uploaded.

.EXAMPLE
    .\make-msix.ps1 -IdentityName 12345BlackMambaAsia.POSPrintSimulator `
                    -Publisher "CN=8A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9"

.EXAMPLE
    .\make-msix.ps1 -IdentityName Test.POSPrintSimulator -Publisher "CN=Test" -SelfSign
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$IdentityName,
    [Parameter(Mandatory = $true)][string]$Publisher,
    [string]$PublisherDisplayName = 'Black Mamba Asia',
    [ValidateSet('x64', 'arm64')][string]$Architecture = 'x64',
    [string]$OutDir,
    [switch]$SelfSign
)

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Resolve-Path (Join-Path $here '..\..')
if (-not $OutDir) { $OutDir = Join-Path $root 'dist' }

$target = if ($Architecture -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }

# Version: from the workspace manifest, as the four parts the Store wants.
# The Store reserves the last part, so it stays 0.
$cargo = Get-Content (Join-Path $root 'Cargo.toml') -Raw
# -match, not -notmatch: only -match is documented to fill $Matches.
if (-not ($cargo -match '(?m)^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"')) {
    throw 'cannot read the version from Cargo.toml'
}
$version = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"
Write-Host "POS Print Simulator $version ($Architecture)" -ForegroundColor Cyan

# makeappx.exe, newest Windows SDK first.
$makeappx = Get-ChildItem -Path "${env:ProgramFiles(x86)}\Windows Kits\10\bin", "${env:ProgramFiles}\Windows Kits\10\bin" `
    -Filter 'makeappx.exe' -Recurse -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match '\\x64\\' } |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $makeappx) { throw 'makeappx.exe not found: install the Windows SDK' }

Push-Location $root
try {
    cargo build --release --target $target -p posprint-sim
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
} finally {
    Pop-Location
}

# Lay the package out: the exe, the tiles and the filled-in manifest.
$stage = Join-Path $OutDir "msix-$Architecture"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Path (Join-Path $stage 'Assets') -Force | Out-Null

Copy-Item (Join-Path $root "target\$target\release\posprint-sim.exe") $stage
Copy-Item (Join-Path $here 'Assets\*.png') (Join-Path $stage 'Assets')
Copy-Item (Join-Path $root 'LICENSE') $stage

$manifest = Get-Content (Join-Path $here 'AppxManifest.xml') -Raw
$manifest = $manifest.
    Replace('__IDENTITY_NAME__', $IdentityName).
    Replace('__PUBLISHER__', $Publisher).
    Replace('__PUBLISHER_DISPLAY_NAME__', $PublisherDisplayName).
    Replace('__VERSION__', $version).
    Replace('__ARCHITECTURE__', $Architecture)
Set-Content -Path (Join-Path $stage 'AppxManifest.xml') -Value $manifest -Encoding UTF8

$msix = Join-Path $OutDir "POSPrintSimulator-$version-$Architecture.msix"
if (Test-Path $msix) { Remove-Item $msix -Force }
& $makeappx.FullName pack /d $stage /p $msix /o
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed' }
Write-Host "packed: $msix" -ForegroundColor Green
Write-Host 'Upload this file in Partner Center; it signs the package for you.'

if ($SelfSign) {
    # A test certificate whose subject equals Identity/Publisher: Windows
    # refuses to install a package whose signer does not match the manifest.
    $signtool = Get-ChildItem -Path (Split-Path $makeappx.FullName) -Filter 'signtool.exe' | Select-Object -First 1
    if (-not $signtool) { throw 'signtool.exe not found next to makeappx.exe' }

    $cert = New-SelfSignedCertificate -Type Custom -Subject $Publisher `
        -KeyUsage DigitalSignature -FriendlyName 'POS Print Simulator test' `
        -CertStoreLocation 'Cert:\CurrentUser\My' `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    $pfx = Join-Path $OutDir 'posprint-test.pfx'
    $password = ConvertTo-SecureString -String 'posprint' -Force -AsPlainText
    Export-PfxCertificate -Cert "Cert:\CurrentUser\My\$($cert.Thumbprint)" -FilePath $pfx -Password $password | Out-Null

    $signed = $msix -replace '\.msix$', '-selfsigned.msix'
    Copy-Item $msix $signed -Force
    & $signtool.FullName sign /fd SHA256 /a /f $pfx /p 'posprint' $signed
    if ($LASTEXITCODE -ne 0) { throw 'signtool failed' }
    Write-Host "signed for testing: $signed" -ForegroundColor Green
    Write-Host "Trust the certificate once (as administrator), then install:"
    Write-Host "  Import-Certificate -FilePath <exported .cer> -CertStoreLocation Cert:\LocalMachine\TrustedPeople"
    Write-Host "  Add-AppxPackage '$signed'"
}

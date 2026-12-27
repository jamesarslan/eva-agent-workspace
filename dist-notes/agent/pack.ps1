# pack.ps1 PROGRAM FOLDER: the archive that install.ps1 downloads, and its checksum.
#   .\pack.ps1 target\release\eva.exe dist
param([Parameter(Mandatory)][string]$Program, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$name = 'eva-agent-windows-x86_64.zip'
New-Item -ItemType Directory -Force -Path $Out | Out-Null
Compress-Archive -Force -DestinationPath (Join-Path $Out $name) -Path $Program,
    (Join-Path $PSScriptRoot 'uninstall.ps1'), (Join-Path $PSScriptRoot 'LICENSE'), (Join-Path $PSScriptRoot 'THIRD-PARTY-NOTICES.txt')
$sum = (Get-FileHash -LiteralPath (Join-Path $Out $name) -Algorithm SHA256).Hash.ToLower()
Set-Content -LiteralPath (Join-Path $Out "$name.sha256") -Value "$sum  $name" -Encoding ascii
Write-Host "$sum  $name"

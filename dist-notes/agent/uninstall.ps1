# Removes what install.ps1 installed: the program and its entry in your PATH. Chats, settings and
# saved keys stay.
#   -All   removes them too, after a question
#   -Yes   with -All: without the question
param([switch]$All, [switch]$Yes)

$ErrorActionPreference = 'Stop'
$folder = $PSScriptRoot
# Started through a link to the folder: the folder itself is meant.
$linked = (Get-Item -LiteralPath $folder -Force).Target
if ($linked) { $folder = @($linked)[0] }
$program = Join-Path $folder 'eva.exe'
if (-not (Test-Path -LiteralPath $program)) { throw "Nothing was removed. There is no eva.exe in $folder." }

if ($All) {
    # The program knows its folder and which keys it put into the password store of Windows.
    $words = @('forget') + @(if ($Yes) { '--yes' })
    & $program @words
    if ($LASTEXITCODE -ne 0) { throw 'Nothing was removed.' }
}

# A folder in which this terminal stands cannot be removed.
if ("$PWD\".StartsWith("$folder\", 'OrdinalIgnoreCase')) { Set-Location (Split-Path $folder) }
# Windows can hold the executable briefly after "forget" exits. Retry only the
# file removal. Never repeat the data removal or change PATH on a failed uninstall.
for ($attempt = 0; ; $attempt++) {
    try {
        Get-ChildItem -LiteralPath $folder -Filter 'eva.exe.old-*' -Force | Remove-Item -Force
        Remove-Item -LiteralPath $program -Force
        break
    }
    catch [System.IO.IOException], [System.UnauthorizedAccessException] {
        if ($attempt -ge 12) {
            throw "Could not remove Eva. If it is running, use /quit and try again. $($_.Exception.Message)"
        }
        Start-Sleep -Milliseconds 250
    }
}

$added = Join-Path $folder 'path-added'
if (Test-Path -LiteralPath $added) {
    $added = ([string](Get-Content -LiteralPath $added -Raw -Encoding UTF8)).Trim()
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try {
        $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        $left = ($path -split ';' | Where-Object { $_ -ne $added }) -join ';'
        if ($left) { $key.SetValue('Path', $left, $key.GetValueKind('Path')) } else { $key.DeleteValue('Path', $false) }
    } finally { $key.Close() }
    # Takes away nothing. Windows tells open programs that PATH is another one.
    [Environment]::SetEnvironmentVariable('EVA_AGENT_PATH', $null, 'User')
}
foreach ($file in 'LICENSE', 'THIRD-PARTY-NOTICES.txt', 'path-added', 'uninstall.ps1') {
    Remove-Item -LiteralPath (Join-Path $folder $file) -Force -ErrorAction SilentlyContinue
}
if (-not (Get-ChildItem -LiteralPath $folder -Force)) { Remove-Item -LiteralPath $folder }
Write-Host 'Removed the program.'
if (-not $All) { Write-Host 'Your chats and settings are still there. They are gone only with -All.' }

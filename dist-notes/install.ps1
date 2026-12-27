# This script verifies the bundle checksums and copies Eva's programs into your personal folder under %LOCALAPPDATA%\Programs\Eva, saving any replaced copies with a .previous suffix.
# It never requests elevated privileges, never edits the system PATH, never downloads anything, never starts or stops services, and never touches Eva's data folder or runs eva setup.
# Pass -DryRun to preview every step without making changes, or -Uninstall to remove only the files this script installed.

param(
    [string]$BinDir = (Join-Path $env:LOCALAPPDATA 'Programs\Eva'),
    [switch]$DryRun,
    [switch]$Uninstall,
    [switch]$Yes
)

$ErrorActionPreference = 'Stop'

$Programs = @('eva.exe', 'eva-d.exe', 'eva-tray.exe', 'wb.exe', 'eva-evals.exe')
$ManifestName = '.eva-installed-files'
$ScriptDir = $PSScriptRoot
$BinDir = $BinDir.TrimEnd('\', '/')

if ([string]::IsNullOrWhiteSpace($BinDir)) {
    Write-Error 'Could not determine install folder (LOCALAPPDATA is unset and -BinDir was not given).'
    exit 1
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]544)) {
    Write-Error 'Do not run this installer from an elevated prompt. Eva installs for your own user account only.'
    exit 1
}

$ManifestPath = Join-Path $BinDir $ManifestName

if ($Uninstall) {
    $DataDir = if (-not [string]::IsNullOrWhiteSpace($env:EVA_HOME)) {
        $env:EVA_HOME
    } elseif (-not [string]::IsNullOrWhiteSpace($env:USERPROFILE)) {
        Join-Path $env:USERPROFILE '.eva-runtime'
    } else {
        ''
    }
    $HasData = (-not [string]::IsNullOrWhiteSpace($DataDir)) -and (Test-Path -LiteralPath $DataDir -PathType Container)

    $HasUnit = $false
    $FoundUnit = ''
    if (-not [string]::IsNullOrWhiteSpace($env:EVA_INSTALL_TEST_UNIT_PATH)) {
        if (Test-Path -LiteralPath $env:EVA_INSTALL_TEST_UNIT_PATH) {
            $HasUnit = $true
            $FoundUnit = $env:EVA_INSTALL_TEST_UNIT_PATH
        }
    } else {
        $taskCmd = Get-Command Get-ScheduledTask -ErrorAction SilentlyContinue
        if ($null -ne $taskCmd) {
            try {
                $tasks = @(Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object { $_.TaskName -eq 'EvaDaemon' -or $_.TaskName -like 'EvaDaemon-*' })
                if ($tasks.Count -gt 0) {
                    $HasUnit = $true
                    $FoundUnit = $tasks[0].TaskName
                }
            } catch {
                # Ignore Task Scheduler query errors; treat as no unit detected.
            }
        }
    }

    if (-not (Test-Path -LiteralPath $ManifestPath -PathType Leaf)) {
        Write-Host "No Eva install record found at $ManifestPath; nothing removed."
        if ($HasData) {
            Write-Host "Eva data folder is at $DataDir. To delete it by hand, run: Remove-Item -LiteralPath '$DataDir' -Recurse -Force"
        }
        exit 0
    }

    if ($HasData -or $HasUnit) {
        Write-Host 'Found existing Eva files that this script does not remove:'
        if ($HasUnit) {
            Write-Host "  start-up unit: $FoundUnit"
        }
        if ($HasData) {
            Write-Host "  data folder:   $DataDir"
        }
        Write-Host 'If you also want the start-up unit and data folder gone, run "eva setup remove" first while eva is still installed.'
        if ($DryRun) {
            if ($Yes) {
                Write-Host '[dry-run] -Yes given; would continue without asking.'
            } else {
                Write-Host '[dry-run] Would ask whether to continue removing the installed programs (pass -Yes to skip).'
            }
        } elseif ($Yes) {
            Write-Host 'Continuing (-Yes given).'
        } else {
            $isTty = if (-not [string]::IsNullOrWhiteSpace($env:EVA_INSTALL_TEST_TTY)) {
                $env:EVA_INSTALL_TEST_TTY -eq '1'
            } else {
                [Environment]::UserInteractive -and (-not [Console]::IsInputRedirected)
            }
            if (-not $isTty) {
                Write-Error 'Cannot ask for confirmation without a terminal. Run "eva setup remove" first, or re-run with -Yes to remove the programs anyway.'
                exit 1
            }
            $answer = Read-Host 'Remove the installed Eva programs anyway? [y/N]'
            if ($answer -notin @('y', 'Y', 'yes', 'YES', 'Yes')) {
                Write-Host 'Cancelled; nothing removed.'
                exit 1
            }
        }
    }

    $entries = Get-Content -LiteralPath $ManifestPath
    foreach ($name in $entries) {
        if ([string]::IsNullOrWhiteSpace($name)) { continue }
        if ($name -match '[\\/]' -or $name -eq '.' -or $name -eq '..') {
            Write-Error "Refusing to remove unexpected entry '$name' from $ManifestPath."
            exit 1
        }
        $target = Join-Path $BinDir $name
        if (Test-Path -LiteralPath $target) {
            if ($DryRun) {
                Write-Host "[dry-run] Would remove $target"
            } else {
                Remove-Item -LiteralPath $target -Force
                Write-Host "Removed $target"
            }
        }
    }

    if ($DryRun) {
        Write-Host "[dry-run] Would remove $ManifestPath"
    } else {
        Remove-Item -LiteralPath $ManifestPath -Force
        Write-Host "Removed $ManifestPath"
    }

    # eva-tray tells Windows about itself when it starts: name and icon of notifications, eva: links, start at sign-in.
    $command = Get-ItemProperty -LiteralPath 'HKCU:\Software\Classes\eva\shell\open\command' -ErrorAction SilentlyContinue
    if ($null -ne $command -and "$($command.'(default)')".StartsWith("`"$BinDir\eva-tray.exe`"", [StringComparison]::OrdinalIgnoreCase)) {
        foreach ($key in 'HKCU:\Software\Classes\eva', 'HKCU:\Software\Classes\AppUserModelId\Eva.Workspace') {
            if ($DryRun) { Write-Host "[dry-run] Would remove $key" } else {
                Remove-Item -LiteralPath $key -Recurse -Force -ErrorAction SilentlyContinue
                Write-Host "Removed $key"
            }
        }
    }
    $runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    $start = Get-ItemProperty -LiteralPath $runKey -Name Eva -ErrorAction SilentlyContinue
    if ($null -ne $start -and "$($start.Eva)".StartsWith("`"$BinDir\eva-tray.exe`"", [StringComparison]::OrdinalIgnoreCase)) {
        if ($DryRun) { Write-Host "[dry-run] Would remove Eva from the programs that start when you sign in" } else {
            Remove-ItemProperty -LiteralPath $runKey -Name Eva
            Write-Host 'Removed Eva from the programs that start when you sign in'
        }
    }

    Write-Host 'Previous backups (*.previous) and other files were left untouched.'
    if ($HasData) {
        if ($DryRun) {
            Write-Host "[dry-run] Eva data folder would remain at $DataDir."
        } else {
            Write-Host "Eva data folder was left at $DataDir."
        }
        Write-Host "To delete that folder by hand, run: Remove-Item -LiteralPath '$DataDir' -Recurse -Force"
    } elseif (-not [string]::IsNullOrWhiteSpace($DataDir)) {
        Write-Host "No Eva data folder was found at $DataDir."
    }
    if ($HasUnit) {
        if ($DryRun) {
            Write-Host "[dry-run] Start-up unit would remain at $FoundUnit."
        } else {
            Write-Host "Start-up unit was left at $FoundUnit."
        }
    }
    exit 0
}

$SumsFile = Join-Path $ScriptDir 'SHA256SUMS'
if (-not (Test-Path -LiteralPath $SumsFile -PathType Leaf)) {
    Write-Error "Checksum file $SumsFile is missing."
    exit 1
}

$ExpectedHashes = @{}
foreach ($line in Get-Content -LiteralPath $SumsFile) {
    if ([string]::IsNullOrWhiteSpace($line)) { continue }
    if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+)$') {
        $ExpectedHashes[$Matches[2].Trim()] = $Matches[1].ToLowerInvariant()
    }
}

function Verify-BundleFile {
    param([string]$RelativePath)

    $fullPath = Join-Path $ScriptDir ($RelativePath -replace '/', '\')
    if (-not (Test-Path -LiteralPath $fullPath -PathType Leaf)) {
        Write-Error "Expected bundle file $fullPath is missing."
        exit 1
    }
    if (-not $ExpectedHashes.ContainsKey($RelativePath)) {
        Write-Error "$RelativePath is not listed in $SumsFile."
        exit 1
    }
    $actual = (Get-FileHash -LiteralPath $fullPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $expected = $ExpectedHashes[$RelativePath]
    if ($actual -ne $expected) {
        Write-Error "Checksum mismatch for $RelativePath (expected $expected, got $actual)."
        exit 1
    }
}

Write-Host "Verifying bundle checksums from $SumsFile..."
Verify-BundleFile 'install.ps1'
foreach ($prog in $Programs) {
    Verify-BundleFile "bin/$prog"
}
Write-Host 'Checksums OK.'

if (-not (Test-Path -LiteralPath $BinDir -PathType Container)) {
    if ($DryRun) {
        Write-Host "[dry-run] Would create folder $BinDir"
    } else {
        New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
        Write-Host "Created folder $BinDir"
    }
}

foreach ($prog in $Programs) {
    $src = Join-Path (Join-Path $ScriptDir 'bin') $prog
    $dst = Join-Path $BinDir $prog
    $backup = "$dst.previous"

    if (Test-Path -LiteralPath $dst) {
        if ($DryRun) {
            Write-Host "[dry-run] Would back up existing $dst to $backup"
        } else {
            Move-Item -LiteralPath $dst -Destination $backup -Force
            Write-Host "Backed up existing $dst to $backup"
        }
    }

    if ($DryRun) {
        Write-Host "[dry-run] Would install $src to $dst"
    } else {
        Copy-Item -LiteralPath $src -Destination $dst -Force
        Write-Host "Installed $dst"
    }
}

if ($DryRun) {
    Write-Host "[dry-run] Would write installed-files list to $ManifestPath"
} else {
    Set-Content -LiteralPath $ManifestPath -Value $Programs -Encoding UTF8
    Write-Host "Recorded installed files in $ManifestPath"
}

# A relative -BinDir must still work when the user pastes the command in another folder.
$BinDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir)
$escapedBinDir = [System.Management.Automation.Language.CodeGeneration]::EscapeSingleQuotedStringContent($BinDir)
if ($DryRun) {
    Write-Host '[dry-run] No files were changed. After a real install, run this in PowerShell:'
} else {
    Write-Host 'Done. To set up this copy of Eva, run this in PowerShell:'
}
Write-Host "  & '$escapedBinDir\eva.exe' setup"

# This bundle has the agent for the terminal too, so a copy that was installed alone is not needed.
$agentAlone = Join-Path $env:LOCALAPPDATA 'Programs\eva-agent'
if (Test-Path -LiteralPath (Join-Path $agentAlone 'uninstall.ps1')) {
    Write-Host "The agent alone is also installed in $agentAlone. This bundle has it already. Remove that copy with:"
    Write-Host "  powershell -ExecutionPolicy Bypass -File `"$agentAlone\uninstall.ps1`""
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$pathParts = @()
if (-not [string]::IsNullOrWhiteSpace($userPath)) {
    $pathParts = $userPath -split ';' | ForEach-Object { $_.Trim().TrimEnd('\', '/') } | Where-Object { $_ -ne '' }
}

$onPath = $false
foreach ($part in $pathParts) {
    if ($part.Equals($BinDir, [System.StringComparison]::OrdinalIgnoreCase)) {
        $onPath = $true
        break
    }
}

if ($onPath) {
    Write-Host "$BinDir is already on your user PATH."
} elseif ($BinDir.Contains(';')) {
    Write-Host 'This folder contains a semicolon, so Windows cannot add it as a single PATH entry. Use the full path above.'
} else {
    Write-Host 'Optional: to use the short command eva in new terminals, add this folder to your user PATH:'
    Write-Host "  [Environment]::SetEnvironmentVariable('Path', '$escapedBinDir;' + [Environment]::GetEnvironmentVariable('Path', 'User'), 'User')"
}

# Install Eva quietly, start her, install over the running Eva, open a page from a notification
# link, and remove everything again. For the release runner, which is thrown away afterwards.
param([Parameter(Mandatory)][string]$Setup)

$ErrorActionPreference = 'Stop'
$app = Join-Path $env:LOCALAPPDATA 'Programs\Eva'
$data = Join-Path $env:USERPROFILE '.eva-runtime'
$link = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Eva.lnk'
$classes = 'HKCU:\Software\Classes'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$health = [uri]'http://127.0.0.1:4310/api/health'

if ($env:CI -ne 'true' -or (Test-Path $app) -or (Test-Path $data)) {
    throw 'This check installs and removes Eva. It runs only on a build runner without Eva.'
}

function Expect([bool]$Holds, [string]$What) {
    if (!$Holds) { throw "Not true: $What" }
    Write-Host "ok: $What"
}

# Not `-Wait`: that also waits for the Eva which the installer starts.
function Run([string]$Program, [string]$Words) {
    $process = Start-Process -FilePath $Program -ArgumentList $Words -PassThru
    $null = $process.Handle
    if (!$process.WaitForExit(180000)) { throw "$Program $Words did not end" }
    if ($process.ExitCode -ne 0) { throw "$Program $Words ended with $($process.ExitCode)" }
}

function Wait-Until([scriptblock]$Holds, [string]$What) {
    foreach ($try in 1..120) {
        if (& $Holds) { Write-Host "ok: $What"; return }
        Start-Sleep -Seconds 1
    }
    throw "Did not happen: $What"
}

function Answers {
    # Health keeps the data path private. The tray records its child in that folder.
    # Match the child to both the installed program and the socket we actually check.
    try {
        $daemonId = [int](Get-Content -Raw -LiteralPath "$data\eva-d.pid")
        if ($daemonId -le 0 -or (Get-Process -Id $daemonId).Path -ne "$app\eva-d.exe") { return $false }
        $reply = Invoke-RestMethod -Uri $health -TimeoutSec 2 -NoProxy -MaximumRedirection 0
        if ($reply.service -cne 'eva-d' -or $reply.status -cne 'ok' -or
            $reply.bind -ne $health.Authority -or $reply.bearer_auth_enforced -isnot [bool] -or
            !$reply.bearer_auth_enforced) { return $false }
        $listener = Get-NetTCPConnection -LocalAddress $health.Host -LocalPort $health.Port -State Listen
        return $listener.OwningProcess -contains $daemonId
    } catch { return $false }
}

function Eva-Processes {
    @(Get-Process -Name 'eva', 'eva-d', 'eva-tray', 'wb' -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$app\*" })
}

$quiet = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG="{0}"' -f (Join-Path $env:RUNNER_TEMP 'eva-setup.log')
try {
    Run $Setup $quiet
    foreach ($program in 'eva', 'eva-d', 'eva-tray', 'wb', 'eva-evals') { Expect (Test-Path "$app\$program.exe") "$program.exe is installed" }
    Expect ((& "$app\eva.exe" --version) -like 'eva *') 'eva.exe says its version'
    Expect (Test-Path $link) 'the Start menu has Eva'
    Expect ((Get-ItemProperty "$classes\AppUserModelId\Eva.Workspace").DisplayName -eq 'Eva') 'notifications carry the name Eva'
    $command = (Get-ItemProperty "$classes\eva\shell\open\command").'(default)'
    Expect ($command -eq "`"$app\eva-tray.exe`" --page `"%1`"") 'a pressed notification opens Eva'
    Expect ((Get-ItemProperty $run).Eva -eq "`"$app\eva-tray.exe`" --no-open") 'Eva starts at sign-in'
    Expect ([Environment]::GetEnvironmentVariable('Path', 'User').Split(';') -contains $app) 'the terminal finds eva'
    Expect ((Eva-Processes).Count -eq 0) 'a quiet installation starts nothing'

    Start-Process -FilePath "$app\eva-tray.exe" -ArgumentList '--no-open'
    Wait-Until { Answers } 'the first start sets Eva up, and she answers'
    Expect (Test-Path "$data\eva.toml") 'the settings are in the data folder'
    Expect (Test-Path "$data\first-open") 'the first window is still to come'

    $before = (Get-Process -Name 'eva-d').Id
    # Reproduce a file held by something outside the installer's process list.
    # The bundle marker would be deleted at the first installation step.
    $marker = Join-Path $app '.eva-installed-files'
    Set-Content -LiteralPath $marker -Value 'eva.exe'
    $locked = [IO.File]::Open("$app\eva.exe", 'Open', 'Read', 'None')
    try {
        $blocked = Start-Process -FilePath $Setup -ArgumentList $quiet -PassThru
        $null = $blocked.Handle
        Expect ($blocked.WaitForExit(60000) -and $blocked.ExitCode -ne 0) 'a locked CLI blocks Setup'
        Expect (Test-Path -LiteralPath $marker) 'Setup stopped before replacing programs'
        Expect ((Get-Process -Name 'eva-d').Id -eq $before) 'a blocked upgrade leaves Eva running'
        Expect (Select-String -Quiet -SimpleMatch 'Windows blocked replacement of eva.exe' -Path (Join-Path $env:RUNNER_TEMP 'eva-setup.log')) 'Setup names the blocked program'
    } finally { $locked.Dispose() }

    Run $Setup $quiet
    Expect (!(Test-Path -LiteralPath $marker)) 'Setup finishes when the file is released'
    Wait-Until { (Answers) -and (Get-Process -Name 'eva-d').Id -ne $before } 'an update ends the running Eva and starts her again'
    Expect ((Get-Process -Name 'eva-tray').Count -eq 1) 'one Eva runs after the update'

    Run "$app\eva-tray.exe" '--page "eva:#/routines"'
    Wait-Until { !(Test-Path "$data\first-open") } 'Eva issued a sign-in link for the first window'
    $refused = Start-Process -FilePath "$app\eva-tray.exe" -ArgumentList '--page "https://example.com/#/"' -PassThru
    $null = $refused.Handle
    Expect ($refused.WaitForExit(20000) -and $refused.ExitCode -eq 2) 'a link to another place is refused'

    Run "$app\unins000.exe" '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
    Wait-Until { !(Test-Path $app) } 'the programs are gone'
    Expect ((Eva-Processes).Count -eq 0) 'nothing of Eva runs any more'
    Expect (!(Test-Path $link)) 'the Start menu entry is gone'
    Expect (!(Test-Path "$classes\eva") -and !(Test-Path "$classes\AppUserModelId\Eva.Workspace")) 'Windows forgot the name and the links'
    Expect ($null -eq (Get-ItemProperty $run).Eva) 'nothing starts at sign-in'
    Expect ([Environment]::GetEnvironmentVariable('Path', 'User').Split(';') -notcontains $app) 'the terminal path is as before'
    Expect (Test-Path "$data\eva.toml") 'the data folder stays'
} catch {
    Get-Content (Join-Path $env:RUNNER_TEMP 'eva-setup.log') -Tail 60 -ErrorAction SilentlyContinue
    Get-Content "$data\eva-d.log" -Tail 40 -ErrorAction SilentlyContinue
    throw
}

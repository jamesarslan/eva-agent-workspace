# Installs the command-line agent `eva` for your own account, on Windows.
#
#   irm https://raw.githubusercontent.com/@REPOSITORY@/main/install.ps1 | iex
#
# It downloads one archive from the releases of @REPOSITORY@, compares its SHA-256 checksum, puts
# the files into %LOCALAPPDATA%\Programs\eva-agent and adds that folder to your own PATH. It asks
# for no administrator and starts nothing.
#
# Remove it again, with -All also chats and keys:
#   powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\eva-agent\uninstall.ps1"
#
# Settings (environment):
#   EVA_VERSION       a version such as 0.29.0 instead of the newest one
#   EVA_AGENT_DIR     another folder
#   EVA_DOWNLOAD_URL  a folder with the archives, for a mirror
#   EVA_NO_PATH       1 leaves PATH alone

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    function Stop-Install([string]$Why) { throw "Eva was not installed. $Why" }

    $folder = if ($env:EVA_AGENT_DIR) { $env:EVA_AGENT_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\eva-agent' }
    if (-not [IO.Path]::IsPathRooted($folder) -or $folder.Contains(';')) { Stop-Install 'EVA_AGENT_DIR must be a full path without a semicolon.' }
    $folder = [IO.Path]::GetFullPath($folder).TrimEnd('\')
    $program = Join-Path $folder 'eva.exe'
    if (-not [Environment]::Is64BitOperatingSystem) { Stop-Install 'It needs a 64-bit Windows.' }

    # The whole Eva has a program with the same name, and this agent is in it already.
    $other = Get-Command eva -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($other -and $other.Source -ne $program -and -not $env:EVA_AGENT_DIR) {
        Stop-Install "There is another program named eva at $($other.Source). If it is Eva, you have this agent already. To install beside it, choose a folder with EVA_AGENT_DIR."
    }
    if ((Test-Path -LiteralPath $folder) -and -not (Test-Path -LiteralPath (Join-Path $folder 'uninstall.ps1')) -and (Get-ChildItem -LiteralPath $folder -Force)) {
        Stop-Install "$folder holds other files. Choose another folder with EVA_AGENT_DIR."
    }

    $releases = 'https://github.com/@REPOSITORY@/releases'
    $from = if ($env:EVA_DOWNLOAD_URL) { $env:EVA_DOWNLOAD_URL }
        elseif ($env:EVA_VERSION) { "$releases/download/v$($env:EVA_VERSION.TrimStart('v'))" }
        else { "$releases/latest/download" }
    # Windows on ARM runs this program too.
    $archive = 'eva-agent-windows-x86_64.zip'

    $work = Join-Path ([IO.Path]::GetTempPath()) ('eva-agent-' + [Guid]::NewGuid())
    New-Item -ItemType Directory -Path $work | Out-Null
    try {
        Write-Host "Downloading $from/$archive"
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing "$from/$archive" -OutFile (Join-Path $work $archive)
        Invoke-WebRequest -UseBasicParsing "$from/$archive.sha256" -OutFile (Join-Path $work 'sum')
        $wanted = ((Get-Content -LiteralPath (Join-Path $work 'sum') -Raw).Trim() -split '\s+')[0]
        if ($wanted -notmatch '^[0-9a-fA-F]{64}$') { Stop-Install 'The checksum file is not a checksum.' }
        if ((Get-FileHash -LiteralPath (Join-Path $work $archive) -Algorithm SHA256).Hash -ne $wanted) {
            Stop-Install 'The download is damaged or was changed: its checksum is another one.'
        }
        $new = Join-Path $work 'new'
        Expand-Archive -LiteralPath (Join-Path $work $archive) -DestinationPath $new
        $files = 'eva.exe', 'uninstall.ps1', 'LICENSE', 'THIRD-PARTY-NOTICES.txt'
        foreach ($file in $files) {
            if (-not (Test-Path -LiteralPath (Join-Path $new $file) -PathType Leaf)) { Stop-Install "The archive has no $file." }
        }
        $version = & (Join-Path $new 'eva.exe') --version
        if ($LASTEXITCODE -ne 0) { Stop-Install 'The program does not run on this system.' }

        New-Item -ItemType Directory -Force -Path $folder | Out-Null
        # An eva that is open now cannot be written over, but it can be moved aside.
        Get-ChildItem -LiteralPath $folder -Filter 'eva.exe.old-*' | Remove-Item -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $program) {
            try { Remove-Item -LiteralPath $program -Force }
            catch { Move-Item -LiteralPath $program -Destination "$program.old-$([Guid]::NewGuid())" }
        }
        foreach ($file in $files) { Copy-Item -LiteralPath (Join-Path $new $file) -Destination (Join-Path $folder $file) -Force }
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }

    Write-Host "Installed ${version}: $program"
    if ($env:EVA_NO_PATH -ne '1') {
        # Read and written as it stands, so that parts such as %USERPROFILE% stay as they are.
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
        try {
            $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
            if (($path -split ';') -notcontains $folder) {
                $kind = if ($path) { $key.GetValueKind('Path') } else { 'ExpandString' }
                # A ; at the end stays there, so that removing gives back exactly what was.
                $new = if (-not $path) { $folder } elseif ($path.EndsWith(';')) { "$path$folder;" } else { "$path;$folder" }
                $key.SetValue('Path', $new, $kind)
                Set-Content -LiteralPath (Join-Path $folder 'path-added') -Value $folder -Encoding UTF8
            }
        } finally { $key.Close() }
        # Takes away nothing. Windows tells open programs that PATH is another one, so that a new
        # terminal finds eva without signing out.
        [Environment]::SetEnvironmentVariable('EVA_AGENT_PATH', $null, 'User')
        if (($env:Path -split ';') -notcontains $folder) { $env:Path = "$env:Path;$folder" }
        Write-Host 'Go to a project in a new terminal and type: eva'
    }
}

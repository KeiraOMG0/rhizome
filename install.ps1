# Rhizome CLI installer for Windows (x64). In PowerShell:
#
#   irm https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.ps1 | iex
#
# Downloads the newest release's rhizome-cli-windows-x64-v<version>.exe from GitHub, checks it
# against the release's SHA256SUMS.txt, installs it as rhizome.exe in
# %LOCALAPPDATA%\Programs\rhizome (or $env:RHIZOME_INSTALL_DIR) and adds that folder to your user
# PATH (skip with $env:RHIZOME_NO_PATH = "1"). No admin rights needed. Later updates:
# `rhizome update install`. Uninstall: delete the folder and remove it from PATH.
# The CLI talks to the phone through adb (Android platform-tools), which it does not install.

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is very slow with the progress bar
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $repo = 'KeiraOMG0/rhizome'
    $headers = @{ 'User-Agent' = 'rhizome-installer'; 'Accept' = 'application/vnd.github+json' }
    $dir = if ($env:RHIZOME_INSTALL_DIR) { $env:RHIZOME_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\rhizome' }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Rhizome publishes a 64-bit (x64) Windows CLI only.' }

    # The release list, newest first: /releases/latest would skip pre-releases.
    # Stored first: Windows PowerShell 5.1 does not unroll a JSON array piped straight from irm.
    $list = Invoke-RestMethod -Headers $headers "https://api.github.com/repos/$repo/releases?per_page=5"
    $rel = @($list) | Where-Object { -not $_.draft } | Select-Object -First 1
    if (-not $rel) { throw 'No published Rhizome release found.' }
    $v = $rel.tag_name.TrimStart('v')
    $name = "rhizome-cli-windows-x64-v$v.exe"
    $asset = $rel.assets | Where-Object { $_.name -eq $name }
    $sums = $rel.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' }
    if (-not $asset -or -not $sums) { throw "Release $($rel.tag_name) has no $name or SHA256SUMS.txt." }
    foreach ($u in @($asset.browser_download_url, $sums.browser_download_url)) {
        if (-not $u.StartsWith("https://github.com/$repo/releases/download/")) { throw "Unexpected download link $u" }
    }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) "rhizome-install-$PID"
    New-Item -ItemType Directory -Force $tmp | Out-Null
    try {
        Write-Host "Downloading $name ..."
        $file = Join-Path $tmp $name
        Invoke-WebRequest -UseBasicParsing -Headers @{ 'User-Agent' = 'rhizome-installer' } $asset.browser_download_url -OutFile $file
        $sumsFile = Join-Path $tmp 'SHA256SUMS.txt'
        Invoke-WebRequest -UseBasicParsing -Headers @{ 'User-Agent' = 'rhizome-installer' } $sums.browser_download_url -OutFile $sumsFile
        $want = $null
        foreach ($line in Get-Content $sumsFile) {
            if ($line -match '^([0-9a-fA-F]{64})\s+\*?(\S+)\s*$' -and $Matches[2] -eq $name) { $want = $Matches[1].ToUpperInvariant() }
        }
        if (-not $want) { throw "SHA256SUMS.txt does not list $name." }
        $got = (Get-FileHash -Algorithm SHA256 $file).Hash.ToUpperInvariant()
        if ($got -ne $want) { throw "Checksum mismatch for $name ($got, expected $want). Nothing was installed." }
        Write-Host 'Checksum OK (SHA256SUMS.txt from the same release).'

        $reported = (& $file --version) -join ''
        if ($reported.Trim() -ne "rhizome $v") { throw "The downloaded CLI reports '$reported', expected 'rhizome $v'." }

        New-Item -ItemType Directory -Force $dir | Out-Null
        $dest = Join-Path $dir 'rhizome.exe'
        $old = Join-Path $dir 'rhizome.old.exe'
        Remove-Item -Force $old -ErrorAction SilentlyContinue
        if (Test-Path $dest) { Move-Item -Force $dest $old }   # a running .exe can be renamed, not overwritten
        Move-Item $file $dest
        Write-Host "Installed rhizome $v in $dest"
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    if ($env:RHIZOME_NO_PATH -ne '1') {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $parts = @($userPath -split ';' | Where-Object { $_ })
        if ($parts -notcontains $dir) {
            [Environment]::SetEnvironmentVariable('Path', (($parts + $dir) -join ';'), 'User')
            $env:Path = "$env:Path;$dir"
            Write-Host "Added $dir to your user PATH (new terminals pick it up)."
        }
    }
    $first = (Get-Command rhizome -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    if ($first -and ($first -ne (Join-Path $dir 'rhizome.exe'))) {
        Write-Warning "Another rhizome comes first on your PATH: $first. Remove it, or it will be the one that runs."
    }
    if (-not (Get-Command adb -ErrorAction SilentlyContinue)) {
        Write-Warning 'adb is not on your PATH. Rhizome needs it: install Android platform-tools (https://developer.android.com/tools/releases/platform-tools).'
    }
    Write-Host 'Next: rhizome devices. Updates later: rhizome update install.'
}

# Rhizome installer for Windows (x64). In PowerShell:
#
#   irm https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.ps1 | iex
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/KeiraOMG0/rhizome/master/install.ps1))) -Desktop
#
# Picks the newest release (a full release before a pre-release: the newest pre-release only when
# no full release exists, or with -Pre), downloads the files from GitHub, checks each against the
# release's SHA256SUMS.txt, then installs them. Options (the second form above passes them):
#
#   (none)          the CLI: rhizome.exe in %LOCALAPPDATA%\Programs\rhizome (or
#                   $env:RHIZOME_INSTALL_DIR), added to your user PATH (skip with
#                   $env:RHIZOME_NO_PATH = "1"). No admin rights needed.
#   -Desktop        the .msi instead (per user, no admin): the CLI in
#                   %LOCALAPPDATA%\Programs\Rhizome\bin with PATH, and Rhizome Desktop
#   -Phone          also download the phone files (root module zip, manager APK); install them with
#                   `rhizome install-module` or your root manager
#   -DownloadOnly   download and check the files into -Dir (default: the current folder), install
#                   nothing
#   -Dir DIR        where -DownloadOnly (and -Phone) put the files
#   -Version X.Y.Z  that release instead of the newest
#   -Pre            the newest release even if it is a pre-release
#
# Later CLI updates: `rhizome update install`. Uninstall the plain CLI: delete its folder and remove
# it from PATH; the .msi: Settings > Apps > Rhizome.
# The CLI talks to the phone through adb (Android platform-tools), which it does not install.
param([switch]$Desktop, [switch]$Phone, [switch]$DownloadOnly, [string]$Dir = '', [string]$Version = '', [switch]$Pre)

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is very slow with the progress bar
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $repo = 'KeiraOMG0/rhizome'
    $headers = @{ 'User-Agent' = 'rhizome-installer'; 'Accept' = 'application/vnd.github+json' }
    $installDir = if ($env:RHIZOME_INSTALL_DIR) { $env:RHIZOME_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\rhizome' }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Rhizome publishes a 64-bit (x64) Windows CLI only.' }

    if (-not $Dir) { $Dir = (Get-Location).Path }
    # The release list, newest first. Stored first: Windows PowerShell 5.1 does not unroll a JSON
    # array piped straight from irm.
    if ($Version) {
        $tag = 'v' + $Version.TrimStart('v')
        $rel = Invoke-RestMethod -Headers $headers "https://api.github.com/repos/$repo/releases/tags/$tag"
    } else {
        $all = Invoke-RestMethod -Headers $headers "https://api.github.com/repos/$repo/releases?per_page=30"
        $list = @($all | ForEach-Object { $_ } | Where-Object { -not $_.draft })
        $full = $list | Where-Object { -not $_.prerelease } | Select-Object -First 1
        $rel = if ($Pre -or -not $full) { $list | Select-Object -First 1 } else { $full }
    }
    if (-not $rel) { throw 'No published Rhizome release found.' }
    $v = $rel.tag_name.TrimStart('v')
    Write-Host "Rhizome $v ($($rel.tag_name))"
    $sums = $rel.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' }
    if (-not $sums) { throw "Release $($rel.tag_name) has no SHA256SUMS.txt." }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) "rhizome-install-$PID"
    New-Item -ItemType Directory -Force $tmp | Out-Null
    $ua = @{ 'User-Agent' = 'rhizome-installer' }
    # Fetch-Asset NAME: download into $tmp, check it against SHA256SUMS.txt, return its path.
    function Fetch-Asset([string]$name) {
        $asset = $rel.assets | Where-Object { $_.name -eq $name }
        if (-not $asset) { throw "Release $($rel.tag_name) has no $name." }
        $u = $asset.browser_download_url
        if (-not $u.StartsWith("https://github.com/$repo/releases/download/")) { throw "Unexpected download link $u" }
        Write-Host "Downloading $name ..."
        $file = Join-Path $tmp $name
        Invoke-WebRequest -UseBasicParsing -Headers $ua $u -OutFile $file
        $want = $null
        foreach ($line in Get-Content $sumsFile) {
            if ($line -match '^([0-9a-fA-F]{64})\s+\*?(\S+)\s*$' -and $Matches[2] -eq $name) { $want = $Matches[1].ToUpperInvariant() }
        }
        if (-not $want) { throw "SHA256SUMS.txt does not list $name." }
        $got = (Get-FileHash -Algorithm SHA256 $file).Hash.ToUpperInvariant()
        if ($got -ne $want) { throw "Checksum mismatch for $name ($got, expected $want). Nothing was installed." }
        return $file
    }
    function Keep-Asset([string]$file) {
        New-Item -ItemType Directory -Force $Dir | Out-Null
        Copy-Item -Force $file $Dir
        Write-Host "Saved $(Join-Path $Dir (Split-Path -Leaf $file)) (checksum OK)"
    }
    $cliName = "rhizome-cli-windows-x64-v$v.exe"
    $msiName = "rhizome-$v-x64.msi"
    try {
        $sumsFile = Join-Path $tmp 'SHA256SUMS.txt'
        Invoke-WebRequest -UseBasicParsing -Headers $ua $sums.browser_download_url -OutFile $sumsFile

        if ($DownloadOnly) {
            Keep-Asset (Fetch-Asset $(if ($Desktop) { $msiName } else { $cliName }))
        }
        if ($Phone) {
            foreach ($n in @("rhizome-module-v$v.zip", "rhizome-manager-v$v.apk")) { Keep-Asset (Fetch-Asset $n) }
        }
        if ($DownloadOnly) { Write-Host 'Downloaded only; nothing was installed.'; return }

        if ($Desktop) {
            $msi = Fetch-Asset $msiName
            Write-Host "Installing $msiName (per user, no admin) ..."
            $p = Start-Process msiexec.exe -ArgumentList @('/i', "`"$msi`"", '/passive', '/norestart') -Wait -PassThru
            if ($p.ExitCode -ne 0 -and $p.ExitCode -ne 3010) { throw "msiexec failed with exit code $($p.ExitCode)." }
            $msiBin = Join-Path $env:LOCALAPPDATA 'Programs\Rhizome\bin'
            $env:Path = "$env:Path;$msiBin"
            Write-Host "Installed Rhizome ${v}: Rhizome Desktop (Start menu) and rhizome.exe in $msiBin (on your PATH in new terminals)."
        } else {
            $file = Fetch-Asset $cliName
            Write-Host 'Checksum OK (SHA256SUMS.txt from the same release).'
            $reported = (& $file --version) -join ''
            if ($reported.Trim() -ne "rhizome $v") { throw "The downloaded CLI reports '$reported', expected 'rhizome $v'." }
            New-Item -ItemType Directory -Force $installDir | Out-Null
            $dest = Join-Path $installDir 'rhizome.exe'
            $old = Join-Path $installDir 'rhizome.old.exe'
            Remove-Item -Force $old -ErrorAction SilentlyContinue
            if (Test-Path $dest) { Move-Item -Force $dest $old }   # a running .exe can be renamed, not overwritten
            Move-Item $file $dest
            Write-Host "Installed rhizome $v in $dest"
        }
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    if (-not $Desktop -and $env:RHIZOME_NO_PATH -ne '1') {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $parts = @($userPath -split ';' | Where-Object { $_ })
        if ($parts -notcontains $installDir) {
            [Environment]::SetEnvironmentVariable('Path', (($parts + $installDir) -join ';'), 'User')
            $env:Path = "$env:Path;$installDir"
            Write-Host "Added $installDir to your user PATH (new terminals pick it up)."
        }
    }
    $first = (Get-Command rhizome -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    if (-not $Desktop -and $first -and ($first -ne (Join-Path $installDir 'rhizome.exe'))) {
        Write-Warning "Another rhizome comes first on your PATH: $first. Remove it, or it will be the one that runs."
    }
    if (-not (Get-Command adb -ErrorAction SilentlyContinue)) {
        Write-Warning 'adb is not on your PATH. Rhizome needs it: install Android platform-tools (https://developer.android.com/tools/releases/platform-tools).'
    }
    Write-Host 'Next: rhizome devices, then rhizome install-module. Updates later: rhizome update install.'
}

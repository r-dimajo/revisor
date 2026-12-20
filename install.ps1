# revisor installer for Windows (PowerShell 5.1 or 7).
#
#   irm https://raw.githubusercontent.com/r-dimajo/revisor/main/install.ps1 | iex
#
# Environment variables:
#   REVISOR_VERSION       release tag to install (default: latest)
#   REVISOR_INSTALL_DIR   install directory (default: %LOCALAPPDATA%\Programs\revisor)
#   REVISOR_NO_MODIFY_PATH=1   do not add the install directory to the user PATH
#
# Everything runs inside one script block, so a truncated download never runs
# half an installer.

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is very slow with the progress bar
    # PowerShell 5.1 may default to TLS 1.0, which GitHub refuses.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $Repo = 'r-dimajo/revisor'

    # A 32-bit PowerShell on 64-bit Windows reports x86 here and the real CPU in PROCESSOR_ARCHITEW6432.
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    $target = switch ($arch) {
        'AMD64' { 'x86_64-pc-windows-msvc' }
        'ARM64' { 'aarch64-pc-windows-msvc' }
        default { throw "revisor: no prebuilt binary for $arch; build it with: cargo install --locked --git https://github.com/$Repo" }
    }

    $asset = "revisor-$target.zip"
    $base = if ($env:REVISOR_DOWNLOAD_BASE) { $env:REVISOR_DOWNLOAD_BASE.TrimEnd('/') }
            elseif ($env:REVISOR_VERSION) { "https://github.com/$Repo/releases/download/$($env:REVISOR_VERSION)" }
            else { "https://github.com/$Repo/releases/latest/download" }
    $dir = if ($env:REVISOR_INSTALL_DIR) { $env:REVISOR_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\revisor' }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("revisor-install-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host "==> downloading $asset"
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile (Join-Path $tmp $asset)
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset.sha256" -OutFile (Join-Path $tmp 'sum')

        $want = ((Get-Content (Join-Path $tmp 'sum') -Raw).Trim() -split '\s+')[0].ToLower()
        $got = (Get-FileHash (Join-Path $tmp $asset) -Algorithm SHA256).Hash.ToLower()
        if ($want -ne $got) { throw "revisor: checksum mismatch for $asset (expected $want, got $got)" }

        Expand-Archive -Path (Join-Path $tmp $asset) -DestinationPath (Join-Path $tmp 'x') -Force
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $dest = Join-Path $dir 'revisor.exe'
        # A running revisor.exe cannot be overwritten, but it can be renamed;
        # revisor deletes revisor.exe.old when it next starts.
        if (Test-Path $dest) {
            Remove-Item "$dest.old" -Force -ErrorAction SilentlyContinue
            Move-Item $dest "$dest.old" -Force
        }
        Get-ChildItem (Join-Path $tmp 'x') -File | Copy-Item -Destination $dir -Force
        Write-Host " ok installed $dest"

        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (-not $userPath) { $userPath = '' }
        if (-not $env:REVISOR_NO_MODIFY_PATH -and ($userPath -split ';') -notcontains $dir) {
            [Environment]::SetEnvironmentVariable('Path', (($userPath.TrimEnd(';') + ";$dir").TrimStart(';')), 'User')
            $env:Path = "$env:Path;$dir"
            Write-Host " ok added $dir to your PATH (new terminals will see it)"
        }
        & $dest --version
        Write-Host "Run 'revisor' inside a folder of git repositories. Windows Terminal is recommended."
    }
    finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }
}

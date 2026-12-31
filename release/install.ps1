# Installs Headless Studio on 64-bit Windows 10 or 11, for this user only:
#   irm https://github.com/Superwheat/headless-studio/releases/latest/download/install.ps1 | iex
# It needs no administrator. Afterwards Headless Studio keeps itself up to date.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'  # with the bar Windows PowerShell loads many times slower
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $from = 'https://github.com/Superwheat/headless-studio/releases/latest/download'
    if ($env:HEADLESS_STUDIO_FROM) { $from = $env:HEADLESS_STUDIO_FROM }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Headless Studio needs 64-bit Windows.' }

    $file = 'headless-studio-windows-x64.zip'
    $to = Join-Path $env:LOCALAPPDATA 'Programs\Headless Studio'
    $new = "$to.new-$PID"
    New-Item -ItemType Directory -Force $new | Out-Null
    try {
        Write-Host "Downloading $file"
        # Again after a lost connection, which Windows PowerShell may only show by a file that is too short, but not when the server says no.
        foreach ($left in 4..0) {
            try {
                Invoke-WebRequest -UseBasicParsing "$from/$file" -OutFile "$new\$file"
                Invoke-WebRequest -UseBasicParsing "$from/SHA256SUMS" -OutFile "$new\SHA256SUMS"
                $want = Get-Content "$new\SHA256SUMS" | Where-Object { $_ -match "^([0-9a-f]{64}) [ *]$([regex]::Escape($file))$" } | ForEach-Object { $Matches[1] }
                $have = (Get-FileHash -Algorithm SHA256 "$new\$file").Hash
                if ($want -and $have -eq $want) { break }
                $why = "$file arrived damaged. Please run this again."
            } catch {
                if ([int]$_.Exception.Response.StatusCode -ge 400) { throw }
                $why = $_
            }
            if (-not $left) { throw $why }
            Start-Sleep 2
        }
        Expand-Archive "$new\$file" "$new\files"

        # A program at work can be moved away, but not replaced.
        New-Item -ItemType Directory -Force $to | Out-Null
        Get-ChildItem $to -Filter '*.old-*' | Remove-Item -Force -ErrorAction SilentlyContinue
        foreach ($one in Get-ChildItem "$new\files") {
            $there = Join-Path $to $one.Name
            if (Test-Path $there) { Move-Item -Force $there "$there.old-$PID" }
            Move-Item $one.FullName $there
        }
        Get-ChildItem $to -Filter '*.old-*' | Remove-Item -Force -ErrorAction SilentlyContinue
    } finally {
        Remove-Item -Recurse -Force $new -ErrorAction SilentlyContinue
    }
    Write-Host "Installed Headless Studio in $to"

    # Read and written as it is, so that entries such as %USERPROFILE%\bin stay what they are.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($path -split ';') -notcontains $to) {
        $key.SetValue('Path', (($path.TrimEnd(';'), $to | Where-Object { $_ }) -join ';'), 'ExpandString')
        # Tells programs that are open, such as Explorer, that the environment changed.
        [Environment]::SetEnvironmentVariable('HEADLESS_STUDIO_PATH', $null, 'User')
    }
    $key.Close()
    if (($env:Path -split ';') -notcontains $to) { $env:Path = "$env:Path;$to" }

    Write-Host ''
    Write-Host 'Sign in to Roblox once:  renium-headless --sign-in'
    Write-Host 'See whether it works:    renium-headless --try'
}

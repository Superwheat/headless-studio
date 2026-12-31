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
    $id = [guid]::NewGuid().ToString('N')
    $new = "$to.new-$id"
    [void][IO.Directory]::CreateDirectory($new)
    # A hard stop releases the handle but leaves the marker. Never reap a live installer.
    $owner = [IO.File]::Open("$new\.installing", 'CreateNew', 'Write', 'None')
    # Windows PowerShell interprets brackets in -OutFile as wildcards.
    Push-Location -LiteralPath $new
    try {
        foreach ($old in [IO.Directory]::GetParent($new).EnumerateDirectories('Headless Studio.new-*')) {
            if ($old.Name -cnotmatch '^Headless Studio\.new-[0-9a-f]{32}$' -or
                ($old.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
            try {
                [IO.File]::Open("$($old.FullName)\.installing", 'Open', 'Write', 'None').Dispose()
                $old.Delete($true)
            } catch [IO.IOException] {} catch [UnauthorizedAccessException] {}
        }
        Write-Host "Downloading $file"
        # Again after a lost connection, which Windows PowerShell may only show by a file that is too short, but not when the server says no.
        foreach ($left in 4..0) {
            try {
                Invoke-WebRequest -UseBasicParsing "$from/$file" -OutFile $file
                Invoke-WebRequest -UseBasicParsing "$from/SHA256SUMS" -OutFile SHA256SUMS
                $want = @(Get-Content SHA256SUMS | Where-Object { $_ -match "^([0-9a-f]{64}) [ *]$([regex]::Escape($file))$" } | ForEach-Object { $Matches[1] })
                $have = (Get-FileHash -Algorithm SHA256 $file).Hash
                if ($want.Count -eq 1 -and $have -eq $want[0]) { break }
                $why = "$file arrived damaged. Please run this again."
            } catch {
                if ([int]$_.Exception.Response.StatusCode -ge 400) { throw }
                $why = $_
            }
            if (-not $left) { throw $why }
            Start-Sleep 2
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory("$new\$file", "$new\files")
        $names = 'LICENSE.txt', 'libraries.txt', 'renium_backend.dll', 'renium-prep.exe', 'renium-headless.exe', 'build.txt'
        foreach ($name in $names) {
            $part = [IO.FileInfo]::new("$new\files\$name")
            if (-not $part.Exists -or -not $part.Length) { throw "$file is missing $name." }
        }

        $version = (Get-Content -LiteralPath "$new\files\build.txt" -Raw).Trim()
        if ($version -match '^([1-9][0-9]*)([0-9]{3})([0-9]{3})$') {
            $version = '{0}.{1}.{2}' -f $Matches[1], [int]$Matches[2], [int]$Matches[3]
        }
        # A running program can be renamed. Keep each previous file until the
        # whole set is in place, with the build number last.
        [void][IO.Directory]::CreateDirectory($to)
        $lock = [IO.FileStream]::new("$to\.install.lock", [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::Write,
            [IO.FileShare]::None, 4096, [IO.FileOptions]::DeleteOnClose)
        $saved = @()
        $placed = @()
        try {
            foreach ($name in $names) {
                $there = "$to\$name"
                if ([IO.File]::Exists($there)) {
                    [IO.File]::Move($there, "$there.old-$id")
                    $saved += $there
                }
                [IO.File]::Move("$new\files\$name", $there)
                $placed += $name
            }
            Get-ChildItem -LiteralPath $to -Filter '*.old-*' -File -ErrorAction SilentlyContinue | Where-Object {
                $_.Name -match '^(.+)\.old-(\d+|[0-9a-f]{32})$' -and $names -contains $Matches[1]
            } | Remove-Item -Force -ErrorAction SilentlyContinue
        } catch {
            foreach ($name in $placed) { [IO.File]::Move("$to\$name", "$new\files\$name") }
            foreach ($there in $saved) { [IO.File]::Move("$there.old-$id", $there) }
            throw
        } finally {
            $lock.Dispose()
        }
    } finally {
        Pop-Location
        $owner.Dispose()
        Remove-Item -LiteralPath $new -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host "Installed Headless Studio $version in $to"

    # Read and written as it is, so that entries such as %USERPROFILE%\bin stay what they are.
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try {
        $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        if (($path -split ';') -notcontains $to) {
            $key.SetValue('Path', (($path.TrimEnd(';'), $to | Where-Object { $_ }) -join ';'), 'ExpandString')
            # Notify Explorer without removing an existing user variable.
            [Environment]::SetEnvironmentVariable("HEADLESS_STUDIO_PATH_$id", $null, 'User')
        }
    } finally {
        $key.Close()
    }
    if (($env:Path -split ';') -notcontains $to) { $env:Path = "$env:Path;$to" }

    Write-Host ''
    Write-Host 'Sign in to Roblox once:  renium-headless --sign-in'
    Write-Host 'See whether it works:    renium-headless --try'
}

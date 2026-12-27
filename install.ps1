# Installs Mest for the current user. Usage: irm https://meslanaa.github.io/mest/install.ps1 | iex
# Set $env:MEST_HOME first to choose another folder.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Mest needs 64-bit Windows.' }
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $target = if ($env:MEST_HOME) { $env:MEST_HOME } else { Join-Path $env:LOCALAPPDATA 'Mest' }
    if ((Test-Path $target) -and (Get-ChildItem $target -Force | Select-Object -First 1) -and -not (Test-Path (Join-Path $target 'bin\mest.exe'))) {
        throw "$target holds other files. Set `$env:MEST_HOME to another folder."
    }
    $name = 'mest-x86_64-pc-windows-msvc.zip'
    $url = "https://github.com/Meslanaa/mest/releases/latest/download/$name"
    $temp = Join-Path ([IO.Path]::GetTempPath()) "mest-install-$PID"
    New-Item -ItemType Directory -Force $temp | Out-Null
    try {
        Write-Host 'Downloading Mest...'
        Invoke-WebRequest $url -OutFile "$temp\$name" -UseBasicParsing
        Invoke-WebRequest "$url.sha256" -OutFile "$temp\sha256" -UseBasicParsing
        $wanted = (Get-Content "$temp\sha256" -Raw).Trim().Split(' ')[0]
        if ((Get-FileHash "$temp\$name" -Algorithm SHA256).Hash -ne $wanted) { throw 'The download is damaged. Nothing was installed, try again.' }
        Write-Host "Unpacking to $target"
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory("$temp\$name", "$temp\new")
        if (Test-Path $target) { Remove-Item -Recurse -Force $target }
        New-Item -ItemType Directory -Force (Split-Path $target) | Out-Null
        Move-Item "$temp\new\mest" $target
    } finally { Remove-Item -Recurse -Force $temp -ErrorAction SilentlyContinue }
    $bin = Join-Path $target 'bin'
    # Read and write the raw value, so entries such as %LOCALAPPDATA% stay as they are.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($path -split ';') -notcontains $bin) {
        $key.SetValue('Path', ((@($path.TrimEnd(';'), $bin) | Where-Object { $_ }) -join ';'), 'ExpandString')
        # Setting any variable this way tells running programs that the environment changed.
        [Environment]::SetEnvironmentVariable('MEST_INSTALL', $null, 'User')
    }
    $key.Close()
    if (($env:Path -split ';') -notcontains $bin) { $env:Path = "$env:Path;$bin" }
    & "$bin\mest.exe" --version
    $where = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $tools = if (Test-Path $where) { & $where -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath }
    if (-not $tools) {
        Write-Host 'One more step: Mest needs the C++ build tools. Install "Desktop development with C++" from'
        Write-Host 'https://visualstudio.microsoft.com/visual-cpp-build-tools/'
    }
    Write-Host 'Ready. Try: mest new hello'
}

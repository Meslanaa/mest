# Builds the Mest toolchain and puts it in <BuildDir>\mest, ready to zip.
# Usage: powershell -ExecutionPolicy Bypass -File src\tools\mest\package.ps1
param(
    [string]$BuildDir,
    # Leave some cores free if you want to keep using the computer.
    [int]$Jobs = [Environment]::ProcessorCount
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path "$PSScriptRoot\..\..\..").Path
if (-not $BuildDir) { $BuildDir = "$repo\build" }
$t = 'x86_64-pc-windows-msvc'
$s = "$BuildDir\$t\stage1"; $out = "$BuildDir\mest"
$log = "$BuildDir\mest-package.log"
New-Item -ItemType Directory -Force $BuildDir | Out-Null
Set-Location $repo
Set-Content $log ''

function Invoke-Build {
    # The build prints its progress on stderr, which PowerShell would take for an error.
    $ErrorActionPreference = 'Continue'
    & python x.py build --config src/tools/mest/bootstrap.toml --build-dir $BuildDir --jobs $Jobs --stage 1 @args *>> $log
    if ($LASTEXITCODE) { Get-Content $log -Tail 40; throw "the build failed, see $log" }
}
# Leftovers of the other library variant can mix into the result, so each one starts clean.
function Clear-Std {
    $d = "$BuildDir\$t\stage1-std"
    if (Test-Path -LiteralPath $d) { Remove-Item -Recurse -Force -LiteralPath $d }
}
function Copy-Std($to) {
    $lib = "$s\lib\rustlib\$t\lib"
    foreach ($m in Get-ChildItem "$lib\*.rmeta") {
        if (-not (Test-Path "$lib\$($m.BaseName).rlib")) { throw "$($m.Name) has no matching rlib: mixed library builds" }
    }
    New-Item -ItemType Directory -Force "$to\lib\rustlib\$t" | Out-Null
    Copy-Item -Recurse $lib "$to\lib\rustlib\$t\"
}

if (Test-Path -LiteralPath $out) {
    if (-not (Test-Path "$out\bin\rustc.exe")) { throw "$out exists and is not a Mest build" }
    Remove-Item -Recurse -Force -LiteralPath $out
}
Write-Host 'Building the compiler, the library, cargo and rustdoc'
Clear-Std
Invoke-Build library src/tools/cargo src/tools/rustdoc
New-Item -ItemType Directory -Force "$out\bin" | Out-Null
Copy-Item "$s\bin\*.exe", "$s\bin\*.dll", "$BuildDir\$t\stage1-tools-bin\cargo.exe" "$out\bin"
Copy-Std $out

# The small library only leaves out the backtrace printer. The `optimize_for_size` feature is
# not used: it made sorting 6 times slower.
# rust.backtrace has to be off as well, or the build adds the feature back.
Write-Host 'Building the small library'
Clear-Std
Invoke-Build library --set rust.backtrace=false --set 'rust.std-features=[\"panic-unwind\"]'
Copy-Std "$out\lib\mest-small"

Write-Host 'Building the mest command'
$env:RUSTC = "$out\bin\rustc.exe"
$ErrorActionPreference = 'Continue'
& "$out\bin\cargo.exe" build --release -q --manifest-path src\tools\mest\Cargo.toml --target-dir "$BuildDir\mest-cli"
if ($LASTEXITCODE) { throw 'the mest command failed to build' }
& "$out\bin\cargo.exe" build --release -q --manifest-path src\tools\mest\init\Cargo.toml --config src\tools\mest\init\cargo-config.toml --target-dir "$BuildDir\mest-init"
if ($LASTEXITCODE) { throw 'the installer failed to build' }
$ErrorActionPreference = 'Stop'
Remove-Item Env:RUSTC
Copy-Item "$BuildDir\mest-cli\release\mest.exe" "$out\bin"

# Debug files of the library are only useful for working on the library itself.
Get-ChildItem $out -Recurse -Filter *.pdb | Remove-Item
Copy-Item LICENSE-MIT, LICENSE-APACHE, COPYRIGHT $out
Copy-Item LICENSES $out -Recurse
Copy-Item src\llvm-project\LICENSE.TXT "$out\LICENSES\LLVM.txt"
Copy-Item src\tools\mest\GUIDE.md $out
Copy-Item src\tools\mest\examples $out -Recurse
Write-Host "Done: $out, installer: $BuildDir\mest-init\release\mest-init.exe"

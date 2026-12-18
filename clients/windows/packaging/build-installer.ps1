<#
.SYNOPSIS
  Build the installer of Freefall for Windows (GPU edition): an x64 MSI with
  the app (freefall-ui.exe) and the bundled brain.

.DESCRIPTION
  The same recipe as build-msi.ps1 (upstream's installer for the command-line
  client), for this edition's app, and able to run on an Arm64 PC:

  1. cargo build --locked --release --target x86_64-pc-windows-msvc of freefall-ui.
  2. The python.org Windows embeddable Python for x64 (pinned version and
     SHA-256), every binary checked for its expected signature.
  3. The brain's dependencies from the hash lock scripts\brain-lock-windows.txt
     (--require-hashes --no-deps, wheels only, PyPI only), fetched for
     win_amd64 whatever this PC is, then the brain itself, built offline with
     the setuptools the lock names.
  4. WiX Toolset 5 (pinned) builds out\Freefall-Windows-GPU-<version>-x64.msi.

  It builds a file. It does not sign, upload or publish anything. The bundled
  x64 Python is run once here (to compile byte-code and to prove the brain
  imports); on an Arm64 PC that goes through Windows' x64 emulation.

  Not bundled: the speech-to-text extra (onnxruntime) and Ollama. Local speech
  and local models are installed from the app.

.EXAMPLE
  powershell -File clients\windows\packaging\build-installer.ps1 -HostPython .venv\Scripts\python.exe -Dotnet C:\tools\dotnet\dotnet.exe
#>
param(
  [ValidatePattern('^3\.\d+\.\d+$')] [string] $PythonVersion = "3.13.17",
  [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $PythonSha256 = "9e35319bffedab8b36ad44d8f377cb4f1733bcec257a0b6d04d94f01486ddb38",
  # A full Python of the same major.minor that runs pip (any architecture).
  [string] $HostPython = "python",
  [string] $Dotnet = "dotnet",
  [ValidatePattern('^\d+\.\d+\.\d+$')] [string] $Version = "0.1.0",
  [string] $WixVersion = "5.0.2"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Here = $PSScriptRoot
$Root = (Resolve-Path -LiteralPath (Join-Path $Here "..\..\..")).Path
$Out = Join-Path $Here "out"
$Stage = Join-Path $Out "stage-gpu"
$Triple = "x86_64-pc-windows-msvc"

if (Test-Path -LiteralPath $Stage) { Remove-Item -LiteralPath $Stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path (Join-Path $Stage "bin"), (Join-Path $Stage "brain") | Out-Null

Write-Host "1/4 app (release, $Triple)"
# No build-machine paths in the binary: panic locations name the checkout and
# the cargo registry (which holds the user name); map both to neutral names.
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME ".cargo" }
$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "clients\target" }
$PreviousRustFlags = $env:RUSTFLAGS
try {
  # +crt-static: the Visual C++ runtime is linked into the exe. Without it the
  # app needs vcruntime140.dll on the PC and does not start where the Visual
  # C++ Redistributable was never installed (the first x64 test: no tray icon).
  $env:RUSTFLAGS = "--remap-path-prefix=$Root=freefall --remap-path-prefix=$CargoHome=cargo -C target-feature=+crt-static"
  $env:FREEFALL_EDITION_VERSION = $Version  # the number Settings > Updates shows
  cargo build --locked --release --target $Triple --manifest-path (Join-Path $Root "clients\Cargo.toml") -p freefall-windows --bin freefall-ui
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
} finally {
  $env:RUSTFLAGS = $PreviousRustFlags
}
Copy-Item -LiteralPath (Join-Path $TargetDir "$Triple\release\freefall-ui.exe") -Destination (Join-Path $Stage "bin")
# The app must start on a PC with nothing else installed: fail the build if it
# still asks for the Visual C++ runtime.
$ExeText = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Join-Path $Stage "bin\freefall-ui.exe")))
if ($ExeText -match '(?i)vcruntime140|msvcp140') { throw "freefall-ui.exe still needs the Visual C++ runtime DLLs" }

Write-Host "2/4 python.org embeddable Python $PythonVersion (x64), checked and signed"
$PythonUrl = "https://www.python.org/ftp/python/$PythonVersion/python-$PythonVersion-embed-amd64.zip"
$Archive = Join-Path $Out "python-embed-amd64.zip"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Invoke-WebRequest -Uri $PythonUrl -OutFile $Archive -UseBasicParsing
$Actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $Archive).Hash
if ($Actual -ne $PythonSha256.ToUpperInvariant()) { throw "Python archive SHA-256 is $Actual, expected $PythonSha256" }
$PyDir = Join-Path $Stage "brain\python"
function Get-FullDir([string] $Path) {
  [IO.Path]::GetFullPath($Path).Replace('/', '\').TrimEnd('\')
}
$PyDirFull = Get-FullDir $PyDir
Expand-Archive -LiteralPath $Archive -DestinationPath $PyDir
$Python = Join-Path $PyDir "python.exe"
if (-not (Test-Path -LiteralPath $Python)) { throw "the archive has no python.exe (use the embed-amd64 zip)" }
# The same signer check as build-msi.ps1: exact certificate thumbprints and
# common names, never a substring. The SHA-256 pin above fixes the files.
$PsfName = "Python Software Foundation"
$PsfThumbprints = @(
  "BC3C0F36FC89EE2CAB2F6A91C724C8C0DB625032",  # python.exe, the core DLLs and the .pyd files
  "D168B1A7474EF0190D23B7CABEB4482986ED73F6",  # libcrypto-3.dll, libssl-3.dll
  "36168EE17C1A240517388540C903BB6717DD2563"   # libffi-8.dll
)
$MsSigners = @{
  "2650247AC56048BC7928663C02733D25898A1D6E" = "Microsoft Windows Software Compatibility Publisher"  # embedded
  "AD714D3C4B2B794A95441375C954130E9109EF4C" = "Microsoft Windows"  # Windows system catalog
}
$MsFiles = @("vcruntime140.dll", "vcruntime140_1.dll")
$PeFilter = { $_.Extension -in @(".exe", ".dll", ".pyd") }
$SimpleName = [System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName
$PyBinaries = @(Get-ChildItem -LiteralPath $PyDir -Recurse -File | Where-Object $PeFilter)
if ($PyBinaries.Count -lt 10) { throw "too few binaries in the embeddable Python ($($PyBinaries.Count))" }
$Unexpected = @()
foreach ($f in $PyBinaries) {
  $sig = Get-AuthenticodeSignature -LiteralPath $f.FullName
  $cert = $sig.SignerCertificate
  $cn = if ($cert) { $cert.GetNameInfo($SimpleName, $false) } else { "" }
  $thumb = if ($cert) { $cert.Thumbprint.ToUpperInvariant() } else { "" }
  if ($MsFiles -ccontains $f.Name -and (Get-FullDir $f.DirectoryName) -eq $PyDirFull) {
    $ok = $sig.Status -eq "Valid" -and $MsSigners.ContainsKey($thumb) -and $cn -ceq $MsSigners[$thumb]
  } else {
    $ok = $sig.Status -eq "Valid" -and $cn -ceq $PsfName -and $PsfThumbprints -ccontains $thumb
  }
  if (-not $ok) {
    $Unexpected += "$($f.Name): status $($sig.Status), signer '$cn', thumbprint $thumb"
  }
}
if ($Unexpected.Count -gt 0) {
  foreach ($line in $Unexpected) { Write-Host "unexpected signature: $line" }
  throw "$($Unexpected.Count) file(s) in the embeddable Python have an unexpected signature"
}
# The ._pth file is the whole sys.path of an embeddable Python.
$Pth = @(Get-ChildItem -LiteralPath $PyDir -Filter "python*._pth")
if ($Pth.Count -ne 1) { throw "expected one python*._pth file, found $($Pth.Count)" }
$StdlibZip = $Pth[0].BaseName + ".zip"
Set-Content -LiteralPath $Pth[0].FullName -Encoding ascii -Value @($StdlibZip, ".", "Lib\site-packages", "import site")
$SitePackages = Join-Path $PyDir "Lib\site-packages"
New-Item -ItemType Directory -Force -Path $SitePackages | Out-Null

Write-Host "3/4 brain and its hash-locked dependencies (win_amd64 wheels only)"
$Want = ($PythonVersion -split '\.')[0..1] -join '.'
$HostMinor = (& $HostPython -c "import sys; print('%d.%d' % sys.version_info[:2])").Trim()
if ($LASTEXITCODE -ne 0) { throw "cannot run the host Python '$HostPython'" }
if ($HostMinor -ne $Want) { throw "the host Python is $HostMinor; it must be $Want, like the embeddable Python" }
$Lock = Join-Path $Root "scripts\brain-lock-windows.txt"
$LockTool = Join-Path $Root "scripts\dmg_brain.py"
Get-ChildItem env: | Where-Object { $_.Name -like "PIP_*" } | ForEach-Object { Remove-Item -LiteralPath "env:$($_.Name)" }
$env:PIP_CONFIG_FILE = "nul"
$env:PIP_NO_INPUT = "1"
& $HostPython -I $LockTool check-lock --target windows
if ($LASTEXITCODE -ne 0) { throw "scripts\brain-lock-windows.txt does not match pyproject.toml" }
$Common = @("-I", "-m", "pip", "install", "--disable-pip-version-check", "--no-cache-dir", "--no-compile",
  "--no-warn-script-location", "--no-deps")
$Hashed = @("--require-hashes", "--only-binary", ":all:", "--index-url", "https://pypi.org/simple")
# The wheels for the PC the installer is for, not for the one building it.
$ForX64 = @("--platform", "win_amd64", "--python-version", $Want, "--implementation", "cp")
$Report = Join-Path $Out "pip-report-gpu.json"
& $HostPython @Common @Hashed @ForX64 -r $Lock --target $SitePackages --report $Report
if ($LASTEXITCODE -ne 0) { throw "pip could not install the locked wheels" }
& $HostPython -I $LockTool check-report --target windows --report $Report
if ($LASTEXITCODE -ne 0) { throw "pip installed something that is not an exact pin" }
# The brain itself: a pure-Python wheel, built offline in a throwaway venv
# that holds only the setuptools the lock names (hash-checked).
$BuildVenv = Join-Path $Out "build-venv-gpu"
if (Test-Path -LiteralPath $BuildVenv) { Remove-Item -LiteralPath $BuildVenv -Recurse -Force }
& $HostPython -I -m venv $BuildVenv
if ($LASTEXITCODE -ne 0) { throw "cannot create the build venv" }
$Pip = Join-Path $BuildVenv "Scripts\python.exe"
$LockLines = [IO.File]::ReadAllLines($Lock)
$First = -1
for ($i = 0; $i -lt $LockLines.Count; $i++) { if ($LockLines[$i] -match '^setuptools==') { $First = $i; break } }
if ($First -lt 0) { throw "the lock has no setuptools pin" }
$Last = $First
while ($Last + 1 -lt $LockLines.Count -and $LockLines[$Last + 1] -match '^\s+--hash=') { $Last++ }
$SetuptoolsReq = Join-Path $Out "setuptools-lock.txt"
[IO.File]::WriteAllLines($SetuptoolsReq, $LockLines[$First..$Last])
& $Pip @Common @Hashed -r $SetuptoolsReq
if ($LASTEXITCODE -ne 0) { throw "pip could not install the locked setuptools into the build venv" }
$WheelDir = Join-Path $Out "wheel-gpu"
if (Test-Path -LiteralPath $WheelDir) { Remove-Item -LiteralPath $WheelDir -Recurse -Force }
& $Pip -I -m pip wheel --disable-pip-version-check --no-cache-dir --no-deps --no-build-isolation --no-index -w $WheelDir $Root
if ($LASTEXITCODE -ne 0) { throw "building the brain's wheel failed" }
$Wheel = @(Get-ChildItem -LiteralPath $WheelDir -Filter "freefall-*-py3-none-any.whl")
if ($Wheel.Count -ne 1) { throw "expected one pure-Python freefall wheel, found $($Wheel.Count)" }
& $Pip @Common --no-index --target $SitePackages $Wheel[0].FullName
if ($LASTEXITCODE -ne 0) { throw "pip install of the brain failed" }
Remove-Item -LiteralPath $BuildVenv -Recurse -Force
Get-ChildItem -LiteralPath $SitePackages -Recurse -Filter "direct_url.json" | Remove-Item -Force
# Leave out what the brain never runs (the same list as build-msi.ps1).
$Pruned = @()
foreach ($Pattern in @("setuptools", "setuptools-*.dist-info", "_distutils_hack", "distutils-precedence.pth",
    "adodbapi", "isapi", "pythonwin", "win32com", "win32comext", "pythoncom.py",
    "win32\Demos", "win32\test", "win32\scripts", "win32\include", "win32\libs")) {
  foreach ($Item in @(Get-Item -Path (Join-Path $SitePackages $Pattern) -ErrorAction SilentlyContinue)) {
    Remove-Item -LiteralPath $Item.FullName -Recurse -Force
    $Pruned += $Item.Name
  }
}
$Win32Keep = @("win32api.pyd", "win32job.pyd", "_win32sysloader.pyd")
$Win32Dir = Join-Path $SitePackages "win32"
if (-not (Test-Path -LiteralPath (Join-Path $Win32Dir "win32api.pyd"))) { throw "pywin32's win32\win32api.pyd is missing: its layout changed" }
foreach ($Item in @(Get-ChildItem -LiteralPath $Win32Dir -File | Where-Object $PeFilter | Where-Object { $Win32Keep -notcontains $_.Name }) +
    @(Get-ChildItem -LiteralPath (Join-Path $SitePackages "pywin32_system32") -File -Filter "pythoncom*.dll")) {
  Remove-Item -LiteralPath $Item.FullName -Force
  $Pruned += $Item.Name
}
if (-not ($Pruned -contains "setuptools" -and $Pruned -contains "pythonwin")) {
  throw "setuptools or pywin32's pythonwin was not found to leave out: check the prune list ($($Pruned -join ', '))"
}
Write-Host "left out ($($Pruned.Count)): $($Pruned -join ', ')"
foreach ($Scripts in @((Join-Path $SitePackages "bin"), (Join-Path $PyDir "Scripts"))) {
  if (Test-Path -LiteralPath $Scripts) { Remove-Item -LiteralPath $Scripts -Recurse -Force }
}
Get-ChildItem -LiteralPath $PyDir -Recurse -Directory -Filter "__pycache__" | Remove-Item -Recurse -Force
& $Python -I -B -m compileall -f -q -j 0 --invalidation-mode unchecked-hash -s $PyDir -p "brain\python" (Join-Path $PyDir "Lib")
if ($LASTEXITCODE -ne 0) { throw "compileall failed" }
& $Python -I -B -c "import freefall, freefall.cli, sys, platform; print('brain', freefall.__name__, sys.version.split()[0], platform.machine())"
if ($LASTEXITCODE -ne 0) { throw "the bundled brain does not import" }
& $Python -I -B -c "import pywintypes, win32api, win32con, win32job, mcp.os.win32.utilities; print('pywin32 ok')"
if ($LASTEXITCODE -ne 0) { throw "pywin32 as pruned does not import" }
& $Python -I -B -m freefall.cli serve --help | Out-Null
if ($LASTEXITCODE -ne 0) { throw "the bundled brain's serve command does not start" }

function Test-Ascii([string] $Text) { -not @($Text.ToCharArray() | Where-Object { [int] $_ -gt 127 }) }
Copy-Item -LiteralPath (Join-Path $Root "LICENSE") -Destination (Join-Path $Stage "LICENSE.txt")
$LicenseText = [IO.File]::ReadAllText((Join-Path $Root "LICENSE"))
if (-not (Test-Ascii $LicenseText)) { throw "LICENSE must be ASCII for the RTF license page" }
$LicenseRtf = Join-Path $Out "license-gpu.rtf"
$Body = $LicenseText.Replace('\', '\\').Replace('{', '\{').Replace('}', '\}') -replace "`r?`n", "\par`r`n"
[IO.File]::WriteAllText($LicenseRtf, "{\rtf1\ansi\deff0{\fonttbl{\f0 Tahoma;}}\f0\fs16 " + $Body + "}", [Text.Encoding]::ASCII)

# Nothing in the package may name the checkout, the stage folder or (in the
# files built here) the cargo home: fail the build if any file does.
$Needles = @($Root, $Stage) | ForEach-Object { $_; $_.Replace('\', '/') } | Select-Object -Unique
$CargoNeedles = @($CargoHome) | ForEach-Object { $_; $_.Replace('\', '/') } | Select-Object -Unique
$Own = @(Get-ChildItem -LiteralPath (Join-Path $Stage "bin") -Recurse -File) +
  @(Get-ChildItem -LiteralPath $SitePackages -Directory | Where-Object { $_.Name -eq "freefall" -or $_.Name -like "freefall-*.dist-info" } |
    Get-ChildItem -Recurse -File)
if ($Own.Count -lt 3) { throw "the files to check for the cargo home were not found" }
$Hits = @(Get-ChildItem -LiteralPath $Stage -Recurse -File | Select-String -SimpleMatch -Pattern $Needles -List) +
  @($Own | Select-String -SimpleMatch -Pattern $CargoNeedles -List)
if ($Hits) {
  $Hits | ForEach-Object { Write-Host "build path in: $($_.Path)" }
  throw "build-machine paths left in the package (see above)"
}

$Unsigned = @(Get-ChildItem -LiteralPath $Stage -Recurse -File | Where-Object $PeFilter |
  Where-Object { (Get-AuthenticodeSignature -LiteralPath $_.FullName).Status -ne "Valid" })
Write-Host "not signed ($($Unsigned.Count)):"
$Unsigned | ForEach-Object { Write-Host "  $($_.FullName.Substring($Stage.Length + 1))" }

Write-Host "4/4 MSI (WiX $WixVersion)"
$Tools = Join-Path $Out ("tools\wix-" + [Uri]::EscapeDataString($WixVersion))
if (-not (Test-Path -LiteralPath (Join-Path $Tools "wix.exe"))) {
  & $Dotnet tool install --tool-path $Tools wix --version $WixVersion
  if ($LASTEXITCODE -ne 0) { throw "cannot install WiX $WixVersion" }
}
$Wix = Join-Path $Tools "wix.exe"
$Msi = Join-Path $Out "Freefall-Windows-GPU-$Version-x64.msi"
$UiExt = "WixToolset.UI.wixext/$WixVersion"
Push-Location -LiteralPath $Out
try {
  & $Wix extension add $UiExt
  if ($LASTEXITCODE -ne 0) { throw "cannot add $UiExt" }
  & $Wix build (Join-Path $Here "FreefallGpu.wxs") -arch x64 -ext $UiExt `
    -d "Version=$Version" -d "StageDir=$Stage" -d "LicenseRtf=$LicenseRtf" -o $Msi
  if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
} finally {
  Pop-Location
}

$Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Msi).Hash
$Size = [math]::Round((Get-Item -LiteralPath $Msi).Length / 1MB, 1)
Write-Host "built $Msi ($Size MB)"
Write-Host "sha256 $Hash"
Write-Host "Not signed and not published. Install for a test with: msiexec /i `"$Msi`""

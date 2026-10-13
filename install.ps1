<#PSScriptInfo
.VERSION 1.0.0
.GUID 8f3b2e1a-4c7d-4a9e-8b6f-1e2d3c4a5b6c
.AUTHOR ritchegerona
.COMPANYNAME nova
.COPYRIGHT (c) 2026 ritchegerona. All rights reserved.
.TAGS nova, installer, rust, ai, agent
.PROJECTURI https://github.com/ritchegerona/Nova
.LICENSEURI https://github.com/ritchegerona/Nova/blob/master/LICENSE
.ICONURI https://raw.githubusercontent.com/ritchegerona/Nova/master/assets/icon.png
.EXTERNALMODULEDEPENDENCIES
.REQUIREDSCRIPTS
.EXTERNALSCRIPTDEPENDENCIES
.RELEASENOTES Initial release of Windows installer
#>

<#
.SYNOPSIS
    nova — unified Windows installer (irm | iex)
    irm https://raw.githubusercontent.com/ritchegerona/Nova/master/install.ps1 | iex

.DESCRIPTION
    Installs: Rust toolchain, git, OpenSSL, Visual Studio Build Tools (MSVC),
    Python toolkit deps (cracking engine), Chromium/Edge, nova binary.
    Builds from `master` so every install gets the latest release.

.NOTES
    Requires: Windows 10/11, PowerShell 5.1+ or PowerShell 7+
    Run in an elevated (Admin) session for system dependency installation.
#>

#requires -Version 5.1
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Continue'

# ── Configuration ──────────────────────────────────────────────────────────
$REPO           = "ritchegerona/Nova"
$INSTALL_DIR    = "$env:USERPROFILE\.cargo\bin"
$BUILD_DIR      = "$env:TEMP\nova-build-$PID"
$MIN_RUST_VER   = [version]"1.75.0"
$MIN_PYTHON_VER = [version]"3.9.0"
$RUSTUP_URL     = "https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe"
$OPENSSL_URL    = "https://github.com/openssl/openssl/releases/download/openssl-3.2.2/openssl-3.2.2-x86_64-windows.zip"

# ── Helpers ────────────────────────────────────────────────────────────────
function Log   { param($msg) Write-Host "[$(Get-Date -Format HH:mm:ss)] $msg" -ForegroundColor Green }
function Warn  { param($msg) Write-Host "[$(Get-Date -Format HH:mm:ss)] $msg" -ForegroundColor Yellow }
function Error { param($msg) Write-Host "[$(Get-Date -Format HH:mm:ss)] $msg" -ForegroundColor Red }
function Die   { param($msg) Error $msg; exit 1 }

function HasCmd($cmd) { (Get-Command $cmd -ErrorAction SilentlyContinue) -ne $null }

function Test-RustVersion {
    if (-not (HasCmd cargo)) { return $false }
    try {
        $ver = (cargo --version) -replace '^cargo\s+', ''
        [version]$ver -ge $MIN_RUST_VER
    } catch { $false }
}

function Test-PythonVersion {
    foreach ($cmd in @('python', 'python3', 'py')) {
        if (HasCmd $cmd) {
            try {
                $ver = (& $cmd --version 2>&1) -replace '^Python\s+', ''
                [version]$ver -ge $MIN_PYTHON_VER
                return $true
            } catch { }
        }
    }
    return $false
}

function Get-PythonCmd {
    foreach ($cmd in @('python', 'python3', 'py')) {
        if (HasCmd $cmd) { return $cmd }
    }
    return $null
}

function Permanently-AddToPath($path) {
    try {
        $current = [Environment]::GetEnvironmentVariable("Path", "User")
        if ($current -notlike "*$path*") {
            [Environment]::SetEnvironmentVariable("Path", "$current;$path", "User")
            Log "Added $path to User PATH (permanent)"
        }
    } catch {
        Warn "Could not permanently add $path to PATH — add it manually"
    }
}

# ── 1. Ensure git ──────────────────────────────────────────────────────────
if (HasCmd git) {
    Log "git found"
} else {
    Log "Installing git via winget..."
    if (HasCmd winget) {
        winget install --id Git.Git --silent --accept-source-agreements --accept-package-agreements
    } else {
        Die "git not found and winget unavailable. Install git manually from https://git-scm.com/download/win"
    }
    if (-not (HasCmd git)) { Die "git install failed" }
}

# ── 2. Ensure Rust toolchain ───────────────────────────────────────────────
if (Test-RustVersion) {
    $v = (cargo --version) -replace '^cargo\s+', ''
    Log "Rust $v OK (≥ $MIN_RUST_VER)"
} else {
    Log "Installing Rust (rustup-init.exe)..."
    $rustupExe = "$env:TEMP\rustup-init.exe"
    try {
        Invoke-WebRequest -Uri $RUSTUP_URL -OutFile $rustupExe -UseBasicParsing
        # --profile default includes rustc, cargo, std; needed for nova build
        & $rustupExe -y --profile default --default-toolchain stable
        Remove-Item -Force $rustupExe -ErrorAction SilentlyContinue
    } catch {
        Die "Failed to install Rust: $_"
    }
    # Refresh PATH for this session
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    if (-not (Test-RustVersion)) {
        Die "Rust installed but cargo not found in PATH. Restart your shell and re-run."
    }
    Permanently-AddToPath "$env:USERPROFILE\.cargo\bin"
}

# ── 3. Ensure OpenSSL (required by reqwest/TLS on Windows) ────────────────
function Test-OpenSSL {
    # Check for openssl DLLs commonly installed by vcpkg or Git for Windows
    $paths = @(
        "$env:ProgramFiles\OpenSSL-Win64\bin",
        "$env:ProgramFiles(x86)\OpenSSL-Win32\bin",
        "$env:USERPROFILE\.vcpkg\installed\x64-windows\bin",
        "$env:ProgramFiles\Git\usr\bin",
    )
    foreach ($p in $paths) {
        if (Test-Path (Join-Path $p "libcrypto-3.dll")) { return $true }
        if (Test-Path (Join-Path $p "libssl-3.dll")) { return $true }
    }
    return $false
}

if (Test-OpenSSL) {
    Log "OpenSSL found"
} else {
    Log "OpenSSL not found — installing OpenSSL 3.2.2 for Windows (required by nova TLS)..."
    $zipPath = "$env:TEMP\openssl-windows.zip"
    try {
        Invoke-WebRequest -Uri $OPENSSL_URL -OutFile $zipPath -UseBasicParsing
        Expand-Archive -Path $zipPath -DestinationPath "$env:TEMP\openssl-install" -Force
        $sslDir = "$env:ProgramFiles\OpenSSL-Win64"
        New-Item -ItemType Directory -Force -Path $sslDir | Out-Null
        Copy-Item -Path "$env:TEMP\openssl-install\*\bin\*" -Destination "$sslDir\bin\" -Force -ErrorAction SilentlyContinue
        Copy-Item -Path "$env:TEMP\openssl-install\*\lib\*" -Destination "$sslDir\lib\" -Force -ErrorAction SilentlyContinue
        Copy-Item -Path "$env:TEMP\openssl-install\*\include\*" -Destination "$sslDir\include\" -Force -ErrorAction SilentlyContinue
        Remove-Item -Force $zipPath -ErrorAction SilentlyContinue
        Remove-Item -Recurse -Force "$env:TEMP\openssl-install" -ErrorAction SilentlyContinue
        $env:OPENSSL_DIR = $sslDir
        [Environment]::SetEnvironmentVariable("OPENSSL_DIR", $sslDir, "User")
        Permanently-AddToPath "$sslDir\bin"
        Log "OpenSSL installed to $sslDir"
    } catch {
        Warn "OpenSSL auto-install failed: $_"
        Warn "Install OpenSSL manually: https://slproweb.com/products/Win32OpenSSL.html"
        Warn "Then set OPENSSL_DIR and add OpenSSL/bin to PATH"
    }
}

# ── 4. Python 3.9+ check (needed for cracking toolkit) ─────────────────────
if (Test-PythonVersion) {
    $pyCmd = Get-PythonCmd
    $v = (& $pyCmd --version 2>&1) -replace '^Python\s+', ''
    Log "Python $v OK (≥ $MIN_PYTHON_VER) via $pyCmd"
} else {
    Warn "Python ≥ $MIN_PYTHON_VER not found — cracking toolkit will not work until installed."
    Warn "Install from https://www.python.org then run:"
    Warn "  pip install numpy scikit-learn onnxruntime llama-cpp-python pytest mypy ruff"
}

# ── 5. Ensure Visual Studio Build Tools (MSVC) ─────────────────────────────
function Ensure-BuildTools {
    # Check if MSVC is already available (cl.exe in PATH or VS installed)
    if (HasCmd cl) {
        Log "MSVC (cl.exe) found in PATH"
        return
    }
    # Check for VS Build Tools / Community / Professional / Enterprise
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $vcPath = & $vswhere -latest -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($vcPath) {
            $vcVars = Join-Path $vcPath "VC\Auxiliary\Build\vcvars64.bat"
            if (Test-Path $vcVars) {
                Log "Found Visual Studio at $vcPath — setting up MSVC environment"
                & "$vcVars" | Out-Null
                $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
                return
            }
        }
    }

    # Not found — install Build Tools via winget
    Warn "MSVC not found. nova requires the MSVC toolchain (cl.exe, link.exe)."
    if (-not (HasCmd winget)) {
        Die "winget not available. Install Visual Studio Build Tools manually from https://visualstudio.microsoft.com/downloads/#build-tools-for-visual-studio-2022"
    }
    Log "Installing Visual Studio Build Tools 2022 via winget (requires Admin)..."
    try {
        winget install --id Microsoft.VisualStudio.2022.BuildTools `
            --silent `
            --accept-source-agreements `
            --accept-package-agreements `
            --custom "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
    } catch {
        Die "Failed to install Build Tools: $_"
    }

    # Refresh environment after install
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $vcPath = & $vswhere -latest -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($vcPath) {
            $vcVars = Join-Path $vcPath "VC\Auxiliary\Build\vcvars64.bat"
            if (Test-Path $vcVars) {
                Log "Setting up MSVC environment from freshly installed Build Tools"
                & "$vcVars" | Out-Null
                $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
            }
        }
    }

    if (-not (HasCmd cl)) {
        Die "Build Tools installed but cl.exe not found in PATH. Restart your shell as Administrator and re-run."
    }
    Log "MSVC toolchain ready"
}
Ensure-BuildTools

# ── 6. Chromium/Edge check ─────────────────────────────────────────────────
$edgePaths = @(
    "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
    "${env:ProgramFiles}\Microsoft\Edge\Application\msedge.exe",
)
$edgeFound = $false
foreach ($p in $edgePaths) {
    if (Test-Path $p) { $edgeFound = $true; break }
}
if ($edgeFound) {
    Log "Microsoft Edge found — browse tools will work."
} else {
    Warn "Edge not found — installing Chromium for browse tools..."
    if (HasCmd winget) {
        try {
            winget install --id Chromium.Chromium --silent --accept-source-agreements --accept-package-agreements
        } catch {
            Warn "Chromium install failed — browse tools may not work"
        }
    } else {
        Warn "winget not available — install Chromium or Edge manually for browse tools"
    }
}

# ── 7. Build nova ──────────────────────────────────────────────────────
Log "Cloning $REPO from master (latest release)..."
if (Test-Path $BUILD_DIR) { Remove-Item -Recurse -Force $BUILD_DIR -ErrorAction SilentlyContinue }
git clone --depth 1 "https://github.com/$REPO.git" $BUILD_DIR

Log "Building release binary (this takes ~2-3 min)..."
Push-Location $BUILD_DIR
try {
    cargo build --release
} catch {
    Die "Build failed: $_"
}
Pop-Location

# ── 8. Install binary ──────────────────────────────────────────────────────
$binSrc = Join-Path $BUILD_DIR "target\release\nova.exe"
if (-not (Test-Path $binSrc)) { Die "Built binary not found at $binSrc" }

New-Item -ItemType Directory -Force -Path $INSTALL_DIR | Out-Null
Copy-Item -Force $binSrc -Destination (Join-Path $INSTALL_DIR "nova.exe")
Log "Installed to $INSTALL_DIR\nova.exe"

# ── 9. PATH check (permanent) ──────────────────────────────────────────────
Permanently-AddToPath $INSTALL_DIR

# ── 10. Cleanup ────────────────────────────────────────────────────────────
Remove-Item -Recurse -Force $BUILD_DIR -ErrorAction SilentlyContinue

# ── 11. Verify ─────────────────────────────────────────────────────────────
$binDst = Join-Path $INSTALL_DIR "nova.exe"
if (Test-Path $binDst) {
    $ver = & $binDst --version
    Log "✅ $ver installed successfully!"
    Log "Run 'nova' to start. First run will guide you through /connect."
} else {
    Die "Binary installed but verification failed."
}

# ── 12. Next steps ─────────────────────────────────────────────────────────
@"
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
NEXT STEPS
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

1) Start the agent (restart shell if PATH was just updated):
   nova

2) Configure a provider (first run):
   /connect        # pick provider, paste API key
   /models         # pick a model

   Keyless local options (no API key needed):
   - Ollama:       /provider → ollama (http://localhost:11434/v1)
   - LM Studio:    /provider → lmstudio (http://localhost:1234/v1)

3) Browse tools:
   Microsoft Edge or Chromium — auto-discovered.

4) Python cracking toolkit (optional, for HACKER MODE password audits):
   pip install numpy scikit-learn onnxruntime llama-cpp-python pytest mypy ruff

5) Keep updated:
   nova update   # git-checkout installs only
   # Or re-run this installer for the latest master

━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
"@

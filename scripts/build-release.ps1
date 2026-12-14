<#
.SYNOPSIS
Builds and packages the portable Windows x64 release (vodka.exe and vodka-launcher.exe).
.DESCRIPTION
Both programs are built from the current checkout with a fresh build ID (commit + time) that is
compiled into them (apps/larp/build.rs, launcher/src-tauri/build.rs). Before and after zipping,
the script checks that both executables carry that ID, so an executable left over from an
earlier build or another target folder can never be packaged (v0.4.14 shipped a stale
vodka.exe that way). It also refuses a checkout with uncommitted changes and versions that
disagree between the launcher manifests and CHANGELOG.md.
.PARAMETER TargetDir
Cargo output directory. Defaults to CARGO_TARGET_DIR, then the checkout's target directory.
The launcher is built into <TargetDir>\launcher.
.PARAMETER SkipBuild
Packages existing builds. Both must carry a build ID of the current commit, from the same run
of this script.
.PARAMETER SkipInstaller
Builds only portable packages and removes any previous installer from dist.
.PARAMETER WithLinux
Also package vodka-linux-x86_64.tar.gz for Wine or Proton using Python 3.10+ on PATH.
Omitting this switch removes any previous Linux archive from dist.
.PARAMETER AllowDirty
Packages a checkout with uncommitted changes, including untracked files (test builds only).
.PARAMETER WaveMatch
Compile the experimental 32-lane ray tracing bins into a separate shader folder
and package that set instead of the default shaders.
.PARAMETER PgoGenerate
Build only the instrumented Windows runtime into a new training folder outside dist.
Use the checkout's Rust toolchain with the llvm-tools-preview component for all PGO steps.
The run folder contains vodka.exe and its replacement shaders. Set up runtimes there as
described in README.md. Clear LLVM_PROFILE_FILE so LLVM writes into the raw folder.
.PARAMETER PgoMerge
Merge the training folder's raw profiles with the Rust toolchain's llvm-profdata.
Finish all training runs first. The script prints the resulting .profdata path.
.PARAMETER PgoUse
Build and package a release using the merged .profdata file. Train on the same sources
and toolchain. Only vodka.exe uses the profile. Omit all PGO options for a normal release.
.EXAMPLE
.\scripts\build-release.ps1 -TargetDir F:\DevCaches\vodka-fat
.EXAMPLE
$training = 'F:\PGO runs\session1'
.\scripts\build-release.ps1 -PgoGenerate $training
.\scripts\get-runtimes.ps1 -Destination "$training\run" -Components D3D12
Remove-Item Env:LLVM_PROFILE_FILE -ErrorAction SilentlyContinue
& "$training\run\vodka.exe" run 'F:\Games\Title\game_scarlett_master.exe' --execute --console series-s
.\scripts\build-release.ps1 -PgoMerge $training
.\scripts\build-release.ps1 -PgoUse "$training\vodka.profdata"
Run representative scenes and exit normally before merging. Repeat the run command as needed.
#>
[CmdletBinding()]
param(
    [string]$TargetDir = $env:CARGO_TARGET_DIR,
    [switch]$SkipBuild,
    [switch]$SkipInstaller,
    [switch]$WithLinux,
    [switch]$AllowDirty,
    [switch]$Help,
    [switch]$WaveMatch,
    [ValidateNotNullOrEmpty()][string]$PgoGenerate,
    [ValidateNotNullOrEmpty()][string]$PgoMerge,
    [ValidateNotNullOrEmpty()][string]$PgoUse
)

$ErrorActionPreference = 'Stop'
if ($Help) {
    Get-Help $PSCommandPath -Detailed
    return
}

# PowerShell 7 binds a $null argument to an empty string, so SetEnvironmentVariable
# would leave a variable set to "" instead of removing it. Cargo rejects an empty
# CARGO_PROFILE_RELEASE_CODEGEN_UNITS, so remove the variable explicitly.
function Set-ProcessEnvironmentVariable([string]$Name, $Value) {
    if ($null -eq $Value) {
        Remove-Item -LiteralPath "Env:$Name" -ErrorAction SilentlyContinue
    } else {
        [Environment]::SetEnvironmentVariable($Name, [string]$Value, 'Process')
    }
}

function Find-Dxc {
    if ($env:DXC) {
        $command = Get-Command -Name $env:DXC -CommandType Application -ErrorAction SilentlyContinue |
            Select-Object -First 1
        if (-not $command) { throw "DXC points to '$env:DXC', which could not be found." }
        return $command.Source
    }

    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    foreach ($root in @($kits, 'C:\VulkanSDK')) {
        $relativeDxc = if ($root -eq $kits) { 'x64\dxc.exe' } else { 'Bin\dxc.exe' }
        $versions = Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue |
            Where-Object Name -Match '^\d+\.\d+(\.\d+){0,2}$' |
            Sort-Object { [version]$_.Name } -Descending
        foreach ($version in $versions) {
            $candidate = Join-Path $version.FullName $relativeDxc
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
        }
    }

    $command = Get-Command -Name dxc.exe -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($command) { return $command.Source }
    throw 'DXC could not be found. Install the Windows or Vulkan SDK, or set DXC to dxc.exe.'
}

function Find-Makensis {
    if ($env:MAKENSIS) {
        $command = Get-Command -Name $env:MAKENSIS -CommandType Application -ErrorAction SilentlyContinue |
            Select-Object -First 1
        if (-not $command) { throw "MAKENSIS points to '$env:MAKENSIS', which could not be found." }
        return $command.Source
    }
    $command = Get-Command -Name makensis.exe -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($command) { return $command.Source }
    foreach ($candidate in @(
        (Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'),
        (Join-Path $env:ProgramFiles 'NSIS\makensis.exe')
    )) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return $candidate }
    }
    throw 'NSIS makensis.exe could not be found. Install NSIS, set MAKENSIS, or pass -SkipInstaller.'
}

# Training IDs have a prefix so -SkipBuild rejects them even if someone copies the executable.
function Get-BuildIds([byte[]]$Bytes) {
    $text = [Text.Encoding]::GetEncoding(28591).GetString($Bytes)
    @([regex]::Matches($text, 'VODKA-BUILD-ID:((?:pgo-)?[0-9a-f]{12}-\d{14}(?:-wave)?);') | ForEach-Object { $_.Groups[1].Value } |
        Select-Object -Unique)
}

# Throws unless the executable carries exactly the expected build ID.
function Assert-BuildId([string]$Name, [byte[]]$Bytes, [string]$Expected) {
    $ids = @(Get-BuildIds $Bytes)
    if ($ids.Count -ne 1 -or $ids[0] -ne $Expected) {
        $found = if ($ids.Count) { $ids -join ', ' } else { 'none (a build made outside this script)' }
        throw "$Name has build ID $found, expected $Expected. Refusing to package a stale or foreign build."
    }
}

# Read only the launcher's [package] or [[package]] table, never a dependency's version.
function Get-LauncherVersion([string]$Path) {
    $packages = @((Get-Content -LiteralPath $Path -Raw) -csplit '(?m)^(?=\[)' |
        Where-Object { $_ -cmatch '^(?:\[package\]|\[\[package\]\])\s' -and $_ -cmatch '(?m)^name\s*=\s*"larp-launcher"\s*$' })
    if ($packages.Count -ne 1 -or $packages[0] -cnotmatch '(?m)^version\s*=\s*"([^"]+)"\s*$') {
        throw "Expected one larp-launcher package with a version in '$Path'."
    }
    $Matches[1]
}

# Runs a native command in a folder with extra environment variables, restoring them after.
function Invoke-Build([string]$Dir, [hashtable]$Env, [scriptblock]$Command) {
    $previous = @{}
    Push-Location -LiteralPath $Dir
    try {
        foreach ($name in $Env.Keys) {
            $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
            Set-ProcessEnvironmentVariable $name $Env[$name]
        }
        # Windows PowerShell turns redirected cargo and pnpm progress on
        # stderr into error records. Judge the native command by its exit code.
        $ErrorActionPreference = 'Continue'
        & $Command
        if ($LASTEXITCODE -ne 0) { throw "Build step in '$Dir' failed with exit code $LASTEXITCODE." }
    } finally {
        Pop-Location
        foreach ($name in $previous.Keys) {
            Set-ProcessEnvironmentVariable $name $previous[$name]
        }
    }
}

$repo = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
if (-not $TargetDir) { $TargetDir = Join-Path $repo 'target' }
$TargetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
$launcherTargetDir = Join-Path $TargetDir 'launcher'
$targetTriple = 'x86_64-pc-windows-msvc'
$launcherDir = Join-Path $repo 'launcher'
$dist = Join-Path $repo 'dist'

$pgoPaths = @(@($PgoGenerate, $PgoMerge, $PgoUse) | Where-Object { $_ })
if ($pgoPaths.Count) {
    if ($pgoPaths.Count -ne 1 -or $SkipBuild) {
        throw 'Use one of -PgoGenerate, -PgoMerge or -PgoUse, without -SkipBuild.'
    }
    if ($WithLinux -and ($PgoGenerate -or $PgoMerge)) {
        throw '-WithLinux requires a release build. Use -PgoUse or omit the PGO options.'
    }
    if ([string]::IsNullOrWhiteSpace($pgoPaths[0])) { throw 'Specify a PGO path.' }
    $pgoPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($pgoPaths[0])
    foreach ($path in @($pgoPath, $TargetDir)) {
        if ($path -eq $dist -or $path.StartsWith("$dist\", [StringComparison]::OrdinalIgnoreCase)) {
            throw "Keep PGO files and build outputs outside '$dist'."
        }
    }
    Push-Location -LiteralPath $repo
    try {
        $rustc = if ($env:RUSTC) { $env:RUSTC } elseif ($env:CARGO_BUILD_RUSTC) {
            $env:CARGO_BUILD_RUSTC
        } else { 'rustc' }
        $libDir = & $rustc --print target-libdir
        if ($LASTEXITCODE -ne 0 -or -not $libDir) { throw 'Could not locate the Rust host toolchain.' }
        $profdata = Join-Path (Split-Path -Parent $libDir) 'bin\llvm-profdata.exe'
        if (-not (Test-Path -LiteralPath $profdata -PathType Leaf)) {
            throw "Missing '$profdata'. Run 'rustup component add llvm-tools-preview' in '$repo'."
        }
    } finally {
        Pop-Location
    }
    if ($PgoGenerate -or $PgoMerge) { $rawDir = Join-Path $pgoPath 'raw' }
    if ($PgoMerge) {
        if (-not (Test-Path -LiteralPath $rawDir -PathType Container)) { throw "Missing '$rawDir'." }
        $profiles = @(Get-ChildItem -LiteralPath $rawDir -Force)
        if (-not $profiles.Count -or @($profiles | Where-Object {
            $_.PSIsContainer -or $_.Extension -ne '.profraw' -or -not $_.Length
        }).Count) { throw "Expected only nonempty .profraw files in '$rawDir'." }
        $merged = Join-Path $pgoPath 'vodka.profdata'
        $part = "$merged.$([guid]::NewGuid()).part"
        try {
            & $profdata merge --failure-mode=any -o $part $rawDir
            if ($LASTEXITCODE -ne 0 -or -not (Get-Item -LiteralPath $part).Length) { throw 'PGO merge failed.' }
            Move-Item -LiteralPath $part -Destination $merged -Force
        } finally {
            if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part }
        }
        Write-Host "Merged $($profiles.Count) profiles into '$merged'."
        return
    }
    if ($PgoGenerate) {
        if ($rawDir.Contains('%')) { throw 'LLVM reserves % in profile output paths.' }
        if (Test-Path -LiteralPath $pgoPath) { throw "Choose a new training folder. '$pgoPath' already exists." }
        $TargetDir = Join-Path $TargetDir 'pgo-generate'
    } else {
        if ([IO.Path]::GetExtension($pgoPath) -ne '.profdata' -or
            -not (Test-Path -LiteralPath $pgoPath -PathType Leaf) -or -not (Get-Item -LiteralPath $pgoPath).Length) {
            throw "Expected a nonempty .profdata file at '$pgoPath'."
        }
        $summary = & $profdata show $pgoPath
        if ($LASTEXITCODE -ne 0 -or -not ($summary -match '^Maximum function count:\s*[1-9]')) {
            throw "Invalid profile or no recorded calls in '$pgoPath'."
        }
    }
}

# The commit being released, and a clean checkout so the build matches it.
$commit = (& git -C $repo rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $commit -notmatch '^[0-9a-f]{40}$') { throw 'Could not read the checkout commit.' }
if (-not $AllowDirty) {
    $status = & git -C $repo status --porcelain=v1 --untracked-files=all
    if ($LASTEXITCODE -ne 0) { throw 'Could not check the checkout for uncommitted changes.' }
    # Only the seven untracked local icon drafts are exempt. Tracked changes still count.
    $dirty = $status | Where-Object { $_ -cnotmatch '^\?\? launcher/src-tauri/icons/icon-[1-7]\.png$' }
    if ($dirty) {
        throw "The checkout has uncommitted changes:`n$($dirty -join "`n")`nCommit them or pass -AllowDirty."
    }
}

# One version everywhere: the launcher reads its own to offer updates.
$version = Get-LauncherVersion (Join-Path $launcherDir 'src-tauri\Cargo.toml')
$versions = [ordered]@{
    'launcher/src-tauri/Cargo.toml' = $version
    'launcher/src-tauri/Cargo.lock' = Get-LauncherVersion (Join-Path $launcherDir 'src-tauri\Cargo.lock')
    'launcher/src-tauri/tauri.conf.json' = (Get-Content -Raw -LiteralPath (Join-Path $launcherDir 'src-tauri\tauri.conf.json') | ConvertFrom-Json).version
    'launcher/package.json' = (Get-Content -Raw -LiteralPath (Join-Path $launcherDir 'package.json') | ConvertFrom-Json).version
    'CHANGELOG.md' = ([regex]::Match((Get-Content -Raw -LiteralPath (Join-Path $repo 'CHANGELOG.md')), '(?m)^## (\d\S*)')).Groups[1].Value
}
$mismatches = @($versions.Values | Where-Object { $_ -isnot [string] -or $_ -cne $version })
if ($version -notmatch '^\d+\.\d+\.\d+$' -or $mismatches.Count) {
    throw "Versions disagree: $(($versions.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ', ')."
}

# Resolve the installer tool before the long build: a missing NSIS should fail now,
# not after the fat-LTO link and shader pass (the pnpm check below does the same).
$makensis = if (-not $SkipInstaller -and -not $PgoGenerate) { Find-Makensis } else { $null }
if ($WithLinux) {
    $python = Get-Command python -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $python) { throw 'Packaging with -WithLinux requires Python 3.10+ on PATH.' }
    & $python.Source -B -c 'import sys; sys.exit(sys.version_info < (3, 10))'
    if ($LASTEXITCODE -ne 0) { throw 'Packaging with -WithLinux requires Python 3.10+ on PATH.' }
    $linuxPackager = Join-Path $repo 'linux\package.py'
    foreach ($path in $linuxPackager, (Join-Path $repo 'linux\launcher.py')) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing Linux packaging input '$path'." }
    }
}

$exe = Join-Path $TargetDir "$targetTriple\release\vodka.exe"
$launcherExe = Join-Path $launcherTargetDir 'release\larp-launcher.exe'

if ($SkipBuild) {
    foreach ($path in @($exe, $launcherExe)) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Release executable missing at '$path'. Run the script without -SkipBuild first."
        }
    }
    $ids = @(Get-BuildIds ([IO.File]::ReadAllBytes($exe)))
    if ($ids.Count -ne 1 -or -not $ids[0].StartsWith($commit.Substring(0, 12) + '-')) {
        throw "'$exe' was not built by this script from commit $($commit.Substring(0, 12)). Run without -SkipBuild."
    }
    $buildId = $ids[0]
    if ($buildId.EndsWith('-wave') -ne [bool]$WaveMatch) {
        throw 'WaveMatch selection differs from the executable. Rebuild without -SkipBuild.'
    }
} else {
    $buildId = $commit.Substring(0, 12) + '-' + (Get-Date).ToUniversalTime().ToString('yyyyMMddHHmmss')
    if ($WaveMatch) { $buildId += '-wave' }
    $dxc = Find-Dxc
    & $dxc -help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "DXC failed to start at '$dxc'." }

    $rustFlags = '-C target-cpu=x86-64-v3'
    $encodedFlags = $null
    if ($PgoGenerate) {
        $buildId = "pgo-$buildId"
        $rustFlags += ' --cfg vodka_pgo_generate'
        $profileFlag = "-Cprofile-generate=$rawDir"
    } else {
        # Check pnpm before the long fat-LTO build (#128).
        $pnpm = @(if (Get-Command pnpm -ErrorAction SilentlyContinue) {
            'pnpm'
        } elseif (Get-Command corepack -ErrorAction SilentlyContinue) {
            'corepack', 'pnpm'
        } else {
            throw "pnpm not found on PATH, and corepack is unavailable. Install pnpm or run 'corepack enable' before building a release."
        })
        $pnpmArgs = @($pnpm | Select-Object -Skip 1)
        $preference = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            & $pnpm[0] @pnpmArgs --version | Out-Null
        } finally {
            $ErrorActionPreference = $preference
        }
        if ($LASTEXITCODE -ne 0) { throw "pnpm failed to start ('$($pnpm -join ' ') --version')." }
    }
    if ($PgoUse) {
        # Cargo fingerprints the path in rustflags, not changes to the profile's contents.
        $profileCache = Join-Path $TargetDir 'pgo-profiles'
        [void][IO.Directory]::CreateDirectory($profileCache)
        $digest = (Get-FileHash -LiteralPath $pgoPath -Algorithm SHA256).Hash
        $profileFile = Join-Path $profileCache "$digest.profdata"
        if ($profileFile -ne $pgoPath) { Copy-Item -LiteralPath $pgoPath -Destination $profileFile -Force }
        $profileFlag = "-Cprofile-use=$profileFile"
    }
    if ($PgoGenerate -or $PgoUse) {
        # Cargo splits RUSTFLAGS on spaces even inside quotes. Encoded flags preserve paths.
        $encodedFlags = (($rustFlags.Split(' ') + $profileFlag) -join [char]31)
    }

    # Fail on dependency or UI errors before spending minutes linking the runtime.
    if (-not $PgoGenerate) {
        Invoke-Build $launcherDir @{ COREPACK_ENABLE_AUTO_PIN = '0' } { & $pnpm[0] @pnpmArgs install --frozen-lockfile }
        Invoke-Build $launcherDir @{ COREPACK_ENABLE_AUTO_PIN = '0' } { & $pnpm[0] @pnpmArgs run build }
    }

    # vodka.exe: fat LTO and one codegen unit, as the published builds are.
    Invoke-Build $repo @{
        DXC = $dxc
        VODKA_WAVE_MATCH = $(if ($WaveMatch) { '1' } else { '0' })
        RUSTFLAGS = $rustFlags
        CARGO_ENCODED_RUSTFLAGS = $encodedFlags
        CARGO_TARGET_DIR = $TargetDir
        CARGO_PROFILE_RELEASE_LTO = 'fat'
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'
        VODKA_BUILD_ID = $buildId
    } { cargo build --release --locked -p larp --target $targetTriple }

    if (-not $PgoGenerate) {
        # Embed the web UI built above.
        Invoke-Build (Join-Path $launcherDir 'src-tauri') @{
            RUSTFLAGS = $null
            CARGO_ENCODED_RUSTFLAGS = $null
            CARGO_TARGET_DIR = $launcherTargetDir
            VODKA_BUILD_ID = $buildId
        } { cargo build --release --locked }
    }
}

Assert-BuildId 'vodka.exe' ([IO.File]::ReadAllBytes($exe)) $buildId
if (-not $PgoGenerate) { Assert-BuildId 'vodka-launcher.exe' ([IO.File]::ReadAllBytes($launcherExe)) $buildId }

# build.rs writes shader output below the checkout, independent of CARGO_TARGET_DIR.
$shaderSource = Join-Path $repo 'shaders\replace'
$shaderOutput = if ($WaveMatch) {
    Join-Path $repo 'target\shader-replace-wave'
} else {
    Join-Path $repo 'target\shader-replace'
}
# Exclude shaders listed in RETIRED (crates/larp-gpu/src/retired_shaders.rs) so clean installs
# do not ship retired replacements or log "is retired" lines on boot (#227).
$shaderReplaceRs = Get-Content -Raw -LiteralPath (Join-Path $repo 'crates\larp-gpu\src\retired_shaders.rs')
# Fail closed if the Rust format changes, even if some entries still look valid.
$retiredBlocks = [regex]::Matches(($shaderReplaceRs -replace '(?m)//.*$', ''),
    '(?ms)^[ \t]*const RETIRED:\s*&\[&str\]\s*=\s*&\[(.*?)\];')
if ($retiredBlocks.Count -ne 1) { throw 'Expected one RETIRED shader list in retired_shaders.rs.' }
$retiredBlock = $retiredBlocks[0].Groups[1].Value.Trim() -replace ',$', ''
$retiredShaders = foreach ($entry in $retiredBlock.Split(',')) {
    if ($entry.Trim() -cnotmatch '^"([0-9a-f]{16}\.(?:compute|pixel|vertex|mesh))"$') {
        throw "Invalid or empty RETIRED shader entry in retired_shaders.rs: '$entry'."
    }
    $Matches[1]
}
$latestInclude = Get-ChildItem -LiteralPath (Join-Path $repo 'shaders') -File -Recurse |
    Where-Object Extension -In '.hlsli', '.h' |
    Sort-Object LastWriteTimeUtc -Descending |
    Select-Object -First 1
$sources = @(Get-ChildItem -LiteralPath $shaderSource -File |
    Where-Object Extension -In '.hlsl', '.views', '.interface' |
    Where-Object {
        $stem = [IO.Path]::GetFileNameWithoutExtension($_.Name).ToLowerInvariant()
        $retiredShaders -notcontains $stem
    })
if (-not ($sources | Where-Object Extension -EQ '.hlsl')) { throw 'No replacement shader sources found.' }

function Get-ShaderOutput([IO.FileInfo]$source, [string]$name) {
    $path = Join-Path $shaderOutput $name
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing shader output '$path'." }
    $output = Get-Item -LiteralPath $path
    if ($source.Extension -eq '.hlsl') {
        if ($output.Length -lt 32 -or $output.LastWriteTimeUtc -lt $source.LastWriteTimeUtc -or
            ($latestInclude -and $output.LastWriteTimeUtc -lt $latestInclude.LastWriteTimeUtc)) {
            throw "Shader output '$path' is incomplete or stale. Rebuild before packaging."
        }
    } elseif ((Get-FileHash -LiteralPath $path).Hash -ne (Get-FileHash -LiteralPath $source.FullName).Hash) {
        throw "Shader metadata '$path' differs from its source. Rebuild before packaging."
    }
    $output
}

# Only this compute shader has an unoptimized Blackwell variant. Keep the
# relative paths explicit so an old or unrelated output cannot enter the ZIP.
$shadowName = '191ecaed66eea3b1.compute.dxil'
$shaderFiles = [ordered]@{}
foreach ($source in $sources) {
    $name = if ($source.Extension -eq '.hlsl') {
        [IO.Path]::ChangeExtension($source.Name, '.dxil')
    } else {
        $source.Name
    }
    $shaderFiles[$name] = Get-ShaderOutput $source $name
    if ($name -eq $shadowName) {
        $odName = "nvidia-od/$shadowName"
        $od = Get-ShaderOutput $source $odName
        if ((Get-FileHash -LiteralPath $od.FullName).Hash -eq (Get-FileHash -LiteralPath $shaderFiles[$name].FullName).Hash) {
            throw "Blackwell shader '$odName' is identical to the optimized shader. Rebuild before packaging."
        }
        $shaderFiles[$odName] = $od
    }
}

if ($PgoGenerate) {
    $runDir = Join-Path $pgoPath 'run'
    $trainingShaders = Join-Path $runDir 'shader-replace'
    [void][IO.Directory]::CreateDirectory($rawDir)
    [void][IO.Directory]::CreateDirectory($trainingShaders)
    Copy-Item -LiteralPath $exe -Destination (Join-Path $runDir 'vodka.exe')
    foreach ($name in $shaderFiles.Keys) {
        $destination = Join-Path $trainingShaders $name
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $destination))
        Copy-Item -LiteralPath $shaderFiles[$name].FullName -Destination $destination
    }
    Write-Host "Training runtime in '$runDir'. Clear LLVM_PROFILE_FILE before running it to write profiles to '$rawDir'."
    return
}

$package = 'vodka-win64'
$zipName = "$package.zip"
$setupName = 'VODKA-Setup.exe'
$linuxName = 'vodka-linux-x86_64.tar.gz'
$release = Join-Path $dist $package
$stage = Join-Path $dist ('.release-' + [guid]::NewGuid().ToString('N') + '.part')
$payload = Join-Path $stage $package
$backup = Join-Path $stage 'previous'

$rootFiles = @('vodka.exe', 'vodka-launcher.exe', 'LICENSE', 'README.md', 'CHANGELOG.md')
$subfolders = @{
    'linux' = '^((setup|run|common)\.sh|README\.md)$'
    'scripts' = '^get-runtimes\.ps1$'
    'licenses' = '^(D3D12MA-(LICENSE|NOTICES)|VI-Ultrawide-CREDITS)\.txt$'
    'shader-replace' = '^[0-9a-f]{16}\.(compute|pixel|vertex|mesh)\.(dxil|views|interface)$'
}
$copies = [ordered]@{
    'linux/run.sh' = 'linux\run.sh'
    'linux/setup.sh' = 'linux\setup.sh'
    'linux/common.sh' = 'linux\common.sh'
    'linux/README.md' = 'linux\README.md'
    'LICENSE' = 'LICENSE'
    'README.md' = 'README.md'
    'CHANGELOG.md' = 'CHANGELOG.md'
    'scripts/get-runtimes.ps1' = 'scripts\get-runtimes.ps1'
    'licenses/D3D12MA-LICENSE.txt' = 'crates\larp-gpu\d3d12ma\LICENSE.txt'
    'licenses/D3D12MA-NOTICES.txt' = 'crates\larp-gpu\d3d12ma\NOTICES.txt'
    'licenses/VI-Ultrawide-CREDITS.txt' = 'crates\larp-ultrawide\CREDITS.txt'
}

# A release folder where someone installed runtimes or copied personal data is in use.
if (Test-Path -LiteralPath $release) {
    $existing = Get-Item -LiteralPath $release -Force
    if (-not $existing.PSIsContainer -or $existing.FullName -ne $release -or
        ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a normal release folder at '$release'."
    }
    foreach ($item in Get-ChildItem -LiteralPath $release -Force) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Move '$($item.FullName)' out of the release folder before rebuilding."
        }
        if ($item.PSIsContainer -and $subfolders.ContainsKey($item.Name)) {
            foreach ($file in Get-ChildItem -LiteralPath $item.FullName -Force) {
                if ($item.Name -eq 'shader-replace' -and $file.PSIsContainer -and $file.Name -eq 'nvidia-od' -and
                    -not ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                    foreach ($od in Get-ChildItem -LiteralPath $file.FullName -Force) {
                        if ($od.PSIsContainer -or ($od.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                            $od.Name -ne $shadowName) {
                            throw "Move '$($od.FullName)' out of the release folder before rebuilding."
                        }
                    }
                    continue
                }
                if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                    $file.Name -notmatch $subfolders[$item.Name]) {
                    throw "Move '$($file.FullName)' out of the release folder before rebuilding."
                }
            }
        } elseif ($item.PSIsContainer -or $item.Name -notin $rootFiles) {
            throw "Move '$($item.FullName)' out of the release folder before rebuilding."
        }
    }
}

try {
    New-Item -ItemType Directory -Path $payload -Force | Out-Null
    foreach ($folder in $subfolders.Keys) {
        New-Item -ItemType Directory -Path (Join-Path $payload $folder) | Out-Null
    }
    Copy-Item -LiteralPath $exe -Destination (Join-Path $payload 'vodka.exe')
    Copy-Item -LiteralPath $launcherExe -Destination (Join-Path $payload 'vodka-launcher.exe')
    foreach ($name in $copies.Keys) {
        Copy-Item -LiteralPath (Join-Path $repo $copies[$name]) -Destination (Join-Path $payload $name)
    }
    if ($shaderFiles.Contains("nvidia-od/$shadowName")) {
        New-Item -ItemType Directory -Path (Join-Path $payload 'shader-replace\nvidia-od') | Out-Null
    }
    foreach ($name in $shaderFiles.Keys) {
        Copy-Item -LiteralPath $shaderFiles[$name].FullName -Destination (Join-Path $payload "shader-replace/$name")
    }

    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = Join-Path $stage $zipName
    $entryNames = @('vodka.exe', 'vodka-launcher.exe') + @($copies.Keys) +
        @($shaderFiles.Keys | ForEach-Object { "shader-replace/$_" })
    $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($entryName in $entryNames) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, (Join-Path $payload $entryName), $entryName, [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally {
        $archive.Dispose()
    }

    # Check what was zipped, not only what was built: every file present, both programs this build.
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entries = @{}
        foreach ($entry in $archive.Entries) { $entries[$entry.FullName] = $entry }
        $missing = @($entryNames | Where-Object { -not $entries.ContainsKey($_) })
        if ($missing) { throw "The zip is missing: $($missing -join ', ')." }
        foreach ($name in @('vodka.exe', 'vodka-launcher.exe')) {
            $memory = New-Object IO.MemoryStream
            $stream = $entries[$name].Open()
            try { $stream.CopyTo($memory) } finally { $stream.Dispose() }
            Assert-BuildId "zipped $name" $memory.ToArray() $buildId
        }
    } finally {
        $archive.Dispose()
    }

    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
    $sumLines = New-Object System.Collections.Generic.List[string]
    $sumLines.Add("$hash  $zipName")

    $setup = $null
    if ($makensis) {
        $nsi = Join-Path $PSScriptRoot 'vodka-setup.nsi'
        $icon = Join-Path $launcherDir 'src-tauri\icons\icon.ico'
        $setup = Join-Path $stage $setupName
        # Derive the uninstaller from the ZIP allowlist. User scripts and
        # custom replacements can share the same directories.
        $uninstallFiles = Join-Path $stage 'uninstall-files.nsh'
        $deletes = foreach ($entryName in $entryNames) {
            if ($entryName -notmatch '^[a-zA-Z0-9_./-]+$' -or $entryName.Contains('..')) {
                throw "Unexpected package name: $entryName"
            }
            'Delete "$INSTDIR\' + $entryName.Replace('/', '\') + '"'
        }
        if ($shaderFiles.Contains("nvidia-od/$shadowName")) {
            $deletes += 'RMDir "$INSTDIR\shader-replace\nvidia-od"'
        }
        Set-Content -LiteralPath $uninstallFiles -Value $deletes -Encoding ascii
        Invoke-Build $repo @{} {
            & $makensis /V2 "/DVERSION=$version" "/DPAYLOAD=$payload" "/DICON=$icon" "/DOUTFILE=$setup" "/DUNINSTALL_FILES=$uninstallFiles" $nsi
        }
        if (-not (Test-Path -LiteralPath $setup -PathType Leaf) -or (Get-Item -LiteralPath $setup).Length -lt 1MB) {
            throw "NSIS installer '$setup' is missing or unexpectedly small."
        }
        $setupHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $setup).Hash.ToLowerInvariant()
        $sumLines.Add("$setupHash  $setupName")
    }

    if ($WithLinux) {
        $linuxArchive = Join-Path $stage $linuxName
        Invoke-Build $repo @{} {
            & $python.Source -B $linuxPackager $payload $linuxArchive
        }
        if (-not (Test-Path -LiteralPath $linuxArchive -PathType Leaf) -or (Get-Item -LiteralPath $linuxArchive).Length -eq 0) {
            throw "Linux archive '$linuxArchive' is missing or empty."
        }
        $linuxHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $linuxArchive).Hash.ToLowerInvariant()
        $sumLines.Add("$linuxHash  $linuxName")
    }
    $sums = Join-Path $stage 'SHA256SUMS.txt'
    Set-Content -LiteralPath $sums -Value $sumLines -Encoding ascii

    if (Test-Path -LiteralPath $release) { [IO.Directory]::Move($release, $backup) }
    try {
        # A locked old installer must stop a portable-only release before the new
        # folder or zip appears. File.Delete is a no-op when no installer exists.
        if ($SkipInstaller) { [IO.File]::Delete((Join-Path $dist $setupName)) }
        if (-not $WithLinux) { [IO.File]::Delete((Join-Path $dist $linuxName)) }
        [IO.Directory]::Move($payload, $release)
    } catch {
        if (Test-Path -LiteralPath $backup) { [IO.Directory]::Move($backup, $release) }
        throw
    }
    Move-Item -LiteralPath $zip -Destination (Join-Path $dist $zipName) -Force
    if ($setup) {
        Move-Item -LiteralPath $setup -Destination (Join-Path $dist $setupName) -Force
    }
    if ($WithLinux) {
        Move-Item -LiteralPath $linuxArchive -Destination (Join-Path $dist $linuxName) -Force
    }
    Move-Item -LiteralPath $sums -Destination (Join-Path $dist 'SHA256SUMS.txt') -Force
} finally {
    $preserveBackup = (Test-Path -LiteralPath $backup) -and -not (Test-Path -LiteralPath $release)
    if ($preserveBackup) {
        Write-Warning "The previous release folder is still at '$backup'."
    } elseif (Test-Path -LiteralPath $stage -PathType Container) {
        $resolvedStage = (Resolve-Path -LiteralPath $stage).ProviderPath
        if ($resolvedStage -eq $stage -and $resolvedStage.StartsWith("$dist\", [StringComparison]::OrdinalIgnoreCase)) {
            Remove-Item -LiteralPath $resolvedStage -Recurse -Force
        }
    }
}

$installerNote = if ($makensis) { ", $(Join-Path $dist $setupName)" } else { '' }
$linuxNote = if ($WithLinux) { ", $(Join-Path $dist $linuxName)" } else { '' }
Write-Host "Wrote $(Join-Path $dist $zipName)$installerNote$linuxNote and SHA256SUMS.txt: v$version, build $buildId ($($shaderFiles.Count) shader files)."

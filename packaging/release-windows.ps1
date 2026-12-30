#requires -Version 7.3
<#
.SYNOPSIS
Builds the Windows downloads: the installer and the zip (docs/design/packaging.md, section 7).

.DESCRIPTION
Writes the files, SHA256SUMS-windows and symbols\ into one folder. It installs nothing, and never uploads, tags or
publishes. It runs none of what it builds, except tka to check it and to write the completions.

.PARAMETER Out
Where the results go. Default: dist in cargo's target folder.
.PARAMETER DryRun
Allows a changed work tree or a missing tag, and adds -dev.<commit> to the file names.
.PARAMETER SkipTests
Leaves out the checks of CLAUDE.md. Only with -DryRun.
.PARAMETER Sign
Signs with TKA_SIGN_COMMAND, a command with $f where the file goes, and stops if it cannot.
.PARAMETER Only
Which packages to make: setup, zip, or both.

.EXAMPLE
$env:CARGO_TARGET_DIR = 'D:\tinker-archive-target'
packaging\release-windows.ps1 -DryRun -Out D:\tinker-archive-release
#>
[CmdletBinding()]
param(
    [string]$Out,
    [switch]$DryRun,
    [switch]$SkipTests,
    [switch]$Sign,
    [ValidateSet('setup', 'zip')]
    [string[]]$Only = @('setup', 'zip')
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
# A program that fails is looked at where it is run, so that no command line ends up in an error message.
$PSNativeCommandUseErrorActionPreference = $false

$triple = 'x86_64-pc-windows-msvc'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

function Stop-Release([string]$Why) {
    throw "release-windows: $Why"
}

function Invoke-Step([string]$What, [string]$Program, [string[]]$Arguments) {
    Write-Host "== $What"
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) {
        Stop-Release "$What failed (exit code $LASTEXITCODE)."
    }
}

# Runs a program and puts what it writes into a file, byte for byte. PowerShell's own redirection re-encodes text.
function Save-Output([string]$Program, [string[]]$Arguments, [string]$File) {
    $run = Start-Process -FilePath $Program -ArgumentList $Arguments -RedirectStandardOutput $File `
        -NoNewWindow -Wait -PassThru
    if ($run.ExitCode -ne 0) {
        Stop-Release "$(Split-Path -Leaf $Program) $($Arguments -join ' ') failed (exit code $($run.ExitCode))."
    }
}

# Inno Setup 7, and no older one: an Inno Setup 6 may be installed beside it.
function Find-Compiler {
    $places = @(
        $env:TKA_ISCC
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 7\ISCC.exe')
        (Join-Path $env:ProgramFiles 'Inno Setup 7\ISCC.exe')
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 7\ISCC.exe')
        (Get-Command ISCC.exe -All -CommandType Application -ErrorAction Ignore | ForEach-Object Source)
    )
    foreach ($place in $places) {
        if ($place -and (Test-Path -LiteralPath $place -PathType Leaf)) {
            # The program's version resource is empty. Its usage text names the version.
            $usage = (& $place '/?' 2>&1 | Out-String)
            if ($usage -match 'Inno Setup 7 Command-Line Compiler') {
                return $place
            }
            if ($place -eq $env:TKA_ISCC) {
                Stop-Release 'TKA_ISCC does not name an Inno Setup 7 compiler.'
            }
        }
    }
}

function Test-Tools {
    $missing = @()
    foreach ($tool in @(
            @('git', 'https://git-scm.com/download/win'),
            @('cargo', 'https://rustup.rs'),
            @('rustc', 'https://rustup.rs'))) {
        if (-not (Get-Command $tool[0] -CommandType Application -ErrorAction Ignore)) {
            $missing += "$($tool[0]): $($tool[1])"
        }
    }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $visualC = (Test-Path -LiteralPath $vswhere) -and (& $vswhere -latest -products '*' `
            -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
    if (-not $visualC) {
        $missing += 'Visual C++ build tools: https://visualstudio.microsoft.com/visual-cpp-build-tools/'
    }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (-not (Test-Path (Join-Path $kits '*\x64\rc.exe'))) {
        $missing += 'Windows SDK (rc.exe): https://developer.microsoft.com/windows/downloads/windows-sdk/'
    }
    if ($Only -contains 'setup' -and -not (Find-Compiler)) {
        $missing += 'Inno Setup 7: https://jrsoftware.org/isdl.php (or set TKA_ISCC to its ISCC.exe)'
    }
    if ($Sign -and ($env:TKA_SIGN_COMMAND -notlike '*$f*')) {
        $missing += 'TKA_SIGN_COMMAND: a signing command with $f where the file goes'
    }
    if ($missing) {
        Stop-Release "missing:`n  $($missing -join "`n  ")"
    }
}

# Signs one file. The command and any password in it are never printed.
function Invoke-Signing([string]$File) {
    $command = $env:TKA_SIGN_COMMAND.Replace('$f', "`"$File`"").Replace('$q', '"')
    cmd.exe /d /s /c "`"$command`"" | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Stop-Release "signing $(Split-Path -Leaf $File) failed (exit code $LASTEXITCODE)."
    }
    if ((Get-AuthenticodeSignature -LiteralPath $File).Status -eq 'NotSigned') {
        Stop-Release "$(Split-Path -Leaf $File) is not signed after TKA_SIGN_COMMAND."
    }
}

# What a program's headers say: the system's protections it asks for, and the libraries it imports.
function Read-Program([string]$File) {
    $bytes = [IO.File]::ReadAllBytes($File)
    $u16 = { param($at) [BitConverter]::ToUInt16($bytes, $at) }
    $u32 = { param($at) [BitConverter]::ToUInt32($bytes, $at) }
    $pe = & $u32 0x3C
    $optional = $pe + 24
    if ((& $u16 $optional) -ne 0x20B) {
        Stop-Release "$File is not a 64-bit program."
    }
    $first = $optional + (& $u16 ($pe + 20))
    $sections = foreach ($i in 0..((& $u16 ($pe + 6)) - 1)) {
        $at = $first + 40 * $i
        [pscustomobject]@{ Start = & $u32 ($at + 12); Size = & $u32 ($at + 16); Raw = & $u32 ($at + 20) }
    }
    $offset = {
        param($rva)
        $in = $sections | Where-Object { $rva -ge $_.Start -and $rva -lt $_.Start + $_.Size } | Select-Object -First 1
        if (-not $in) { Stop-Release "$File has an address outside its sections." }
        $rva - $in.Start + $in.Raw
    }
    $directory = { param($index) & $u32 ($optional + 112 + 8 * $index) }
    $text = {
        param($at)
        $end = [Array]::IndexOf($bytes, [byte]0, [int]$at)
        [Text.Encoding]::ASCII.GetString($bytes, $at, $end - $at)
    }

    $imports = @()
    # Imports are entries of 20 bytes with the name at 12; delayed ones of 32 bytes with the name at 4.
    foreach ($table in @(@(1, 20, 12), @(13, 32, 4))) {
        $rva = & $directory $table[0]
        if ($rva -eq 0) { continue }
        for ($at = & $offset $rva; (& $u32 ($at + $table[2])) -ne 0; $at += $table[1]) {
            $imports += & $text (& $offset (& $u32 ($at + $table[2])))
        }
    }

    # CET is a debug entry of type 20, not a flag of the header.
    $cet = $false
    $rva = & $directory 6
    if ($rva -ne 0) {
        $at = & $offset $rva
        $size = & $u32 ($optional + 112 + 8 * 6 + 4)
        for ($entry = $at; $entry -lt $at + $size; $entry += 28) {
            if ((& $u32 ($entry + 12)) -eq 20) {
                $cet = ((& $u32 (& $u32 ($entry + 24))) -band 1) -ne 0
            }
        }
    }
    [pscustomobject]@{ Characteristics = & $u16 ($optional + 70); Cet = $cet; Imports = $imports }
}

function Test-Program([string]$File, [string[]]$BuildFolders) {
    $name = Split-Path -Leaf $File
    $program = Read-Program $File
    foreach ($import in $program.Imports) {
        if ($import -match '^(VCRUNTIME|MSVCP)') {
            Stop-Release "$name imports $import, which a plain Windows does not have."
        }
    }
    foreach ($flag in @(@(0x0040, 'ASLR'), @(0x0100, 'DEP'), @(0x4000, 'Control Flow Guard'))) {
        if (($program.Characteristics -band $flag[0]) -eq 0) {
            Stop-Release "$name is built without $($flag[1])."
        }
    }
    if (-not $program.Cet) {
        Stop-Release "$name is not marked CET-compatible."
    }
    # No path of this machine, as narrow or as wide text.
    $latin = [Text.Encoding]::Latin1
    $content = $latin.GetString([IO.File]::ReadAllBytes($File))
    foreach ($folder in $BuildFolders) {
        foreach ($form in @($folder, $folder.Replace('\', '/'))) {
            foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode)) {
                $wanted = $latin.GetString($encoding.GetBytes($form))
                $at = $content.IndexOf($wanted, [StringComparison]::OrdinalIgnoreCase)
                if ($at -ge 0) {
                    $around = $content.Substring($at, [Math]::Min(160, $content.Length - $at))
                    Stop-Release "$name holds a path of this machine: $($around -replace '[^ -~]', '')"
                }
            }
        }
    }
}

# The files under a folder by their names from it, with `/`, in one order everywhere.
function Get-Names([string]$Folder) {
    $names = [string[]]@(Get-ChildItem -LiteralPath $Folder -Recurse -File | ForEach-Object {
            [IO.Path]::GetRelativePath($Folder, $_.FullName).Replace('\', '/')
        })
    [Array]::Sort($names, [StringComparer]::Ordinal)
    $names
}

function New-Zip([string]$Folder, [string]$File, [string]$Top, [DateTimeOffset]$Time) {
    Add-Type -AssemblyName System.IO.Compression
    $stream = [IO.File]::Open($File, [IO.FileMode]::Create)
    try {
        $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($name in Get-Names $Folder) {
                $entry = $zip.CreateEntry("$Top/$name", [IO.Compression.CompressionLevel]::SmallestSize)
                $entry.LastWriteTime = $Time
                $into = $entry.Open()
                try {
                    $from = [IO.File]::OpenRead((Join-Path $Folder $name))
                    try { $from.CopyTo($into) } finally { $from.Dispose() }
                } finally { $into.Dispose() }
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
}

$required = @('docs/LICENSE.txt', 'docs/UnRAR-LICENSE.md', 'docs/THIRD-PARTY-NOTICES.txt')

if ($SkipTests -and -not $DryRun) {
    Stop-Release '-SkipTests goes only with -DryRun.'
}
if (-not $IsWindows) {
    Stop-Release 'this script runs on Windows.'
}
Test-Tools

$saved = @{}
foreach ($name in 'CARGO_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR', 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS',
    'CFLAGS_x86_64_pc_windows_msvc', 'CXXFLAGS_x86_64_pc_windows_msvc') {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
}
Push-Location $repo
try {
    # The version and the tree.
    $metadata = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { Stop-Release 'cargo metadata failed.' }
    $version = ($metadata.packages | Where-Object name -EQ 'tinker-archive-cli').version
    $commit = git rev-parse --short=10 HEAD
    if ($LASTEXITCODE -ne 0) { Stop-Release 'git rev-parse failed.' }
    $changed = git status --porcelain
    $tagged = @(git tag --points-at HEAD) -contains "v$version"
    if (-not $DryRun) {
        if ($changed) { Stop-Release "the work tree is changed:`n$($changed -join "`n")" }
        if (-not $tagged) { Stop-Release "HEAD does not have the tag v$version." }
    }
    $suffix = if ($DryRun) { "-dev.$commit" } else { '' }
    $time = [DateTimeOffset]::FromUnixTimeSeconds([long](git log -1 --format=%ct))

    $target = $metadata.target_directory
    $build = if ($metadata.PSObject.Properties['build_directory']) { $metadata.build_directory } else { $target }
    if (-not $Out) { $Out = Join-Path $target 'dist' }
    $Out = (New-Item -ItemType Directory -Force -Path $Out).FullName

    if (-not $SkipTests) {
        Invoke-Step 'format' cargo @('fmt', '--all', '--check')
        foreach ($features in @(@(), @('--no-default-features'))) {
            Invoke-Step "clippy $features" cargo (@('clippy', '--workspace', '--all-targets', '--locked') + $features +
                @('--', '-D', 'warnings'))
            Invoke-Step "test $features" cargo (@('test', '--workspace', '--locked') + $features)
        }
    }

    # A target folder of the release's own, so that nothing built for daily work is taken or redone.
    $env:CARGO_TARGET_DIR = Join-Path $target 'release-windows'
    $env:CARGO_BUILD_BUILD_DIR = Join-Path $build 'release-windows'
    Remove-Item Env:RUSTFLAGS, Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction Ignore
    # UnRAR and the other C and C++ code get Control Flow Guard too. Rust's flag does not reach them.
    $env:CFLAGS_x86_64_pc_windows_msvc = '/guard:cf'
    $env:CXXFLAGS_x86_64_pc_windows_msvc = '/guard:cf'
    New-Item -ItemType Directory -Force -Path $env:CARGO_TARGET_DIR | Out-Null

    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    # The longer of two folders inside one another has to come later: the last that fits is taken.
    $folders = @(
        @($cargoHome, 'cargo'), @($repo, '.'), @($target, 'target'), @($build, 'build'),
        @($env:CARGO_TARGET_DIR, 'target'), @($env:CARGO_BUILD_BUILD_DIR, 'build')
    ) | Sort-Object { $_[0].Length }
    $flags = @(
        '-Ctarget-feature=+crt-static', '-Ccontrol-flow-guard=yes', '-Clink-arg=/CETCOMPAT',
        '-Clink-arg=/PDBALTPATH:%_PDB%'
    ) + @($folders | ForEach-Object { "--remap-path-prefix=$($_[0])=$($_[1])" })
    # A file, not arguments: no quoting to get wrong. JSON's strings are TOML's.
    $config = Join-Path $env:CARGO_TARGET_DIR 'release.toml'
    @(
        "[target.$triple]"
        "rustflags = $(ConvertTo-Json -Compress -InputObject $flags)"
        '[profile.release]'
        'debug = "line-tables-only"'
    ) | Set-Content -LiteralPath $config -Encoding utf8NoBOM

    $release = @('--release', '--locked', '--target', $triple, '--config', $config)
    Invoke-Step 'build' cargo (@('build') + $release +
        @('-p', 'tinker-archive-gui', '-p', 'tinker-archive-cli'))
    Invoke-Step 'build the notices' cargo (@('build') + $release +
        @('-p', 'tinker-archive-gui', '--example', 'notices'))
    $built = Join-Path $env:CARGO_TARGET_DIR "$triple\release"

    $stage = Join-Path $env:CARGO_TARGET_DIR 'stage'
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    foreach ($folder in 'bin', 'docs', 'completions') {
        New-Item -ItemType Directory -Force -Path (Join-Path $stage $folder) | Out-Null
    }
    $app = Join-Path $stage 'tinker-archive.exe'
    $tka = Join-Path $stage 'bin\tka.exe'
    Copy-Item (Join-Path $built 'tinker-archive.exe') $app
    Copy-Item (Join-Path $built 'tka.exe') $tka
    Copy-Item 'LICENSE' (Join-Path $stage 'docs\LICENSE.txt')
    Copy-Item 'crates\unrar\LICENSE.md' (Join-Path $stage 'docs\UnRAR-LICENSE.md')
    Save-Output (Join-Path $built 'examples\notices.exe') @() (Join-Path $stage 'docs\THIRD-PARTY-NOTICES.txt')
    Save-Output $tka @('completions', 'powershell') (Join-Path $stage 'completions\tka.ps1')

    Write-Host '== check the programs'
    $says = & $tka --version
    if ($LASTEXITCODE -ne 0 -or $says -notmatch "\b$([regex]::Escape($version))\b") {
        Stop-Release "tka --version says '$says', not $version."
    }
    # Samples of others, from the tests. Listing them shows that RAR is in.
    foreach ($sample in 'test_read_format_rar.rar', 'test_read_format_rar5_compressed.rar') {
        & $tka list (Join-Path 'crates\core\tests\data\rar\libarchive' $sample) | Out-Null
        if ($LASTEXITCODE -ne 0) { Stop-Release "tka cannot list $sample (exit code $LASTEXITCODE)." }
    }
    $private = @($cargoHome, $repo, $target, $build, $env:USERPROFILE)
    Test-Program $app $private
    Test-Program $tka $private

    if ($Sign) {
        Invoke-Signing $app
        Invoke-Signing $tka
    }

    $made = @()
    $name = "tinker-archive-$version$suffix-windows-x64"
    # No sums while the files are being replaced: a run that fails leaves none rather than wrong ones.
    $sumsFile = Join-Path $Out 'SHA256SUMS-windows'
    Remove-Item -LiteralPath $sumsFile -ErrorAction Ignore
    if ($Only -contains 'zip') {
        Write-Host '== zip'
        $zipFile = Join-Path $Out "$name.zip"
        New-Zip $stage $zipFile "tinker-archive-$version" $time
        $zip = [IO.Compression.ZipFile]::OpenRead($zipFile)
        try { $held = @($zip.Entries | ForEach-Object FullName) } finally { $zip.Dispose() }
        $held | ForEach-Object { Write-Host "   $_" }
        foreach ($file in $required) {
            if ($held -notcontains "tinker-archive-$version/$file") { Stop-Release "the zip is missing $file." }
        }
        $made += $zipFile
    }
    if ($Only -contains 'setup') {
        Write-Host '== setup'
        $arguments = @(
            "/DVersion=$version", "/DNumbers=$($version -replace '[-+].*$', '').0", "/DStage=$stage",
            "/DSuffix=$suffix", "/O$Out"
        )
        if ($Sign) { $arguments += '/DSigned', "/Stka=$env:TKA_SIGN_COMMAND" }
        $arguments += 'packaging\windows\setup.iss'
        # The compiler writes out the signing command as it runs it: those lines are never shown.
        $output = @(& (Find-Compiler) @arguments 2>&1 | ForEach-Object { "$_" } |
                Where-Object { -not ($Sign -and ($_ -match 'Sign ?Tool' -or $_.Contains($env:TKA_SIGN_COMMAND))) })
        if ($LASTEXITCODE -ne 0) {
            $output | ForEach-Object { Write-Host $_ }
            Stop-Release "Inno Setup failed (exit code $LASTEXITCODE)."
        }
        # A setup program cannot be listed, so what the compiler says it packed is taken.
        # It writes a path with the prefix that lifts Windows' limit on length.
        $held = @($output | ForEach-Object {
                if ($_ -match '^\s*Compressing: (?:\\\\\?\\)?(.+?)(\s+\([\d.]+\))?$') { $Matches[1] }
            })
        $held | ForEach-Object { Write-Host "   $_" }
        foreach ($file in $required) {
            if ($held -notcontains (Join-Path $stage $file)) { Stop-Release "the installer is missing $file." }
        }
        $setup = Join-Path $Out "$name-setup.exe"
        if (-not (Test-Path -LiteralPath $setup)) { Stop-Release "Inno Setup did not write $setup." }
        if ($Sign -and (Get-AuthenticodeSignature -LiteralPath $setup).Status -eq 'NotSigned') {
            Stop-Release 'the installer is not signed.'
        }
        $made += $setup
    }

    $symbols = Join-Path $Out "symbols\tinker-archive-$version$suffix-windows-x64"
    New-Item -ItemType Directory -Force -Path $symbols | Out-Null
    # Their own names: a debugger looks for those.
    Copy-Item (Join-Path $built 'tinker_archive.pdb'), (Join-Path $built 'tka.pdb') $symbols

    # One line a file, as sha256sum writes and reads it: of every download of this version that the folder holds, as it
    # is now, since -Only leaves the others where they were.
    $downloads = "$name-setup.exe", "$name.zip" | ForEach-Object { Join-Path $Out $_ } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf }
    $sums = foreach ($file in $downloads) {
        "$((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant())  $(Split-Path -Leaf $file)`n"
    }
    Set-Content -LiteralPath $sumsFile -Value ($sums -join '') -NoNewline -Encoding ascii

    Write-Host "`nIn $Out"
    foreach ($file in @($made) + $app + $tka) {
        Write-Host ('  {0,8:N1} MB  {1}' -f ((Get-Item -LiteralPath $file).Length / 1MB), (Split-Path -Leaf $file))
    }
    Write-Host '  SHA256SUMS-windows, symbols\'
    if (-not $Sign) {
        Write-Host 'NOT SIGNED: neither the programs nor the installer. Windows will warn whoever downloads them.'
    }
    Write-Host 'Nothing was uploaded, tagged or published. Next: try the files, then join the SHA256SUMS parts.'
} finally {
    foreach ($name in $saved.Keys) {
        [Environment]::SetEnvironmentVariable($name, $saved[$name])
    }
    Pop-Location
}

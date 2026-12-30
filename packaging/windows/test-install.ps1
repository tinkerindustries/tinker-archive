#requires -Version 7.3
<#
.SYNOPSIS
Installs, upgrades and removes Tinker Archive for real, for the current user, and reports every difference it leaves
behind (docs/design/packaging.md, section 9: checks 9, 10 and 12).

.DESCRIPTION
THIS CHANGES THE REGISTRY OF WHOEVER RUNS IT. Ask them first.

Between its first install and its uninstall it adds, under HKEY_CURRENT_USER: the file types, menu entries and list of
the app under Software\Classes, Software\TinkerArchive and Software\RegisteredApplications; the installed folder's bin
on the user's Path; and Setup's Uninstall key. It also adds a Start menu shortcut, installs into -Folder, and writes
into %APPDATA%\Tinker Archive. All of that is taken away by the uninstaller, which is what is being tested. It needs no
administrator rights. It takes two to three minutes, most of it reading the registry between the steps.

It refuses to start if the app is installed or any of those keys is there. It repairs nothing: if something is left or
lost, it says what, and prints the Path there was before. The settings file is copied aside and put back.

What it reads of others stays out of -Results. The user's environment variables are never written down: only a hash of
each is compared, and Path alone in full. An export of any other key is deleted as soon as it is read, and the lists of
files are held in memory. -Results is left with Setup's logs and, when something is not as expected, the lines that
differ and the Path there was before.

.PARAMETER Setup
The installer to test.
.PARAMETER ChangeMyRegistry
Says that the person whose registry this is has agreed. Without it the script does nothing.
.PARAMETER Folder
Where to install. Must not exist.
.PARAMETER Results
Where the logs and differences go.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [switch]$ChangeMyRegistry,
    [string]$Folder = 'D:\tka-install-test',
    [string]$Results = 'D:\tka-install-test-results'
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

$uninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall'
$ownKey = "$uninstallKey\{12F3EF01-88C1-44D8-8534-661A0C192308}_is1"
$extensions = '.zip', '.7z', '.rar', '.tar', '.tgz', '.gz', '.001'
$types = @(
    @('.zip', 'TinkerArchive.Zip.1', 'ZIP archive', 11),
    @('.7z', 'TinkerArchive.SevenZip.1', '7z archive', 12),
    @('.rar', 'TinkerArchive.Rar.1', 'RAR archive', 13),
    @('.tar', 'TinkerArchive.Tar.1', 'tar archive', 14),
    @('.tgz', 'TinkerArchive.Tar.1', 'tar archive', 14),
    @('.gz', 'TinkerArchive.Gzip.1', 'gzip file', 15))
# What Windows writes by itself while programs run: Explorer's note of programs' names and of how folders look, and when
# the apps that come with Windows last ran.
$noise = @(
    'Software\Classes\Local Settings\MuiCache',
    'Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache',
    'Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\BagMRU',
    'Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\Bags',
    'Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData')

$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$data = Join-Path $env:APPDATA 'Tinker Archive'
$settings = Join-Path $data 'settings.json'
$app = Join-Path $Folder 'tinker-archive.exe'
$tka = Join-Path $Folder 'bin\tka.exe'
$uninstaller = Join-Path $Folder 'unins000.exe'
$differences = Join-Path $Results 'differences.txt'
$pathFile = Join-Path $Results 'path-before.txt'
$problems = [Collections.Generic.List[string]]::new()
$compared = $false

function Note-Problem([string]$What) {
    $problems.Add($What)
    Write-Host "PROBLEM: $What" -ForegroundColor Red
    Add-Content -LiteralPath $differences -Value $What
}

# A value of HKEY_CURRENT_USER, unexpanded, with its kind. Nothing if it is not there.
function Get-Value([string]$Key, [string]$Name) {
    $open = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($Key)
    if (-not $open) { return }
    try {
        $value = $open.GetValue($Name, $null, 'DoNotExpandEnvironmentNames')
        if ($null -ne $value) {
            [pscustomobject]@{ Data = $value; Kind = "$($open.GetValueKind($Name))" }
        }
    } finally { $open.Dispose() }
}

# Every key and value under the places an install can touch: key, or key and value name, to the value as `reg export`
# writes it. An export holds what other programs keep there, so it is deleted as soon as it is read.
function Read-Registry {
    $entries = [Collections.Generic.Dictionary[string, string]]::new([StringComparer]::OrdinalIgnoreCase)
    $file = Join-Path $Results 'export.tmp'
    foreach ($root in 'Software\Classes', 'Software\RegisteredApplications', 'Software\TinkerArchive', $uninstallKey) {
        $open = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($root)
        if (-not $open) { continue }
        $open.Dispose()
        try {
            reg.exe export "HKCU\$root" $file /y | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "reg export of HKCU\$root failed." }
            $key = ''
            $line = ''
            foreach ($part in [IO.File]::ReadLines($file)) {
                # A long value goes on over lines that end in `\`.
                if ($part.EndsWith('\') -and ($line -or $part -match '=hex')) {
                    $line += $part.Substring(0, $part.Length - 1).Trim()
                    continue
                }
                $line += if ($line) { $part.Trim() } else { $part }
                if ($line -match '^\[HKEY_CURRENT_USER\\(.*)\]$') {
                    $key = $Matches[1]
                    $entries[$key] = ''
                } elseif ($line -match '^(@|"(?:[^"\\]|\\.)*")=(.*)$') {
                    $name = if ($Matches[1] -eq '@') { '' } else {
                        $Matches[1].Substring(1, $Matches[1].Length - 2) -replace '\\(.)', '$1'
                    }
                    $entries["$key`t$name"] = $Matches[2]
                }
                $line = ''
            }
        } finally { Remove-Item -LiteralPath $file -Force -ErrorAction Ignore }
    }
    Add-Environment $entries
    $entries
}

# The user's environment variables can hold tokens, so they are read here and never written down. Of each only a hash
# is kept, and of Path the whole value.
function Add-Environment($Entries) {
    $open = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    if (-not $open) { return }
    try {
        $Entries['Environment'] = ''
        foreach ($name in $open.GetValueNames()) {
            $value = $open.GetValue($name, $null, 'DoNotExpandEnvironmentNames')
            $text = "$($open.GetValueKind($name)):$(@($value) -join "`0")"
            if ($name -ine 'Path') {
                $hash = [Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($text))
                $text = [Convert]::ToHexString($hash)
            }
            $Entries["Environment`t$name"] = $text
        }
        foreach ($below in $open.GetSubKeyNames()) { $Entries["Environment\$below"] = '' }
    } finally { $open.Dispose() }
}

# The files that an install could leave.
function Read-Files {
    $(Get-ChildItem -LiteralPath $startMenu -Recurse -Force | ForEach-Object FullName)
    if (Test-Path -LiteralPath $data) { Get-ChildItem -LiteralPath $data -Recurse -Force | ForEach-Object FullName }
    Get-ChildItem -LiteralPath (Split-Path -Parent $Folder) -Force | ForEach-Object FullName
}

# The entries of the table in section 2 for the given switches: each a key, a name and the data.
function Get-Expected([string[]]$Tasks) {
    $classes = 'Software\Classes'
    if ($Tasks -contains 'open') {
        foreach ($type in $types) {
            $extension, $id, $description, $icon = $type
            , @("$classes\$id", '', $description)
            , @("$classes\$id\DefaultIcon", '', "`"$app`",-$icon")
            , @("$classes\$id\shell\open\command", '', "`"$app`" -- `"%1`"")
            , @("$classes\$extension\OpenWithProgids", $id, '')
            , @('Software\TinkerArchive\Capabilities\FileAssociations', $extension, $id)
        }
        $capabilities = 'Software\TinkerArchive\Capabilities'
        , @($capabilities, 'ApplicationName', 'Tinker Archive')
        , @($capabilities, 'ApplicationDescription', 'Opens and extracts ZIP, 7z, RAR, tar and gzip archives')
        , @($capabilities, 'ApplicationIcon', "`"$app`",-1")
        , @('Software\RegisteredApplications', 'Tinker Archive', $capabilities)
    }
    foreach ($command in @(
            @('here', 'TinkerArchive.ExtractHere', 'Extract here', '--extract-here'),
            @('folder', 'TinkerArchive.ExtractToFolder', 'Extract to folder', '--extract-to'))) {
        $task, $name, $words, $option = $command
        if ($Tasks -notcontains $task) { continue }
        foreach ($extension in $extensions) {
            $key = "$classes\SystemFileAssociations\$extension\shell\$name"
            , @($key, 'MUIVerb', $words)
            , @($key, 'Icon', "`"$app`",-1")
            , @($key, 'MultiSelectModel', 'Player')
            if ($extension -eq '.001') {
                , @($key, 'AppliesTo', 'System.FileName:~"*.7z.001" OR System.FileName:~"*.zip.001"')
            }
            , @("$key\command", '', "`"$app`" $option -- `"%1`"")
        }
    }
}

# Compares the registry and the files with what was there before, plus the entries of the given switches.
function Test-State([string]$Label, [string[]]$Tasks, [bool]$Installed) {
    Write-Host "== $Label"
    $now = Read-Registry
    $expected = @(Get-Expected $Tasks)
    $allowed = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($entry in $expected) {
        $key, $name, $text = $entry
        $value = Get-Value $key $name
        if (-not $value -or $value.Data -cne $text -or $value.Kind -ne 'String') {
            Note-Problem "${Label}: $key [$name] should be '$text', is '$(if ($value) { $value.Data })'"
        }
        [void]$allowed.Add("$key`t$name")
        for ($above = $key; $above.Contains('\'); $above = $above.Substring(0, $above.LastIndexOf('\'))) {
            [void]$allowed.Add($above)
        }
    }

    $path = Get-Value 'Environment' 'Path'
    $wanted = if ($pathBefore) { $pathBefore.Data } else { '' }
    if ($Tasks -contains 'path') {
        $bin = Join-Path $Folder 'bin'
        $wanted = if (-not $wanted) { $bin } elseif ($wanted.EndsWith(';')) { "$wanted$bin;" } else { "$wanted;$bin" }
    }
    $is = if ($path) { $path.Data } else { '' }
    if ($is -cne $wanted) { Note-Problem "${Label}: the user's Path is '$is', should be '$wanted'" }
    if ($pathBefore -and $path -and $path.Kind -ne $pathBefore.Kind) {
        Note-Problem "${Label}: Path was $($pathBefore.Kind), is $($path.Kind)"
    }

    $left = @{}
    foreach ($item in @($now.Keys) + @($before.Keys) | Sort-Object -Unique) {
        if ($now.ContainsKey($item) -and $before.ContainsKey($item) -and $now[$item] -ceq $before[$item]) { continue }
        if ($allowed.Contains($item) -and -not $before.ContainsKey($item)) { continue }
        if ($item -ieq "Environment`tPath") { continue }
        $key = $item.Split("`t")[0]
        if ($Installed -and ($key -ieq $ownKey)) { continue }
        $known = $noise | Where-Object { $key -ieq $_ -or $key.StartsWith("$_\", 'OrdinalIgnoreCase') } |
            Select-Object -First 1
        if ($known) { $left[$known] = 1 + $left[$known]; continue }
        # The app removes the key of an extension that its own value leaves empty. It cannot tell one that was there,
        # empty, before it, and nothing reads an empty one.
        if ($emptyBefore -contains $item -and -not $now.ContainsKey($item)) {
            Write-Host "   gone, and was empty before: $item"
            continue
        }
        $how = if (-not $before.ContainsKey($item)) { 'added' } elseif (-not $now.ContainsKey($item)) { 'removed' }
        else { 'changed' }
        Note-Problem "${Label}: $how $($item.Replace("`t", ' [') )$(if ($item.Contains("`t")) { ']' })"
        # What differs, so that it can be put right by hand. Of a variable there is only a hash, which says nothing.
        if ($key -ine 'Environment' -and $item.Contains("`t")) {
            if ($before.ContainsKey($item)) { Add-Content -LiteralPath $differences -Value "  before: $($before[$item])" }
            if ($now.ContainsKey($item)) { Add-Content -LiteralPath $differences -Value "  now: $($now[$item])" }
        }
    }
    foreach ($known in $left.Keys) { Write-Host "   left out, Windows' own: $($left[$known]) under $known" }

    $files = @(Read-Files)
    foreach ($difference in Compare-Object @($filesBefore) $files) {
        $file = $difference.InputObject
        $ours = $file -ieq $Folder -or $file -ieq $data -or $file -ieq $settings -or
            ($Installed -and $file -ieq (Join-Path $startMenu 'Tinker Archive.lnk'))
        if (-not $ours) {
            Note-Problem "${Label}: $(if ($difference.SideIndicator -eq '=>') { 'added' } else { 'removed' }) $file"
        }
    }
}

# Runs a program and waits for it and whatever it starts.
function Invoke-Waiting([string]$Program, [string]$Arguments) {
    $run = Start-Process -FilePath $Program -ArgumentList $Arguments -Wait -PassThru
    if ($run.ExitCode -ne 0) {
        Note-Problem "$(Split-Path -Leaf $Program) $Arguments ended with exit code $($run.ExitCode)"
    }
}

function Install([string]$Label, [string]$Tasks) {
    $log = Join-Path $Results "$Label-setup.log"
    Invoke-Waiting $Setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART $Tasks /DIR=`"$Folder`" /LOG=`"$log`""
}

if (-not $ChangeMyRegistry) {
    throw 'This installs for real and changes your registry. Read its help, then give -ChangeMyRegistry.'
}
$Setup = (Resolve-Path -LiteralPath $Setup).Path

# Nothing of the app's may be there already: the test would take it away.
$found = @()
if (Test-Path -LiteralPath $Folder) { $found += "the folder $Folder" }
if (Get-Process -Name 'tinker-archive', 'tka' -ErrorAction Ignore) { $found += 'a running tinker-archive or tka' }
if (Test-Path -LiteralPath (Join-Path $startMenu 'Tinker Archive.lnk')) { $found += 'a Start menu shortcut' }
foreach ($key in @($ownKey, 'Software\TinkerArchive') +
    @($types | ForEach-Object { "Software\Classes\$($_[1])" }) +
    @($extensions | ForEach-Object {
            "Software\Classes\SystemFileAssociations\$_\shell\TinkerArchive.ExtractHere"
            "Software\Classes\SystemFileAssociations\$_\shell\TinkerArchive.ExtractToFolder"
        })) {
    $open = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($key)
    if ($open) { $open.Dispose(); $found += "HKCU\$key" }
}
if (Get-Value 'Software\RegisteredApplications' 'Tinker Archive') { $found += 'the RegisteredApplications value' }
foreach ($type in $types) {
    if (Get-Value "Software\Classes\$($type[0])\OpenWithProgids" $type[1]) { $found += "$($type[0]) OpenWithProgids" }
}
$pathBefore = Get-Value 'Environment' 'Path'
if ($pathBefore -and $pathBefore.Data -match [regex]::Escape((Join-Path $Folder 'bin'))) { $found += 'a Path entry' }
if ($found) {
    throw "Not started, as these are there already:`n  $($found -join "`n  ")"
}

New-Item -ItemType Directory -Force -Path $Results | Out-Null
Remove-Item -LiteralPath $differences -Force -ErrorAction Ignore
$work = Join-Path $Results 'work'
if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
New-Item -ItemType Directory -Path $work | Out-Null

# The settings aside. Where there are none, some are made, to see that removing the app leaves them.
$hadData = Test-Path -LiteralPath $data
$hadSettings = Test-Path -LiteralPath $settings
$aside = Join-Path $Results 'settings.json.aside'
if ($hadSettings) { Copy-Item -LiteralPath $settings -Destination $aside -Force }
else {
    New-Item -ItemType Directory -Force -Path $data | Out-Null
    Set-Content -LiteralPath $settings -Value '{}'
}

# Kept until the end shows that nothing changed, in case the script is cut off.
$pathBefore | ForEach-Object { "$($_.Kind)`n$($_.Data)" } | Set-Content -LiteralPath $pathFile
$before = Read-Registry
$emptyBefore = @($extensions | ForEach-Object { "Software\Classes\$_" } | Where-Object {
        $key = $_
        $before.ContainsKey($key) -and
        -not ($before.Keys | Where-Object { $_.StartsWith("$key`t", 'OrdinalIgnoreCase') -or $_.StartsWith("$key\", 'OrdinalIgnoreCase') })
    })
$filesBefore = @(Read-Files)
$started = Get-Date

try {
    Install '1-none' ''
    Test-State '1-none' @() $true

    $all = 'open', 'here', 'folder', 'path'
    Install '2-all' "/TASKS=`"$($all -join ',')`""
    Test-State '2-all' $all $true

    Install '3-again' ''
    Test-State '3-again' $all $true

    # Changed in the app since, as its Settings do it.
    $some = 'open', 'folder'
    Invoke-Waiting $app "--integrate $($some -join ',')"
    Install '3-some' ''
    Test-State '3-some' $some $true

    Install '4-off' '/TASKS=""'
    Test-State '4-off' @() $true

    Install '5-all' "/TASKS=`"$($all -join ',')`""
    Test-State '5-all' $all $true

    Write-Host '== extract'
    Set-Content -LiteralPath (Join-Path $work 'hello.txt') -Value 'hello' -NoNewline
    Compress-Archive -LiteralPath (Join-Path $work 'hello.txt') -DestinationPath (Join-Path $work 'hello.zip')
    Invoke-Waiting $tka "x `"$work\hello.zip`" -o `"$work\by-tka`""
    New-Item -ItemType Directory -Path (Join-Path $work 'here') | Out-Null
    Copy-Item (Join-Path $work 'hello.zip') (Join-Path $work 'here')
    Invoke-Waiting $app "--extract-here -- `"$work\here\hello.zip`""
    foreach ($file in "$work\by-tka\hello.txt", "$work\here\hello.txt") {
        if (-not (Test-Path -LiteralPath $file)) { Note-Problem "extracting did not give $file" }
    }
} finally {
    if (Test-Path -LiteralPath $uninstaller) {
        Write-Host '== uninstall'
        Invoke-Waiting $uninstaller '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
        if (-not (Test-Path -LiteralPath $settings)) { Note-Problem 'uninstalling removed settings.json' }
        Test-State '6-after' @() $false
        if (Test-Path -LiteralPath $Folder) { Note-Problem "$Folder is still there" }
        $compared = $true
    }
    if ($hadSettings) {
        Copy-Item -LiteralPath $aside -Destination $settings -Force
        Remove-Item -LiteralPath $aside -Force
    } else {
        Remove-Item -LiteralPath $settings -Force -ErrorAction Ignore
        if (-not $hadData -and -not (Get-ChildItem -LiteralPath $data -Force -ErrorAction Ignore)) {
            Remove-Item -LiteralPath $data -Force -ErrorAction Ignore
        }
    }
    if ($compared -and -not $problems.Count) {
        Remove-Item -LiteralPath $pathFile -Force -ErrorAction Ignore
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Ignore
    }
    Write-Host "`nThe registry had the app's entries for $([int]((Get-Date) - $started).TotalSeconds) seconds at most."
    if ($problems.Count) {
        Write-Host "$($problems.Count) differences from what was expected. Nothing was repaired." -ForegroundColor Red
        Write-Host "The user's Path before the test ($($pathBefore ? $pathBefore.Kind : 'none')):"
        Write-Host $($pathBefore ? $pathBefore.Data : '')
        if (Test-Path -LiteralPath $uninstaller) { Write-Host "The app is still installed: run $uninstaller" }
    }
}
if ($problems.Count) { exit 1 }
Write-Host 'All as expected.'

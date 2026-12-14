#requires -Version 7.4
# This suite is unsigned. Verify the ZIP hash against a trusted channel
# and extract to a clean, protected directory BEFORE running any script.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-PlainPath([string]$Path) {
    $full = [IO.Path]::GetFullPath($Path)
    if ($IsWindows -and $full -notmatch '^[a-zA-Z]:\\') { throw 'Local paths only.' }
    $parts = [Collections.Generic.Stack[string]]::new()
    for ($p = $full; $p; $p = [IO.Path]::GetDirectoryName($p)) { $parts.Push($p) }
    foreach ($p in $parts) {
        if ([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Links and reparse points are forbidden.'
        }
    }
}

function Read-Tree([string]$Root) {
    Assert-PlainPath $Root
    foreach ($entry in [IO.DirectoryInfo]::new($Root).EnumerateFileSystemInfos()) {
        if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid package link.' }
        if ($entry -is [IO.DirectoryInfo]) { Read-Tree $entry.FullName }
        else { $entry }
    }
}

function Assert-AppPath([string]$Relative, [string]$Component) {
    if ($Component -ceq 'Server') {
        if ($Relative -cnotin @('app/api.exe','app/FONT-LICENSE.txt')) { throw 'Unexpected server file.' }
        return
    }
    # Only files from a fresh x64 publish. In particular no arbitrary JSON,
    # environment, certificate/key, SQL, dump, log, archive or script payload.
    if ($Relative -cnotmatch '^app/(?:[\w-][\w. -]*/)*[\w-][\w. -]*$' -or
        ($Relative -notmatch '\.(dll|pri|xbf|winmd|mui|png|jpg|svg|ttf|otf|xml|manifest|dat)$' -and
         $Relative -notmatch '^app/(Shell\.exe|Shell\.(deps|runtimeconfig)\.json)$' -and
         $Relative -notmatch '/(DeploymentAgent|RestartAgent)\.exe$' -and
         $Relative -notmatch '/workloads(\.(j32|lnl|stx|qnn|365))?\.json$' -and
         $Relative -notmatch '/Microsoft\.UI\.Xaml/Assets/map\.html$' -and
         $Relative -notmatch '/(LICENSE|THIRD-PARTY-NOTICES|ThirdPartyNotices)\.txt$')) {
        throw 'Unexpected workstation payload type. Inspect a clean publish.'
    }
}

function Read-Package([string]$Root, [string]$Component, [switch]$Installed) {
    Assert-PlainPath $Root
    $items = @(Read-Tree $Root)
    $manifest = Get-Content -LiteralPath (Join-Path $Root 'manifest.json') -Raw | ConvertFrom-Json
    if ($manifest.product -cne 'MinhDuc' -or $manifest.component -cne $Component -or
        $manifest.architecture -cne 'x64' -or $manifest.version -notmatch '^\d+\.\d+\.\d+$' -or
        $manifest.schema -lt 1 -or $manifest.signed -ne $false) { throw 'Invalid package identity.' }
    $expected = @{}
    $scripts = @("Install-$Component.ps1","Uninstall-$Component.ps1",'Package.Common.ps1','Test-Deployment.ps1')
    if ($Component -eq 'Server') {
        $scripts += 'Protect-ServerConfig.ps1','Server.Common.ps1','service.env.example','Uat.Common.ps1'
    }
    foreach ($entry in $manifest.files) {
        $path = [string]$entry.path
        if ($path.StartsWith('app/', [StringComparison]::Ordinal)) {
            Assert-AppPath $path $Component
            if ($Installed) { $path = $path.Substring(4) }
        } elseif ($path -cin $scripts) {
            if ($Installed) { continue }
        } else { throw 'Unexpected package entry.' }
        if ($expected.ContainsKey($path) -or $entry.sha256 -notmatch '^[A-Fa-f0-9]{64}$') {
            throw 'Invalid package manifest.'
        }
        $expected[$path] = $entry.sha256
    }
    if (!$Installed) {
        foreach ($name in $scripts) {
            if (!$expected.ContainsKey($name)) { throw 'Required deployment file missing.' }
        }
    }
    $binary = if ($Component -eq 'Server') { 'api.exe' } else { 'Shell.exe' }
    if (!$Installed) { $binary = "app/$binary" }
    if (!$expected.ContainsKey($binary)) { throw 'Executable missing.' }
    if ($Component -eq 'Server' -and $manifest.schema -ge 21) {
        $fontLicense = if ($Installed) { 'FONT-LICENSE.txt' } else { 'app/FONT-LICENSE.txt' }
        if (!$expected.ContainsKey($fontLicense)) { throw 'PDF font license missing.' }
    }
    foreach ($file in $items) {
        $name = [IO.Path]::GetRelativePath($Root, $file.FullName).Replace('\','/')
        if ($name -ceq 'manifest.json') { continue }
        if (!$expected.ContainsKey($name) -or
            (Get-FileHash -Algorithm SHA256 -LiteralPath $file.FullName).Hash -ne $expected[$name]) {
            throw 'Unknown or modified file. Installation stopped.'
        }
        $expected.Remove($name)
    }
    if ($expected.Count) { throw 'Incomplete package.' }
    return $manifest
}

function Install-Payload([string]$Source, [string]$Target, [string]$Component) {
    $parent = [IO.Path]::GetDirectoryName($Target)
    Assert-PlainPath $parent
    $stage = Join-Path $parent ([Guid]::NewGuid().ToString('N'))
    $old = Join-Path $parent ([Guid]::NewGuid().ToString('N'))
    $upgrade = Test-Path -LiteralPath $Target
    if ($upgrade) { $null = Read-Package $Target $Component -Installed }
    $null = New-Item -ItemType Directory -Path $stage
    try {
        $app = Join-Path $Source 'app'
        foreach ($file in Read-Tree $app) {
            $relative = [IO.Path]::GetRelativePath($app, $file.FullName)
            Assert-AppPath ('app/' + $relative.Replace('\','/')) $Component
            $dest = Join-Path $stage $relative
            $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
            [IO.File]::Copy($file.FullName, $dest)
        }
        [IO.File]::Copy((Join-Path $Source 'manifest.json'), (Join-Path $stage 'manifest.json'))
        $null = Read-Package $stage $Component -Installed
        if ($upgrade) { [IO.Directory]::Move($Target, $old) }
        try { [IO.Directory]::Move($stage, $Target) }
        catch {
            if ($upgrade) { [IO.Directory]::Move($old, $Target) }
            throw
        }
        if ($upgrade) { [IO.Directory]::Delete($old, $true) }
    } finally {
        if ([IO.Directory]::Exists($stage)) { [IO.Directory]::Delete($stage, $true) }
    }
}

function Assert-WindowsSession([bool]$Admin) {
    if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Requires Windows x64 and PowerShell 7.4+.' }
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($Admin -ne $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Use an elevated server session or an unelevated workstation session.'
    }
}

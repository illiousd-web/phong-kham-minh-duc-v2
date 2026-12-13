#requires -Version 7.4
#requires -RunAsAdministrator
# Run after provisioning or rotating certificates, and after an upgrade.
. "$PSScriptRoot/Server.Common.ps1"
$svc = Get-OurService
if (!$svc -or $svc.State -ne 'Stopped') { throw 'Stop the installed service first.' }
$serviceSid = Get-ServiceIdentity
foreach ($dir in $stateRoot,$stateDir,$settings,$tls) { Assert-PrivateDirectory $dir }
$envFile = Join-Path $settings 'service.env'
$required = @($envFile) + @('ca.cer','server.cer','server.key' | ForEach-Object { Join-Path $tls $_ })
$files = @(Read-Tree $settings)
if ($files.Count -ne 4 -or @($files | Where-Object { $_.FullName -cnotin $required }).Count) {
    throw 'Expected service.env and exactly ca.cer, server.cer, server.key under config/tls.'
}
foreach ($file in $files) {
    $node = Get-Item -LiteralPath $file.FullName -Force
    if ($node.LinkType) { throw 'Configuration files must not be links.' }
    $acl = Get-DeploymentAcl $false ReadAndExecute
    [IO.FileSystemAclExtensions]::SetAccessControl($file, $acl)
}
$port = 0
try {
    foreach ($line in [IO.File]::ReadLines($envFile)) {
        if ($line -cmatch '^V2_BIND=.+:([0-9]{1,5})$') { $port = [int]$Matches[1] }
    }
} catch { throw 'Cannot validate V2_BIND.' }
$rule = Get-OurRule
if (!$rule -or !$port) { throw 'Missing HTTPS rule or V2_BIND port.' }
$profiles = @(([string]$rule.Profile) -split ',' | ForEach-Object { $_.Trim() })
$filters = @($rule | Get-NetFirewallPortFilter)
if ($profiles.Count -ne 2 -or $profiles -notcontains 'Private' -or $profiles -notcontains 'Domain' -or
    [string]$rule.Enabled -ne 'True' -or [string]$rule.Action -ne 'Allow' -or [string]$rule.Direction -ne 'Inbound' -or
    $filters.Count -ne 1 -or [string]$filters[0].Protocol -ne 'TCP' -or
    @($filters[0].LocalPort).Count -ne 1 -or [string]$filters[0].LocalPort -ne [string]$port) {
    throw 'Check HTTPS profiles, scope and V2_BIND port before starting.'
}
Write-Host 'Configuration permissions set. Review schema and prerequisites before starting.'

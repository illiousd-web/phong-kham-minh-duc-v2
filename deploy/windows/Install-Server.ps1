#requires -Version 7.4
#requires -RunAsAdministrator
[CmdletBinding()]
param([Parameter(Mandatory)][ValidateRange(1,65535)][int]$HttpsPort)
. "$PSScriptRoot/Server.Common.ps1"

function Get-StartupPolicy($Service) {
    # Win32_Service splits automatic and delayed automatic across two fields.
    switch ([string]$Service.StartMode) {
        'Manual'   { return 'demand' }
        'Disabled' { return 'disabled' }
        'Auto' {
            if ($Service.DelayedAutoStart -isnot [bool]) { throw 'Cannot determine automatic start policy.' }
            if ($Service.DelayedAutoStart) { return 'delayed-auto' }
            return 'auto'
        }
        default { throw 'Unknown service start mode. Inspect before upgrading.' }
    }
}

$package = Read-Package $PSScriptRoot Server
$prior = Get-OurService
$rule = Get-OurRule
$startup = 'demand'
if ($prior) {
    $startup = Get-StartupPolicy $prior
    if (!(Test-Path -LiteralPath $program)) { throw 'Existing service has no package. Inspect first.' }
    $null = Read-Package $program Server -Installed
    Stop-OurService
    Invoke-ServiceControl config $serviceName 'start=' disabled
} else {
    # Specify obj= on the FIRST CreateService call. Never use a default identity.
    Invoke-ServiceControl create $serviceName 'binPath=' $image 'obj=' $serviceAccount 'start=' disabled 'type=' own
}
if (!(Get-OurService)) { throw 'Service identity was not confirmed.' }
$serviceSid = Get-ServiceIdentity
Invoke-ServiceControl sidtype $serviceName unrestricted
Invoke-ServiceControl privs $serviceName SeChangeNotifyPrivilege
Set-LimitedRecovery
foreach ($dir in $programRoot,$stateRoot,$stateDir,$settings,$tls) {
    Initialize-PrivateDirectory $dir
}
foreach ($leaf in 'logs','data') {
    Initialize-PrivateDirectory (Join-Path $stateDir $leaf) Modify
}
Install-Payload $PSScriptRoot $program Server

if ($rule) { $rule | Remove-NetFirewallRule }
$null = New-NetFirewallRule -Name $ruleName -DisplayName 'MinhDuc API HTTPS' -PolicyStore PersistentStore `
    -Direction Inbound -Action Allow -Enabled True -Profile Private,Domain -Protocol TCP `
    -Program $binary -LocalPort $HttpsPort -RemoteAddress LocalSubnet
Invoke-ServiceControl config $serviceName 'start=' $startup
$installed = Get-OurService
if (!$installed -or $installed.State -ne 'Stopped' -or (Get-StartupPolicy $installed) -ne $startup) {
    throw 'Expected a stopped service with the selected startup policy. Check SCM.'
}
Write-Host "MinhDuc server $($package.version) installed, stopped. Provision TLS and configuration, then run Protect-ServerConfig.ps1."

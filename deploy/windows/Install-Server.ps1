#requires -Version 7.4
#requires -RunAsAdministrator
[CmdletBinding()]
param([Parameter(Mandatory)][ValidateRange(1,65535)][int]$HttpsPort)
. "$PSScriptRoot/Server.Common.ps1"
$package = Read-Package $PSScriptRoot Server
$prior = Get-OurService
$rule = Get-OurRule
if ($prior) {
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
Invoke-ServiceControl config $serviceName 'start=' demand
Write-Host "MinhDuc server $($package.version) installed, stopped. Provision TLS and configuration, then run Protect-ServerConfig.ps1."

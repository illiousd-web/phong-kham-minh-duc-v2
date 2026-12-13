#requires -Version 7.4
#requires -RunAsAdministrator
. "$PSScriptRoot/Server.Common.ps1"
$svc = Get-OurService
$rule = Get-OurRule
$hasProgram = Test-Path -LiteralPath $program
if ($hasProgram) { $null = Read-Package $program Server -Installed }
if ($svc) {
    Stop-OurService
    Invoke-ServiceControl delete $serviceName
}
if ($rule) { $rule | Remove-NetFirewallRule }
if ($hasProgram) { [IO.Directory]::Delete($program, $true) }
Write-Host 'Service, rule and verified program package removed. All persistent data retained.'

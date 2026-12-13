#requires -Version 7.4
. "$PSScriptRoot/Package.Common.ps1"
Assert-WindowsSession $false
$app = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'MinhDuc/Workstation/app'
if (Test-Path -LiteralPath $app) {
    $null = Read-Package $app Workstation -Installed
    [IO.Directory]::Delete($app, $true)
}
Write-Host 'Workstation binaries removed. The HTTPS address is retained.'

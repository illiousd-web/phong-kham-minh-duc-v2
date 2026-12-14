#requires -Version 7.4
#requires -RunAsAdministrator
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateRange(1,65535)][int]$HttpsPort,
    [switch]$Uat,
    [string]$PgBin,
    [string]$UatClusterDir
)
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
$uatConfig = $null
if ($Uat) {
    if (!$PgBin -or !$UatClusterDir -or $HttpsPort -eq 55445 -or $prior -or $rule -or
        (Test-Path -LiteralPath $stateRoot) -or (Test-Path -LiteralPath $programRoot)) {
        throw 'UAT cần VM trắng, PostgreSQL riêng, hai đường dẫn tuyệt đối và cổng HTTPS khác 55445.'
    }
    if (![IO.Path]::IsPathFullyQualified($PgBin) -or ![IO.Path]::IsPathFullyQualified($UatClusterDir)) {
        throw 'Chỉ nhận đường dẫn tuyệt đối cho PostgreSQL UAT.'
    }
    . "$PSScriptRoot/Uat.Common.ps1"
    $dba = Read-Host 'Mật khẩu postgres của cụm UAT mới' -AsSecureString
    $owner = Read-Host 'Mật khẩu UAT owner riêng từ kho bí mật (64 hex)' -AsSecureString
    $key = Read-Host 'Khóa toàn vẹn riêng của UAT từ kho bí mật (64 hex)' -AsSecureString
    $app = ConvertTo-SecureString ([Convert]::ToHexString(
        [Security.Cryptography.RandomNumberGenerator]::GetBytes(32))) -AsPlainText -Force
    try {
        $unique = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($secret in $dba,$owner,$key,$app) {
            if (!$secret.Length -or !$unique.Add([Net.NetworkCredential]::new('', $secret).Password)) {
                throw 'Cần mật khẩu và khóa riêng cho UAT.'
            }
        }
        $unique.Clear()
        $uatConfig = New-UatServiceConfig $HttpsPort $tls $app $key
        Initialize-UatDatabase $PgBin $UatClusterDir $dba $owner $app
    } finally {
        if ($unique) { $unique.Clear() }
        foreach ($secret in $dba,$owner,$key,$app) { $secret.Dispose() }
    }
} elseif ($PgBin -or $UatClusterDir) {
    throw 'Tham số PostgreSQL chỉ được dùng cùng -Uat.'
}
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
if ($Uat) {
    $envPath = Join-Path $settings 'service.env'
    $file = [IO.File]::Open($envPath, 'CreateNew', 'Write', 'None')
    try { $file.Write([Text.Encoding]::UTF8.GetBytes($uatConfig + "`n")) }
    finally { $file.Dispose(); $uatConfig = $null }
    [IO.FileSystemAclExtensions]::SetAccessControl([IO.FileInfo]::new($envPath), (Get-DeploymentAcl $false Read))
}

if ($rule) { $rule | Remove-NetFirewallRule }
$scope = if ($Uat) { @{ LocalAddress = '127.0.0.1' } } else { @{} }
$null = New-NetFirewallRule -Name $ruleName -DisplayName 'MinhDuc API HTTPS' -PolicyStore PersistentStore `
    -Direction Inbound -Action Allow -Enabled True -Profile Private,Domain -Protocol TCP `
    -Program $binary -LocalPort $HttpsPort -RemoteAddress LocalSubnet @scope
Invoke-ServiceControl config $serviceName 'start=' $startup
$installed = Get-OurService
if (!$installed -or $installed.State -ne 'Stopped' -or (Get-StartupPolicy $installed) -ne $startup) {
    throw 'Expected a stopped service with the selected startup policy. Check SCM.'
}
Write-Host "MinhDuc server $($package.version) installed, stopped. Provision TLS and configuration, then run Protect-ServerConfig.ps1."

if ($Uat) {
    Write-Host 'UAT: DB/vai owner/app đã tạo, dịch vụ chưa chạy. Dùng phiên bảo trì tách biệt và cấu hình TLS theo tài liệu KE1.'
}

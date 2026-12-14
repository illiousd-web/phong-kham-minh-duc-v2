#requires -Version 7.4
#requires -RunAsAdministrator
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateRange(1,65535)][int]$HttpsPort,
    [switch]$Uat,
    [string]$PgBin,
    [string]$UatClusterDir,
    [switch]$ResumeIncompleteUat,
    [switch]$RecoverOrphanedAppCredential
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
$uatIdentity = $null
$identityPath = Join-Path $stateDir 'uat-cluster.sha256'
$envPath = Join-Path $settings 'service.env'
$hasConfig = Test-Path -LiteralPath $envPath
$hasProgram = Test-Path -LiteralPath $program
$enrolled = Test-Path -LiteralPath $identityPath
$resume = $ResumeIncompleteUat -or ($enrolled -and !$hasConfig)
if ($Uat) {
    if (!$PgBin -or !$UatClusterDir -or $HttpsPort -eq 55445 -or ($prior -and $prior.State -ne 'Stopped')) {
        throw 'Cần PostgreSQL UAT riêng với hai đường dẫn và cổng HTTPS khác 55445. Dừng dịch vụ trước khi tiếp tục.'
    }
    if (![IO.Path]::IsPathFullyQualified($PgBin) -or ![IO.Path]::IsPathFullyQualified($UatClusterDir)) {
        throw 'Chỉ nhận đường dẫn tuyệt đối cho PostgreSQL UAT.'
    }
    . "$PSScriptRoot/Uat.Common.ps1"
    if ($hasProgram) { $null = Read-Package $program Server -Installed }
    if ($rule -and [string]($rule | Get-NetFirewallAddressFilter).LocalAddress -cne '127.0.0.1') {
        throw 'Không dùng lại quy tắc mạng ngoài loopback cho UAT.'
    }
    if ($hasConfig) {
        if (!$prior -or $RecoverOrphanedAppCredential) {
            throw 'Không đổi mật khẩu hoặc cấu hình của cài đặt UAT hiện có.'
        }
        $serviceSid = Get-ServiceIdentity
        foreach ($dir in $stateRoot,$stateDir,$settings) { Assert-PrivateDirectory $dir }
        $existing = Read-UatInstallConfig $envPath $HttpsPort $tls
        $app = $existing.App
        $key = $existing.Key
    } else {
        $hasFootprint = $prior -or $rule -or (Test-Path -LiteralPath $stateRoot) -or (Test-Path -LiteralPath $programRoot)
        if (($hasFootprint -and !$resume) -or
            ($prior -and $prior.StartMode -ne 'Disabled') -or
            ($RecoverOrphanedAppCredential -and !$ResumeIncompleteUat)) {
            throw 'Không xác định được cài đặt UAT dở. Chỉ dùng -ResumeIncompleteUat với VM UAT không có service.env và dịch vụ chưa bật.'
        }
        if (!$enrolled) {
            foreach ($leaf in 'logs','data') {
                $folder = Join-Path $stateDir $leaf
                if (Test-Path -LiteralPath $folder) {
                    Assert-PlainPath $folder
                    if (@(Get-ChildItem -LiteralPath $folder -Force).Count) {
                        throw 'Dấu vết máy từng vận hành mà chưa xác định được là UAT; dừng cài.'
                    }
                }
            }
        }
        $app = Read-Host 'Mật khẩu app UAT từ kho bí mật (64 hex)' -AsSecureString
        $key = Read-Host 'Khóa toàn vẹn UAT từ kho bí mật (64 hex)' -AsSecureString
    }
    $expectedIdentity = ''
    if ($enrolled) {
        Assert-PlainPath $identityPath
        if ([IO.FileInfo]::new($identityPath).Length -gt 65) { throw 'Dấu cụm UAT không hợp lệ.' }
        $expectedIdentity = [IO.File]::ReadAllText($identityPath).TrimEnd()
        if ($expectedIdentity -cnotmatch '\A[0-9a-f]{64}\z') { throw 'Dấu cụm UAT không hợp lệ.' }
    }
    $dba = Read-Host 'Mật khẩu postgres của cụm UAT' -AsSecureString
    $owner = Read-Host 'Mật khẩu owner UAT từ kho bí mật (64 hex)' -AsSecureString
    $unique = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    try {
        foreach ($secret in $dba,$owner,$key,$app) {
            if (!$secret.Length -or !$unique.Add([Net.NetworkCredential]::new('', $secret).Password)) {
                throw 'Cần mật khẩu và khóa riêng cho UAT.'
            }
        }
        $unique.Clear()
        if (!$hasConfig) { $uatConfig = New-UatServiceConfig $HttpsPort $tls $app $key }
        $uatIdentity = Initialize-UatDatabase $PgBin $UatClusterDir $dba $owner $app -RequireExisting:$hasConfig `
            -RecoverOrphanedApp:$RecoverOrphanedAppCredential -ExpectedIdentity $expectedIdentity -ReturnIdentity
    } finally {
        $unique.Clear()
        foreach ($secret in $dba,$owner,$key,$app) { $secret.Dispose() }
    }
} elseif ($PgBin -or $UatClusterDir -or $ResumeIncompleteUat -or $RecoverOrphanedAppCredential) {
    throw 'Tham số PostgreSQL chỉ được dùng cùng -Uat.'
}
$startup = 'demand'
if ($prior) {
    $startup = Get-StartupPolicy $prior
    if ($hasProgram) { $null = Read-Package $program Server -Installed }
    elseif (!$Uat -or !$resume -or $hasConfig -or $startup -ne 'disabled') {
        throw 'Existing service has no package. Inspect first.'
    }
    if ($Uat -and $resume -and $startup -eq 'disabled') { $startup = 'demand' }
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
if ($Uat -and !(Test-Path -LiteralPath $identityPath)) {
    $stagedProof = Join-Path $stateDir ([Guid]::NewGuid().ToString('N') + '.uat.tmp')
    try {
        $proof = [IO.File]::Open($stagedProof, 'CreateNew', 'Write', 'None')
        try { $proof.Write([Text.Encoding]::ASCII.GetBytes($uatIdentity)); $proof.Flush($true) }
        finally { $proof.Dispose() }
        [IO.File]::Move($stagedProof, $identityPath, $false)
    } finally { [IO.File]::Delete($stagedProof) }
}
Install-Payload $PSScriptRoot $program Server
if ($Uat -and !$hasConfig) {
    # Publish the env file atomically without replacing any earlier config.
    $tempConfig = Join-Path $stateDir ([Guid]::NewGuid().ToString('N') + '.uat.tmp')
    try {
        $file = [IO.File]::Open($tempConfig, 'CreateNew', 'Write', 'None')
        try { $file.Write([Text.Encoding]::UTF8.GetBytes($uatConfig + "`n")); $file.Flush($true) }
        finally { $file.Dispose(); $uatConfig = $null }
        [IO.FileSystemAclExtensions]::SetAccessControl([IO.FileInfo]::new($tempConfig), (Get-DeploymentAcl $false Read))
        [IO.File]::Move($tempConfig, $envPath, $false)
    } finally { [IO.File]::Delete($tempConfig) }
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

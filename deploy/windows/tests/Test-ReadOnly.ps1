#requires -Version 7.4
# Exercise the production checker against a private file tree and injected OS/HTTPS observations.
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../Test-Deployment.ps1'
$tokens = $null; $errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count -ne 0) { throw 'checker syntax' }
$commands = $ast.FindAll({ param($n) $n -is [Management.Automation.Language.CommandAst] }, $true)
$allowed = @(
    'Set-StrictMode', 'Get-Item', 'Get-FileHash', 'Get-ChildItem', 'Get-NetFirewallRule',
    'Get-NetFirewallPortFilter', 'Get-NetFirewallApplicationFilter', 'Get-CimInstance',
    'Get-NetTCPConnection', 'Join-Path', 'ConvertFrom-Json', 'Where-Object', 'ForEach-Object',
    'Sort-Object', 'Select-Object', 'Write-Host', 'Report', 'Read-Origin', 'Read-Health',
    'Read-AppDirectory', 'Read-LocalSchema', 'Get-LocalPath', 'Read-FileInfo', 'Read-Json', 'Read-Package', 'Read-NewestBackup', 'Read-Rule',
    'Read-ServiceState', 'Test-Listener', 'Read-FreeGB', 'Invoke-DeploymentChecks'
)
foreach ($command in $commands) {
    if ($command.GetCommandName() -notin $allowed -and $command.Extent.Text -ne '& $Probe') {
        throw "Unexpected command in checker: $($command.GetCommandName())"
    }
}
if ($ast.Extent.Text -match '(?i)ServerCertificateCustomValidationCallback|SkipCertificateCheck|ServicePointManager|\.PostAsync\(|\.SendAsync\(|\.WriteAll|\.Delete\(|\.Move\(') {
    throw 'Expected read-only HTTPS and file operations'
}
$oldProgram = $env:ProgramFiles
$oldClient = $env:LOCALAPPDATA
$sandbox = [IO.Directory]::CreateTempSubdirectory('k12-deployment-').FullName
try {
    $env:ProgramFiles = Join-Path $sandbox 'Program Files'
    $env:LOCALAPPDATA = Join-Path $sandbox 'Local'
    $serverDir = Join-Path $env:ProgramFiles 'MinhDuc/Server'
    $clientDir = Join-Path $env:LOCALAPPDATA 'MinhDuc/Workstation/app'
    $vault = Join-Path $sandbox 'vault'
    $endpoint = 'https://192.0.2.42:8443'
    foreach ($part in @('Server', 'Workstation')) {
        $appDir = if ($part -eq 'Server') { $serverDir } else { $clientDir }
        $binary = if ($part -eq 'Server') { 'api.exe' } else { 'Shell.exe' }
        $null = [IO.Directory]::CreateDirectory($appDir)
        $exePath = Join-Path $appDir $binary
        [IO.File]::WriteAllText($exePath, 'synthetic fixture, not executable')
        $meta = @{ product = 'MinhDuc'; component = $part; version = '0.1.0'; schema = 9; architecture = 'x64'
            files = @(@{ path = "app/$binary"; sha256 = (Get-FileHash -LiteralPath $exePath).Hash }) }
        [IO.File]::WriteAllText((Join-Path $appDir 'manifest.json'), ($meta | ConvertTo-Json -Depth 5))
    }
    $config = Join-Path $env:LOCALAPPDATA 'MinhDuc/Workstation/server-url.txt'
    [IO.File]::WriteAllText($config, $endpoint)
    function New-BackupFixture([int]$Hours) {
        $ns = [DateTimeOffset]::UtcNow.AddHours(-$Hours).ToUnixTimeMilliseconds() * 1000000L
        $nonce = 'ac' * 19
        $dir = Join-Path $vault ('mdv2-{0:D20}-{1}' -f $ns,$nonce)
        $null = [IO.Directory]::CreateDirectory($dir)
        $payload = Join-Path $dir 'data.enc'
        [IO.File]::WriteAllText($payload, 'synthetic fixture ciphertext')
        $manifest = @{format=1; created_unix_ns=$ns; nonce=$nonce; migration=9
            sha256=(Get-FileHash -LiteralPath $payload).Hash.ToLowerInvariant()}
        [IO.File]::WriteAllText((Join-Path $dir 'manifest.json'), ($manifest | ConvertTo-Json))
        return $dir
    }
    $null = New-BackupFixture 50
    $latest = New-BackupFixture 2

    # Define all original functions, omitting only the final exit wrapper in this runspace.
    $body = [IO.File]::ReadAllText($source).Substring(0, $ast.EndBlock.Statements[-1].Extent.StartOffset)
    . ([scriptblock]::Create($body)) -Mode Server -ServerUrl $endpoint -BackupRoot $vault
    function Read-AppDirectory([bool]$Server) {
        if ($Server) { return $serverDir }
        return $clientDir
    }
    $script:queries = 0
    function Read-LocalSchema {
        $script:queries++
        if ($null -eq $state.schema) { throw 'PRIVATE_FIXTURE_VALUE' }
        return $state.schema
    }
    $state = @{
        schema = 9L
        service = [pscustomobject]@{ StartName='NT SERVICE\MinhDucApi'; State='Running'; ProcessId=777
            PathName='"{0}" windows-service' -f (Join-Path $serverDir 'api.exe') }
        rule = [pscustomobject]@{ Enabled='True'; Direction='Inbound'; Action='Allow'; Profile='Private, Domain' }
        program = Join-Path $serverDir api.exe
        port = 8443
        listener = 777
        free = 40
        health = [pscustomobject]@{version='0.1.0'; database_ok=$true; migration_version=9L; tls=@{days_remaining=44L}}
    }
    function Get-CimInstance { param($ClassName,$Filter) $state.service }
    function Get-NetFirewallRule { param($PolicyStore,$Name) $state.rule }
    function Get-NetFirewallPortFilter { process { [pscustomobject]@{LocalPort=$state.port;Protocol='TCP'} } }
    function Get-NetFirewallApplicationFilter { process { [pscustomobject]@{Program=$state.program} } }
    function Get-NetTCPConnection {
        param($State,$OwningProcess)
        if ($OwningProcess -eq $script:state.listener) { [pscustomobject]@{LocalPort=8443;LocalAddress='192.0.2.42'} }
    }
    function Read-FreeGB { $state.free }
    function Read-Health {
        param($Origin)
        if ($Origin.AbsoluteUri -ne "$endpoint/" -or !$state.health) { throw 'PRIVATE_FIXTURE_VALUE' }
        $state.health
    }
    function Snapshot {
        $tree = @(Get-ChildItem -LiteralPath $sandbox -Recurse -Force -File |
            Sort-Object FullName | ForEach-Object {
                $_.FullName + '|' + $_.LastWriteTimeUtc.Ticks + '|' + (Get-FileHash -LiteralPath $_.FullName).Hash
            })
        return (@($tree; ($state | ConvertTo-Json -Depth 6 -Compress)) -join ";")
    }
    $script:cases = 0
    function Check([int]$ExitCode, [string]$Label) {
        $before = Snapshot
        $out = @(Invoke-DeploymentChecks 6>&1)
        if ((Snapshot) -cne $before) { throw "Changed state in $Label" }
        if (($out -join ' ') -match 'PRIVATE_FIXTURE_VALUE') { throw 'Unexpected private output' }
        if ($out[-1] -ne $ExitCode) { throw "$Label returned $($out -join '|')" }
        if ($ExitCode -ne 0 -and ($out -join ' ') -notmatch ('\[FAIL\] ' + [regex]::Escape($Label))) {
            throw "Missing failure report for $Label"
        }
        $script:cases++
    }
    Check 0 'server'
    if ($script:queries -ne 0) { throw 'Schema CLI should be opt-in.' }
    $SchemaViaCli = $true; Check 0 'optional schema read'
    $state.schema=8L; Check 1 'Schema CLI'; $state.schema=9L
    $state.schema=$null; Check 1 'Schema CLI'; $state.schema=9L
    $response = $state.health
    $state.health = $null
    $before = Snapshot
    $messages = @(Invoke-DeploymentChecks 6>&1)
    if ($messages[-1] -ne 1 -or ($messages -join ' ') -notmatch '\[PASS\] Schema CLI' -or
        ($messages -join ' ') -notmatch '\[FAIL\] Kết nối' -or $before -cne (Snapshot)) {
        throw 'CLI fallback should not disguise HTTPS failure.'
    }
    $script:cases++
    $state.health = $response
    $SchemaViaCli = $false
    $BackupRoot = 'not-an-absolute-path'; Check 1 'Bản mới nhất'; $BackupRoot = $vault
    $state.service.StartName='LocalSystem'; Check 1 'Tài khoản'; $state.service.StartName='NT SERVICE\MinhDucApi'
    $state.service.State='Stopped'; Check 1 'Dịch vụ'; $state.service.State='Running'
    $state.rule.Profile='Domain, Private, Public'; Check 1 'Tường lửa chỉ'
    $state.rule.Profile='Any'; Check 1 'Tường lửa chỉ'; $state.rule.Profile='Domain, Private'
    $state.port='Any'; Check 1 'Tường lửa cho phép'; $state.port=8443
    $state.program='Any'; Check 1 'Tường lửa cho phép'; $state.program=Join-Path $serverDir api.exe
    $state.listener=888; Check 1 'Cổng'; $state.listener=777
    $state.health.migration_version=8L; Check 1 'Schema'; $state.health.migration_version=9L
    $state.health.tls.days_remaining=0L; Check 1 'Chứng chỉ'; $state.health.tls.days_remaining=45L
    $state.free=1; Check 1 'Dung lượng'; $state.free=40
    $MaxAgeHours=1; Check 1 'Tuổi'; $MaxAgeHours=36
    [IO.File]::AppendAllText((Join-Path $latest data.enc), 'x')
    Check 1 'Bản mới nhất'
    $SchemaViaCli = $true
    $calls = $script:queries
    [IO.File]::AppendAllText((Join-Path $serverDir 'api.exe'), 'x')
    Check 1 'Phiên bản'
    $Mode='Workstation'; Check 1 'Tham số'
    if ($script:queries -ne $calls) { throw 'Do not launch unverified executable or client.' }
    $SchemaViaCli = $false
    Check 0 'workstation'
    $ServerUrl='https://192.0.2.11:8443'; Check 1 'Địa chỉ'; $ServerUrl = $endpoint
    $ServerUrl=''; Check 0 'workstation config'
    $state.health.version='0.2.0'; Check 1 'Kết nối'; $state.health.version='0.1.0'
    $state.health=$null; Check 1 'Kết nối'
    [IO.File]::WriteAllText($config,'https://PRIVATE_FIXTURE_VALUE@192.0.2.42:8443')
    Check 1 'Địa chỉ'
    [IO.File]::AppendAllText((Join-Path $clientDir 'Shell.exe'), 'x')
    Check 1 'Phiên bản'
    Write-Host "K12 read-only deployment checks: $script:cases/$script:cases passed"
} finally {
    $env:ProgramFiles=$oldProgram
    $env:LOCALAPPDATA=$oldClient
    [IO.Directory]::Delete($sandbox, $true)
}

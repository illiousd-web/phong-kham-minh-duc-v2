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
    'Get-NetFirewallPortFilter', 'Get-NetFirewallApplicationFilter', 'Get-NetFirewallAddressFilter', 'Get-CimInstance',
    'Get-NetTCPConnection', 'Join-Path', 'ConvertFrom-Json', 'Where-Object', 'ForEach-Object',
    'Sort-Object', 'Select-Object', 'Write-Host', 'Report', 'Read-Origin', 'Read-Health',
    'Read-AppDirectory', 'Read-LocalSchema', 'Get-LocalPath', 'Read-FileInfo', 'Read-Json', 'Read-Package', 'Read-NewestBackup', 'Read-Rule',
    'Read-ServiceState', 'Test-Listener', 'Read-FreeGB', 'Invoke-DeploymentChecks',
    'New-ReadOnlyProbe', 'Read-Addresses', 'Read-UatSettingsDirectory', 'Read-UatSettings'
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
    function New-BackupFixture([int]$Hours, [int]$SchemaNumber = 9) {
        $ns = [DateTimeOffset]::UtcNow.AddHours(-$Hours).ToUnixTimeMilliseconds() * 1000000L
        $nonce = 'ac' * 19
        $dir = Join-Path $vault ('mdv2-{0:D20}-{1}' -f $ns,$nonce)
        $null = [IO.Directory]::CreateDirectory($dir)
        $payload = Join-Path $dir 'data.enc'
        [IO.File]::WriteAllText($payload, 'synthetic fixture ciphertext')
        $manifest = @{format=1; created_unix_ns=$ns; nonce=$nonce; migration=$SchemaNumber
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
    $script:probes = 0
    function Read-LocalSchema($Settings) {
        if ($Uat -and ($Settings['V2_DATABASE_URL'] -cne ('postgresql://minhduc_uat_app:' + ('AB' * 32) + '@127.0.0.1:55445/minhduc_uat') -or
            $Settings['V2_INTEGRITY_KEY'] -cne ('CD' * 32))) { throw 'Expected isolated app settings' }
        $script:queries++
        if ($null -eq $state.schema) { throw 'PRIVATE_FIXTURE_VALUE' }
        if (!$Uat -or $state.LegacyCli) { return [pscustomobject]@{schema=$state.schema} }
        return [pscustomobject]@{schema=$state.schema; challenge=('ef' * 64); expected=('cd' * 32)}
    }
    $state = @{
        schema = 9L
        LegacyCli = $false
        Proof = 'cd' * 32
        service = [pscustomobject]@{ StartName='NT SERVICE\MinhDucApi'; State='Running'; ProcessId=777
            PathName='"{0}" windows-service' -f (Join-Path $serverDir 'api.exe') }
        rule = [pscustomobject]@{ Enabled='True'; Direction='Inbound'; Action='Allow'; Profile='Private, Domain' }
        program = Join-Path $serverDir api.exe
        port = 8443
        listener = 777
        Address = '192.0.2.42'
        Dns = @('192.0.2.42')
        free = 40
        health = [pscustomobject]@{version='0.1.0'; database_ok=$true; migration_version=9L; tls=@{days_remaining=44L}}
    }
    function Get-CimInstance { param($ClassName,$Filter) $state.service }
    function Get-NetFirewallRule { param($PolicyStore,$Name) $state.rule }
    function Get-NetFirewallPortFilter { process { [pscustomobject]@{LocalPort=$state.port;Protocol='TCP'} } }
    function Get-NetFirewallAddressFilter { process { [pscustomobject]@{LocalAddress=$state.Scope} } }
    function Get-NetFirewallApplicationFilter { process { [pscustomobject]@{Program=$state.program} } }
    function Get-NetTCPConnection {
        param($State,$OwningProcess,$LocalPort)
        if ($LocalPort -eq 55445) { return [pscustomobject]@{LocalPort=55445;LocalAddress=$script:state.Pg} }
        if ($OwningProcess -eq $script:state.listener) { [pscustomobject]@{LocalPort=8443;LocalAddress=$script:state.Address} }
    }
    function Read-Addresses { foreach ($address in $state.Dns) { [ipaddress]::Parse($address) } }
    function Read-FreeGB { $state.free }
    function Read-Health {
        param($Origin, $Challenge)
        $script:probes++
        if ($Origin.AbsoluteUri -ne "$endpoint/" -or !$state.health) { throw 'PRIVATE_FIXTURE_VALUE' }
        if ($Uat -and $Mode -eq 'Server') {
            if ($Challenge -cne ('ef' * 64)) { throw 'Expected authenticated CLI challenge.' }
            if ($state.Proof) {
                $reply = $state.health.PSObject.Copy()
                $reply | Add-Member -NotePropertyName runtime_proof -NotePropertyValue $state.Proof
                return $reply
            }
        } elseif ($Challenge) { throw 'Unexpected runtime challenge outside UAT server.' }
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
        if (($out -join ' ') -match 'PRIVATE_FIXTURE_VALUE|postgresql://|(?:AB|CD|EF){16}') { throw 'Unexpected private output' }
        if ($out[-1] -ne $ExitCode) { throw "$Label returned $($out -join '|')" }
        if ($ExitCode -ne 0 -and ($out -join ' ') -notmatch ('\[FAIL\] ' + [regex]::Escape($Label))) {
            throw "Missing failure report for $Label"
        }
        $script:cases++
    }
    $plain = New-ReadOnlyProbe $null
    if ($plain.ArgumentList.Count -ne 1 -or $plain.ArgumentList[0] -cne 'schema-version') {
        throw 'Standard mode must not change the legacy probe.'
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

    # KE1: only exercise synthetic files and OS, DNS, CLI, HTTPS observations.
    $uatStart = $script:cases
    $Uat = $true
    $prodEndpoint = $endpoint
    $endpoint = 'https://minhduc-uat.internal:8443'
    $ServerUrl = $endpoint
    $state.Address = '127.0.0.1'
    $state.Dns = @('127.0.0.1')
    $state.Pg = '127.0.0.1'
    $state.Scope = '127.0.0.1'
    $state.schema = 30L
    $state.health.migration_version = 30L
    $uatDir = Join-Path $sandbox 'config'
    $null = [IO.Directory]::CreateDirectory($uatDir)
    function Read-UatSettingsDirectory { $uatDir }
    $filePath = Join-Path $uatDir 'service.env'
    $fixture = @(
        'V2_DATABASE_URL=postgresql://minhduc_uat_app:' + ('AB' * 32) + '@127.0.0.1:55445/minhduc_uat'
        'V2_INTEGRITY_KEY=' + ('CD' * 32)
        'V2_TLS_NAME=minhduc-uat.internal'
        'V2_TLS_DIR=' + (Join-Path $uatDir 'tls')
        'V2_BIND=127.0.0.1:8443'
    ) -join [Environment]::NewLine
    [IO.File]::WriteAllText($filePath, $fixture)
    Check 1 'UAT: gói'
    foreach ($d in $serverDir, $clientDir) {
        $manifestPath = Join-Path $d 'manifest.json'
        $meta = [IO.File]::ReadAllText($manifestPath) | ConvertFrom-Json
        $meta.schema = 30
        [IO.File]::WriteAllText($manifestPath, ($meta | ConvertTo-Json -Depth 5))
    }
    Check 1 'UAT: kho'
    $oldVault = $vault
    $vault = $BackupRoot = Join-Path $sandbox 'UAT-Backups'
    $null = New-BackupFixture 2 30
    $baseQueryCount = $script:queries
    $baseProbeCount = $script:probes
    $ServerUrl = $prodEndpoint; Check 1 'UAT: tên'; $ServerUrl = $endpoint
    $state.Dns += '192.0.2.77'; Check 1 'UAT: tên'; $state.Dns = @('127.0.0.1')
    $state.Pg = '0.0.0.0'; Check 1 'UAT: PostgreSQL'; $state.Pg = '127.0.0.1'
    foreach ($invalid in @(
        $fixture.Replace('minhduc_uat_app', 'minhduc_uat_owner')
        $fixture.Replace('/minhduc_uat', '/different')
        $fixture.Replace('127.0.0.1:55445', '127.0.0.1:5432')
        $fixture.Replace('127.0.0.1:55445', '192.0.2.66:55445')
        $fixture.Replace('/minhduc_uat', '/minhduc_uat?host=192.0.2.66')
        $fixture.Replace(('CD' * 32), 'PRIVATE_FIXTURE_VALUE')
        $fixture.Replace(('CD' * 32), ('ab' * 32))
        $fixture.Replace('minhduc-uat.internal', 'different.internal')
        $fixture.Replace('127.0.0.1:8443', '0.0.0.0:8443')
        $fixture.Replace((Join-Path $uatDir 'tls'), 'PRIVATE_FIXTURE_VALUE')
        ($fixture + [Environment]::NewLine + 'V2_OWNER_DATABASE_URL=PRIVATE_FIXTURE_VALUE')
        ($fixture + [Environment]::NewLine + 'V2_DATABASE_URL=PRIVATE_FIXTURE_VALUE')
    )) {
        [IO.File]::WriteAllText($filePath, $invalid)
        Check 1 'UAT: đúng DB'
    }
    if ($script:queries -ne $baseQueryCount -or $script:probes -ne $baseProbeCount) {
        throw 'No DB or HTTPS probe permitted until UAT isolation is established.'
    }
    [IO.File]::WriteAllText($filePath, $fixture.Replace(('AB' * 32), ('ab' * 32)))
    $reused = Read-UatSettings ([uri]$endpoint)
    if (!$reused['V2_DATABASE_URL'].Contains(('ab' * 32))) { throw 'Do not change the case of a reused password.' }
    $script:cases++
    [IO.File]::WriteAllText($filePath, $fixture)
    $uatFields = Read-UatSettings ([uri]$endpoint)
    $probe = New-ReadOnlyProbe $uatFields
    if ($probe.ArgumentList.Count -ne 2 -or $probe.ArgumentList[0] -cne 'runtime-readiness' -or
        $probe.ArgumentList[1] -cne '--challenge' -or
        $probe.FileName -ine (Join-Path $serverDir 'api.exe') -or $probe.UseShellExecute -or
        !$probe.RedirectStandardOutput -or !$probe.RedirectStandardError -or
        $probe.Environment['V2_DATABASE_URL'] -cne $uatFields['V2_DATABASE_URL'] -or
        $probe.Environment['V2_INTEGRITY_KEY'] -cne $uatFields['V2_INTEGRITY_KEY'] -or
        @($probe.Environment.Keys | Where-Object { $_ -notin 'SystemRoot','WINDIR','V2_DATABASE_URL','V2_INTEGRITY_KEY' }).Count) {
        throw 'Expected a fixed isolated KN2 runtime role and readiness check, no credential arguments.'
    }
    $script:cases++
    Check 0 'UAT server'
    if ($script:queries -ne $baseQueryCount + 1) { throw 'UAT requires the KN2 integrity probe.' }
    # Identical package, schema, CLI readiness and HTTPS 200 are not enough.
    # Refuse a mismatched proof, a legacy listener with no proof, and a
    # legacy CLI which supplies no challenge. No fallback to a plain GET.
    $state.Proof = 'ab' * 32; Check 1 'UAT: dịch vụ đang chạy'
    $state.Proof = $null; Check 1 'UAT: dịch vụ đang chạy'
    $state.Proof = 'cd' * 32; $state.LegacyCli = $true
    $healthyProbes = $script:probes
    Check 1 'UAT: phiên đối chiếu'
    if ($script:probes -ne $healthyProbes) { throw 'No fallback to schema-only HTTPS.' }
    $state.LegacyCli = $false
    $state.Scope = 'Any'; Check 1 'UAT: tường lửa'; $state.Scope = '127.0.0.1'
    $state.schema = $null; Check 1 'Schema CLI'; $state.schema = 30L
    $state.health.database_ok = $false; Check 1 'Schema HTTPS'; $state.health.database_ok = $true
    $Mode = 'Workstation'
    $baseQueryCount = $script:queries
    $baseProbeCount = $script:probes
    Check 1 'Địa chỉ'
    [IO.File]::WriteAllText($config, $endpoint)
    $ServerUrl = ''; Check 1 'UAT: tên'; $ServerUrl = $endpoint
    if ($script:probes -ne $baseProbeCount) { throw 'No HTTPS probe to unapproved workstation target.' }
    Check 0 'UAT workstation'
    if ($script:queries -ne $baseQueryCount) { throw 'No DB probe on workstation.' }
    $Mode = 'Server'
    $vault = $BackupRoot = $oldVault
    $endpoint = $ServerUrl = $prodEndpoint
    [IO.File]::WriteAllText($config, $endpoint)
    $state.Address = '192.0.2.42'
    $state.Dns = @('192.0.2.42')
    $state.schema = 9L
    $state.health.migration_version = 9L
    foreach ($d in $serverDir, $clientDir) {
        $manifestPath = Join-Path $d 'manifest.json'
        $meta = [IO.File]::ReadAllText($manifestPath) | ConvertFrom-Json
        $meta.schema = 9
        [IO.File]::WriteAllText($manifestPath, ($meta | ConvertTo-Json -Depth 5))
    }
    $Uat = $false
    $uatCases = $script:cases - $uatStart
    Write-Host "KE1 read-only UAT checks: $uatCases/$uatCases passed"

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
    $k12Cases = $script:cases - $uatCases
    Write-Host "K12 read-only deployment checks: $k12Cases/$k12Cases passed"
} finally {
    $env:ProgramFiles=$oldProgram
    $env:LOCALAPPDATA=$oldClient
    [IO.Directory]::Delete($sandbox, $true)
}

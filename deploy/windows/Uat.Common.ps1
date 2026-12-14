#requires -Version 7.4
# Only called for a dedicated, disposable UAT cluster. No production
# provisioning, migration, backup restoration or service start here.

function Invoke-UatPostgres([string]$Psql, [string]$Database, [securestring]$AdminPassword, [string]$Sql) {
    $spec = [Diagnostics.ProcessStartInfo]::new($Psql)
    $spec.UseShellExecute = $false
    $spec.RedirectStandardInput = $true
    $spec.RedirectStandardOutput = $true
    $spec.RedirectStandardError = $true
    $spec.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    foreach ($entry in @($spec.Environment.Keys)) {
        if ($entry -match '^(PG|V2_)') { $null = $spec.Environment.Remove($entry) }
    }
    foreach ($arg in '-X', '-w', '-q', '-v', 'ON_ERROR_STOP=1', '-h', '127.0.0.1',
        '-p', '55445', '-U', 'postgres', '-d', $Database, '-f', '-') { $spec.ArgumentList.Add($arg) }
    # Suppress native query/diagnostic output, which can contain connection or SQL details.
    $spec.Environment['PGCONNECT_TIMEOUT'] = '5'
    $spec.Environment['PGPASSWORD'] = [Net.NetworkCredential]::new('', $AdminPassword).Password
    try {
        $proc = [Diagnostics.Process]::Start($spec)
    } catch { throw 'Không mở được psql cho cụm UAT.' }
    finally { $null = $spec.Environment.Remove('PGPASSWORD') }
    try {
        $stdout = $proc.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
        $stderr = $proc.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        try {
            $write = $proc.StandardInput.WriteAsync($Sql)
            if (!$write.Wait(10000)) { throw 'Timeout' }
            $proc.StandardInput.Close()
            if (!$proc.WaitForExit(15000) -or $proc.ExitCode -ne 0) { throw 'Rejected' }
            $null = $stdout.GetAwaiter().GetResult()
            $null = $stderr.GetAwaiter().GetResult()
        } catch {
            if (!$proc.HasExited) { $proc.Kill($true); $null = $proc.WaitForExit(3000) }
            throw 'Không chuẩn bị được DB UAT. Kiểm tra cổng 55445, thư mục cụm, SCRAM và quyền bootstrap; không thử trên cụm đang dùng.'
        }
    } finally { $proc.Dispose() }
}

function Initialize-UatDatabase([string]$PgBin, [string]$ClusterDir, [securestring]$AdminPassword,
    [securestring]$OwnerPassword, [securestring]$AppPassword) {
    $psql = Join-Path $PgBin $(if ($IsWindows) { 'psql.exe' } else { 'psql' })
    Assert-PlainPath $psql
    Assert-PlainPath (Join-Path $ClusterDir 'PG_VERSION')
    $dir = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath($ClusterDir)).Replace('\','/')
    $directoryHex = [Convert]::ToHexString([Text.Encoding]::UTF8.GetBytes($dir))
    $pathCheck = "rtrim(replace(current_setting('data_directory'), chr(92), '/'), '/') = convert_from(decode('$directoryHex', 'hex'), 'UTF8')"
    if ($IsWindows) { $pathCheck = "lower(rtrim(replace(current_setting('data_directory'), chr(92), '/'), '/')) = lower(convert_from(decode('$directoryHex', 'hex'), 'UTF8'))" }
    $ownerSecret = [Net.NetworkCredential]::new('', $OwnerPassword).Password
    $appSecret = [Net.NetworkCredential]::new('', $AppPassword).Password
    if ($ownerSecret -cnotmatch '\A[0-9A-Fa-f]{64}\z' -or $appSecret -cnotmatch '\A[0-9A-Fa-f]{64}\z' -or $ownerSecret -ieq $appSecret) {
        throw 'Dùng hai mật khẩu UAT riêng, mỗi mật khẩu 64 ký tự hex.'
    }

    # Turn off built-in statement logging before creating the two passwords.
    # The bootstrap cluster must be fresh, without external audit extensions.
    $quiet = @'
SET log_statement = 'none';
SET log_min_duration_statement = -1;
SET log_min_duration_sample = -1;
SET log_transaction_sample_rate = 0;
SET log_min_error_statement = 'panic';
SET password_encryption = 'scram-sha-256';
SET lock_timeout = '3s';
SET statement_timeout = '8s';
'@
    $guard = @"
DO `$gate`$
BEGIN
    IF NOT ($pathCheck) OR current_setting('port') <> '55445'
       OR current_setting('listen_addresses') <> '127.0.0.1'
       OR inet_server_addr() <> inet '127.0.0.1'
       OR current_user <> 'postgres' OR pg_is_in_recovery()
       OR current_setting('shared_preload_libraries') <> ''
       OR EXISTS (SELECT FROM pg_database WHERE datname NOT IN ('postgres','template0','template1'))
       OR EXISTS (SELECT FROM pg_roles WHERE rolname <> 'postgres' AND rolname !~ '^pg_')
       OR EXISTS (SELECT FROM pg_extension WHERE extname <> 'plpgsql')
       OR EXISTS (SELECT FROM pg_hba_file_rules WHERE error IS NOT NULL OR auth_method NOT IN ('scram-sha-256','reject'))
       OR NOT EXISTS (SELECT FROM pg_hba_file_rules WHERE auth_method='scram-sha-256' AND type='host' AND address='127.0.0.1' AND netmask='255.255.255.255')
    THEN RAISE EXCEPTION 'Invalid UAT cluster'; END IF;
END `$gate`$;
"@
    # Require a dedicated cluster before even creating a role. Serialize bootstrap
    # attempts; an interrupted fresh disposable cluster is rebuilt, never cleaned here.
    $create = @"
SELECT pg_advisory_lock(55445, 1);
$guard
BEGIN;
CREATE ROLE minhduc_uat_owner LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS PASSWORD '$ownerSecret';
CREATE ROLE minhduc_uat_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS PASSWORD '$appSecret';
COMMIT;
CREATE DATABASE minhduc_uat OWNER minhduc_uat_owner TEMPLATE template0;
REVOKE ALL ON DATABASE minhduc_uat FROM PUBLIC;
GRANT CONNECT ON DATABASE minhduc_uat TO minhduc_uat_app;
"@
    try {
        Invoke-UatPostgres $psql 'postgres' $AdminPassword ($quiet + "`n" + $create)
        # GRANT on the system-identifier function is per database, not per cluster.
        Invoke-UatPostgres $psql 'minhduc_uat' $AdminPassword @"
$quiet
BEGIN;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO minhduc_uat_owner, minhduc_uat_app;
COMMIT;
"@
    } finally { $create = $null; $ownerSecret = $null; $appSecret = $null }
}

function New-UatServiceConfig([int]$Port, [string]$TlsDir, [securestring]$AppPassword, [securestring]$IntegrityKey) {
    $app = [Net.NetworkCredential]::new('', $AppPassword).Password
    $key = [Net.NetworkCredential]::new('', $IntegrityKey).Password
    if ($key -cnotmatch '\A[0-9A-Fa-f]{64}\z' -or $app -cnotmatch '\A[0-9A-Fa-f]{64}\z' -or $app -ieq $key) {
        throw 'Khóa toàn vẹn UAT phải là 64 ký tự hex và khác mật khẩu.'
    }
    @(
        "V2_DATABASE_URL=postgresql://minhduc_uat_app:${app}@127.0.0.1:55445/minhduc_uat"
        "V2_BIND=127.0.0.1:$Port"
        "V2_TLS_DIR=$TlsDir"
        'V2_TLS_NAME=minhduc-uat.internal'
        "V2_INTEGRITY_KEY=$key"
    ) -join "`n"
}

#requires -Version 7.4
# Only called for a dedicated, disposable UAT cluster. No production
# provisioning, migration, backup restoration or service start here.

function Invoke-UatPostgres([string]$Psql, [string]$Database, [securestring]$AdminPassword, [string]$Sql,
    [ValidateSet('postgres','minhduc_uat_owner','minhduc_uat_app')][string]$Role = 'postgres', [switch]$ReadState,
    [int]$PreflightMajor = 0) {
    $spec = [Diagnostics.ProcessStartInfo]::new($Psql)
    $spec.UseShellExecute = $false
    $spec.RedirectStandardInput = $true
    $spec.RedirectStandardOutput = $true
    $spec.RedirectStandardError = $true
    $spec.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    foreach ($entry in @($spec.Environment.Keys)) {
        if ($entry -match '^(PG|V2_)') { $null = $spec.Environment.Remove($entry) }
    }
    foreach ($arg in '-X', '-w', '-q', '-A', '-t', '-v', 'ON_ERROR_STOP=1', '-h', '127.0.0.1',
        '-p', '55445', '-U', $Role, '-d', $Database, '-f', '-') { $spec.ArgumentList.Add($arg) }
    # Suppress native query/diagnostic output, which can contain connection or SQL details.
    $spec.Environment['PGCONNECT_TIMEOUT'] = '5'
    if ($PreflightMajor) {
        # Read catalogs only. PG17+ can run a LOGIN trigger before the first
        # SQL statement: suppress it for this inspection connection only.
        $spec.Environment['PGOPTIONS'] = '-c search_path=pg_catalog -c default_transaction_read_only=on'
        if ($PreflightMajor -ge 17) { $spec.Environment['PGOPTIONS'] += ' -c event_triggers=off' }
    }
    $spec.Environment['PGPASSWORD'] = [Net.NetworkCredential]::new('', $AdminPassword).Password
    try {
        $proc = [Diagnostics.Process]::Start($spec)
    } catch { throw 'Không mở được psql cho cụm UAT.' }
    finally { $null = $spec.Environment.Remove('PGPASSWORD') }
    try {
        $stdout = if ($ReadState) { $proc.StandardOutput.ReadToEndAsync() }
            else { $proc.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null) }
        $stderr = $proc.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        try {
            $write = $proc.StandardInput.WriteAsync($Sql)
            if (!$write.Wait(10000)) { throw 'Timeout' }
            $proc.StandardInput.Close()
            if (!$proc.WaitForExit(15000) -or $proc.ExitCode -ne 0) { throw 'Rejected' }
            $state = $stdout.GetAwaiter().GetResult()
            $null = $stderr.GetAwaiter().GetResult()
            if ($ReadState) {
                $token = $state.Trim()
                if ($token -cnotmatch '\A(?:roles-new|roles-only|database-existing):[0-9a-f]{64}\z') { throw 'Invalid cluster state' }
                return $token
            }
        } catch {
            if (!$proc.HasExited) { $proc.Kill($true); $null = $proc.WaitForExit(3000) }
            throw 'Không chuẩn bị được DB UAT. Kiểm tra cổng 55445, thư mục cụm, SCRAM, quyền bootstrap và DB mặc định sạch; không thử trên cụm đang dùng.'
        }
    } finally { $proc.Dispose() }
}

function Initialize-UatDatabase([string]$PgBin, [string]$ClusterDir, [securestring]$AdminPassword,
    [securestring]$OwnerPassword, [securestring]$AppPassword,
    [switch]$RequireExisting, [switch]$RecoverOrphanedApp,
    [string]$ExpectedIdentity = '', [switch]$ReturnIdentity) {
    if ($RequireExisting -and $RecoverOrphanedApp) {
        throw 'Không phục hồi mật khẩu app khi đã có cấu hình UAT.'
    }
    $psql = Join-Path $PgBin $(if ($IsWindows) { 'psql.exe' } else { 'psql' })
    Assert-PlainPath $psql
    $versionFile = Join-Path $ClusterDir 'PG_VERSION'
    Assert-PlainPath $versionFile
    $major = [int][IO.File]::ReadAllText($versionFile).Trim()
    if ($major -lt 14) { throw 'Cần PostgreSQL 14 trở lên cho UAT.' }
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
    # The dedicated cluster must not use external audit extensions.
    $quiet = @'
SET search_path = pg_catalog;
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
       OR current_setting('server_version_num')::int / 10000 <> $major
       OR current_setting('listen_addresses') <> '127.0.0.1'
       OR inet_server_addr() <> inet '127.0.0.1'
       OR current_user <> 'postgres' OR pg_is_in_recovery()
       OR current_setting('shared_preload_libraries') <> ''
       OR EXISTS (SELECT FROM pg_database WHERE datname NOT IN ('postgres','template0','template1','minhduc_uat'))
       OR NOT EXISTS (SELECT FROM pg_database WHERE datname='template0' AND datistemplate AND NOT datallowconn)
       OR NOT EXISTS (SELECT FROM pg_database WHERE datname='template1' AND datistemplate AND datallowconn)
       OR EXISTS (SELECT FROM pg_database WHERE datname IN ('postgres','template0','template1')
                  AND datdba <> 'postgres'::regrole)
       OR EXISTS (SELECT FROM pg_roles WHERE rolname NOT IN ('postgres','minhduc_uat_owner','minhduc_uat_app') AND rolname !~ '^pg_')
       OR (SELECT count(*) FROM pg_roles WHERE rolname IN ('minhduc_uat_owner','minhduc_uat_app')) NOT IN (0,2)
       OR EXISTS (
           SELECT FROM pg_roles r WHERE r.rolname IN ('minhduc_uat_owner','minhduc_uat_app')
           AND (r.rolsuper OR r.rolcreatedb OR r.rolcreaterole OR r.rolinherit OR r.rolreplication
                OR r.rolbypassrls OR NOT r.rolcanlogin OR EXISTS (
                    SELECT FROM pg_auth_members m WHERE m.member=r.oid OR m.roleid=r.oid)))
       OR EXISTS (SELECT FROM pg_database d WHERE d.datname='minhduc_uat' AND
           (NOT d.datallowconn OR NOT EXISTS (SELECT FROM pg_roles r
             WHERE r.rolname='minhduc_uat_owner' AND r.oid=d.datdba)))
       OR EXISTS (SELECT FROM pg_extension WHERE extname <> 'plpgsql')
       OR EXISTS (SELECT FROM pg_hba_file_rules WHERE error IS NOT NULL OR auth_method NOT IN ('scram-sha-256','reject'))
       OR NOT EXISTS (SELECT FROM pg_hba_file_rules WHERE auth_method='scram-sha-256' AND type='host' AND address='127.0.0.1' AND netmask='255.255.255.255')
    THEN RAISE EXCEPTION 'Invalid UAT cluster'; END IF;
    -- PostgreSQL catalogs are local to the connected DB. Inspect the stock
    -- maintenance DB and template separately, never the legitimate UAT data.
    IF current_database() IN ('postgres','template1') AND (
        EXISTS (SELECT FROM pg_namespace WHERE nspname NOT IN ('pg_catalog','pg_toast','information_schema','public'))
        -- FirstNormalObjectId is 16384 on supported PostgreSQL versions.
        -- Also reject user objects inside built-in namespaces (e.g. a
        -- pg_catalog function may have no dependency on its pinned schema).
        OR EXISTS (SELECT FROM pg_class WHERE oid >= 16384 OR relnamespace='public'::regnamespace)
        OR EXISTS (SELECT FROM pg_proc WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_type WHERE oid >= 16384)
        -- Catalog objects need not have a public-schema dependency or a relation.
        OR EXISTS (SELECT FROM pg_collation WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_operator WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_opclass WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_opfamily WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_amop WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_amproc WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_cast WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_conversion WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_ts_config WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_ts_dict WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_ts_parser WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_ts_template WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_statistic_ext WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_policy WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_trigger WHERE oid >= 16384)
        OR EXISTS (SELECT FROM pg_rewrite WHERE oid >= 16384)
        -- Configuration mappings have no row OID; check their owning config
        -- and referenced dictionary for user allocations instead.
        OR EXISTS (SELECT FROM pg_ts_config_map WHERE mapcfg >= 16384 OR mapdict >= 16384)
        -- Includes standalone functions, types, operators and other public objects.
        OR EXISTS (SELECT FROM pg_depend WHERE refclassid='pg_namespace'::regclass AND refobjid='public'::regnamespace)
        OR EXISTS (SELECT FROM pg_event_trigger)
        OR EXISTS (SELECT FROM pg_largeobject_metadata)
        OR EXISTS (SELECT FROM pg_foreign_data_wrapper)
        OR EXISTS (SELECT FROM pg_publication)
        OR EXISTS (SELECT FROM pg_subscription WHERE subdbid=(SELECT oid FROM pg_database WHERE datname=current_database()))
        OR EXISTS (SELECT FROM pg_default_acl)
    ) THEN RAISE EXCEPTION 'Default UAT database is not clean'; END IF;
END `$gate`$;
"@
    $clusterIdentity = "encode(sha256(convert_to('KE1-UAT:'||(pg_control_system()).system_identifier::text,'UTF8')),'hex')"
    $stateQuery = @"
SELECT CASE
    WHEN EXISTS (SELECT FROM pg_database WHERE datname='minhduc_uat') THEN 'database-existing'
    WHEN EXISTS (SELECT FROM pg_roles WHERE rolname='minhduc_uat_owner') THEN 'roles-only'
    ELSE 'roles-new'
END || ':' || $clusterIdentity;
"@
    # Check both connectable default databases before *any* provisioning,
    # including retry and credential recovery. Never enable template0.
    $selected = Invoke-UatPostgres $psql 'postgres' $AdminPassword "$quiet`n$guard`n$stateQuery" -ReadState -PreflightMajor $major
    $state, $identity = $selected.Split(':',2)
    if ($ExpectedIdentity -and $ExpectedIdentity -cne $identity) {
        throw 'Cụm PostgreSQL không khớp dấu cài đặt UAT; không thay đổi dữ liệu.'
    }
    $checkIdentity = @"
DO `$binding`$
BEGIN
    IF $clusterIdentity <> '$identity' THEN RAISE EXCEPTION 'UAT cluster changed'; END IF;
END `$binding`$;
"@
    Invoke-UatPostgres $psql 'template1' $AdminPassword "$quiet`n$guard`n$checkIdentity" -PreflightMajor $major
    if ($RequireExisting -and $state -ne 'database-existing') {
        throw 'Cấu hình UAT hiện có không khớp với cụm/CSDL đích; không tạo DB thay thế.'
    }
    if ($RecoverOrphanedApp -and $state -eq 'roles-new') { throw 'Không có vai UAT cũ để phục hồi mật khẩu.' }
    $dbGuard = @'
DO $check$
BEGIN
    IF EXISTS (SELECT FROM pg_extension WHERE extname <> 'plpgsql')
       OR EXISTS (SELECT FROM pg_namespace n WHERE n.nspname='v2'
                 AND n.nspowner<>(SELECT oid FROM pg_roles WHERE rolname='minhduc_uat_owner'))
       OR has_database_privilege('minhduc_uat_app','minhduc_uat','CREATE')
       OR (to_regnamespace('v2') IS NOT NULL AND has_schema_privilege('minhduc_uat_app','public','CREATE'))
    THEN RAISE EXCEPTION 'Invalid UAT database layout'; END IF;
END $check$;
'@
    if ($state -eq 'database-existing') {
        Invoke-UatPostgres $psql 'minhduc_uat' $AdminPassword $dbGuard
    }
    if ($state -ne 'roles-new') {
        # Authenticate both existing roles before making changes. Use the admin
        # DB for this handshake since an interruption may precede app CONNECT.
        $ownerDb = if ($state -eq 'database-existing') { 'minhduc_uat' } else { 'postgres' }
        Invoke-UatPostgres $psql $ownerDb $OwnerPassword 'SELECT 1;' -Role 'minhduc_uat_owner'
        if (!$RecoverOrphanedApp) {
            try { Invoke-UatPostgres $psql $ownerDb $AppPassword 'SELECT 1;' -Role 'minhduc_uat_app' }
            catch {
                if ($ownerDb -ne 'minhduc_uat') { throw }
                # A new DB can exist before its app CONNECT grant was applied.
                Invoke-UatPostgres $psql 'postgres' $AppPassword 'SELECT 1;' -Role 'minhduc_uat_app'
            }
        }
    }

    # Revalidate under the same provisioning lock as the DDL. Complete missing
    # steps only; retain data, existing roles, and their passwords by default.
    $conditional = if ($state -eq 'roles-new') {
        @"
DO `$create`$
BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname IN ('minhduc_uat_owner','minhduc_uat_app')) THEN
        RAISE EXCEPTION 'Concurrent UAT installer; retry after it finishes';
    END IF;
    CREATE ROLE minhduc_uat_owner LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS PASSWORD '$ownerSecret';
    CREATE ROLE minhduc_uat_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS PASSWORD '$appSecret';
END `$create`$;
"@
    } elseif ($RecoverOrphanedApp) {
        @"
DO `$recover`$
BEGIN
    IF EXISTS (SELECT FROM pg_stat_activity WHERE datname='minhduc_uat'
               AND pid<>pg_backend_pid() AND backend_type='client backend') THEN
        RAISE EXCEPTION 'UAT is active';
    END IF;
    ALTER ROLE minhduc_uat_app PASSWORD '$appSecret';
END `$recover`$;
"@
    } else { '' }
    $require = if ($RequireExisting) { @'
DO $bind$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_database WHERE datname='minhduc_uat')
       THEN RAISE EXCEPTION 'UAT database concurrently removed'; END IF;
END $bind$;
'@ } else { '' }
    $create = @"
SELECT pg_advisory_lock(55445, 1);
$guard
$checkIdentity
$require
$conditional
SELECT NOT EXISTS (SELECT FROM pg_database WHERE datname='minhduc_uat') AS needs_database \gset
\if :needs_database
CREATE DATABASE minhduc_uat OWNER minhduc_uat_owner TEMPLATE template0;
\endif
SELECT EXISTS(
    SELECT FROM pg_database d, LATERAL aclexplode(coalesce(d.datacl,acldefault('d',d.datdba))) p
    WHERE d.datname='minhduc_uat' AND p.grantee=0) AS public_db_grant \gset
\if :public_db_grant
REVOKE ALL ON DATABASE minhduc_uat FROM PUBLIC;
\endif
SELECT NOT has_database_privilege('minhduc_uat_app','minhduc_uat','CONNECT') AS missing_app_connect \gset
\if :missing_app_connect
GRANT CONNECT ON DATABASE minhduc_uat TO minhduc_uat_app;
\endif
"@
    try {
        Invoke-UatPostgres $psql 'postgres' $AdminPassword "$quiet`n$create"
        # EXECUTE on the system-identifier function is per DB. Preserve
        # application schema and data; runtime still verifies the KN2 matrix.
        Invoke-UatPostgres $psql 'minhduc_uat' $AdminPassword @"
$quiet
BEGIN;
$guard
$checkIdentity
$dbGuard
SELECT EXISTS(
    SELECT FROM pg_namespace n, LATERAL aclexplode(coalesce(n.nspacl,acldefault('n',n.nspowner))) p
    WHERE n.nspname='public' AND p.grantee=0 AND p.privilege_type='CREATE') AS public_schema_create \gset
\if :public_schema_create
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
\endif
SELECT NOT has_function_privilege('minhduc_uat_owner','pg_catalog.pg_control_system()','EXECUTE')
    OR NOT has_function_privilege('minhduc_uat_app','pg_catalog.pg_control_system()','EXECUTE') AS missing_control_read \gset
\if :missing_control_read
GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO minhduc_uat_owner, minhduc_uat_app;
\endif
COMMIT;
"@
        if ($ReturnIdentity) { return $identity }
    } finally { $create = $null; $conditional = $null; $ownerSecret = $null; $appSecret = $null }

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

# Existing config is never regenerated, even with matching values.
function Read-UatInstallConfig([string]$Path, [int]$Port, [string]$TlsDir) {
    Assert-PlainPath $Path
    if ([IO.FileInfo]::new($Path).Length -gt 8192) { throw 'Cấu hình dịch vụ không đúng UAT.' }
    $fields = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    foreach ($line in [IO.File]::ReadAllLines($Path, [Text.UTF8Encoding]::new($false,$true))) {
        if (!$line -or $line.StartsWith('#')) { continue }
        $part = $line.Split('=',2)
        if ($part.Count -ne 2 -or $part[0] -cnotin 'V2_DATABASE_URL','V2_BIND','V2_TLS_DIR','V2_TLS_NAME','V2_INTEGRITY_KEY' -or
            !$fields.TryAdd($part[0],$part[1])) { throw 'Cấu hình dịch vụ không đúng UAT.' }
    }
    if ($fields.Count -ne 5) { throw 'Cấu hình dịch vụ không đúng UAT.' }
    $dsn = [regex]::Match($fields['V2_DATABASE_URL'], '\Apostgresql://minhduc_uat_app:([0-9A-Fa-f]{64})@127\.0\.0\.1:55445/minhduc_uat\z')
    if (!$dsn.Success -or $fields['V2_BIND'] -cne "127.0.0.1:$Port" -or $fields['V2_TLS_DIR'] -cne $TlsDir -or
        $fields['V2_TLS_NAME'] -cne 'minhduc-uat.internal' -or
        $fields['V2_INTEGRITY_KEY'] -cnotmatch '\A[0-9A-Fa-f]{64}\z' -or $fields['V2_INTEGRITY_KEY'] -ieq $dsn.Groups[1].Value) {
        throw 'Cấu hình dịch vụ không đúng UAT.'
    }
    return @{
        App = ConvertTo-SecureString $dsn.Groups[1].Value -AsPlainText -Force
        Key = ConvertTo-SecureString $fields['V2_INTEGRITY_KEY'] -AsPlainText -Force
    }
}

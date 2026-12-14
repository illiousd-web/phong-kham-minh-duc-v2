#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PgBin,
    [string]$ServerExe,
    [string]$PackageDir
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path $PSScriptRoot
$passes = 0
function Assert-Uat([bool]$Ok, [string]$Name) {
    if (!$Ok) { throw "FAIL KE1: $Name" }
    $script:passes++
    Write-Output "PASS KE1: $Name"
}
function New-RandomHex {
    [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
}
# Do not put pg_ctl in a PowerShell native pipeline. On Windows the server
# it starts can inherit pipe handles; waiting for EOF can outlive pg_ctl.
# Close stdin, drain both streams independently, and wait only for the
# named process with a deadline. Do not emit raw fixture diagnostics.
function Invoke-UatFixture([string]$Program, [string[]]$Arguments, [string]$Phase, [int]$TimeoutSeconds) {
    Write-Host "KE1 fixture: $Phase"
    $spec = [Diagnostics.ProcessStartInfo]::new($Program)
    $spec.UseShellExecute = $false
    $spec.CreateNoWindow = $true
    $spec.RedirectStandardInput = $true
    $spec.RedirectStandardOutput = $true
    $spec.RedirectStandardError = $true
    foreach ($arg in $Arguments) { $spec.ArgumentList.Add($arg) }
    $proc = [Diagnostics.Process]::Start($spec)
    try {
        $proc.StandardInput.Close()
        $null = $proc.StandardOutput.BaseStream.CopyToAsync([IO.Stream]::Null)
        $null = $proc.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        if (!$proc.WaitForExit($TimeoutSeconds * 1000)) {
            if (!$proc.HasExited) { $proc.Kill($true); $null = $proc.WaitForExit(3000) }
            throw "KE1 fixture: $Phase timed out."
        }
        if ($proc.ExitCode -ne 0) { throw "KE1 fixture: $Phase failed with exit code $($proc.ExitCode)." }
    } finally {
        $proc.StandardOutput.Dispose()
        $proc.StandardError.Dispose()
        $proc.Dispose()
    }
}

$binSuffix = if ($IsWindows) { '.exe' } else { '' }
$initdb = Join-Path $PgBin "initdb$binSuffix"
$pgCtl = Join-Path $PgBin "pg_ctl$binSuffix"
$testRoot = [IO.Directory]::CreateTempSubdirectory('minhduc-uat-test-')
$cluster = Join-Path $testRoot.FullName 'pg'
$pwfile = Join-Path $testRoot.FullName 'init-secret'
$rawDba = New-RandomHex
$rawOwner = New-RandomHex
$rawApp = New-RandomHex
$rawKey = New-RandomHex
$dba = ConvertTo-SecureString $rawDba -AsPlainText -Force
$owner = ConvertTo-SecureString $rawOwner -AsPlainText -Force
$app = ConvertTo-SecureString $rawApp -AsPlainText -Force
$key = ConvertTo-SecureString $rawKey -AsPlainText -Force
$started = $false
try {
    if ($PackageDir) {
        $serverZip = @(Get-ChildItem -LiteralPath $PackageDir -Filter 'MinhDuc-Server-*.zip')
        if ($serverZip.Count -ne 1) { throw 'Expected one server package.' }
        $root = Join-Path $testRoot.FullName 'packaged'
        Expand-Archive -LiteralPath $serverZip[0].FullName -DestinationPath $root
        $ServerExe = Join-Path $root 'app/api.exe'
    }
    . "$root/Package.Common.ps1"
    if ($PackageDir) { $null = Read-Package $root Server }
    . "$root/Uat.Common.ps1"
    $config = New-UatServiceConfig 8443 (Join-Path $testRoot.FullName 'tls') $app $key
    Assert-Uat ($config -cmatch '(?m)^V2_DATABASE_URL=postgresql://minhduc_uat_app:[0-9A-F]{64}@127\.0\.0\.1:55445/minhduc_uat$') 'app DSN has fixed UAT user, host, port and DB'
    Assert-Uat ($config -cmatch '(?m)^V2_BIND=127\.0\.0\.1:8443$' -and $config -cmatch '(?m)^V2_TLS_NAME=minhduc-uat\.internal$') 'HTTPS UAT origin is loopback only'
    Assert-Uat (!$config.Contains($rawOwner) -and !$config.Contains($rawDba) -and !$config.Contains('V2_OWNER_DATABASE_URL')) 'runtime config never includes owner or bootstrap credentials'
    $rejected = $false
    try { $null = New-UatServiceConfig 8443 'synthetic' $app $app } catch { $rejected = $true }
    Assert-Uat $rejected 'reject reused password as integrity key'

    [IO.File]::WriteAllText($pwfile, $rawDba + "`n")
    try {
        if (!$IsWindows) { [IO.File]::SetUnixFileMode($pwfile, 'UserRead, UserWrite') }
        Invoke-UatFixture $initdb @('-D',$cluster,'-U','postgres','-A','scram-sha-256',
            '-E','UTF8','--locale=C',"--pwfile=$pwfile") 'initdb' 45
    } finally { [IO.File]::Delete($pwfile) }
    $pgOptions = '-h 127.0.0.1 -p 55445'
    if (!$IsWindows) { $pgOptions += " -c unix_socket_directories=" }
    Invoke-UatFixture $pgCtl @('-D',$cluster,'-l',(Join-Path $testRoot.FullName 'pg.log'),
        '-o',$pgOptions,'-w','-t','25','start') 'start PostgreSQL' 35
    $started = $true
    $psql = Join-Path $PgBin "psql$binSuffix"
    $other = Join-Path $testRoot.FullName 'not-connected'
    $null = [IO.Directory]::CreateDirectory($other)
    [IO.File]::Copy((Join-Path $cluster 'PG_VERSION'), (Join-Path $other 'PG_VERSION'))
    $rejected = $false
    try { Initialize-UatDatabase $PgBin $other $dba $owner $app } catch { $rejected = $true }
    Assert-Uat $rejected 'wrong cluster directory rejected before provisioning'
    Invoke-UatPostgres $psql 'postgres' $dba 'CREATE DATABASE unrelated_synthetic;'
    $rejected = $false
    try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app } catch { $rejected = $true }
    Assert-Uat $rejected 'cluster with existing DB rejected'
    Invoke-UatPostgres $psql 'postgres' $dba 'DROP DATABASE unrelated_synthetic;'

    # Names and extensions alone cannot distinguish initdb from an unrelated
    # application using postgres or template1. Exercise the actual bootstrap.
    $noUat = @'
DO $verify$
BEGIN
    IF EXISTS (SELECT FROM pg_roles WHERE rolname IN ('minhduc_uat_owner','minhduc_uat_app'))
       OR EXISTS (SELECT FROM pg_database WHERE datname='minhduc_uat')
    THEN RAISE EXCEPTION 'Provisioning changed the cluster'; END IF;
END $verify$;
'@
    foreach ($db in 'postgres','template1') {
        Invoke-UatPostgres $psql $db $dba @'
CREATE TABLE public.ke1_default_fixture (marker text NOT NULL);
INSERT INTO public.ke1_default_fixture VALUES ('SYNTHETIC-ONLY');
'@
        try {
            $rejected = $false
            try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app } catch { $rejected = $true }
            Assert-Uat $rejected "refuses existing table in default DB $db"
            Invoke-UatPostgres $psql $db $dba $noUat
            Invoke-UatPostgres $psql $db $dba @'
DO $verify$
BEGIN
    IF (SELECT count(*) FROM public.ke1_default_fixture) <> 1 OR NOT EXISTS (
        SELECT FROM public.ke1_default_fixture WHERE marker='SYNTHETIC-ONLY')
    THEN RAISE EXCEPTION 'Changed synthetic source'; END IF;
END $verify$;
'@
            Assert-Uat $true "preserves row in $db and creates neither UAT role nor database"
        } finally { Invoke-UatPostgres $psql $db $dba 'DROP TABLE public.ke1_default_fixture;' }
    }
    # A pg_catalog collation has no relation or dependency on public.
    # Verify the original marked object survives, not just the failure status.
    foreach ($db in 'postgres','template1') {
        Invoke-UatPostgres $psql $db $dba @'
CREATE COLLATION pg_catalog.ke1_no6_fixture FROM pg_catalog."C";
COMMENT ON COLLATION pg_catalog.ke1_no6_fixture IS 'SYNTHETIC-ONLY';
'@
        try {
            $rejected = $false
            try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app } catch { $rejected = $true }
            Assert-Uat $rejected "refuses pg_catalog collation in $db"
            Invoke-UatPostgres $psql $db $dba $noUat
            Invoke-UatPostgres $psql $db $dba @'
DO $verify$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_collation WHERE oid >= 16384
        AND collnamespace='pg_catalog'::regnamespace AND collname='ke1_no6_fixture'
        AND obj_description(oid,'pg_collation')='SYNTHETIC-ONLY')
    THEN RAISE EXCEPTION 'Changed synthetic collation'; END IF;
END $verify$;
'@
            Assert-Uat $true "preserves collation in $db and creates neither UAT role nor database"
        } finally { Invoke-UatPostgres $psql $db $dba 'DROP COLLATION pg_catalog.ke1_no6_fixture;' }
    }

    # Some rows require a parent object already rejected by the gate.
    # Check their independent predicates without editing the system catalogs.
    $preflight = (Get-Command Initialize-UatDatabase).Definition
    foreach ($catalog in 'pg_amop','pg_amproc','pg_statistic_ext','pg_policy','pg_trigger','pg_rewrite') {
        Assert-Uat ($preflight -match "OR\s+EXISTS\s*\(SELECT\s+FROM\s+$catalog\s+WHERE\s+oid\s*>=\s*16384\s*\)") "preflight checks $catalog by OID"
    }
    Assert-Uat ($preflight -match 'FROM\s+pg_ts_config_map\s+WHERE\s+mapcfg\s*>=\s*16384\s+OR\s+mapdict\s*>=\s*16384') 'preflight checks both text-search mapping OIDs'

    $objects = @(
        @{ Kind='operator'; Create='CREATE OPERATOR pg_catalog.=== (FUNCTION=int4eq, LEFTARG=int4, RIGHTARG=int4);'; Remove='DROP OPERATOR pg_catalog.=== (int4,int4);' },
        @{ Kind='operator family'; Create='CREATE OPERATOR FAMILY pg_catalog.ke1_foreign USING btree;'; Remove='DROP OPERATOR FAMILY pg_catalog.ke1_foreign USING btree;' },
        @{ Kind='operator class, amop, amproc'; Create='CREATE OPERATOR CLASS pg_catalog.ke1_foreign FOR TYPE int4 USING btree AS OPERATOR 1 <, FUNCTION 1 btint4cmp(int4,int4);'; Remove='DROP OPERATOR FAMILY pg_catalog.ke1_foreign USING btree CASCADE;' },
        @{ Kind='cast'; Create='CREATE CAST (boolean AS date) WITH INOUT;'; Remove='DROP CAST (boolean AS date);' },
        @{ Kind='conversion'; Create="CREATE CONVERSION pg_catalog.ke1_foreign FOR 'UTF8' TO 'LATIN1' FROM pg_catalog.utf8_to_iso8859_1;"; Remove='DROP CONVERSION pg_catalog.ke1_foreign;' },
        @{ Kind='text search config and mapping'; Create='CREATE TEXT SEARCH CONFIGURATION pg_catalog.ke1_foreign (COPY=pg_catalog.simple);'; Remove='DROP TEXT SEARCH CONFIGURATION pg_catalog.ke1_foreign;' },
        @{ Kind='text search dictionary'; Create='CREATE TEXT SEARCH DICTIONARY pg_catalog.ke1_foreign (TEMPLATE=pg_catalog.simple);'; Remove='DROP TEXT SEARCH DICTIONARY pg_catalog.ke1_foreign;' },
        @{ Kind='text search parser'; Create='CREATE TEXT SEARCH PARSER pg_catalog.ke1_foreign (START=prsd_start, GETTOKEN=prsd_nexttoken, END=prsd_end, LEXTYPES=prsd_lextype);'; Remove='DROP TEXT SEARCH PARSER pg_catalog.ke1_foreign;' },
        @{ Kind='text search template'; Create='CREATE TEXT SEARCH TEMPLATE pg_catalog.ke1_foreign (LEXIZE=dsimple_lexize);'; Remove='DROP TEXT SEARCH TEMPLATE pg_catalog.ke1_foreign;' },
        @{ Kind='empty custom schema'; Create='CREATE SCHEMA ke1_foreign;'; Remove='DROP SCHEMA ke1_foreign;' },
        @{ Kind='function'; Create="CREATE FUNCTION public.ke1_foreign() RETURNS int LANGUAGE sql AS 'SELECT 1';"; Remove='DROP FUNCTION public.ke1_foreign();' },
        @{ Kind='type'; Create="CREATE TYPE public.ke1_foreign AS ENUM ('SYNTHETIC');"; Remove='DROP TYPE public.ke1_foreign;' },
        @{ Kind='relation in information_schema'; Create='CREATE TABLE information_schema.ke1_foreign (i int);'; Remove='DROP TABLE information_schema.ke1_foreign;' },
        @{ Kind='function in pg_catalog'; Create="CREATE FUNCTION pg_catalog.ke1_foreign() RETURNS int LANGUAGE sql AS 'SELECT 1';"; Remove='DROP FUNCTION pg_catalog.ke1_foreign();' },
        @{ Kind='type in pg_catalog'; Create="CREATE TYPE pg_catalog.ke1_foreign AS ENUM ('SYNTHETIC');"; Remove='DROP TYPE pg_catalog.ke1_foreign;' },
        @{ Kind='large object'; Create='SELECT lo_create(42);'; Remove='SELECT lo_unlink(42);' },
        @{ Kind='connectable template0'; Create='ALTER DATABASE template0 ALLOW_CONNECTIONS TRUE;'; Remove='ALTER DATABASE template0 ALLOW_CONNECTIONS FALSE;' }
    )
    foreach ($fixture in $objects) {
        Invoke-UatPostgres $psql 'postgres' $dba $fixture.Create
        try {
            $rejected = $false
            try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app } catch { $rejected = $true }
            Invoke-UatPostgres $psql 'postgres' $dba $noUat
            Assert-Uat $rejected "refuses $($fixture.Kind) before provisioning"
        } finally { Invoke-UatPostgres $psql 'postgres' $dba $fixture.Remove }
    }

    $pgMajor = [int][IO.File]::ReadAllText((Join-Path $cluster 'PG_VERSION')).Trim()
    if ($pgMajor -ge 17) {
        Invoke-UatPostgres $psql 'template1' $dba @'
CREATE TABLE public.ke1_login_seen (marker int);
CREATE FUNCTION public.ke1_on_login() RETURNS event_trigger LANGUAGE plpgsql AS
$$ BEGIN INSERT INTO public.ke1_login_seen VALUES (1); END; $$;
CREATE EVENT TRIGGER ke1_login ON login EXECUTE FUNCTION public.ke1_on_login();
'@
        try {
            $rejected = $false
            try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app } catch { $rejected = $true }
            Invoke-UatPostgres $psql 'postgres' $dba $noUat
            Invoke-UatPostgres $psql 'template1' $dba -PreflightMajor $pgMajor -Sql @'
DO $verify$
BEGIN
    IF EXISTS (SELECT FROM public.ke1_login_seen)
    THEN RAISE EXCEPTION 'Unexpected login trigger write'; END IF;
END $verify$;
'@
            Assert-Uat $rejected 'refuses a default DB with LOGIN trigger without executing the trigger'
        } finally {
            Invoke-UatPostgres $psql 'template1' $dba @'
DROP EVENT TRIGGER ke1_login;
DROP FUNCTION public.ke1_on_login();
DROP TABLE public.ke1_login_seen;
'@
        }
    }

    Initialize-UatDatabase $PgBin $cluster $dba $owner $app
    Invoke-UatPostgres $psql 'minhduc_uat' $dba @'
DO $guard$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_database d JOIN pg_roles r ON d.datdba=r.oid
                   WHERE d.datname='minhduc_uat' AND r.rolname='minhduc_uat_owner' AND NOT r.rolsuper)
       OR NOT EXISTS (SELECT FROM pg_roles WHERE rolname='minhduc_uat_app' AND rolcanlogin
           AND NOT (rolsuper OR rolcreatedb OR rolcreaterole OR rolinherit OR rolreplication OR rolbypassrls))
       OR EXISTS (SELECT FROM pg_auth_members m JOIN pg_roles r ON m.member=r.oid WHERE r.rolname='minhduc_uat_app')
       OR has_schema_privilege('minhduc_uat_app','public','CREATE')
       OR NOT has_function_privilege('minhduc_uat_app','pg_catalog.pg_control_system()','EXECUTE')
       OR to_regnamespace('v2') IS NOT NULL
    THEN RAISE EXCEPTION 'Wrong synthetic owner/app privileges or migration ran'; END IF;
END $guard$;
'@
    Assert-Uat $true 'created real isolated OWNER/app roles without applying schema'
    Invoke-UatPostgres $psql 'minhduc_uat' $dba @'
CREATE TABLE public.ke1_retry_fixture (marker text NOT NULL, owner_oid oid, app_oid oid, db_oid oid);
INSERT INTO public.ke1_retry_fixture SELECT 'SYNTHETIC-ONLY',
    (SELECT oid FROM pg_roles WHERE rolname='minhduc_uat_owner'),
    (SELECT oid FROM pg_roles WHERE rolname='minhduc_uat_app'),
    (SELECT oid FROM pg_database WHERE datname='minhduc_uat');
'@
    $identity = Initialize-UatDatabase $PgBin $cluster $dba $owner $app -ReturnIdentity
    $same = @'
DO $same$
BEGIN
    IF (SELECT count(*) FROM public.ke1_retry_fixture) <> 1 OR NOT EXISTS (
        SELECT FROM public.ke1_retry_fixture WHERE marker='SYNTHETIC-ONLY'
        AND owner_oid=(SELECT oid FROM pg_roles WHERE rolname='minhduc_uat_owner')
        AND app_oid=(SELECT oid FROM pg_roles WHERE rolname='minhduc_uat_app')
        AND db_oid=(SELECT oid FROM pg_database WHERE datname='minhduc_uat'))
    THEN RAISE EXCEPTION 'Changed UAT data or identities'; END IF;
END $same$;
'@
    Invoke-UatPostgres $psql 'minhduc_uat' $dba $same
    Assert-Uat $true 'retry keeps existing data, DB and exact roles'
    Invoke-UatPostgres $psql 'template1' $dba 'CREATE SCHEMA ke1_foreign;'
    try {
        $replacement = ConvertTo-SecureString (New-RandomHex) -AsPlainText -Force
        try {
            $rejected = $false
            try { Initialize-UatDatabase $PgBin $cluster $dba $owner $replacement -RecoverOrphanedApp -ExpectedIdentity $identity } catch { $rejected = $true }
            Invoke-UatPostgres $psql 'minhduc_uat' $app 'SELECT 1;' -Role 'minhduc_uat_app'
            Invoke-UatPostgres $psql 'minhduc_uat' $dba $same
            Assert-Uat $rejected 'dirty default DB also blocks recovery before app password changes'
        } finally { $replacement.Dispose() }
    } finally { Invoke-UatPostgres $psql 'template1' $dba 'DROP SCHEMA ke1_foreign;' }
    Assert-Uat ($identity -cmatch '\A[0-9a-f]{64}\z') 'generated cluster identity'
    $rejected = $false
    try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app -RequireExisting -ExpectedIdentity (New-RandomHex).ToLowerInvariant() } catch { $rejected = $true }
    Assert-Uat $rejected 'rejects a mismatched enrolled cluster identity before changing data'
    $wrong = ConvertTo-SecureString (New-RandomHex) -AsPlainText -Force
    try {
        $rejected = $false
        try { Initialize-UatDatabase $PgBin $cluster $dba $owner $wrong -RequireExisting } catch { $rejected = $true }
        Assert-Uat $rejected 'retry refuses incorrect app password without resetting it'
    } finally { $wrong.Dispose() }
    Invoke-UatPostgres $psql 'postgres' $dba 'GRANT pg_read_all_data TO minhduc_uat_app;'
    try {
        $rejected = $false
        try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app -RequireExisting } catch { $rejected = $true }
        Assert-Uat $rejected 'retry refuses app with unexpected membership'
    } finally { Invoke-UatPostgres $psql 'postgres' $dba 'REVOKE pg_read_all_data FROM minhduc_uat_app;' }
    Invoke-UatPostgres $psql 'minhduc_uat' $dba $same

    $configPath = Join-Path $testRoot.FullName 'synthetic-service.env'
    [IO.File]::WriteAllText($configPath, $config)
    $before = (Get-FileHash -LiteralPath $configPath -Algorithm SHA256).Hash
    $existing = Read-UatInstallConfig $configPath 8443 (Join-Path $testRoot.FullName 'tls')
    try { Initialize-UatDatabase $PgBin $cluster $dba $owner $existing.App -RequireExisting -ExpectedIdentity $identity }
    finally { $existing.App.Dispose(); $existing.Key.Dispose() }
    Assert-Uat ((Get-FileHash -LiteralPath $configPath -Algorithm SHA256).Hash -ceq $before) 'reusing config does not rewrite a byte'
    $rejected = $false
    try { $null = Read-UatInstallConfig $configPath 9443 (Join-Path $testRoot.FullName 'tls') } catch { $rejected = $true }
    Assert-Uat $rejected 'rejects existing config for a different port'

    if ($ServerExe) {
        $saved = @{}
        foreach ($name in 'V2_OWNER_DATABASE_URL','V2_DATABASE_URL','V2_INTEGRITY_KEY') {
            $saved[$name] = [Environment]::GetEnvironmentVariable($name)
        }
        try {
            $env:V2_OWNER_DATABASE_URL = "postgresql://minhduc_uat_owner:${rawOwner}@127.0.0.1:55445/minhduc_uat"
            $env:V2_DATABASE_URL = "postgresql://minhduc_uat_app:${rawApp}@127.0.0.1:55445/minhduc_uat"
            $env:V2_INTEGRITY_KEY = $rawKey
            & $ServerExe runtime-readiness | Out-Null
            Assert-Uat ($LASTEXITCODE -ne 0) 'binary rejects uninitialized UAT DB'
            & $ServerExe migrate | Out-Null
            Assert-Uat ($LASTEXITCODE -eq 0) 'installed binary applies 030 only by explicit owner command'
            $appUrl = $env:V2_DATABASE_URL
            $env:V2_DATABASE_URL = $env:V2_OWNER_DATABASE_URL
            & $ServerExe runtime-readiness | Out-Null
            Assert-Uat ($LASTEXITCODE -ne 0) 'runtime-readiness rejects the DB owner even with correct schema and key'
            $env:V2_DATABASE_URL = $appUrl
            Remove-Item Env:V2_OWNER_DATABASE_URL
            $schema = (& $ServerExe runtime-readiness)
            Assert-Uat ($LASTEXITCODE -eq 0 -and [string]$schema -match '30') 'runtime app verifies KN2 role/ACL, binding, schema 030'
            & $ServerExe verify-integrity | Out-Null
            Assert-Uat ($LASTEXITCODE -eq 0) 'standalone integrity check runs under UAT app'
            Invoke-UatPostgres $psql 'minhduc_uat' $dba 'CREATE TABLE public.ke1_binding_before AS SELECT * FROM v2.legacy_binding;'
            Initialize-UatDatabase $PgBin $cluster $dba $owner $app -RequireExisting -ExpectedIdentity $identity
            Invoke-UatPostgres $psql 'minhduc_uat' $dba $same
            Invoke-UatPostgres $psql 'minhduc_uat' $dba @'
DO $seal$
BEGIN
    IF EXISTS (SELECT * FROM public.ke1_binding_before EXCEPT SELECT * FROM v2.legacy_binding)
       OR EXISTS (SELECT * FROM v2.legacy_binding EXCEPT SELECT * FROM public.ke1_binding_before)
    THEN RAISE EXCEPTION 'Changed KN2 binding'; END IF;
END $seal$;
'@
            & $ServerExe runtime-readiness | Out-Null
            Assert-Uat ($LASTEXITCODE -eq 0) 'migrated KE1 retry retains KN2 binding, fixtures, role checks'

        } finally {
            foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
        }
    }
    # Simulate interruption after the pair of roles was committed but before
    # CREATE DATABASE, without reusing any user data or touching other clusters.
    Invoke-UatPostgres $psql 'postgres' $dba 'DROP DATABASE minhduc_uat;'
    $rejected = $false
    try { Initialize-UatDatabase $PgBin $cluster $dba $owner $app -RequireExisting } catch { $rejected = $true }
    Assert-Uat $rejected 'existing config cannot bind to replacement empty DB'
    Initialize-UatDatabase $PgBin $cluster $dba $owner $app
    Invoke-UatPostgres $psql 'minhduc_uat' $dba 'SELECT 1;'
    Assert-Uat $true 'continues safely after role creation but before DB creation'
    $replacement = ConvertTo-SecureString (New-RandomHex) -AsPlainText -Force
    try {
        $rejected = $false
        try { Initialize-UatDatabase $PgBin $cluster $dba $owner $replacement -RequireExisting -RecoverOrphanedApp } catch { $rejected = $true }
        Assert-Uat $rejected 'cannot reset app credential for an existing installed configuration'
        Initialize-UatDatabase $PgBin $cluster $dba $owner $replacement -RecoverOrphanedApp -ExpectedIdentity $identity
        Invoke-UatPostgres $psql 'minhduc_uat' $replacement 'SELECT 1;' -Role 'minhduc_uat_app'
        Assert-Uat $true 'explicit orphan recovery restores only the app login in the isolated fixture'
    } finally { $replacement.Dispose() }


} finally {
    try {
        if ($started -or (Test-Path -LiteralPath (Join-Path $cluster 'postmaster.pid'))) {
            Invoke-UatFixture $pgCtl @('-D',$cluster,'-w','-t','15','-m','fast','stop') 'stop PostgreSQL' 20
        }
    } finally {
        foreach ($secret in $dba,$owner,$app,$key) { $secret.Dispose() }
        $testRoot.Delete($true)
    }
}
Write-Output "KE1 UAT bootstrap: $passes/$passes passed"

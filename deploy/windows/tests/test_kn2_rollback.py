"""Rehearse KN2 -> KE1 -> KN2 on three fresh local clusters. Synthetic data only.

No external DSN, SQL dump, service installation, production DB or existing
cluster is accepted. Only K10 (the receiving binary) may restore each blank target.
"""
import argparse
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import ssl
import subprocess
import tempfile
import time
from types import SimpleNamespace
from zipfile import ZipFile


passes = 0
NO_WINDOW = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0


def check(ok, name):
    global passes
    if not ok:
        raise RuntimeError(f"FAIL KE1 rollback: {name}")
    passes += 1
    print(f"PASS KE1 rollback: {name}", flush=True)


def run(*args, env=None, stdin="", reject=False):
    # Do not include stderr, stdin or the environment in failure diagnostics.
    result = subprocess.run(args, env=env, input=stdin, encoding="utf-8", errors="replace",
                            capture_output=True, timeout=120, creationflags=NO_WINDOW)
    if (result.returncode > 0 if reject else result.returncode == 0):
        return result.stdout.strip()
    # Only emit a fixed category, never raw PG diagnostics (paths, SQL or keys).
    category = next((label for label in ("permission denied", "access is denied",
                     "no such file", "invalid locale", "no space left", "already exists",
                     "could not open", "could not create", "could not connect", "authentication failed",
                     "bootstrap failed", "post-bootstrap initialization failed")
                     if label in result.stderr.lower()), "command failed")
    raise RuntimeError(f"Unexpected exit {result.returncode}: {Path(args[0]).name} {args[1]} ({category})")


@contextlib.contextmanager
def scratch():
    if os.name != "nt":
        with tempfile.TemporaryDirectory(prefix="ke1-kn2-") as tmp:
            yield Path(tmp).resolve()
        return
    # Match Test-UatBootstrap: Windows initdb relaunches with a restricted
    # token. Inherit the disposable test directory ACL, not Python's 0700.
    path = Path(run("pwsh", "-NoProfile", "-NonInteractive", "-Command",
                    "[IO.Directory]::CreateTempSubdirectory('ke1-kn2-').FullName"))
    if not path.is_absolute() or not path.name.startswith("ke1-kn2-") or not path.is_dir():
        raise RuntimeError("Could not create Windows test directory")
    try:
        yield path.resolve()
    finally:
        shutil.rmtree(path)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def install(package, root, stage):
    # Use the exact archived payload, not the current workspace's exe or
    # helpers. Only consume CI-built ZIPs from the two trusted checkouts.
    checksum = Path(str(package) + ".sha256").read_text(encoding="ascii").strip()
    check(checksum == f"{digest(package).upper()}  {package.name}", f"{stage}: Server ZIP SHA-256")
    scripts = root / "server"
    with ZipFile(package) as bundle:
        bundle.extractall(scripts)
    program = root / "program"
    run("pwsh", "-NoProfile", "-NonInteractive", "-Command", r"""
        $ErrorActionPreference = 'Stop'
        $p = [Console]::In.ReadToEnd() | ConvertFrom-Json
        . (Join-Path $p.scripts 'Package.Common.ps1')
        $null = Read-Package $p.scripts Server
        Install-Payload $p.scripts $p.program Server
        $null = Read-Package $p.program Server -Installed
    """, stdin=json.dumps(dict(scripts=str(scripts), program=str(program))))
    exe = program / "api.exe"
    if os.name != "nt":
        exe.chmod(0o700)  # Linux fixture packages the CLI under the same name.
    manifest = json.loads((scripts / "manifest.json").read_text(encoding="utf-8"))
    metadata = json.loads(run(exe, "deployment-info"))
    check(digest(exe) == digest(scripts / "app" / "api.exe")
          and metadata["schema"] == manifest["schema"] == 30
          and metadata["version"] == manifest["version"]
          and (scripts / "Uat.Common.ps1").exists() == (stage == "KE1"),
          f"{stage}: installed Server binary matches package, version and schema 030")
    return exe


def protect(path):
    # Same owner-only ACL as the K10 CLI (the console test never grants SCM access).
    if os.name == "nt":
        acl = Path(__file__).resolve().parents[3] / "api" / "src" / "tls" / "acl.ps1"
        run(Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe",
            "-NoProfile", "-NonInteractive", "-Command", acl.read_text(encoding="utf-8"),
            env=dict(os.environ, V2_CHECK_MODE="create", V2_CHECK_PATH=str(path)))
    else:
        path.chmod(0o700 if path.is_dir() else 0o600)


def files(site):
    # Do not emit fingerprints of keys, configuration or data.
    return {p.relative_to(site.root): digest(p)
            for folder in ("program", "ca", "tls", "UAT-Backups", "Incoming")
            for p in (site.root / folder).rglob("*") if p.is_file()} | {
                Path("service.env"): digest(site.root / "service.env")}


def key():
    return secrets.token_hex(32)


@contextlib.contextmanager
def cluster(pg, root, stage, package, db, port, integrity):
    root.mkdir()
    exe = install(package, root, stage)
    initdb, psql, pg_ctl = [pg / (x + (".exe" if os.name == "nt" else ""))
                            for x in ("initdb", "psql", "pg_ctl")]
    # Distinct SCRAM credentials for each fresh cluster. pg_ctl must start
    # *our* initdb instance and data_directory must match before any DDL.
    data = root / db
    dba, owner, app = key(), key(), key()
    pwfile = root / f"{db}.secret"
    try:
        # Only this synthetic, single-use input to initdb inherits the test
        # directory ACL. Keep owner-only ACLs on service config and K10 files.
        with pwfile.open("xb") as stream:
            stream.write((dba + "\n").encode("utf-8"))
        run(initdb, "-D", data, "-U", "postgres", "-A", "scram-sha-256",
            "-E", "UTF8", "--locale=C", f"--pwfile={pwfile}")
    finally:
        pwfile.unlink(missing_ok=True)

    def sql(query, database=db):
        return run(psql, "-XAtqw", "-v", "ON_ERROR_STOP=1", "-h", "127.0.0.1",
                   "-p", str(port), "-U", "postgres", "-d", database, "-f", "-",
                   env={**os.environ, "PGPASSWORD": dba, "PGCONNECT_TIMEOUT": "5",
                        "PGCLIENTENCODING": "UTF8"},
                   stdin=query)

    opts = (f"-h 127.0.0.1 -p {port} -c autovacuum=off "
            "-c log_statement=none -c log_min_error_statement=panic")
    if os.name != "nt":
        opts += " -c unix_socket_directories="
    try:
        # Windows postgres children can hold an inherited pipe open past pg_ctl.
        subprocess.run([pg_ctl, "-D", data, "-l", root / f"{db}.log", "-o", opts,
                        "-w", "-t", "30", "start"], check=True, timeout=45, creationflags=NO_WINDOW,
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        check(Path(sql("SHOW data_directory;", "postgres")).resolve() == data, f"{stage}: disposable cluster")
        while True:
            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                https_port = s.getsockname()[1]
            if https_port not in (55445, 55446, 55447):
                break
        ca, tls = root / "ca", root / "tls"
        run(exe, "tls-ca", ca)
        run(exe, "tls-issue", ca, tls, "minhduc-uat.internal", "127.0.0.1")
        suffix = f"@127.0.0.1:{port}/{db}"
        expected = dict(V2_DATABASE_URL=f"postgresql://{db}_app:{app}{suffix}",
                        V2_INTEGRITY_KEY=integrity, V2_BIND=f"127.0.0.1:{https_port}",
                        V2_TLS_NAME="minhduc-uat.internal", V2_TLS_DIR=str(tls))
        config = root / "service.env"
        config.touch(exist_ok=False)
        protect(config)
        if stage == "KE1":
            # Exercise the installer's actual PostgreSQL and config helpers.
            # Feed disposable credentials on stdin only, never as arguments.
            params = dict(scripts=str(root / "server"), pg=str(pg),
                          data=str(data), dba=dba, owner=owner, app=app, key=integrity,
                          https=https_port, tls=str(tls), config=str(config))
            run("pwsh", "-NoProfile", "-NonInteractive", "-Command", r"""
                $ErrorActionPreference = 'Stop'
                $p = [Console]::In.ReadToEnd() | ConvertFrom-Json
                . (Join-Path $p.scripts 'Package.Common.ps1')
                . (Join-Path $p.scripts 'Uat.Common.ps1')
                $dba, $owner, $app, $integrity = @($p.dba, $p.owner, $p.app, $p.key) |
                    ForEach-Object { ConvertTo-SecureString $_ -AsPlainText -Force }
                Initialize-UatDatabase $p.pg $p.data $dba $owner $app
                $cfg = New-UatServiceConfig $p.https $p.tls $app $integrity
                [IO.File]::WriteAllText($p.config, $cfg + "`n")
                $null = Read-UatInstallConfig $p.config $p.https $p.tls
            """, stdin=json.dumps(params))
        else:
            sql(f"""
                SET password_encryption = 'scram-sha-256';
                CREATE ROLE {db}_owner LOGIN NOINHERIT PASSWORD '{owner}';
                CREATE ROLE {db}_app LOGIN NOINHERIT PASSWORD '{app}';
                CREATE DATABASE {db} OWNER {db}_owner TEMPLATE template0;
                REVOKE ALL ON DATABASE {db} FROM PUBLIC;
                GRANT CONNECT ON DATABASE {db} TO {db}_app;
            """, "postgres")
            sql(f"""REVOKE CREATE ON SCHEMA public FROM PUBLIC;
                GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO {db}_owner, {db}_app;""")
            config.write_text("".join(f"{k}={v}\n" for k, v in expected.items()), encoding="utf-8")
        # Run the console process with only the five settings from this stage,
        # not with the preceding service's env or any owner/backup credential.
        rows = config.read_text(encoding="utf-8").splitlines()
        settings = dict(line.split("=", 1) for line in rows)
        check(len(rows) == 5 and settings == expected,
              f"{stage}: isolated service.env, app only, exact DB/port/TLS/key")
        yield SimpleNamespace(sql=sql, owner=f"postgresql://{db}_owner:{owner}{suffix}",
                              exe=exe, stage=stage, root=root, runtime=dict(os.environ, **settings),
                              config=config.read_bytes())
    finally:
        if (data / "postmaster.pid").exists():
            run(pg_ctl, "-D", data, "-m", "fast", "-w", "-t", "20", "stop")


def snapshot(sql):
    # Compare every application table and sequence offline; never emit row
    # data. Sessions are deliberately invalidated and the cluster seal changes.
    return sql(r"""
        BEGIN READ ONLY;
        SET LOCAL TIME ZONE 'UTC';
        SELECT CASE WHEN relkind='S' THEN
          format('SELECT %L,last_value,is_called FROM v2.%I;', relname, relname)
        ELSE format(
            'SELECT %L,count(*),sha256(convert_to(coalesce(jsonb_agg(to_jsonb(t) ORDER BY to_jsonb(t))::text, ''''), ''UTF8'')) FROM v2.%I t;',
            relname, relname) END
        FROM pg_class WHERE relnamespace='v2'::regnamespace AND relkind IN ('r','S')
          AND relname NOT IN ('sessions','legacy_binding') ORDER BY relname
        \gexec
        COMMIT;
    """)


def serve(site, password, desk_password, patients, new_patient=None):
    stage, runtime = site.stage, site.runtime
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cadata=(site.root / "tls" / "ca.cer").read_bytes())
    port = int(runtime["V2_BIND"].split(":")[1])
    run(site.exe, "verify-integrity", env=runtime)

    def request(path, body=None, token=None, challenge=None):
        conn = http.client.HTTPSConnection("127.0.0.1", port, context=context, timeout=5)
        try:
            headers = {"Content-Type": "application/json"}
            if challenge:
                headers["x-minhduc-runtime-challenge"] = challenge
            if path == "patients":
                headers["Idempotency-Key"] = key()
            if token:
                headers["Authorization"] = f"Bearer {token}"
            conn.request("POST" if body else "GET", "/api/v2/" + path,
                         json.dumps(body) if body else None, headers)
            resp = conn.getresponse()
            if resp.status != 200:
                raise RuntimeError(f"{stage} {path}: HTTP {resp.status}")
            return json.loads(resp.read())
        finally:
            conn.close()

    with subprocess.Popen([site.exe], env=runtime, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as proc:
        try:
            deadline = time.monotonic() + 45
            while True:
                try:
                    health = request("health")
                    break
                except ConnectionRefusedError:
                    if proc.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError(f"{stage} did not start") from None
                    time.sleep(0.1)
            check(health["database_ok"] and health["migration_version"] == 30,
                  f"{stage} app serves HTTPS health on 030")
            check(site.sql("""SELECT EXISTS(SELECT FROM pg_stat_activity
                                 WHERE datname=current_database() AND usename=current_database()||'_app'
                                 AND client_addr=inet '127.0.0.1');""") == "t",
                  f"{stage}: live service holds expected DB app lease")
            if stage == "KE1":
                proof = json.loads(run(site.exe, "runtime-readiness", "--challenge", env=runtime))
                check(request("health", challenge=proof["challenge"])["runtime_proof"] == proof["expected"],
                      "KE1: live HTTPS proof matches the service configuration")
            token = request("login", {"username": "fake.ke1", "password": password})["token"]
            profile = request("session", token=token)
            check(profile["username"] == "fake.ke1" and profile["roles"] == ["admin"],
                  f"{stage}: synthetic account can sign in with original role")
            if not patients:
                request("users", {"username": "desk.fake", "display_name": "Lễ tân GIẢ",
                                  "password": desk_password, "roles": ["reception"]}, token)
            desk = request("login", {"username": "desk.fake", "password": desk_password})["token"]

            def verify_patient(patient):
                row = request(f"patients?id={patient['id']}", token=desk)
                return all(row[k] == patient[k] for k in ("id", "code", "full_name"))

            if patients:
                check(all(verify_patient(p) for p in patients),
                      f"{stage}: reception reads all earlier patients by original ID/code/name")
            if new_patient:
                created = request("patients", {"full_name": new_patient}, desk)
                created["full_name"] = new_patient  # POST returns ID/code; verify name by GET.
                check(verify_patient(created)
                      and all(created["code"] != p["code"] and created["id"] != p["id"] for p in patients),
                      f"{stage}: distinct synthetic patient created and re-read")
                patients.append(created)
            check(int(site.sql("SELECT count(*) FROM v2.patients;")) == len(patients)
                  and site.sql("SELECT count(*) > 0 FROM v2.sessions;") == "t",
                  f"{stage}: correct patient count and fresh sessions")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()


def binding(site):
    return site.sql("""SELECT system_identifier FROM v2.legacy_binding
                       WHERE database_name=current_database()
                       AND system_identifier=(SELECT system_identifier FROM pg_control_system());""")


def transfer(src, dst, maintenance):
    label = f"{src.stage} -> {dst.stage}"
    before = snapshot(src.sql)
    origin = binding(src)
    source_files = files(src)
    vault = src.root / "UAT-Backups"
    run(src.exe, "backup-init", vault)
    run(src.exe, "backup", vault, env=dict(maintenance, V2_DATABASE_URL=src.owner))
    archive, = vault.glob("mdv2-*")
    run(src.exe, "backup-verify", archive, env=maintenance)
    frozen = files(src)
    check(source_files.items() <= frozen.items(),
          f"{label}: backup preserved source configuration, TLS and prior archives")
    # Copy only the verified ciphertext and manifest into the receiving VM.
    incoming = dst.root / "Incoming"
    run(dst.exe, "backup-init", incoming)
    copied = incoming / archive.name
    copied.mkdir()
    protect(copied)
    for name in ("data.enc", "manifest.json"):
        shutil.copyfile(archive / name, copied / name)
        protect(copied / name)
    check(all(digest(copied / name) == digest(archive / name) for name in ("data.enc", "manifest.json")),
          f"{label}: offline encrypted archive copied intact")
    archive = copied
    run(dst.exe, "backup-verify", archive, env=maintenance)
    run(dst.exe, "backup-verify", archive, env=dict(maintenance, V2_BACKUP_KEY=key()), reject=True)
    restore = dict(maintenance, V2_DATABASE_URL=dst.owner)
    run(dst.exe, "restore", archive, env=dict(restore, V2_INTEGRITY_KEY=key()), reject=True)
    check(dst.sql("SELECT to_regnamespace('v2') IS NULL;") == "t" and snapshot(src.sql) == before,
          f"{label}: wrong keys rejected; target empty and source unchanged")
    run(dst.exe, "restore", archive, env=restore)
    check(before == snapshot(dst.sql) and before,
          f"{label}: all table/sequence fingerprints match except sessions and binding")
    check(dst.sql("""SELECT NOT EXISTS (SELECT FROM pg_roles WHERE rolname !~ '^pg_'
                     AND rolname NOT IN ('postgres',current_database()||'_app',current_database()||'_owner'))
                     AND NOT EXISTS (SELECT FROM v2.sessions)
                     AND NOT has_schema_privilege(current_database()||'_app','v2','CREATE')
                     AND NOT has_table_privilege(current_database()||'_app','v2.audit_log','DELETE');""") == "t",
          f"{label}: no foreign roles or stale sessions; app cannot create or delete audit")
    check(origin and binding(dst) and binding(dst) != origin, f"{label}: K10 rebound to receiver")
    return before, origin, frozen


def rehearse(ke1, kn2, pg, root):
    integrity, backup, password, desk_password = key(), key(), key(), key()
    base = dict(os.environ, V2_INTEGRITY_KEY=integrity)
    maintenance = dict(base, V2_BACKUP_KEY=backup)
    patients = []
    # Two legacy installations deliberately use the same DB/role names,
    # but never the same cluster, service config, TLS material or credentials.
    with (cluster(pg, root / "origin", "KN2 initial", kn2, "minhduc_v2", 55447, integrity) as old,
          cluster(pg, root / "uat", "KE1", ke1, "minhduc_uat", 55445, integrity) as uat,
          cluster(pg, root / "return", "KN2 return", kn2, "minhduc_v2", 55446, integrity) as back):
        # Only the original KN2 is initialized. No migrate/bootstrap on either receiver.
        run(old.exe, "migrate", env=dict(base, V2_OWNER_DATABASE_URL=old.owner))
        run(old.exe, "bootstrap-admin", "fake.ke1", stdin=password + "\n", env=old.runtime)
        serve(old, password, desk_password, patients, "Hồ sơ GIẢ KN2")
        old_snapshot, old_id, old_files = transfer(old, uat, maintenance)
        run(back.exe, "verify-integrity", env=uat.runtime, reject=True)
        check(uat.sql("SELECT count(*) FROM v2.users WHERE username='fake.ke1';") == "1",
              "KN2 account preserved; old binary rejects KE1 app DSN")
        serve(uat, password, desk_password, patients, "Hồ sơ GIẢ KE1")
        check(files(old) == old_files and snapshot(old.sql) == old_snapshot,
              "KN2 -> KE1: original data, config, TLS, program and vault unchanged")
        uat_snapshot, uat_id, uat_files = transfer(uat, back, maintenance)
        check(old_snapshot != uat_snapshot and len({old_id, uat_id, binding(back)}) == 3,
              "rollback used latest KE1 changes, not initial KN2 backup; three different seals")
        check(digest(back.exe) == digest(old.exe) != digest(uat.exe),
              "return runs the exact initial KN2 package binary, not KE1")
        serve(back, password, desk_password, patients)
        check(files(old) == old_files and files(uat) == uat_files,
              "round trip: both source configurations, TLS trees, programs and backup vaults unchanged")
        for site, state, original_id in [(old, old_snapshot, old_id), (uat, uat_snapshot, uat_id)]:
            run(site.exe, "verify-integrity", env=site.runtime)
            check(snapshot(site.sql) == state and binding(site) == original_id,
                  f"{site.stage}: frozen original data and binding remain intact")
        check(all((site.root / "service.env").read_bytes() == site.config for site in (old, uat, back)),
              "all three service configurations remain intact")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pg-bin", type=Path, required=True)
    parser.add_argument("--ke1-package", type=Path, required=True)
    parser.add_argument("--kn2-package", type=Path, required=True)
    args = parser.parse_args()
    if os.name != "nt":
        os.umask(0o077)
    for name in list(os.environ):
        if name.startswith(("PG", "V2_")) or name == "SSLKEYLOGFILE":
            del os.environ[name]
    with scratch() as tmp:
        rehearse(args.ke1_package.resolve(), args.kn2_package.resolve(), args.pg_bin.resolve(), tmp)
    print(f"KE1 full KN2 -> KE1 -> KN2 package rehearsal: {passes}/{passes} passed")

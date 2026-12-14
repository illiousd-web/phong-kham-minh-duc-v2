"""Rehearse KE1 -> KN2 on two fresh local Linux clusters. Synthetic data only.

No external DSN, SQL dump, service installation, production DB or existing
cluster is accepted. Only K10 (the old binary) may restore the target.
"""
import argparse
import contextlib
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import time


def check(ok, name):
    if not ok:
        raise RuntimeError(f"FAIL KE1 rollback: {name}")
    print(f"PASS KE1 rollback: {name}", flush=True)


def run(*args, env=None, stdin="", reject=False):
    # Do not include stderr, stdin or the environment in failure diagnostics.
    result = subprocess.run(args, env=env, input=stdin, text=True, capture_output=True,
                            timeout=60)
    if (result.returncode > 0 if reject else result.returncode == 0):
        return result.stdout.strip()
    raise RuntimeError(f"Unexpected exit {result.returncode}: {Path(args[0]).name} {args[1]}")


def key():
    return secrets.token_hex(32)


@contextlib.contextmanager
def cluster(pg, root, db, port):
    # Distinct SCRAM credentials for each fresh cluster. pg_ctl must start
    # *our* initdb instance and data_directory must match before any DDL.
    data = root / db
    dba, owner, app = key(), key(), key()
    pwfile = root / f"{db}.secret"
    try:
        pwfile.write_text(dba + "\n", encoding="ascii")
        run(pg / "initdb", "-D", data, "-A", "scram-sha-256", "-U", "postgres",
            "-E", "UTF8", "--locale=C", f"--pwfile={pwfile}")
    finally:
        pwfile.unlink(missing_ok=True)

    def sql(query, database=db):
        return run(pg / "psql", "-XAtqw", "-v", "ON_ERROR_STOP=1", "-h", "127.0.0.1",
                   "-p", str(port), "-U", "postgres", "-d", database, "-f", "-",
                   env={**os.environ, "PGPASSWORD": dba, "PGCONNECT_TIMEOUT": "5"},
                   stdin=query)

    opts = (f"-h 127.0.0.1 -p {port} -c unix_socket_directories= -c autovacuum=off "
            "-c log_statement=none -c log_min_error_statement=panic")
    try:
        run(pg / "pg_ctl", "-D", data, "-l", root / f"{db}.log", "-o", opts,
            "-w", "-t", "30", "start")
        check(sql("SHOW data_directory;", "postgres") == str(data), f"{db}: disposable cluster")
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
        suffix = f"@127.0.0.1:{port}/{db}"
        yield sql, f"postgresql://{db}_owner:{owner}{suffix}", f"postgresql://{db}_app:{app}{suffix}"
    finally:
        if (data / "postmaster.pid").exists():
            run(pg / "pg_ctl", "-D", data, "-m", "fast", "-w", "-t", "20", "stop")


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


def serve(exe, root, env, password, desk_password, patient=None):
    root.mkdir()
    stage = "KE1" if patient is None else "KN2"
    # Start the real console entrypoint with fresh private TLS material.
    ca, tls = root / "ca", root / "tls"
    run(exe, "tls-ca", ca)
    run(exe, "tls-issue", ca, tls, "minhduc-uat.internal", "127.0.0.1")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cadata=(tls / "ca.cer").read_bytes())
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    runtime = dict(env, V2_TLS_DIR=str(tls), V2_TLS_NAME="minhduc-uat.internal",
                   V2_BIND=f"127.0.0.1:{port}")

    def request(path, body=None, token=None):
        conn = http.client.HTTPSConnection("127.0.0.1", port, context=context, timeout=5)
        try:
            headers = {"Content-Type": "application/json"}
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

    with subprocess.Popen([exe], env=runtime, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as proc:
        try:
            deadline = time.monotonic() + 20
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
            token = request("login", {"username": "fake.ke1", "password": password})["token"]
            profile = request("session", token=token)
            check(profile["username"] == "fake.ke1" and profile["roles"] == ["admin"],
                  f"{stage}: synthetic account can sign in with original role")
            if patient is None:
                request("users", {"username": "desk.fake", "display_name": "Lễ tân GIẢ",
                                  "password": desk_password, "roles": ["reception"]}, token)
            desk = request("login", {"username": "desk.fake", "password": desk_password})["token"]
            fake_name = "Hồ sơ GIẢ KE1"
            if patient is None:
                patient = request("patients", {"full_name": fake_name}, desk)
            row = request(f"patients?id={patient['id']}", token=desk)
            check(row["full_name"] == fake_name and row["code"] == patient["code"],
                  f"{stage}: reception can read the same synthetic patient")
            return patient
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()


def rehearse(ke1, kn2, pg, root):
    integrity, backup, password = key(), key(), key()
    with (cluster(pg, root, "minhduc_uat", 55445) as (src, owner, app),
          cluster(pg, root, "minhduc_v2", 55446) as (dst, old_owner, old_app)):
        base = dict(os.environ, V2_INTEGRITY_KEY=integrity)
        source = dict(base, V2_DATABASE_URL=app)
        target = dict(base, V2_DATABASE_URL=old_app)
        run(ke1, "migrate", env=dict(base, V2_OWNER_DATABASE_URL=owner))
        run(ke1, "runtime-readiness", env=source)
        run(ke1, "bootstrap-admin", "fake.ke1", stdin=password + "\n", env=source)
        run(kn2, "verify-integrity", env=source, reject=True)
        check(src("SELECT count(*) FROM v2.users WHERE username='fake.ke1';") == "1",
              "synthetic KE1 account present; old binary rejects KE1 app DSN")
        desk_password = key()
        patient = serve(ke1, root / "ke1", source, password, desk_password)
        check(src("SELECT count(*) > 0 FROM v2.sessions;") == "t", "KE1 sessions exist")
        before = snapshot(src)
        vault = root / "UAT-Backups"
        maintenance = dict(base, V2_BACKUP_KEY=backup)
        run(ke1, "backup-init", vault)
        run(ke1, "backup", vault, env=dict(maintenance, V2_DATABASE_URL=owner))
        archive, = vault.glob("mdv2-*")
        run(ke1, "backup-verify", archive, env=maintenance)
        run(kn2, "backup-verify", archive, env=maintenance)
        run(kn2, "backup-verify", archive, env=dict(maintenance, V2_BACKUP_KEY=key()), reject=True)
        restore = dict(maintenance, V2_DATABASE_URL=old_owner)
        run(kn2, "restore", archive, env=dict(restore, V2_INTEGRITY_KEY=key()), reject=True)
        check(dst("SELECT to_regnamespace('v2') IS NULL;") == "t" and snapshot(src) == before,
              "wrong keys rejected; target empty and KE1 unchanged")
        run(kn2, "restore", archive, env=restore)
        check(before == snapshot(dst) and before,
              "all table/sequence fingerprints match except sessions and binding")
        check(dst("""SELECT NOT EXISTS (SELECT FROM pg_roles WHERE rolname LIKE 'minhduc_uat%')
                         AND NOT EXISTS (SELECT FROM v2.sessions)
                         AND NOT has_schema_privilege('minhduc_v2_app','v2','CREATE')
                         AND NOT has_table_privilege('minhduc_v2_app','v2.audit_log','DELETE');""") == "t",
              "no KE1 roles or stale sessions; no schema creation or audit deletion by app")
        identity = """SELECT system_identifier FROM v2.legacy_binding
                      WHERE database_name=current_database()
                      AND system_identifier=(SELECT system_identifier FROM pg_control_system());"""
        old_id, new_id = dst(identity), src(identity)
        check(old_id and new_id and old_id != new_id, "K10 rebound to an independent cluster")
        run(kn2, "verify-integrity", env=target)
        serve(kn2, root / "kn2", target, password, desk_password, patient)
        run(ke1, "runtime-readiness", env=source)
        check(snapshot(src) == before and src(identity) == new_id,
              "original KE1 remains intact and ready for fallback")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pg-bin", type=Path, required=True)
    parser.add_argument("--ke1", type=Path, required=True)
    parser.add_argument("--kn2", type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    for name in list(os.environ):
        if name.startswith(("PG", "V2_")) or name == "SSLKEYLOGFILE":
            del os.environ[name]
    with tempfile.TemporaryDirectory(prefix="ke1-kn2-") as tmp:
        rehearse(args.ke1.resolve(), args.kn2.resolve(), args.pg_bin.resolve(), Path(tmp).resolve())

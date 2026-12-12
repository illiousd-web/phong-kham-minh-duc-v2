CREATE TABLE v2.roles (
    code text PRIMARY KEY CHECK (code <> ''),
    title text UNIQUE NOT NULL
);
INSERT INTO v2.roles VALUES
    ('reception','Lễ tân'), ('doctor','Bác sĩ'), ('nurse','Điều dưỡng'),
    ('lab','Kỹ thuật viên xét nghiệm'), ('pharmacy','Dược/nhà thuốc'),
    ('cashier','Thu ngân'), ('manager','Quản lý'), ('admin','Quản trị'),
    ('ksk','Nhân viên khám đoàn');

CREATE TABLE v2.users (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username text NOT NULL UNIQUE CHECK (username ~ '^[a-z0-9._-]{1,64}$'),
    display_name text NOT NULL CHECK (length(btrim(display_name)) BETWEEN 1 AND 120),
    password_hash text NOT NULL CHECK (password_hash LIKE '$argon2id$%'),
    locked boolean NOT NULL DEFAULT false,
    failures integer NOT NULL DEFAULT 0 CHECK (failures BETWEEN 0 AND 4),
    locked_until timestamptz
);
CREATE TABLE v2.user_roles (
    user_id bigint REFERENCES v2.users(id),
    role_code text REFERENCES v2.roles(code),
    PRIMARY KEY (user_id, role_code)
);
CREATE INDEX user_roles_role ON v2.user_roles(role_code);

CREATE TABLE v2.sessions (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    user_id bigint NOT NULL REFERENCES v2.users(id),
    expires_at timestamptz NOT NULL DEFAULT (clock_timestamp() + interval '8 hours'),
    idle_until timestamptz NOT NULL DEFAULT (clock_timestamp() + interval '30 minutes')
);
CREATE INDEX sessions_user ON v2.sessions(user_id);
CREATE INDEX sessions_expiry ON v2.sessions(expires_at);

-- No free-form payloads. A failed login has no authenticated actor.
CREATE TABLE v2.audit_log (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    actor_id bigint REFERENCES v2.users(id),
    action text NOT NULL CHECK (action <> ''),
    target_id bigint REFERENCES v2.users(id),
    CHECK (actor_id IS NOT NULL OR action IN ('login.failed','login.locked'))
);
CREATE INDEX audit_actor_time ON v2.audit_log(actor_id, occurred_at);
CREATE INDEX audit_target_time ON v2.audit_log(target_id, occurred_at);

CREATE FUNCTION v2.reject_audit_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'audit_log is append-only' USING ERRCODE = '42501';
END;
$$;
CREATE TRIGGER audit_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_audit_change();

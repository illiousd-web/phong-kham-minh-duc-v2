-- Membership checks cover SET ROLE too, including NOINHERIT logins.
WITH ns AS (
    SELECT oid,nspowner,nspacl FROM pg_catalog.pg_namespace WHERE nspname='v2'
), app AS (
    SELECT * FROM pg_catalog.pg_roles WHERE rolname=current_database() || '_app'
), policy AS (
    SELECT * FROM unnest($1::text[],$2::text[]) AS p(tbl,rights)
), locks AS (
    SELECT * FROM unnest($3::text[],$4::text[]) AS p(tbl,col)
), relations AS (
    SELECT c.* FROM pg_catalog.pg_class c JOIN ns ON ns.oid=c.relnamespace
), objects AS (
    SELECT nspowner AS owner_id, nspacl AS acl, acldefault('n',nspowner) AS baseline,
           'USAGE'::text AS rights FROM ns
    UNION ALL
    SELECT r.relowner,r.relacl,acldefault('r',r.relowner),p.rights
    FROM relations r JOIN policy p ON p.tbl=r.relname WHERE r.relkind='r'
    UNION ALL
    SELECT r.relowner,a.attacl,ARRAY[]::aclitem[],CASE WHEN l.col IS NOT NULL THEN 'UPDATE' END
    FROM relations r JOIN pg_catalog.pg_attribute a ON a.attrelid=r.oid
        LEFT JOIN locks l ON l.tbl=r.relname AND l.col=a.attname
    WHERE a.attacl IS NOT NULL OR l.col IS NOT NULL
), checked AS (
    SELECT coalesce(o.acl,o.baseline)=o.baseline AS bare,
           o.rights IS NOT NULL AND o.acl IS NOT NULL
             AND cardinality(o.acl)=cardinality(o.baseline)+1
             AND (cardinality(o.baseline)=0 OR o.baseline[1]=ANY(o.acl))
             AND NOT EXISTS(SELECT FROM aclexplode(o.acl) g WHERE g.is_grantable)
             AND ARRAY(SELECT g.privilege_type FROM aclexplode(o.acl) g JOIN app ON g.grantee=app.oid
                       WHERE g.grantor=o.owner_id ORDER BY g.privilege_type COLLATE "C")
                 =string_to_array(o.rights,',') AS granted
    FROM objects o
), layout AS (
    SELECT EXISTS(SELECT FROM ns)
      AND NOT EXISTS (SELECT FROM relations r JOIN ns ON true
                      WHERE r.relowner<>ns.nspowner OR (r.relkind<>'r' AND r.relacl IS NOT NULL)
                         OR (r.relkind='r' AND r.relname NOT IN (SELECT tbl FROM policy)
                             AND r.relacl IS NOT NULL AND r.relacl<>acldefault('r',r.relowner)))
      AND NOT EXISTS (SELECT FROM pg_catalog.pg_proc p JOIN ns ON p.pronamespace=ns.oid
                      WHERE p.proowner<>ns.nspowner OR p.prosecdef OR p.proacl IS NOT NULL)
      AS valid
)
SELECT valid AND coalesce(bool_and(bare),false),
       valid AND count(*)=1+cardinality($1)+cardinality($3) AND coalesce(bool_and(granted),false),
       EXISTS(SELECT FROM app),
       EXISTS(SELECT FROM app a,ns,pg_catalog.pg_database d WHERE d.datname=current_database()
          AND a.rolcanlogin AND NOT (a.rolsuper OR a.rolcreatedb OR a.rolcreaterole
                                      OR a.rolreplication OR a.rolbypassrls)
          AND a.oid NOT IN (ns.nspowner,d.datdba)
          AND NOT EXISTS(SELECT FROM pg_catalog.pg_auth_members WHERE member=a.oid)
          AND NOT has_database_privilege(a.oid,d.oid,'CREATE')
          AND NOT EXISTS(SELECT FROM pg_catalog.pg_namespace n WHERE n.nspname IN ('public','v2')
                         AND has_schema_privilege(a.oid,n.oid,'CREATE'))
          AND NOT EXISTS(
              SELECT FROM relations r WHERE
                  r.relname IN (SELECT tbl FROM locks WHERE tbl<>'user_roles')
                  AND NOT EXISTS(SELECT FROM pg_catalog.pg_trigger t WHERE t.tgrelid=r.oid
                     AND t.tgfoid=to_regprocedure('v2.reject_record_change()')
                     AND t.tgenabled IN ('O','A') AND t.tgtype=58
                     AND t.tgqual IS NULL AND t.tgattr=''::int2vector))),
       EXISTS(SELECT FROM app WHERE rolname=current_user AND current_user=session_user
                  AND current_setting('session_replication_role')='origin'),
       current_setting('server_version_num')::int>=150000
FROM layout LEFT JOIN checked ON true GROUP BY valid

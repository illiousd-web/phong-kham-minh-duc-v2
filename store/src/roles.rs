//! KN2. Only the owner CLI grants rights, inside its migration/K10 transaction.
//! The service checks the actual login and the entire grant set, never SET ROLE.
use tokio_postgres::{Error, GenericClient, Transaction};

const OWNER: &str = "Cần vai owner riêng của CSDL và schema v2 để chạy migration hoặc K10.";
const APP: &str =
    "Kiểm tra vai PostgreSQL <tên CSDL>_app và quyền KN2; không chạy dịch vụ bằng owner.";

// A new table never implicitly becomes writable. Sorted rights are also used
// when comparing aclexplode() to the exact grant matrix during startup/K10.
const GRANTS: &[(&str, &str)] = &[
    ("SELECT", "schema_migrations roles legacy_binding"),
    ("SELECT,UPDATE", "ultrasound_settings"),
    ("DELETE,INSERT,SELECT,UPDATE", "sessions exam_drafts"),
    ("DELETE,INSERT,SELECT", "user_roles drug_ingredients"),
    (
        "INSERT,SELECT,UPDATE",
        "appointments patients visits users ksk_companies ksk_contracts ksk_members
      ksk_packages prescriptions queue_counters icd standard_catalog drugs print_paper_defaults",
    ),
    (
        "INSERT,SELECT",
        "allergy_history appointment_events audit_log bill_adjustments bill_items bill_prints
      bills catalog_version_items catalog_versions clinic_profile cls_adjustment_decisions
      cls_adjustment_requests cls_orders cls_payments cls_performed controlled_identity_events
      controlled_ledger controlled_policies document_prints drug_cancellations drug_discounts
      drug_price_books drug_prices drug_prints drug_refunds drug_rejections drug_return_requests
      drug_sales ecg_files exam_snapshots imaging_approvals imaging_blobs imaging_cases
      imaging_images imaging_imports imaging_report_images imaging_reports imaging_services
      imaging_templates ksk_batches ksk_contract_settlements ksk_events ksk_postings lab_imports
      lab_indicators lab_ranges lab_result_approvals lab_result_versions
      patient_administrative_history payments practitioner_profiles price_books
      print_paper_changes request_receipts service_prices settlement_assignments
      settlement_closures settlement_corrections settlement_handovers settlement_matches
      settlement_returns stock_approvals stock_disposal_acknowledgments stock_documents
      stock_entries stock_lots stock_return_disposals stock_sale_issues stock_units
      transfer_references",
    ),
];

// PostgreSQL row locking (FOR UPDATE / SHARE) requires UPDATE on at least
// one column, not the whole row. Existing immutable tables still reject writes
// in their statement triggers; never grant TRIGGER, TRUNCATE or any DDL.
const LOCK_KEYS: &[(&str, &str)] = &[
    ("user_roles", "user_id"),
    ("bills", "id"),
    ("bill_adjustments", "bill_id"),
    ("cls_orders", "id"),
    ("drug_sales", "id"),
    ("settlement_closures", "day"),
    ("ksk_batches", "id"),
];

pub async fn owner(c: &impl GenericClient) -> Result<(), &'static str> {
    let owns = c.query_one(
        "SELECT current_user=session_user
           AND current_user::text <> current_database() || '_app'
           AND r.oid=d.datdba
           AND NOT EXISTS(SELECT FROM pg_catalog.pg_namespace WHERE nspname='v2' AND nspowner<>r.oid)
         FROM pg_catalog.pg_roles r, pg_catalog.pg_database d
         WHERE r.rolname=current_user AND d.datname=current_database()", &[]
    ).await.map_err(|_| OWNER)?.get::<_,bool>(0);
    owns.then_some(()).ok_or(OWNER)
}

struct Access {
    bare: bool,
    granted: bool,
    app_exists: bool,
    safe: bool,
    logged_in: bool,
}

async fn access(c: &impl GenericClient) -> Result<Access, Error> {
    let (mut names, mut rights) = (Vec::new(), Vec::new());
    for &(privileges, tables) in GRANTS {
        for table in tables.split_ascii_whitespace() {
            names.push(table);
            rights.push(privileges);
        }
    }
    let (tables, keys): (Vec<_>, Vec<_>) = LOCK_KEYS.iter().copied().unzip();
    let row = c
        .query_one(
            include_str!("roles.sql"),
            &[&names, &rights, &tables, &keys],
        )
        .await?;
    // Per-parameter grants exist only from PostgreSQL 15 onwards. On 14,
    // session_replication_role is restricted to superusers.
    let mut safe: bool = row.get(3);
    if safe && row.get::<_, bool>(5) {
        safe = c.query_one(
            "SELECT NOT pg_catalog.has_parameter_privilege(oid,'session_replication_role','SET')
             FROM pg_catalog.pg_roles WHERE rolname=current_database()||'_app'", &[]
        ).await?.get(0);
    }
    Ok(Access {
        bare: row.get(0),
        granted: row.get(1),
        app_exists: row.get(2),
        safe,
        logged_in: row.get(4),
    })
}

/// K10 may replay only a clean, owner-only layout or the exact KN2 rights.
/// Never silently discard a custom schema, table, sequence or column grant.
pub async fn acl_supported(c: &impl GenericClient) -> Result<bool, Error> {
    let a = access(c).await?;
    Ok(a.bare || (a.safe && a.granted))
}

pub async fn runtime(c: &impl GenericClient) -> Result<(), &'static str> {
    let a = access(c).await.map_err(|_| APP)?;
    (a.logged_in && a.safe && a.granted)
        .then_some(())
        .ok_or(APP)
}

pub async fn provision(tx: &Transaction<'_>) -> Result<(), &'static str> {
    owner(tx).await?;
    let before = access(tx).await.map_err(|_| APP)?;
    // Offline schema-only maintenance can precede creation of the login.
    // This is never sufficient for serving; rerun migrate after creating it.
    if before.bare && !before.app_exists {
        return Ok(());
    }
    if !before.safe || !(before.bare || before.granted) {
        return Err(APP);
    }
    if before.granted {
        return Ok(());
    }
    // quote_ident on the server. All object names and privileges below are
    // constants; neither a DSN nor user-controlled SQL enters these statements.
    let role: String = tx
        .query_one(
            "SELECT pg_catalog.quote_ident(current_database() || '_app')",
            &[],
        )
        .await
        .map_err(|_| APP)?
        .get(0);
    let mut sql = format!("GRANT USAGE ON SCHEMA v2 TO {role};");
    for &(rights, tables) in GRANTS {
        let list = tables
            .split_ascii_whitespace()
            .map(|t| format!("v2.{t}"))
            .collect::<Vec<_>>()
            .join(",");
        sql.push_str(&format!("GRANT {rights} ON {list} TO {role};"));
    }
    for &(table, column) in LOCK_KEYS {
        sql.push_str(&format!("GRANT UPDATE({column}) ON v2.{table} TO {role};"));
    }
    tx.batch_execute(&sql).await.map_err(|_| APP)?;
    let after = access(tx).await.map_err(|_| APP)?;
    (after.safe && after.granted).then_some(()).ok_or(APP)
}

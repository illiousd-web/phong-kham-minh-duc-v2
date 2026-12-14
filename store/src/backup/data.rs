//! Versioned logical rows, **not** executable SQL. Only this binary's own
//! migrations and identifiers are used. Values are bound as PostgreSQL text,
//! preserving SQL NULL vs JSON null, bytea, exact JSON numbers and arrays.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{BufRead, Read, Write};
use tokio_postgres::Transaction;

type Result<T> = std::result::Result<T, String>;
const INVALID: &str = "Cấu trúc bản sao, phiên bản, số dòng hoặc bộ đếm ID không hợp lệ.";
const LAYOUT: &str = "Lược đồ CSDL khác bố cục v2 được hỗ trợ; kiểm tra migration, bảng và cột.";
const IO: &str = "Không đọc/ghi được luồng sao lưu.";
const DB: &str = "Không đọc/ghi được dữ liệu sao lưu trong PostgreSQL.";
const MAX_LINE: u64 = 8 * 1024 * 1024;
const SETTINGS: &str = "SET LOCAL search_path = pg_catalog;
    SET LOCAL TIME ZONE 'UTC'; SET LOCAL DateStyle = 'ISO, YMD';
    SET LOCAL bytea_output = 'hex'; SET LOCAL row_security = off;";

// FK order. ! = GENERATED ALWAYS AS IDENTITY; * = STORED generated
// column (check its presence but let PostgreSQL recompute its value).
#[derive(Clone, Copy)]
struct Table(&'static str, &'static str);

const TABLES: &[Table] = &[
    Table("schema_migrations", "version:int4"),
    // Replay the authenticated source proof, not a freshly initialized row.
    // Rebinding to the new schema is the last step after data verification.
    Table(
        "legacy_binding",
        "singleton:bool database_name:text database_oid:int8 schema_oid:int8 system_identifier:int8 nonce:bytea tag:bytea",
    ),
    Table("roles", "code:text title:text"),
    Table(
        "users",
        "!id:int8 username:text display_name:text password_hash:text locked:bool failures:int4 locked_until:timestamptz",
    ),
    Table("user_roles", "user_id:int8 role_code:text"),
    // Always empty in the archive. A restore must not reactivate old sessions.
    Table(
        "sessions",
        "token_hash:bytea user_id:int8 expires_at:timestamptz idle_until:timestamptz",
    ),
    Table(
        "catalog_versions",
        "!id:int8 kind:text source_doc:text effective_from:date imported_at:timestamptz imported_by:int8 row_count:int4 sha256:text",
    ),
    Table(
        "standard_catalog",
        "kind:text code:text name:text parent_code:text aliases:text official_code:text active:bool details:jsonb search_key:text import_id:int8 parent_kind:text",
    ),
    Table(
        "lab_imports",
        "!id:int8 source_doc:text effective_from:date imported_at:timestamptz imported_by:int8 row_count:int4 sha256:text",
    ),
    Table(
        "lab_indicators",
        "import_id:int8 service_kind:text service_code:text code:text name:text unit:text value_type:text decimals:int4 display_order:int4 active:bool",
    ),
    Table(
        "lab_ranges",
        "!id:int8 import_id:int8 service_code:text code:text sex:text min_age_days:int4 max_age_days:int4 low:numeric high:numeric critical_low:numeric critical_high:numeric",
    ),
    Table(
        "imaging_imports",
        "!id:int8 source_doc:text effective_from:date imported_at:timestamptz imported_by:int8 row_count:int4 sha256:text",
    ),
    Table(
        "imaging_services",
        "import_id:int8 service_kind:text service_code:text modality:text",
    ),
    Table(
        "imaging_templates",
        "import_id:int8 service_code:text code:text name:text sections:jsonb",
    ),
    Table(
        "catalog_version_items",
        "import_id:int8 kind:text code:text name:text parent_code:text aliases:text official_code:text details:jsonb",
    ),
    Table(
        "patients",
        "!id:int8 *code:text full_name:text search_name:text birth_date:date phone:text version:int8 *phone_key:text administrative_version:int8 sex:text ethnicity_code:text ethnicity:text occupation_code:text occupation:text province_code:text province:text commune_code:text commune:text address_detail:text emergency_name:text emergency_relationship:text emergency_phone:text *ethnicity_kind:text *occupation_kind:text *province_kind:text *commune_kind:text",
    ),
    Table(
        "allergy_history",
        "!id:int8 patient_id:int8 actor_id:int8 recorded_at:timestamptz state:text details:text",
    ),
    Table(
        "visits",
        "!id:int8 patient_id:int8 registered_at:timestamptz *service_date:date status:text queue_number:int8 version:int8 doctor_id:int8 completed_before_k13:bool",
    ),
    Table(
        "appointments",
        "!id:int8 patient_id:int8 visit_id:int8 scheduled_at:timestamptz reason:text preparation:text status:text version:int8 created_by:int8 created_at:timestamptz updated_by:int8 updated_at:timestamptz",
    ),
    Table(
        "appointment_events",
        "appointment_id:int8 version:int8 actor_id:int8 occurred_at:timestamptz action:text old_scheduled_at:timestamptz new_scheduled_at:timestamptz old_status:text new_status:text cancel_reason:text",
    ),
    Table(
        "ksk_companies",
        "!id:int8 code:text name:text tax_code:text address:text contact:text phone:text email:text active:bool search:text version:int8",
    ),
    Table(
        "ksk_packages",
        "!id:int8 code:text name:text items:jsonb amount:int8 active:bool search:text version:int8",
    ),
    Table(
        "ksk_contracts",
        "!id:int8 company_id:int8 package_id:int8 package_version:int8 number:text signed_on:date valid_from:date valid_to:date value:int8 terms:text status:text snapshot:jsonb amount:int8 version:int8",
    ),
    Table(
        "ksk_contract_settlements",
        "contract_id:int8 actor_id:int8 confirmed_at:timestamptz snapshot:jsonb source_version:text",
    ),
    Table(
        "ksk_batches",
        "!id:int8 contract_id:int8 name:text exam_date:date amount:int8",
    ),
    Table(
        "ksk_members",
        "!id:int8 batch_id:int8 member_code:text full_name:text search_name:text birth_date:date patient_id:int8 visit_id:int8 amount:int8 admitted_at:timestamptz admitted_by:int8",
    ),
    Table(
        "ksk_events",
        "!id:int8 actor_id:int8 occurred_at:timestamptz action:text entity_id:int8 details:jsonb",
    ),
    Table("queue_counters", "service_date:date last_number:int8"),
    Table(
        "request_receipts",
        "actor_id:int8 operation:text key_hash:bytea payload_mac:bytea receipt:jsonb",
    ),
    Table("icd", "code:text name:text search_name:text parent:text"),
    Table("exam_drafts", "visit_id:int8 version:int8 content:jsonb"),
    Table(
        "exam_snapshots",
        "visit_id:int8 revision:int8 doctor_id:int8 recorded_at:timestamptz reason:text content:jsonb",
    ),
    Table(
        "drugs",
        "code:text name:text name_key:text strength:text revision:int8 ingredients_verified:bool ingredient_count:int4",
    ),
    Table(
        "drug_ingredients",
        "drug_code:text position:int4 name:text name_key:text",
    ),
    Table("prescriptions", "visit_id:int8 version:int8 items:jsonb"),
    Table(
        "price_books",
        "version:int8 effective_at:timestamptz created_by:int8",
    ),
    Table(
        "service_prices",
        "version:int8 code:text name:text price:int8",
    ),
    Table(
        "bills",
        "!id:int8 visit_id:int8 patient_id:int8 patient_code:text patient_name:text exam_revision:int8 price_version:int8 version:int8 total:int8 actor_id:int8 created_at:timestamptz",
    ),
    Table(
        "bill_items",
        "bill_id:int8 position:int4 code:text name:text price:int8",
    ),
    Table(
        "transfer_references",
        "code_key:text original:text source:text record_id:int8",
    ),
    // Claims precede payments. Keep all K18 evidence before reconciliation
    // and closures. Deferred guards check the full payment/approval history
    // together at SET CONSTRAINTS ALL IMMEDIATE, never on a partial replay.
    Table(
        "cls_orders",
        "!id:int8 visit_id:int8 code:text name:text price_version:int8 price_key:text total:int8 actor_id:int8 created_at:timestamptz",
    ),
    Table(
        "cls_payments",
        "!id:int8 order_id:int8 amount:int8 method:text transaction_code:text actor_id:int8 paid_at:timestamptz",
    ),
    Table(
        "cls_performed",
        "order_id:int8 actor_id:int8 created_at:timestamptz",
    ),
    Table(
        "lab_result_versions",
        "!id:int8 order_id:int8 import_id:int8 service_code:text code:text name:text unit:text value:text flag:text reference:jsonb reason:text entered_by:int8 entered_at:timestamptz",
    ),
    Table(
        "lab_result_approvals",
        "version_id:int8 entered_by:int8 approved_by:int8 approved_at:timestamptz",
    ),
    Table(
        "imaging_cases",
        "order_id:int8 import_id:int8 service_code:text",
    ),
    Table(
        "imaging_images",
        "id:text order_id:int8 position:int4 mime:text width:int4 height:int4 sha256:text uploaded_by:int8 uploaded_at:timestamptz",
    ),
    Table(
        "ecg_files",
        "id:text order_id:int8 position:int4 file_name:text byte_size:int4 pages:int4 sha256:text uploaded_by:int8 uploaded_at:timestamptz data_base64:text",
    ),
    Table("imaging_blobs", "image_id:text bytes:bytea"),
    Table(
        "imaging_reports",
        "!id:int8 order_id:int8 template:jsonb fields:jsonb stage:text reason:text entered_by:int8 entered_at:timestamptz",
    ),
    Table(
        "imaging_report_images",
        "version_id:int8 order_id:int8 image_id:text position:int4",
    ),
    Table("ultrasound_settings", "id:int2 enabled:bool version:int8"),
    Table(
        "imaging_approvals",
        "version_id:int8 entered_by:int8 approved_by:int8 approved_at:timestamptz snapshot:jsonb",
    ),
    Table(
        "cls_adjustment_requests",
        "!id:int8 order_id:int8 kind:text reason:text before_amount:int8 after_amount:int8 method:text transaction_code:text requester_id:int8 requested_at:timestamptz",
    ),
    Table(
        "cls_adjustment_decisions",
        "request_id:int8 decision:text reason:text decider_id:int8 decided_at:timestamptz",
    ),
    Table(
        "payments",
        "visit_id:int8 bill_id:int8 amount:int8 method:text transaction_code:text collector_id:int8 collector_name:text paid_at:timestamptz",
    ),
    Table(
        "bill_adjustments",
        "visit_id:int8 bill_id:int8 kind:text actor_id:int8 amount_before:int8 amount_after:int8 reason:text method:text transaction_code:text created_at:timestamptz",
    ),
    Table(
        "bill_prints",
        "visit_id:int8 bill_id:int8 print_number:int8 actor_id:int8 status:text printed_at:timestamptz",
    ),
    Table(
        "stock_units",
        "drug_code:text unit:text catalog_revision:int8",
    ),
    Table(
        "stock_lots",
        "!id:int8 drug_code:text lot_number:text expires_on:date",
    ),
    Table(
        "stock_documents",
        "!id:int8 document:text document_key:text kind:text actor_id:int8 created_at:timestamptz drug_code:text name:text lot_id:int8 version:int8 delta:int8 original_id:int8 reason:text received_on:date source:text pack_unit:text pack_count:int8 units_per_pack:int8",
    ),
    Table(
        "stock_approvals",
        "document_id:int8 requester_id:int8 manager_id:int8 created_at:timestamptz",
    ),
    Table(
        "stock_entries",
        "!id:int8 document_id:int8 drug_code:text lot_id:int8 delta:int8 balance:int8 original_id:int8 created_at:timestamptz previous_id:int8 prior_balance:int8",
    ),
    // Restore K14 first, before any drug is classified.
    Table(
        "controlled_policies",
        "drug_code:text version:int8 group_code:text max_quantity:int8 reason:text actor_id:int8 created_at:timestamptz catalog_revision:int8 identity_snapshot:jsonb reconfirmed:bool",
    ),
    Table(
        "controlled_identity_events",
        "drug_code:text policy_version:int8 observed_revision:int8 observed_identity:jsonb occurred_at:timestamptz reason:text",
    ),
    Table(
        "controlled_ledger",
        "!id:int8 drug_code:text lot_id:int8 policy_version:int8 entry_id:int8 kind:text prior_balance:int8 delta:int8 balance:int8 actor_id:int8 created_at:timestamptz opening_entry_id:int8",
    ),
    Table(
        "drug_price_books",
        "version:int8 effective_at:timestamptz actor_id:int8",
    ),
    Table(
        "drug_prices",
        "version:int8 drug_code:text catalog_revision:int8 price:int8",
    ),
    Table(
        "drug_discounts",
        "!id:int8 visit_id:int8 cart_hash:bytea lines:jsonb gross:int8 amount:int8 actor_id:int8 reason:text created_at:timestamptz",
    ),
    Table(
        "drug_sales",
        "!id:int8 visit_id:int8 patient_id:int8 patient_name:text patient_code:text rx_version:int8 exam_revision:int8 price_version:int8 cart_hash:bytea discount_id:int8 lines:jsonb gross:int8 discount:int8 total:int8 actor_id:int8 seller:text paid_at:timestamptz method:text transaction_code:text",
    ),
    Table(
        "drug_return_requests",
        "!id:int8 sale_id:int8 actor_id:int8 reason:text lines:jsonb amount:int8 created_at:timestamptz",
    ),
    Table(
        "drug_refunds",
        "!id:int8 request_id:int8 sale_id:int8 actor_id:int8 lines:jsonb amount:int8 reason:text created_at:timestamptz method:text transaction_code:text",
    ),
    Table(
        "drug_rejections",
        "request_id:int8 actor_id:int8 reason:text created_at:timestamptz",
    ),
    Table(
        "drug_cancellations",
        "sale_id:int8 actor_id:int8 reason:text created_at:timestamptz",
    ),
    Table(
        "drug_prints",
        "sale_id:int8 print_count:int8 actor_id:int8 status:text refunded:int8 printed_at:timestamptz",
    ),
    Table(
        "stock_sale_issues",
        "sale_id:int8 drug_code:text document_id:int8",
    ),
    Table(
        "stock_return_disposals",
        "refund_id:int8 sale_id:int8 document_id:int8 lot_id:int8 quantity:int8 created_at:timestamptz",
    ),
    Table(
        "stock_disposal_acknowledgments",
        "refund_id:int8 actor_id:int8 reason:text created_at:timestamptz",
    ),
    Table(
        "settlement_assignments",
        "!id:int8 day:date receptionist_id:int8 actor_id:int8 created_at:timestamptz reason:text previous_receptionist_id:int8",
    ),
    Table(
        "settlement_handovers",
        "!id:int8 day:date actor_id:int8 created_at:timestamptz counted_cash:int8 snapshot:jsonb",
    ),
    Table(
        "settlement_returns",
        "handover_id:int8 actor_id:int8 created_at:timestamptz reason:text",
    ),
    Table(
        "ksk_postings",
        "!id:int8 batch_id:int8 kind:text original_id:int8 amount:int8 method:text transaction_code:text note:text actor_id:int8 actor_name:text created_at:timestamptz due:int8 paid_before:int8 paid_after:int8 company_name:text contract_number:text batch_name:text",
    ),
    Table(
        "settlement_matches",
        "!id:int8 day:date code_key:text matched:bool actor_id:int8 created_at:timestamptz",
    ),
    Table(
        "settlement_corrections",
        "!id:int8 day:date original_day:date source:text record_id:int8 amount:int8 reason:text actor_id:int8 created_at:timestamptz",
    ),
    Table(
        "practitioner_profiles",
        "user_id:int8 version:int8 print_name:text professional_title:text license_number:text scope:text issued_on:date issued_at:text actor_id:int8 recorded_at:timestamptz",
    ),
    Table(
        "clinic_profile",
        "version:int8 name:text address:text phone:text license_number:text medical_lead:text logo_path:text reason:text actor_id:int8 recorded_at:timestamptz",
    ),
    Table(
        "patient_administrative_history",
        "!id:int8 patient_id:int8 actor_id:int8 recorded_at:timestamptz before_profile:jsonb after_profile:jsonb",
    ),
    Table(
        "document_prints",
        "!id:int8 kind:text document_id:int8 visit_id:int8 paper:text revision:text print_number:int8 actor_id:int8 printed_at:timestamptz snapshot:jsonb",
    ),
    Table("print_paper_defaults", "kind:text paper:text"),
    Table(
        "print_paper_changes",
        "!id:int8 actor_id:int8 changed_at:timestamptz kind:text old_paper:text new_paper:text",
    ),
    Table(
        "audit_log",
        "!id:int8 occurred_at:timestamptz actor_id:int8 action:text target_id:int8 patient_id:int8 visit_id:int8 reviewed_patient_ids:_int8 cancel_role:text from_status:text to_status:text cancel_reason:text transfer_from_id:int8 transfer_to_id:int8 transfer_reason:text prescription_id:int8 rx_override:jsonb rx_review:jsonb bill_id:int8 amount_before:int8 amount_after:int8 billing_reason:text price_version:int8 print_number:int8 stock_document_id:int8 drug_sale_id:int8 drug_refund_id:int8 drug_price_version:int8 drug_discount_id:int8 drug_request_id:int8 drug_print_count:int8 settlement_id:int8 catalog_import_id:int8 lab_import_id:int8 imaging_import_id:int8 imaging_image_id:text document_print_id:int8 print_paper_change_id:int8 ultrasound_event:jsonb ecg_file_id:text ksk_posting_id:int8",
    ),
    // Install closed-day fences last: old receipts, completion events and
    // adjustments load with their original timestamps and guards enabled.
    // The correction -> original_day FK is checked before restore commits.
    Table(
        "settlement_closures",
        "day:date handover_id:int8 actor_id:int8 created_at:timestamptz cash_difference:int8 unmatched:int8 reason:text snapshot:jsonb",
    ),
];

impl Table {
    fn fields(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.1
            .split_ascii_whitespace()
            .filter(|f| !f.starts_with('*'))
            .map(|f| {
                f.trim_start_matches('!')
                    .split_once(':')
                    .expect("static schema")
            })
    }

    fn sequence(self) -> Option<String> {
        self.1
            .starts_with('!')
            .then(|| format!("{}_id_seq", self.0))
    }

    fn select(self) -> String {
        let columns = self
            .fields()
            .map(|(name, _)| format!(r#""{name}"::text"#))
            .collect::<Vec<_>>()
            .join(",");
        let order = match self.0 {
            "schema_migrations" => "ORDER BY version",
            // Triggers validate each transition against its predecessor.
            "controlled_policies" => "ORDER BY drug_code,version",
            "settlement_assignments" | "ksk_postings" | "controlled_ledger" => "ORDER BY id",
            _ => "",
        };
        // Limit the encoded row in the server before transferring it to RAM.
        format!(
            "SELECT CASE WHEN octet_length(line)<{MAX_LINE} THEN line END
          FROM (SELECT array_to_json(ARRAY[{columns}])::text AS line
                FROM v2.{} {order}) AS encoded",
            self.0
        )
    }

    fn insert(self) -> String {
        let columns = self
            .fields()
            .map(|(name, _)| format!(r#""{name}""#))
            .collect::<Vec<_>>()
            .join(",");
        let values = self
            .fields()
            .enumerate()
            .map(|(i, (_, ty))| format!("($1::text[])[{}]::pg_catalog.{ty}", i + 1))
            .collect::<Vec<_>>()
            .join(",");
        let preserve = if self.sequence().is_some() {
            "OVERRIDING SYSTEM VALUE"
        } else {
            ""
        };
        format!(
            "INSERT INTO v2.{} ({columns}) {preserve} SELECT {values}",
            self.0
        )
    }

    async fn count(self, tx: &Transaction<'_>) -> Result<i64> {
        let sql = format!("SELECT count(*) FROM v2.{}", self.0);
        tx.query_one(&sql, &[])
            .await
            .map_err(|_| DB)?
            .try_get(0)
            .map_err(|_| DB.into())
    }
}

// Refuse to silently omit new tables, generated attributes, custom types or
// identities. layout() validates ACLs, including column privileges: only
// canonical KN2 grants can be reproduced after a logical rebuild.
pub(super) async fn check_schema(tx: &Transaction<'_>) -> Result<()> {
    let relations = tx
        .query(
            "SELECT c.relname, c.relkind::text, c.relpersistence='p' AND NOT c.relrowsecurity
            AND NOT c.relispartition AND NOT c.relhassubclass AS regular,
            (SELECT string_agg(
               CASE WHEN t.typnamespace<>'pg_catalog'::regnamespace
                         OR a.atttypmod<>-1 THEN '?'
                    WHEN a.attidentity='a' THEN '!' WHEN a.attgenerated='s' THEN '*'
                    WHEN a.attidentity<>'' OR a.attgenerated<>'' THEN '?' ELSE '' END
                 || a.attname || ':' || t.typname, ' ' ORDER BY a.attnum)
             FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_type t ON t.oid=a.atttypid
             WHERE a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped) AS shape
         FROM pg_catalog.pg_class c WHERE c.relnamespace='v2'::regnamespace AND c.relkind<>'i'",
            &[],
        )
        .await
        .map_err(|_| LAYOUT)?;
    let identities = TABLES.iter().filter(|t| t.sequence().is_some()).count();
    if relations.len() != TABLES.len() + identities {
        return Err(LAYOUT.into());
    }
    for row in relations {
        let name = row.get::<_, &str>(0);
        let valid = match row.get::<_, &str>(1) {
            "r" => TABLES
                .iter()
                .any(|t| t.0 == name && Some(t.1) == row.get::<_, Option<&str>>(3)),
            "S" => TABLES.iter().any(|t| t.sequence().as_deref() == Some(name)),
            _ => false,
        };
        if !valid || !row.get::<_, bool>(2) {
            return Err(LAYOUT.into());
        }
    }
    // setval restores state, not custom sequence definitions. Reject any
    // definition or identity ownership that the migrations would change.
    let matching = tx
        .query_one(
            "SELECT count(*) FROM pg_catalog.pg_sequence s
         JOIN pg_catalog.pg_class seq ON seq.oid=s.seqrelid
         JOIN pg_catalog.pg_depend d ON d.objid=seq.oid AND d.deptype='i'
             AND d.classid='pg_catalog.pg_class'::regclass
             AND d.refclassid='pg_catalog.pg_class'::regclass
         JOIN pg_catalog.pg_class t ON t.oid=d.refobjid
         JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid AND a.attnum=d.refobjsubid
         WHERE seq.relnamespace='v2'::regnamespace AND t.relnamespace=seq.relnamespace
           AND seq.relname=t.relname || '_id_seq' AND a.attname='id' AND a.attidentity='a'
           AND s.seqtypid='int8'::regtype AND s.seqstart=1 AND s.seqincrement=1
           AND s.seqmin=1 AND s.seqmax=9223372036854775807 AND s.seqcache=1 AND NOT s.seqcycle",
            &[],
        )
        .await
        .map_err(|_| LAYOUT)?
        .get::<_, i64>(0);
    if matching != identities as i64
        || crate::version(tx).await.map_err(|_| LAYOUT)? != crate::LATEST
    {
        return Err(LAYOUT.into());
    }
    Ok(())
}

fn table_list() -> String {
    TABLES
        .iter()
        .map(|t| format!("v2.{}", t.0))
        .collect::<Vec<_>>()
        .join(",")
}

/// Replace only the migration-owned objects. A single DROP covers the
/// mutually referencing tables, so RESTRICT still protects outside dependents.
/// Unknown objects left in v2 also cause the last DROP to fail and roll back.
pub(super) async fn drop_schema(tx: &Transaction<'_>) -> Result<()> {
    tx.batch_execute(SETTINGS).await.map_err(|_| DB)?;
    check_schema(tx).await?;
    let tables = table_list();
    tx.batch_execute(&format!(
        "DROP FUNCTION v2.patient_profile(v2.patients) RESTRICT;
         DROP TABLE {tables} RESTRICT;
         DROP FUNCTION v2.reject_audit_change(), v2.reject_record_change(),
                       v2.phone_key(text), v2.clinic_now(),
                       v2.require_transfer(), v2.require_stock_postings(), v2.guard_cls_payment(),
                       v2.guard_controlled_policy(), v2.open_controlled_lots(),
                       v2.controlled_issue_status(text,bigint), v2.post_controlled_entry(),
                       v2.guard_controlled_row(), v2.controlled_identity(text),
                       v2.controlled_same_identity(jsonb,jsonb), v2.bind_controlled_policy(),
                       v2.controlled_reconfirmation_required(text),
                       v2.controlled_note_identity_change(text), v2.check_controlled_catalog(),
                       v2.guard_cls_adjustment_decision(), v2.guard_ksk_posting(),
                       v2.guard_settlement_match(),
                       v2.settlement_gate(date), v2.guard_settlement_write(), v2.guard_settlement_assignment() RESTRICT;
         DROP SCHEMA v2 RESTRICT;"
    ))
    .await
    .map_err(|_| "Không thể thay riêng lược đồ v2. Kiểm tra đối tượng phụ thuộc.".to_owned())
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
enum Mark {
    Header {
        format: u32,
        migration: i32,
    },
    Table {
        name: String,
        shape: String,
        count: i64,
    },
    Sequence {
        name: String,
        last: i64,
        called: bool,
    },
    End,
}

const HEADER: Mark = Mark::Header {
    format: 1,
    migration: crate::LATEST,
};

fn write_mark(out: &mut dyn Write, mark: &Mark) -> Result<()> {
    serde_json::to_writer(&mut *out, mark).map_err(|_| IO)?;
    out.write_all(b"\n").map_err(|_| IO.into())
}

fn read<T: DeserializeOwned>(input: &mut dyn BufRead) -> Result<T> {
    let mut line = Vec::new();
    let size = (&mut *input)
        .take(MAX_LINE + 1)
        .read_until(b'\n', &mut line)
        .map_err(|_| IO)?;
    if size as u64 > MAX_LINE || line.last() != Some(&b'\n') {
        return Err(INVALID.into());
    }
    serde_json::from_slice(&line).map_err(|_| INVALID.into())
}

fn header(input: &mut dyn BufRead) -> Result<()> {
    if read::<Mark>(input)? != HEADER {
        return Err(INVALID.into());
    }
    Ok(())
}

fn end(input: &mut dyn BufRead) -> Result<()> {
    if read::<Mark>(input)? != Mark::End || !input.fill_buf().map_err(|_| IO)?.is_empty() {
        return Err(INVALID.into());
    }
    Ok(())
}

struct Rows<'a> {
    input: &'a mut dyn BufRead,
    table: Table,
    count: i64,
    width: usize,
    seen: i64,
    max_id: i64,
}

impl<'a> Rows<'a> {
    fn open(input: &'a mut dyn BufRead, table: Table) -> Result<Self> {
        let Mark::Table { name, shape, count } = read(input)? else {
            return Err(INVALID.into());
        };
        if name != table.0
            || shape != table.1
            || count < 0
            || (name == "sessions" && count != 0)
            || (name == "legacy_binding" && count != 1)
            || (name == "schema_migrations" && count != i64::from(crate::LATEST))
        {
            return Err(INVALID.into());
        }
        Ok(Self {
            input,
            table,
            count,
            width: table.fields().count(),
            seen: 0,
            max_id: 0,
        })
    }

    fn next(&mut self) -> Result<Option<Vec<Option<String>>>> {
        if self.seen == self.count {
            return Ok(None);
        }
        let values: Vec<Option<String>> = read(self.input)?;
        if values.len() != self.width || values.iter().flatten().any(|v| v.contains('\0')) {
            return Err(INVALID.into());
        }
        if self.table.0 == "legacy_binding" {
            // Only K10's canonical bool, OID and bytea text encodings are
            // accepted, even by offline backup-verify. Authentication of
            // the actual binding additionally requires replaying the data.
            if values[0].as_deref() != Some("true")
                || values[1].as_deref().is_none_or(str::is_empty)
                || !values[2..4].iter().all(|v| {
                    v.as_deref()
                        .and_then(|s| s.parse::<u32>().ok())
                        .is_some_and(|oid| oid != 0)
                })
                || !values[4]
                    .as_deref()
                    .is_some_and(|id| id.parse::<i64>().is_ok_and(|n| n.to_string() == id))
                || !values[5..].iter().all(|v| {
                    v.as_deref()
                        .and_then(|s| s.strip_prefix(r"\x"))
                        .is_some_and(|hex| {
                            hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                })
            {
                return Err(INVALID.into());
            }
        }
        if self.table.0 == "transfer_references" {
            let code = values[0].as_deref().ok_or(INVALID)?;
            let original = values[1].as_deref().ok_or(INVALID)?;
            let source = values[2].as_deref().ok_or(INVALID)?;
            let id = values[3]
                .as_deref()
                .and_then(|value| value.parse::<i64>().ok())
                .ok_or(INVALID)?;
            // Legacy raw text may retain historical formatting; recompute
            // only its canonical key. Never silently restore a forged key.
            if code.is_empty()
                || crate::transfer::key(original) != code
                || !matches!(
                    source,
                    "service_payment"
                        | "service_refund"
                        | "drug_sale"
                        | "drug_refund"
                        | "cls_payment"
                        | "cls_refund"
                        | "ksk_payment"
                        | "ksk_refund"
                )
                || id <= 0
            {
                return Err(INVALID.into());
            }
        }
        self.seen += 1;
        if self.table.1.starts_with('!') || self.table.0 == "schema_migrations" {
            let id = values[0]
                .as_deref()
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or(INVALID)?;
            if self.table.0 == "schema_migrations" && self.seen != id {
                return Err(INVALID.into());
            }
            self.max_id = self.max_id.max(id);
        }
        Ok(Some(values))
    }

    fn finish(self) -> Result<Option<(String, i64, bool)>> {
        if self.seen != self.count {
            return Err(INVALID.into());
        }
        let Some(seq) = self.table.sequence() else {
            return Ok(None);
        };
        let Mark::Sequence { name, last, called } = read(self.input)? else {
            return Err(INVALID.into());
        };
        if name != seq || last < 1 || last < self.max_id || (!called && last == self.max_id) {
            return Err(INVALID.into());
        }
        Ok(Some((seq, last, called)))
    }
}

/// Same bounded structural pass for a standalone verify and before restore.
/// SQL casts, checks and relational constraints also run inside the target tx.
pub(super) fn validate(input: &mut dyn BufRead) -> Result<()> {
    header(input)?;
    for &table in TABLES {
        let mut rows = Rows::open(input, table)?;
        while rows.next()?.is_some() {}
        rows.finish()?;
    }
    end(input)
}

async fn check_ultrasound_settings(tx: &Transaction<'_>) -> Result<()> {
    let present: bool = tx
        .query_one(
            "SELECT EXISTS(SELECT FROM v2.ultrasound_settings WHERE id=1)",
            &[],
        )
        .await
        .map_err(|_| DB)?
        .get(0);
    if !present {
        return Err("Thiếu cấu hình tự duyệt siêu âm. Hủy sao lưu/khôi phục.".into());
    }
    Ok(())
}

/// A missing tail (including a zero balance) must fail verification, not
/// appear as an apparently reconciled zero after restore.
pub(crate) async fn check_controlled_stock(tx: &Transaction<'_>) -> Result<()> {
    let corrupt: bool = tx
        .query_one(
            "SELECT EXISTS (
            SELECT FROM v2.controlled_policies p JOIN v2.drugs d ON d.code=p.drug_code
            LEFT JOIN v2.controlled_identity_events prior_event
              ON prior_event.drug_code=p.drug_code AND prior_event.policy_version=p.version-1
            WHERE p.catalog_revision>d.revision
               OR p.reconfirmed<>(prior_event.policy_version IS NOT NULL)
         ) OR EXISTS (
            SELECT FROM (SELECT DISTINCT ON(drug_code) * FROM v2.controlled_policies
                         ORDER BY drug_code,version DESC) p
            LEFT JOIN v2.controlled_identity_events e
              ON e.drug_code=p.drug_code AND e.policy_version=p.version
            WHERE e.policy_version IS NULL AND
                  NOT v2.controlled_same_identity(p.identity_snapshot,v2.controlled_identity(p.drug_code))
         ) OR EXISTS (
            SELECT FROM v2.stock_lots l
            JOIN v2.controlled_policies p ON p.drug_code=l.drug_code AND p.version=1
            CROSS JOIN LATERAL (SELECT id,balance FROM v2.stock_entries
                WHERE lot_id=l.id ORDER BY id DESC LIMIT 1) e
            LEFT JOIN LATERAL (SELECT COALESCE(entry_id,opening_entry_id) AS source_id
                FROM v2.controlled_ledger WHERE lot_id=l.id ORDER BY id DESC LIMIT 1) k ON true
            WHERE k.source_id IS DISTINCT FROM e.id OR e.balance IS DISTINCT FROM
                (SELECT sum(delta) FROM v2.controlled_ledger WHERE lot_id=l.id)
         )",
            &[],
        )
        .await
        .map_err(|_| DB)?
        .get(0);
    if corrupt {
        return Err("Sổ thuốc kiểm soát lệch tồn kho. Hủy sao lưu/khôi phục.".into());
    }
    Ok(())
}

/// Image bytes and their metadata are in the same snapshot / restore transaction.
/// A missing blob or a byte/hash mismatch invalidates the whole backup.
async fn check_imaging(tx: &Transaction<'_>) -> Result<()> {
    let corrupt: bool = tx.query_one(
        "SELECT EXISTS(SELECT FROM v2.imaging_images i LEFT JOIN v2.imaging_blobs b ON b.image_id=i.id
             WHERE encode(sha256(b.bytes),'hex') IS DISTINCT FROM i.sha256)
         OR EXISTS(SELECT FROM v2.ecg_files e JOIN v2.imaging_cases c USING(order_id)
             JOIN v2.imaging_services s USING(import_id,service_code)
             WHERE s.modality<>'ecg' OR encode(sha256(decode(e.data_base64,'base64')),'hex')<>e.sha256)
         OR EXISTS(SELECT FROM v2.imaging_approvals a WHERE a.snapshot->'images'
             IS DISTINCT FROM coalesce((SELECT jsonb_agg(jsonb_build_object(
                   'id',i.id,'mime',i.mime,'width',i.width,'height',i.height,'sha256',i.sha256) ORDER BY ri.position)
                FROM v2.imaging_report_images ri JOIN v2.imaging_images i ON i.id=ri.image_id
                WHERE ri.version_id=a.version_id),'[]'::jsonb))",
        &[],
    ).await.map_err(|_|DB)?.get(0);
    if corrupt {
        return Err("Bản CĐHA thiếu ảnh hoặc SHA-256 không hợp lệ. Hủy sao lưu/khôi phục.".into());
    }
    Ok(())
}

pub(super) async fn dump(tx: &Transaction<'_>, out: &mut dyn Write) -> Result<()> {
    tx.batch_execute(SETTINGS).await.map_err(|_| DB)?;
    // Block table rewrites/TRUNCATE from the start, not normal application writes.
    tx.batch_execute(&format!("LOCK TABLE {} IN ACCESS SHARE MODE", table_list()))
        .await
        .map_err(|_| LAYOUT)?;
    check_schema(tx).await?;
    check_ultrasound_settings(tx).await?;
    crate::integrity::verify_integrity(tx).await?;
    check_imaging(tx).await?;
    write_mark(out, &HEADER)?;
    for &table in TABLES {
        let count = if table.0 == "sessions" {
            0
        } else {
            table.count(tx).await?
        };
        write_mark(
            out,
            &Mark::Table {
                name: table.0.into(),
                shape: table.1.into(),
                count,
            },
        )?;
        if count > 0 {
            let portal = tx.bind(&table.select(), &[]).await.map_err(|_| DB)?;
            let mut seen = 0_i64;
            loop {
                let batch = tx.query_portal(&portal, 1).await.map_err(|_| DB)?;
                let Some(row) = batch.first() else { break };
                let line = row
                    .get::<_, Option<&str>>(0)
                    .ok_or("Một bản ghi vượt giới hạn sao lưu 8 MiB.")?;
                out.write_all(line.as_bytes()).map_err(|_| IO)?;
                out.write_all(b"\n").map_err(|_| IO)?;
                seen += 1;
            }
            if seen != count {
                return Err(INVALID.into());
            }
        }
        if let Some(name) = table.sequence() {
            let sql = format!("SELECT last_value,is_called FROM v2.{name}");
            let row = tx.query_one(&sql, &[]).await.map_err(|_| DB)?;
            write_mark(
                out,
                &Mark::Sequence {
                    name,
                    last: row.get(0),
                    called: row.get(1),
                },
            )?;
        }
    }
    write_mark(out, &Mark::End)
}

/// Caller owns the exclusive fence and transaction. Recreate from embedded
/// migrations, never execute archived SQL, and never disable append-only/FK
/// enforcement. All setval calls concern the newly created sequences only.
pub(super) async fn load(tx: &Transaction<'_>, input: &mut dyn BufRead) -> Result<()> {
    header(input)?;
    tx.batch_execute(SETTINGS).await.map_err(|_| DB)?;
    for step in crate::STEPS {
        tx.batch_execute(step).await.map_err(|_| DB)?;
    }
    // The archive is authoritative for seeded roles and per-document settings.
    // schema_migrations itself is populated from the contiguous frame below.
    tx.batch_execute("DELETE FROM v2.roles; DELETE FROM v2.print_paper_defaults; DELETE FROM v2.ultrasound_settings")
        .await
        .map_err(|_| DB)?;
    for &table in TABLES {
        // A historical opening is a snapshot at classification, NOT today's
        // balance. Flush catalog checks before replaying the saved policies
        // and sticky events. Never regenerate openings or replace historical
        // snapshots with today's identity. Keep policy ordering guards active.
        if table.0 == "controlled_policies" {
            tx.batch_execute(
                "SET CONSTRAINTS v2.check_controlled_ingredient IMMEDIATE;
                 ALTER TABLE v2.controlled_policies DISABLE TRIGGER open_controlled_lots,
                    DISABLE TRIGGER bind_controlled_policy",
            )
            .await
            .map_err(|_| DB)?;
        }
        let mut rows = Rows::open(input, table)?;
        let stmt = tx.prepare(&table.insert()).await.map_err(|_| DB)?;
        while let Some(values) = rows.next()? {
            if tx.execute(&stmt, &[&values]).await.map_err(|_| DB)? != 1 {
                return Err(INVALID.into());
            }
        }
        if table.count(tx).await? != rows.count {
            return Err(INVALID.into());
        }
        if table.0 == "controlled_policies" {
            tx.batch_execute(
                "ALTER TABLE v2.controlled_policies ENABLE TRIGGER open_controlled_lots,
                    ENABLE TRIGGER bind_controlled_policy",
            )
            .await
            .map_err(|_| DB)?;
        }
        if let Some((name, last, called)) = rows.finish()? {
            let sql = format!("SELECT setval('v2.{name}'::regclass,$1,$2)");
            tx.query_one(&sql, &[&last, &called])
                .await
                .map_err(|_| DB)?;
        }
    }
    end(input)?;
    tx.batch_execute("SET CONSTRAINTS ALL IMMEDIATE")
        .await
        .map_err(|_| DB)?;
    check_schema(tx).await?;
    check_ultrasound_settings(tx).await?;
    check_imaging(tx).await?;
    // Only the authenticated K10 path may replace the source proof. Both
    // replay and rebind are inside the fenced transaction, before COMMIT.
    crate::integrity::rebind_restored(tx).await?;
    crate::integrity::verify_integrity(tx).await?;
    crate::roles::provision(tx).await?;
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/fixtures/ecg_pdf.rs"]
mod synthetic;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        let mut bytes = vec![];
        write_mark(&mut bytes, &HEADER).unwrap();
        for &table in TABLES {
            let count = match table.0 {
                "schema_migrations" => i64::from(crate::LATEST),
                "users" | "legacy_binding" => 1,
                _ => 0,
            };
            write_mark(
                &mut bytes,
                &Mark::Table {
                    name: table.0.to_owned(),
                    shape: table.1.to_owned(),
                    count,
                },
            )
            .unwrap();
            if table.0 == "schema_migrations" {
                for version in 1..=crate::LATEST {
                    writeln!(bytes, r#"["{version}"]"#).unwrap();
                }
            } else if table.0 == "legacy_binding" {
                writeln!(
                    bytes,
                    r#"["true","v2_store_test","1","2","777","\\x{}","\\x{}"]"#,
                    "ab".repeat(32),
                    "cd".repeat(32)
                )
                .unwrap();
            } else if table.0 == "users" {
                writeln!(
                    bytes,
                    r#"["7","fake","Giả lập","synthetic","false","0",null]"#
                )
                .unwrap();
            }
            if let Some(name) = table.sequence() {
                write_mark(
                    &mut bytes,
                    &Mark::Sequence {
                        name,
                        last: if table.0 == "users" { 8 } else { 1 },
                        called: false,
                    },
                )
                .unwrap();
            }
        }
        write_mark(&mut bytes, &Mark::End).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn structure_rejects_incompatible_fields_versions_sessions_and_sequences() {
        let archive = sample();
        validate(&mut archive.as_bytes()).unwrap();
        for (original, replacement) in [
            ("version:int4", "version:text"),
            (r#"tag:bytea","count":1"#, r#"tag:bytea","count":0"#),
            (r#"["true","v2_store_test""#, r#"["false","v2_store_test""#),
            (r#""777""#, r#""invalid""#),
            (" system_identifier:int8", ""),
            (r#"\\xabab"#, r#"\\xab"#),
            (r#"["1"]"#, r#"["2"]"#),
            (r#""name":"patients""#, r#""name":"unmanaged""#),
            (r#""last":8"#, r#""last":7"#),
            ("users_id_seq", "audit_log_id_seq"),
            (r#""0",null]"#, r#""0"]"#),
            (
                r#"idle_until:timestamptz","count":0"#,
                r#"idle_until:timestamptz","count":1"#,
            ),
        ] {
            let bad = archive.replacen(original, replacement, 1);
            assert_ne!(archive, bad);
            assert!(validate(&mut bad.as_bytes()).is_err(), "{original}");
        }
    }

    #[tokio::test]
    async fn kn2_restore_rejects_a_structurally_valid_but_forged_binding() {
        let url = std::env::var("V2_STORE_TEST_URL").unwrap();
        let mut db = crate::connect(&url).await.unwrap();
        db.query_one(
            "SELECT FROM pg_database WHERE datname=current_database() AND datname='v2_store_test'",
            &[],
        )
        .await
        .unwrap();
        db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        crate::apply(&mut db, &crate::STEPS[..29]).await.unwrap();
        // A synthetic historical K24 event exists *before* migration 030.
        // It must not disappear (or be replaced with today's catalog) in K10.
        db.batch_execute(
            "INSERT INTO v2.users(username,display_name,password_hash)
                VALUES('kn2_gia','Người GIẢ','$argon2id$fixture');
             INSERT INTO v2.drugs(code,name,name_key,strength,ingredient_count,ingredients_verified)
                VALUES('FAKE','Thuốc GIẢ','thuoc gia','GIẢ',1,true);
             INSERT INTO v2.drug_ingredients(drug_code,position,name,name_key)
                VALUES('FAKE',1,'Chất GIẢ','chat gia');
             INSERT INTO v2.controlled_policies(drug_code,version,group_code,reason,actor_id)
                VALUES('FAKE',1,'restricted','Phân loại GIẢ',1);
             INSERT INTO v2.controlled_identity_events
                (drug_code,policy_version,observed_revision,observed_identity,reason)
                SELECT drug_code,version,catalog_revision,identity_snapshot,'legacy_binding'
                FROM v2.controlled_policies;",
        )
        .await
        .unwrap();
        crate::migrate(&mut db).await.unwrap();
        let tx = db.transaction().await.unwrap();
        let mut bytes = Vec::new();
        dump(&tx, &mut bytes).await.unwrap();
        let binding = tx
            .query_one(
                "SELECT encode(tag,'hex'),system_identifier FROM v2.legacy_binding",
                &[],
            )
            .await
            .unwrap();
        let tag: String = binding.get(0);
        let system_id: i64 = binding.get(1);
        tx.commit().await.unwrap();
        let archive = String::from_utf8(bytes).unwrap();
        for altered in [
            archive.replacen(&tag, &"0".repeat(64), 1),
            archive.replacen(&system_id.to_string(), &(system_id ^ 1).to_string(), 1),
            archive.replacen("Phân loại GIẢ", "Đã thay GIẢ", 1),
        ] {
            assert!(archive != altered);
            validate(&mut altered.as_bytes()).unwrap();
            let tx = db.transaction().await.unwrap();
            drop_schema(&tx).await.unwrap();
            assert!(load(&tx, &mut altered.as_bytes()).await.is_err());
            tx.rollback().await.unwrap();
        }
        let tx = db.transaction().await.unwrap();
        crate::integrity::verify_integrity(&tx).await.unwrap();
        assert!(
            tx.query_one(
                "SELECT FROM v2.legacy_binding WHERE encode(tag,'hex')=$1",
                &[&tag]
            )
            .await
            .is_ok()
        );
        drop_schema(&tx).await.unwrap();
        load(&tx, &mut archive.as_bytes()).await.unwrap();
        tx.query_one(
            "SELECT FROM v2.controlled_identity_events WHERE reason='legacy_binding'
             AND drug_code='FAKE' AND v2.controlled_issue_status(drug_code,1)='CONTROLLED_RECONFIRM'",
            &[],
        ).await.unwrap();
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn k20_restore_rejects_missing_or_modified_image_inside_envelope() {
        // Exercises the authenticated, decoded archive *inside* the restore
        // transaction. The external encryption/hash gates have their own tests.
        let url = std::env::var("V2_STORE_TEST_URL").unwrap();
        let mut db = crate::connect(&url).await.unwrap();
        assert_eq!(
            db.query_one("SELECT current_database()::text", &[])
                .await
                .unwrap()
                .get::<_, &str>(0),
            "v2_store_test"
        );
        db.query_one("SELECT pg_advisory_lock(20261212,4)", &[])
            .await
            .unwrap();
        db.batch_execute("DROP SCHEMA IF EXISTS v2 CASCADE")
            .await
            .unwrap();
        crate::migrate(&mut db).await.unwrap();
        crate::auth::bootstrap(
            &mut db,
            "phuc_hoi_gia",
            "mat-khau-gia-k20-khong-su-dung".into(),
        )
        .await
        .unwrap();
        db.batch_execute(r#"
            INSERT INTO v2.patients(full_name,search_name) VALUES ('Người GIẢ','nguoi gia');
            INSERT INTO v2.visits(patient_id,status,queue_number,doctor_id) VALUES(1,'in_progress',1,1);
            INSERT INTO v2.catalog_versions(kind,source_doc,effective_from,imported_by,row_count,sha256)
               VALUES('clinical_index','Tệp GIẢ','2020-01-01',1,1,repeat('b',64));
            INSERT INTO v2.standard_catalog(kind,code,name,search_key,active,import_id)
               VALUES('clinical_index','9900020','Dịch vụ GIẢ','dich vu gia',true,1);
            INSERT INTO v2.price_books(version,created_by) VALUES(1,1);
            INSERT INTO v2.service_prices(version,code,name,price)
               VALUES(1,'CLS_9900020','Dịch vụ GIẢ',100);
            INSERT INTO v2.cls_orders(visit_id,code,name,price_version,price_key,total,actor_id)
               VALUES(1,'9900020','Chỉ định GIẢ',1,'CLS_9900020',100,1);
            INSERT INTO v2.cls_performed(order_id,actor_id) VALUES(1,1);
            INSERT INTO v2.imaging_imports(source_doc,effective_from,imported_by,row_count,sha256)
               VALUES('Mẫu GIẢ','2020-01-01',1,1,repeat('c',64));
            INSERT INTO v2.imaging_services(import_id,service_code,modality) VALUES(1,'9900020','ecg');
            INSERT INTO v2.imaging_cases VALUES(1,1,'9900020');
            INSERT INTO v2.imaging_images(id,order_id,position,mime,width,height,sha256,uploaded_by)
                VALUES(repeat('d',32),1,1,'image/png',1,1,encode(sha256(decode('89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082','hex')),'hex'),1);
            INSERT INTO v2.imaging_blobs VALUES(repeat('d',32),decode('89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082','hex'));
        "#).await.unwrap();
        let pdf = synthetic::blank_pdf(20, 5 * 1024 * 1024);
        db.execute(
            "INSERT INTO v2.ecg_files(id,order_id,position,file_name,byte_size,pages,sha256,uploaded_by,data_base64)
            SELECT repeat('b',32),1,1,'dien-tim-GIA.pdf',octet_length($1::bytea),20,
               encode(sha256($1),'hex'),1,replace(encode($1,'base64'),chr(10),'')", &[&pdf]).await.unwrap();
        let mut bytes = Vec::new();
        let tx = db.transaction().await.unwrap();
        dump(&tx, &mut bytes).await.unwrap();
        tx.commit().await.unwrap();
        let good = String::from_utf8(bytes).unwrap();
        let corrupt=good.replacen("89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082","00504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082",1);
        assert_ne!(good, corrupt);
        let mut missing = Vec::new();
        let mut lines = good.lines();
        let mut found = false;
        while let Some(line) = lines.next() {
            if line.contains(r#""name":"imaging_blobs""#) {
                found = true;
                missing.push(line.replace(r#""count":1"#, r#""count":0"#));
                assert!(lines.next().unwrap().contains("89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c6310f6ac0400014800d6a6fca5a90000000049454e44ae426082"));
            } else {
                missing.push(line.to_owned());
            }
        }
        assert!(found);
        let missing = missing.join("\n") + "\n";
        db.batch_execute("DROP SCHEMA v2 CASCADE").await.unwrap();
        let bad_pdf = good.replacen("JVBERi0xLj", "AVBERi0xLj", 1);
        assert_ne!(good, bad_pdf);
        for bad in [corrupt, missing, bad_pdf] {
            validate(&mut bad.as_bytes()).unwrap();
            let tx = db.transaction().await.unwrap();
            assert!(
                load(&tx, &mut bad.as_bytes())
                    .await
                    .unwrap_err()
                    .contains("SHA-256")
            );
            tx.rollback().await.unwrap();
            assert!(
                db.query_one("SELECT to_regnamespace('v2') IS NULL", &[])
                    .await
                    .unwrap()
                    .get::<_, bool>(0)
            );
        }
        let tx = db.transaction().await.unwrap();
        load(&tx, &mut good.as_bytes()).await.unwrap();
        assert!(
            tx.query_one("SELECT count(*)=1 FROM v2.imaging_blobs", &[])
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        let restored = tx
            .query_one("SELECT decode(data_base64,'base64') FROM v2.ecg_files", &[])
            .await
            .unwrap();
        assert_eq!(restored.get::<_, &[u8]>(0), pdf);
        tx.rollback().await.unwrap();
    }

    #[test]
    fn bounded_reader_rejects_truncation_junk_and_overlong_records() {
        let archive = sample();
        assert!(validate(&mut archive.trim_end().as_bytes()).is_err());
        assert!(validate(&mut format!("{archive}\n").as_bytes()).is_err());
        let mut excessive = std::io::BufReader::new(std::io::repeat(b' ')).take(MAX_LINE + 2);
        assert!(validate(&mut excessive).is_err());
        assert_eq!(excessive.limit(), 1);
    }
}

//! The K21 packet is assembled inside the authorized transaction, never from
//! client-supplied clinical or financial data. Official revisions are pinned.
use super::{Error, Permission, Result, Session, visits::VisitAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod appointment;
mod extra;
mod ksk;
mod paper_defaults;
pub use paper_defaults::PaperDefaultsPatch;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Exam,
    Prescription,
    Lab,
    Imaging,
    ServiceReceipt,
    DrugReceipt,
    ClsOrder,
    ClsReceipt,
    Refund,
    ServiceRefund,
    DrugRefund,
    Settlement,
    Appointment,
    KskReceipt,
    KskForm03,
}
impl Kind {
    fn code(self) -> &'static str {
        match self {
            Self::Exam => "exam",
            Self::Prescription => "prescription",
            Self::Lab => "lab",
            Self::Imaging => "imaging",
            Self::ServiceReceipt => "service_receipt",
            Self::DrugReceipt => "drug_receipt",
            Self::ClsOrder => "cls_order",
            Self::ClsReceipt => "cls_receipt",
            Self::Refund => "refund",
            Self::ServiceRefund => "service_refund",
            Self::DrugRefund => "drug_refund",
            Self::Settlement => "settlement",
            Self::Appointment => "appointment",
            Self::KskReceipt => "ksk_receipt",
            Self::KskForm03 => "ksk_form03",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Exam => "PHIẾU KHÁM",
            Self::Prescription => "ĐƠN THUỐC",
            Self::Lab => "PHIẾU KẾT QUẢ XÉT NGHIỆM",
            Self::Imaging => "PHIẾU KẾT QUẢ CHẨN ĐOÁN HÌNH ẢNH",
            Self::ServiceReceipt => "BIÊN LAI DỊCH VỤ",
            Self::DrugReceipt => "BIÊN LAI BÁN THUỐC",
            Self::ClsOrder => "PHIẾU CHỈ ĐỊNH CẬN LÂM SÀNG",
            Self::ClsReceipt => "BIÊN LAI CẬN LÂM SÀNG",
            Self::Refund | Self::ServiceRefund | Self::DrugRefund => "PHIẾU HOÀN",
            Self::Settlement => "BẢNG QUYẾT TOÁN",
            Self::Appointment => "GIẤY HẸN",
            Self::KskReceipt => "CHỨNG TỪ THANH TOÁN KHÁM ĐOÀN",
            Self::KskForm03 => "MẪU 03 · KHÁM SỨC KHỎE ĐOÀN",
        }
    }
    fn is_clinical(self) -> bool {
        matches!(
            self,
            Self::Exam
                | Self::Prescription
                | Self::ClsOrder
                | Self::Lab
                | Self::Imaging
                | Self::KskForm03
        )
    }
    fn permission(self) -> Permission {
        match self {
            Self::Exam | Self::Prescription => Permission::Examine,
            Self::Lab => Permission::LabEntry,
            Self::Imaging => Permission::ImagingEntry,
            Self::ServiceReceipt | Self::DrugReceipt | Self::ClsReceipt => Permission::Reception,
            Self::ClsOrder => Permission::Examine,
            Self::Appointment => Permission::ManageAppointments,
            Self::KskReceipt => Permission::GroupFinance,
            Self::KskForm03 => Permission::GroupAdmin,
            Self::Refund | Self::ServiceRefund | Self::DrugRefund | Self::Settlement => {
                Permission::BillManage
            }
        }
    }
}

#[derive(Clone, Copy, Serialize)]
pub enum Paper {
    A4,
    A5,
    F4,
}
impl Paper {
    pub fn code(self) -> &'static str {
        match self {
            Self::A4 => "A4",
            Self::A5 => "A5",
            Self::F4 => "F4",
        }
    }

    pub fn size_mm(self) -> (f32, f32) {
        match self {
            Self::A4 => (210.0, 297.0),
            Self::A5 => (148.0, 210.0),
            Self::F4 => (210.0, 330.0),
        }
    }

    fn checked(raw: &str) -> Result<Self> {
        match raw {
            "A4" => Ok(Self::A4),
            "A5" => Ok(Self::A5),
            "F4" => Ok(Self::F4),
            _ => Err(Error::Field("paper")),
        }
    }
}

// Omitted means default; a present value must be a paper code, not null.
fn explicit_paper<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub kind: Kind,
    pub id: i64,
    #[serde(default, deserialize_with = "explicit_paper")]
    pub paper: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issue {
    pub kind: Kind,
    pub id: i64,
    #[serde(default, deserialize_with = "explicit_paper")]
    pub paper: Option<String>,
    pub expected_count: i64,
    pub preview_version: String,
    pub reprint: bool,
}
#[derive(Serialize, Deserialize)]
pub struct Document {
    pub title: String,
    pub lines: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub visit_cancelled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub self_approved: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub appointment_cancelled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub provisional_ksk: bool,
}
pub struct Packet {
    pub paper: Paper,
    pub document: Document,
    pub count: i64,
    pub preview_version: String,
    pub printed_at: Option<String>,
    pub appointment_preview_day: Option<String>,
}
pub struct Form03Output<T> {
    pub set_code: String,
    pub rendered: T,
}
struct Source {
    visit: Option<i64>,
    revision: String,
    lines: Vec<String>,
    receipt: Option<Value>,
    state: Option<String>,
    self_approved: bool,
    signers: Vec<i64>,
}
impl Source {
    fn new(visit: i64, revision: String) -> Self {
        Self {
            visit: Some(visit),
            ..Self::without_visit(revision)
        }
    }

    fn without_visit(revision: String) -> Self {
        Self {
            visit: None,
            revision,
            lines: vec![],
            receipt: None,
            state: None,
            self_approved: false,
            signers: vec![],
        }
    }
}
fn not_ready() -> Error {
    Error::Print("PRINT_NOT_READY")
}
fn number(v: &Value) -> Result<i64> {
    v.as_i64().ok_or(Error::Unavailable)
}
fn value(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
fn show(v: &Value) -> String {
    value(v).unwrap_or_else(|| "—".into())
}
fn pairs(out: &mut Vec<String>, obj: &Value, labels: &[(&str, &str)]) {
    for (key, label) in labels {
        if let Some(v) = value(&obj[*key]) {
            out.push(format!("{label}: {v}"));
        }
    }
}
fn array(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn patient(out: &mut Vec<String>, p: &Value) {
    pairs(
        out,
        p,
        &[
            ("full_name", "Bệnh nhân"),
            ("code", "Mã bệnh nhân"),
            ("birth_date", "Ngày sinh"),
            ("service_date", "Ngày khám"),
            ("patient_name", "Bệnh nhân"),
            ("patient_code", "Mã bệnh nhân"),
        ],
    );
}
fn vi_flag(v: &Value) -> &str {
    match v.as_str() {
        Some("normal") => "Bình thường",
        Some("low") => "Thấp",
        Some("high") => "Cao",
        Some("critical" | "critical_high" | "critical_low") => "NGUY KỊCH",
        _ => "Chưa có khoảng tham chiếu",
    }
}
fn receipt_state(v: &Value) -> Result<&'static str> {
    match v.as_str() {
        Some("paid") => Ok("Đã thu"),
        Some("cancelled") => Ok("Đã hủy"),
        Some("refunded" | "returned") => Ok("Đã hoàn"),
        Some("partial_return") => Ok("Đã hoàn một phần"),
        _ => Err(not_ready()),
    }
}
fn format_receipt(s: &mut Source, r: Value, drug: bool) -> Result<()> {
    let receipt = if drug { "sale_id" } else { "receipt_id" };
    s.lines
        .push(format!("Số biên lai: {}", number(&r[receipt])?));
    patient(&mut s.lines, &r);
    for item in array(&r[if drug { "lines" } else { "items" }]) {
        if drug {
            s.lines.push(format!(
                "{} · {} đơn vị · Đơn giá {} đồng",
                show(&item["name"]),
                show(&item["quantity"]),
                show(&item["price"])
            ));
            for lot in array(&item["lots"]) {
                s.lines.push(format!(
                    "  Lô {} · Hạn {} · SL {}",
                    show(&lot["lot_number"]),
                    show(&lot["expires_on"]),
                    show(&lot["quantity"])
                ));
            }
        } else {
            s.lines.push(format!(
                "{} · {} đồng",
                show(&item["name"]),
                show(&item["price"])
            ));
        }
    }
    pairs(
        &mut s.lines,
        &r,
        &[
            ("gross", "Tổng trước giảm (đồng)"),
            ("discount", "Giảm giá (đồng)"),
            (if drug { "total" } else { "paid" }, "Tổng đã thu (đồng)"),
            ("transaction_code", "Mã chuyển khoản"),
            ("collector", "Người thu"),
            ("seller", "Người bán"),
            ("paid_at", "Thời điểm thu"),
        ],
    );
    s.lines.push(format!(
        "Phương thức: {}",
        match r["method"].as_str() {
            Some("cash") => "Tiền mặt",
            Some("transfer") => "Chuyển khoản",
            _ => "—",
        }
    ));
    s.state = Some(format!(
        "Trạng thái: {} · Đã hoàn: {} đồng",
        receipt_state(&r["status"])?,
        show(&r[if drug { "refunded" } else { "refund" }])
    ));
    s.receipt = Some(r);
    Ok(())
}

impl Session<'_> {
    async fn clinical_print_source(&self, kind: Kind, id: i64, cancelled: bool) -> Result<Source> {
        if matches!(kind, Kind::Exam | Kind::Prescription) {
            let rx = matches!(kind, Kind::Prescription);
            // The outer transaction holds the visit lock already. Don't
            // upgrade it here (source FKs can take KEY SHARE).
            let v = self
                .tx
                .query_one("SELECT * FROM v2.visits WHERE id=$1", &[&id])
                .await?;
            self.authorize_visit(
                if rx {
                    VisitAction::RxRead
                } else {
                    VisitAction::ReadExam
                },
                Some(&v),
            )?;
            if !cancelled && v.get::<_, &str>("status") != "completed" {
                return Err(not_ready());
            }
            let exam = self.tx.query_opt(
                "SELECT revision,doctor_id,content,to_char(recorded_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI')
                 FROM v2.exam_snapshots WHERE visit_id=$1 ORDER BY revision DESC LIMIT 1", &[&id])
                .await?.ok_or_else(not_ready)?;
            let data: Value = exam.get(2);
            let revision: i64 = exam.get(0);
            let mut s = Source::new(id, revision.to_string());
            s.signers.push(exam.get(1));
            patient(&mut s.lines, &data["patient"]);
            let admin = &data["patient"]["administrative"];
            pairs(
                &mut s.lines,
                admin,
                &[
                    ("sex", "Giới tính"),
                    ("address_detail", "Địa chỉ"),
                    ("commune", "Xã/phường"),
                    ("province", "Tỉnh/thành"),
                ],
            );
            s.lines.push(format!(
                "Lượt khám: {id} · Phiếu khám phiên bản {revision} · {}",
                exam.get::<_, &str>(3)
            ));
            if rx {
                let ord = self.read_prescription_for_locked_visit(id).await?;
                if ord["items"].as_array().is_none_or(Vec::is_empty) {
                    return Err(not_ready());
                }
                s.revision = format!("{revision}/{}", number(&ord["version"])?);
                for (i, line) in array(&ord["items"]).enumerate() {
                    s.lines.push(format!(
                        "{}. {} · {} · SL {}",
                        i + 1,
                        show(&line["name"]),
                        show(&line["strength"]),
                        show(&line["quantity"])
                    ));
                    pairs(
                        &mut s.lines,
                        line,
                        &[("drug_code", "Mã thuốc"), ("dosage", "Liều dùng")],
                    );
                    let ingredients: Vec<_> =
                        array(&line["ingredients"]).filter_map(value).collect();
                    if !ingredients.is_empty() {
                        s.lines
                            .push(format!("Hoạt chất: {}", ingredients.join(", ")));
                    }
                }
            } else {
                pairs(
                    &mut s.lines,
                    &data["content"],
                    &[
                        ("reason", "Lý do đến khám"),
                        ("clinical", "Khám lâm sàng"),
                        ("pulse", "Mạch"),
                        ("systolic", "Huyết áp tâm thu"),
                        ("diastolic", "Huyết áp tâm trương"),
                        ("temperature_c", "Nhiệt độ (°C)"),
                        ("weight_kg", "Cân nặng (kg)"),
                        ("height_cm", "Chiều cao (cm)"),
                        ("spo2", "SpO₂ (%)"),
                    ],
                );
                for (i, line) in array(&data["diagnoses"]).enumerate() {
                    s.lines.push(format!(
                        "Chẩn đoán {}: {} · {}",
                        if i == 0 { "chính" } else { "kèm theo" },
                        show(&line["code"]),
                        show(&line["name"])
                    ));
                }
                pairs(
                    &mut s.lines,
                    &data["content"],
                    &[("conclusion", "Kết luận")],
                );
            }
            return Ok(s);
        }
        let head = self.tx.query_opt(
            "SELECT o.visit_id,jsonb_build_object('code',p.code,'full_name',p.full_name,'birth_date',p.birth_date),
             o.name,o.code FROM v2.cls_orders o JOIN v2.cls_performed f ON f.order_id=o.id
             JOIN v2.visits v ON v.id=o.visit_id JOIN v2.patients p ON p.id=v.patient_id
             WHERE o.id=$1
               AND NOT EXISTS (SELECT FROM v2.cls_adjustment_requests r
                 JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id AND d.decision='approve'
                 WHERE r.order_id=o.id AND r.kind='cancel')
             FOR UPDATE OF o", &[&id])
            .await?.ok_or_else(not_ready)?;
        let mut s = Source::new(head.get(0), String::new());
        if matches!(kind, Kind::Imaging) {
            let row = self.tx.query_opt(
                "SELECT r.id,a.approved_by,a.snapshot,to_char(a.approved_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI')
                 FROM v2.imaging_reports r JOIN v2.imaging_approvals a ON a.version_id=r.id
                 WHERE r.order_id=$1 ORDER BY r.id DESC LIMIT 1", &[&id])
                .await?.ok_or_else(not_ready)?;
            let snap: Value = row.get(2);
            s.self_approved = snap["self_approved"] == true;
            s.revision = row.get::<_, i64>(0).to_string();
            s.signers.push(row.get(1));
            patient(&mut s.lines, &snap["patient"]);
            pairs(
                &mut s.lines,
                &snap["order"],
                &[("service_code", "Mã dịch vụ"), ("service_name", "Dịch vụ")],
            );
            s.lines.push(format!(
                "Chỉ định {id} · Bản {} · Duyệt {}",
                s.revision,
                row.get::<_, &str>(3)
            ));
            for section in array(&snap["template"]["sections"]) {
                if let (Some(k), Some(label)) = (section["key"].as_str(), section["label"].as_str())
                {
                    s.lines
                        .push(format!("{label}: {}", show(&snap["fields"][k])));
                }
            }
        } else {
            let rows = self.tx.query(
                "SELECT DISTINCT ON(r.code) r.id,r.code,r.name,r.value,r.unit,r.flag,r.reference,a.approved_by,
                 to_char(a.approved_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI')
                 FROM v2.lab_result_versions r JOIN v2.lab_result_approvals a ON a.version_id=r.id
                 WHERE r.order_id=$1 ORDER BY r.code,r.id DESC", &[&id]).await?;
            if rows.is_empty() {
                return Err(not_ready());
            }
            patient(&mut s.lines, &head.get::<_, Value>(1));
            s.lines.push(format!(
                "Chỉ định {id} · {} · {}",
                head.get::<_, &str>(3),
                head.get::<_, &str>(2)
            ));
            let mut ids = Vec::new();
            for r in rows {
                ids.push(r.get::<_, i64>(0));
                let signer: i64 = r.get(7);
                s.signers.push(signer);
                s.lines.push(format!(
                    "{} [{}]: {} {} · {}",
                    r.get::<_, &str>(2),
                    r.get::<_, &str>(1),
                    r.get::<_, &str>(3),
                    r.get::<_, &str>(4),
                    vi_flag(&json!(r.get::<_, &str>(5)))
                ));
                if let Some(reference) = r.get::<_, Option<Value>>(6) {
                    pairs(
                        &mut s.lines,
                        &reference,
                        &[
                            ("low", "Cận dưới"),
                            ("high", "Cận trên"),
                            ("critical_low", "Ngưỡng nguy kịch dưới"),
                            ("critical_high", "Ngưỡng nguy kịch trên"),
                        ],
                    );
                }
                s.lines.push(format!(
                    "Duyệt {} · Người duyệt #{}",
                    r.get::<_, &str>(8),
                    signer
                ));
            }
            s.revision = hex::encode(Sha256::digest(
                serde_json::to_vec(&ids).map_err(|_| Error::Unavailable)?,
            ));
        }
        Ok(s)
    }

    async fn print_source(&self, target: &Target, cancelled: bool) -> Result<Source> {
        let id = target.id;
        if id < 1 {
            return Err(Error::Field("id"));
        }
        match target.kind {
            Kind::ServiceReceipt => {
                let r = self.service_receipt_for_print(id, cancelled).await?;
                let mut s = Source::new(id, number(&r["receipt_id"])?.to_string());
                format_receipt(&mut s, r, false)?;
                Ok(s)
            }
            Kind::DrugReceipt => {
                let r = self.lock_sale_for_document_print(id).await?;
                let mut s = Source::new(number(&r["visit_id"])?, id.to_string());
                format_receipt(&mut s, r, true)?;
                Ok(s)
            }
            Kind::Exam | Kind::Prescription | Kind::Lab | Kind::Imaging => {
                self.clinical_print_source(target.kind, id, cancelled).await
            }
            Kind::KskForm03 => {
                // The admitted member-to-visit FK is immutable in K25. This
                // source is pinned once, independent of later profile edits.
                let visit = self.ksk_form03_visit(id).await?;
                Ok(Source::new(visit, format!("k26-v1/{visit}")))
            }
            _ => self.extra_print_source(target.kind, id, cancelled).await,
        }
    }

    async fn print_document(&self, kind: Kind, src: &Source) -> Result<Document> {
        let mut lines = vec![];
        if let Some(row) = self.tx.query_opt(
            "SELECT jsonb_build_object('name',name,'address',address,'phone',phone,'license_number',license_number)
             FROM v2.clinic_profile ORDER BY version DESC LIMIT 1", &[]).await? {
            pairs(&mut lines, &row.get(0), &[("name","Phòng khám"),("address","Địa chỉ phòng khám"),
                ("phone","Điện thoại"),("license_number","Giấy phép hoạt động")]);
        } else if matches!(kind, Kind::Appointment) {
            lines.push("Cơ sở khám bệnh · Chưa cấu hình hồ sơ cơ sở".into());
        } else {
            lines.push("Phòng khám Minh Đức · Chưa cấu hình hồ sơ cơ sở".into());
        }
        lines.push(String::new());
        lines.extend(src.lines.iter().cloned());
        if !src.signers.is_empty() {
            let rows = self.tx.query("SELECT jsonb_build_object('print_name',coalesce(p.print_name,u.display_name),
                'professional_title',p.professional_title,'license_number',p.license_number,'id',u.id)
                FROM v2.users u LEFT JOIN LATERAL(SELECT print_name,professional_title,license_number
                    FROM v2.practitioner_profiles p WHERE p.user_id=u.id ORDER BY version DESC LIMIT 1) p ON true
                WHERE u.id=ANY($1) ORDER BY u.id", &[&src.signers]).await?;
            for row in rows {
                let person: Value = row.get(0);
                lines.push(String::new());
                pairs(
                    &mut lines,
                    &person,
                    &[
                        ("id", "Mã người hành nghề"),
                        ("print_name", "Họ tên người hành nghề"),
                        ("professional_title", "Chức danh"),
                        ("license_number", "Số CCHH"),
                    ],
                );
            }
        }
        Ok(Document {
            title: kind.title().into(),
            lines,
            visit_cancelled: false,
            self_approved: src.self_approved,
            appointment_cancelled: false,
            provisional_ksk: false,
        })
    }

    pub async fn document_print<T>(
        &self,
        target: Target,
        issue: Option<Issue>,
        validate_form03_text: fn(&Document) -> Result<()>,
        render_form03: impl FnOnce(&Document, Paper, &str, i64, Option<&str>) -> Result<T>,
    ) -> Result<(Packet, Option<Form03Output<T>>)> {
        if !(matches!(target.kind, Kind::Lab | Kind::Imaging)
            && Permission::Reception.allows(&self.user.roles))
        {
            self.require(target.kind.permission())?;
        }
        if target.id < 1 {
            return Err(Error::Field("id"));
        }
        let paper = self
            .resolve_print_paper(target.kind, target.paper.as_deref())
            .await?;
        // Financial writers acquire the ledger fence before any visit/source
        // lock. Only look up an immutable FK to resolve the visit; do not
        // evaluate source state until AFTER acquiring the visit row lock.
        if matches!(
            target.kind,
            Kind::ServiceReceipt
                | Kind::DrugReceipt
                | Kind::ClsReceipt
                | Kind::Refund
                | Kind::ServiceRefund
                | Kind::DrugRefund
                | Kind::Settlement
                | Kind::KskReceipt
        ) {
            self.enter_ledger().await?;
        }
        let id = target.id;
        // An appointment may be linked to a prior visit, but its lifecycle is
        // independent. Lock its own row as the serialization point before
        // reading status, revision or print count; never lock that prior visit.
        let (direct_source, visit, cancelled, appointment_cancelled) =
            if matches!(target.kind, Kind::Appointment) {
                let (src, cancelled) = self.appointment_print_source(id).await?;
                let visit = src.visit;
                (Some(src), visit, false, cancelled)
            } else if matches!(target.kind, Kind::KskReceipt) {
                (Some(self.ksk_print_source(id).await?), None, false, false)
            } else {
                let visit = match target.kind {
                    Kind::Exam | Kind::Prescription | Kind::ServiceReceipt => Some(id),
                    Kind::KskForm03 => Some(self.ksk_form03_visit(id).await?),
                    Kind::Lab | Kind::Imaging => Some(
                        self.tx
                            .query_opt("SELECT visit_id FROM v2.cls_orders WHERE id=$1", &[&id])
                            .await?
                            .ok_or_else(not_ready)?
                            .get(0),
                    ),
                    Kind::DrugReceipt => Some(
                        self.tx
                            .query_opt("SELECT visit_id FROM v2.drug_sales WHERE id=$1", &[&id])
                            .await?
                            .ok_or(Error::MissingRecord)?
                            .get(0),
                    ),
                    _ => self.extra_print_visit(target.kind, id).await?,
                };
                let cancelled = if let Some(visit) = visit {
                    self.tx
                        .query_opt(
                            "SELECT status FROM v2.visits WHERE id=$1 FOR NO KEY UPDATE",
                            &[&visit],
                        )
                        .await?
                        .ok_or(Error::MissingRecord)?
                        .get::<_, &str>(0)
                        == "cancelled"
                } else {
                    self.settlement_has_cancelled_visits(id).await?
                };
                (None, visit, cancelled, false)
            };
        let code = target.kind.code();
        // A cancelled visit never authorizes a first clinical print. Pin the
        // last already-issued official revision, not a newer unseen revision.
        let previous = if cancelled && target.kind.is_clinical() {
            Some(
                self.tx
                    .query_opt(
                        "SELECT revision FROM v2.document_prints
                 WHERE kind=$1 AND document_id=$2 ORDER BY print_number DESC LIMIT 1",
                        &[&code, &id],
                    )
                    .await?
                    .ok_or_else(not_ready)?,
            )
        } else {
            None
        };
        let mut src = match direct_source {
            Some(src) => src,
            None => self.print_source(&target, cancelled).await?,
        };
        if src.visit != visit {
            return Err(not_ready());
        }
        if let Some(row) = &previous {
            src.revision = row.get(0);
        }
        let prior: i64 = if let Some(r) = &src.receipt {
            number(&r["print_count"])?
        } else {
            self.tx
                .query_one(
                    "SELECT coalesce(max(print_number),0) FROM v2.document_prints
                WHERE kind=$1 AND document_id=$2",
                    &[&code, &id],
                )
                .await?
                .get(0)
        };
        if cancelled
            && src
                .receipt
                .as_ref()
                .is_some_and(|r| r["status"] == "cancelled")
        {
            return Err(not_ready());
        }
        if prior == 0 && src.receipt.as_ref().is_some_and(|r| r["status"] != "paid") {
            return Err(not_ready());
        }
        let frozen = self
            .tx
            .query_opt(
                "SELECT snapshot FROM v2.document_prints
            WHERE kind=$1 AND document_id=$2 AND revision=$3 ORDER BY print_number LIMIT 1",
                &[&code, &id, &src.revision],
            )
            .await?;
        let mut document = match frozen {
            Some(row) => serde_json::from_value(row.get(0)).map_err(|_| Error::Unavailable)?,
            None if matches!(target.kind, Kind::KskForm03) => {
                self.ksk_form03_document(id, src.visit.ok_or_else(not_ready)?)
                    .await?
            }
            None => self.print_document(target.kind, &src).await?,
        };
        if document.provisional_ksk != matches!(target.kind, Kind::KskForm03) {
            // Never render a partial/mismatched snapshot without its warning.
            return Err(not_ready());
        }
        // The content stays frozen, but the cancellation label reflects the
        // latest locked visit state and is recorded in this new issue only.
        document.visit_cancelled = cancelled;
        document.appointment_cancelled = appointment_cancelled;
        let mut canonical = serde_json::to_value(&document).map_err(|_| Error::Unavailable)?;
        if canonical.to_string().len() > 512 * 1024 {
            return Err(Error::Print("PRINT_TOO_LONG"));
        }
        if let Some(state) = &src.state {
            document.lines.push(state.clone());
        }
        // Both source data and frozen snapshots use this gate. Check before
        // inserting the print record: sequence values would survive rollback.
        if document.provisional_ksk {
            validate_form03_text(&document)?;
        }
        let fingerprint_for = |doc: &Document| -> Result<String> {
            Ok(hex::encode(Sha256::digest(
                serde_json::to_vec(&json!([
                    self.user.id,
                    code,
                    id,
                    src.revision,
                    paper.code(),
                    prior,
                    doc
                ]))
                .map_err(|_| Error::Unavailable)?,
            )))
        };
        let fingerprint = fingerprint_for(&document)?;
        let issue_count = if let Some(req) = issue {
            // A financial document can be issued if cancellation alone won
            // the race since preview. Never accept other stale source/paper/
            // count changes; the new PDF always carries the server label.
            let same_version = req.preview_version == fingerprint
                || if cancelled && !target.kind.is_clinical() {
                    document.visit_cancelled = false;
                    let old_version = fingerprint_for(&document);
                    document.visit_cancelled = true;
                    req.preview_version == old_version?
                } else {
                    false
                };
            if req.expected_count != prior || req.reprint != (prior > 0) || !same_version {
                return Err(Error::Print("PRINT_CHANGED"));
            }
            Some(prior.checked_add(1).ok_or(Error::Unavailable)?)
        } else {
            None
        };
        // An issue and its PDF must use exactly the same timestamp. Preview
        // renders too, but never reserves a print number or writes metadata.
        let mut form03_at: Option<time::OffsetDateTime> = None;
        let form03 = if document.provisional_ksk {
            let local_at: Option<String> = if issue_count.is_some() {
                let row = self.tx.query_one(
                    "SELECT at,to_char(at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS')
                     FROM (SELECT v2.clinic_now() AS at) AS t", &[]
                ).await?;
                form03_at = Some(row.get(0));
                Some(row.get(1))
            } else {
                None
            };
            let set_code = ksk::form03_set_code()?;
            // Render the full verified set BEFORE reserving any SQL identity.
            // Only the successful bytes are subsequently returned to the API.
            let rendered = render_form03(
                &document,
                paper,
                &set_code,
                issue_count.unwrap_or(prior),
                local_at.as_deref(),
            )?;
            if issue_count.is_some() {
                canonical["form03_set_code"] = json!(set_code);
            }
            Some(Form03Output { set_code, rendered })
        } else {
            None
        };
        let (count, printed_at) = if let Some(n) = issue_count {
            match target.kind {
                Kind::ServiceReceipt => self.advance_service_print(id, cancelled).await?,
                Kind::DrugReceipt => {
                    self.advance_drug_print(src.receipt.as_ref().ok_or(Error::Unavailable)?)
                        .await?
                }
                _ => (),
            }
            let row = self.tx.query_one(
                "INSERT INTO v2.document_prints(kind,document_id,visit_id,revision,print_number,actor_id,snapshot,paper,printed_at)
                 VALUES($1,$2,$3,$4,$5,$6,$7,$8,coalesce($9::timestamptz,v2.clinic_now()))
                 RETURNING id,to_char(printed_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS')",
                &[&code,&id,&src.visit,&src.revision,&n,&self.user.id,&canonical,&paper.code(),&form03_at]).await?;
            let action = if n == 1 {
                "print.issue"
            } else {
                "print.reissue"
            };
            self.tx
                .execute(
                    "INSERT INTO v2.audit_log(actor_id,action,visit_id,document_print_id)
                VALUES($1,$2,$3,$4)",
                    &[&self.user.id, &action, &src.visit, &row.get::<_, i64>(0)],
                )
                .await?;
            (n, Some(row.get::<_, String>(1)))
        } else {
            (prior, None)
        };
        let appointment_preview_day = if matches!(target.kind, Kind::Appointment)
            && printed_at.is_none()
        {
            Some(
                self.tx
                    .query_one(
                        "SELECT to_char(v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY')",
                        &[],
                    )
                    .await?
                    .get(0),
            )
        } else {
            None
        };
        Ok((
            Packet {
                paper,
                document,
                count,
                preview_version: fingerprint,
                printed_at,
                appointment_preview_day,
            },
            form03,
        ))
    }
}

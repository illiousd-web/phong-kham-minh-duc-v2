//! Fixed A4 internal receipts over the immutable K25 posting ledger.
use super::*;

impl Session<'_> {
    pub(super) async fn ksk_print_source(&self, id: i64) -> Result<Source> {
        self.require(Permission::GroupFinance)?;
        let batch: i64 = self
            .tx
            .query_opt("SELECT batch_id FROM v2.ksk_postings WHERE id=$1", &[&id])
            .await?
            .ok_or_else(not_ready)?
            .get(0);
        // The ledger fence is taken in document_print; payment and reversal
        // also acquire that fence and this same batch lock, in that order.
        self.tx
            .query_opt(
                "SELECT id FROM v2.ksk_batches WHERE id=$1 FOR NO KEY UPDATE",
                &[&batch],
            )
            .await?
            .ok_or_else(not_ready)?;
        let row = self.tx.query_opt(
            "SELECT jsonb_build_object('kind',kind,'company',company_name,'contract',contract_number,
            'batch',batch_name,'original',original_id,'amount',amount,'method',method,
            'transaction',transaction_code,'note',note,'actor',actor_name,'due',due,
            'paid_before',paid_before,'paid_after',paid_after,
            'at',to_char(created_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS'))
            FROM v2.ksk_postings WHERE id=$1 AND batch_id=$2",
            &[&id, &batch],
        ).await?.ok_or_else(not_ready)?;
        let data: Value = row.get(0);
        let mut source = Source::without_visit(id.to_string());
        let kind = data["kind"].as_str().ok_or_else(not_ready)?;
        let label = match kind {
            "pay" => "BIÊN NHẬN THU TIỀN",
            "refund" => "PHIẾU HOÀN TIỀN",
            "cancel" => "PHIẾU HỦY KHOẢN THU",
            _ => return Err(not_ready()),
        };
        source.lines.push(format!("{label} · Số chứng từ KSK-{id}"));
        pairs(
            &mut source.lines,
            &data,
            &[
                ("company", "Doanh nghiệp"),
                ("contract", "Hợp đồng"),
                ("batch", "Đợt khám"),
                ("original", "ID chứng từ thu gốc"),
                ("at", "Thời điểm ghi sổ"),
                ("actor", "Người thực hiện"),
            ],
        );
        let method = match data["method"].as_str() {
            Some("cash") => "Tiền mặt",
            Some("transfer") => "Chuyển khoản",
            _ => "—",
        };
        source.lines.push(format!("Phương thức: {method}"));
        pairs(
            &mut source.lines,
            &data,
            &[("transaction", "Mã giao dịch"), ("note", "Ghi chú / lý do")],
        );
        for (field, label) in [
            ("amount", "Số tiền chứng từ"),
            ("due", "Tổng phải thu lúc ghi sổ"),
            ("paid_before", "Đã thu trước lần ghi sổ"),
            ("paid_after", "Đã thu sau lần ghi sổ"),
        ] {
            source
                .lines
                .push(format!("{label}: {} đồng", number(&data[field])?));
        }
        if kind == "pay" {
            let state = self
                .tx
                .query_one(
                    "SELECT coalesce(sum(amount),0)::bigint, coalesce(bool_or(kind='cancel'),false)
                 FROM v2.ksk_postings WHERE original_id=$1 AND batch_id=$2",
                    &[&id, &batch],
                )
                .await?;
            let returned: i64 = state.get(0);
            source.state = Some(if state.get::<_, bool>(1) {
                "Trạng thái hiện tại: KHOẢN THU ĐÃ HỦY".into()
            } else if returned > 0 {
                format!("Trạng thái hiện tại: ĐÃ HOÀN {returned} đồng")
            } else {
                "Trạng thái hiện tại: ĐÃ THU".into()
            });
        }
        Ok(source)
    }
}

// Each rendered set gets a fresh opaque code, with no patient data embedded.
pub(super) fn form03_set_code() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(hex::encode_upper(bytes))
}

// Project only the names required on the temporary administrative sheet.
// A legacy free-text name with an apparent personal number is not a source
// of identification data. Refuse the sheet; do not log or echo the value.
fn form_name(name: &str) -> Result<&str> {
    if name.chars().filter(|c| c.is_numeric()).count() >= 12 || name.chars().any(char::is_control) {
        return Err(Error::Print("KSK_FORM03_SOURCE"));
    }
    Ok(name)
}

impl Session<'_> {
    pub(super) async fn ksk_form03_visit(&self, member: i64) -> Result<i64> {
        self.tx
            .query_opt(
                "SELECT visit_id FROM v2.ksk_members WHERE id=$1 AND visit_id IS NOT NULL",
                &[&member],
            )
            .await?
            .map(|r| r.get(0))
            .ok_or_else(not_ready)
    }

    pub(super) async fn ksk_form03_document(&self, member: i64, visit: i64) -> Result<Document> {
        self.require(Permission::GroupAdmin)?;
        // BB-S1: only this member and its locked, admitted visit. Read no
        // patient profile, contacts, member code, clinical notes or prices.
        let r = self
            .tx
            .query_opt(
                "SELECT m.full_name,to_char(m.birth_date,'DD/MM/YYYY'),
                extract(year FROM age(v.service_date::timestamp,m.birth_date::timestamp))::integer,
                to_char(v.service_date,'DD/MM/YYYY'),co.name,
                (SELECT name FROM v2.clinic_profile ORDER BY version DESC LIMIT 1)
             FROM v2.ksk_members m
             JOIN v2.visits v ON (v.id,v.patient_id)=(m.visit_id,m.patient_id)
             JOIN v2.ksk_batches b ON b.id=m.batch_id
             JOIN v2.ksk_contracts c ON c.id=b.contract_id
             JOIN v2.ksk_companies co ON co.id=c.company_id
             WHERE m.id=$1 AND m.visit_id=$2 AND m.admitted_at IS NOT NULL
             FOR SHARE OF co",
                &[&member, &visit],
            )
            .await?
            .ok_or_else(not_ready)?;
        let age = r
            .get::<_, Option<i32>>(2)
            .filter(|years| *years >= 18)
            .ok_or(Error::Print("KSK_FORM03_AGE"))?;
        let name = form_name(r.get(0))?;
        let company = form_name(r.get(4))?;
        let clinic = form_name(r.get::<_, Option<&str>>(5).unwrap_or("Chưa cấu hình cơ sở"))?;
        Ok(Document {
            title: Kind::KskForm03.title().into(),
            lines: vec![
                format!("Cơ sở khám: {clinic}"),
                format!("Đơn vị tổ chức: {company}"),
                format!("Họ và tên: {name}"),
                format!(
                    "Ngày sinh: {}     ·     Tuổi: {age}     ·     Ngày tiếp nhận: {}",
                    r.get::<_, &str>(1),
                    r.get::<_, &str>(3)
                ),
            ],
            visit_cancelled: false,
            self_approved: false,
            appointment_cancelled: false,
            provisional_ksk: true,
        })
    }
}

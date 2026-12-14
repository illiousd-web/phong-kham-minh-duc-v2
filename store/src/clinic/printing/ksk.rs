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

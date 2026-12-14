//! K21 projections over existing K13/K15/K16/K18 records. No new posting,
//! mutable price lookup or synthesized financial event is involved.
use super::*;

impl Session<'_> {
    // Only resolve immutable foreign keys here. document_print takes the visit
    // lock and rechecks the returned source's visit before issuing anything.
    pub(super) async fn extra_print_visit(&self, kind: Kind, id: i64) -> Result<Option<i64>> {
        let sql = match kind {
            Kind::ClsOrder | Kind::ClsReceipt => "SELECT visit_id FROM v2.cls_orders WHERE id=$1",
            Kind::Refund => {
                "SELECT o.visit_id FROM v2.cls_adjustment_requests r
                JOIN v2.cls_orders o ON o.id=r.order_id WHERE r.id=$1"
            }
            Kind::ServiceRefund => "SELECT visit_id FROM v2.bills WHERE id=$1",
            Kind::DrugRefund => {
                "SELECT s.visit_id FROM v2.drug_refunds r
                JOIN v2.drug_sales s ON s.id=r.sale_id WHERE r.id=$1"
            }
            Kind::Settlement => return Ok(None),
            _ => return Err(Error::Invalid),
        };
        Ok(Some(
            self.tx
                .query_opt(sql, &[&id])
                .await?
                .ok_or_else(not_ready)?
                .get(0),
        ))
    }

    pub(super) async fn extra_print_source(
        &self,
        kind: Kind,
        id: i64,
        cancelled: bool,
    ) -> Result<Source> {
        match kind {
            Kind::ClsOrder | Kind::ClsReceipt | Kind::Refund => {
                // Same serialization point as K18 collection, performance and
                // approval. Reread decisions in a fresh statement after waiting.
                let sql = if matches!(kind, Kind::Refund) {
                    "SELECT o.id,o.visit_id FROM v2.cls_orders o
                     JOIN v2.cls_adjustment_requests r ON r.order_id=o.id
                     WHERE r.id=$1 AND r.kind='refund' FOR UPDATE OF o"
                } else {
                    "SELECT id,visit_id FROM v2.cls_orders WHERE id=$1 FOR UPDATE"
                };
                let locked = self
                    .tx
                    .query_opt(sql, &[&id])
                    .await?
                    .ok_or_else(not_ready)?;
                let order = locked.get(0);
                let visit = locked.get(1);
                if matches!(kind, Kind::ClsOrder) {
                    // K18 orders are posted at creation (no draft state).
                    // document_print already holds the visit lock. Do not
                    // upgrade it after locking the order (FK KEY SHARE).
                    let current = self
                        .tx
                        .query_one(
                            "SELECT doctor_id,status FROM v2.visits WHERE id=$1",
                            &[&visit],
                        )
                        .await?;
                    self.authorize_visit(
                        if cancelled {
                            VisitAction::ReprintCancelledClsOrder
                        } else {
                            VisitAction::ClsRead
                        },
                        Some(&current),
                    )?;
                }
                self.cls_print(kind, id, order, visit).await
            }
            Kind::ServiceRefund => self.service_refund_print(id).await,
            Kind::DrugRefund => self.drug_refund_print(id).await,
            Kind::Settlement => self.settlement_print(id).await,
            _ => Err(Error::Invalid),
        }
    }

    async fn cls_print(&self, kind: Kind, id: i64, order: i64, visit: i64) -> Result<Source> {
        let row = self.tx.query_opt(
            "SELECT o.actor_id,jsonb_build_object('code',p.code,'full_name',p.full_name,
                'birth_date',p.birth_date,'service_date',v.service_date,
                'service_code',o.code,'service_name',o.name,'total',o.total,
                'ordered_at',to_char(o.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI'))
             FROM v2.cls_orders o JOIN v2.visits v ON v.id=o.visit_id
             JOIN v2.patients p ON p.id=v.patient_id
             WHERE o.id=$1 AND NOT EXISTS (
                SELECT FROM v2.cls_adjustment_requests r JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
                WHERE r.order_id=o.id AND r.kind='cancel' AND d.decision='approve')",
            &[&order]).await?.ok_or_else(not_ready)?;
        let data: Value = row.get(1);
        let mut s = Source::new(visit, id.to_string());
        patient(&mut s.lines, &data);
        s.lines
            .push(format!("Lượt khám #{visit} · Chỉ định #{order}"));
        s.lines.push(format!(
            "{} · {}",
            show(&data["service_code"]),
            show(&data["service_name"])
        ));
        pairs(&mut s.lines, &data, &[("ordered_at", "Thời điểm chỉ định")]);
        if matches!(kind, Kind::ClsOrder) {
            s.lines.push(format!(
                "Giá tại thời điểm chỉ định: {} đồng",
                number(&data["total"])?
            ));
            s.signers.push(row.get(0));
        } else if matches!(kind, Kind::ClsReceipt) {
            let payment: Value = self.tx.query_opt(
                "SELECT jsonb_build_object('id',x.id,'paid',x.amount,'method',x.method,
                    'transaction_code',x.transaction_code,'collector',u.display_name,
                    'paid_at',to_char(x.paid_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS'),
                    'refunded',(SELECT r.before_amount-r.after_amount FROM v2.cls_adjustment_requests r
                      JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
                      WHERE r.order_id=x.order_id AND r.kind='refund' AND d.decision='approve'))
                 FROM v2.cls_payments x JOIN v2.users u ON u.id=x.actor_id WHERE x.order_id=$1",
                &[&order]).await?.ok_or_else(not_ready)?.get(0);
            s.revision = number(&payment["id"])?.to_string();
            let gross = number(&data["total"])?;
            let paid = number(&payment["paid"])?;
            if paid > gross {
                return Err(not_ready());
            }
            s.lines.push(format!("Số biên lai CLS: {}", s.revision));
            s.lines.push(format!(
                "Giá chỉ định: {gross} đồng · Giảm: {} đồng",
                gross - paid
            ));
            s.lines.push(format!("Đã thu: {paid} đồng"));
            payment_details(&mut s.lines, &payment)?;
            pairs(
                &mut s.lines,
                &payment,
                &[("collector", "Người thu"), ("paid_at", "Thời điểm thu")],
            );
            // Keep the immutable payment separate from a later approved return.
            s.state = Some(match payment["refunded"].as_i64() {
                Some(amount) => format!("Đã hoàn: {amount} đồng"),
                None => "Trạng thái: Đã thu".into(),
            });
        } else {
            let refund: Value = self.tx.query_opt(
                "SELECT jsonb_build_object('amount',r.before_amount-r.after_amount,
                   'method',r.method,'transaction_code',r.transaction_code,'reason',r.reason,
                   'actor',u.display_name,'receipt_id',x.id,
                   'at',to_char(d.decided_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS'))
                 FROM v2.cls_adjustment_requests r JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
                 JOIN v2.cls_payments x ON x.order_id=r.order_id AND x.amount=r.before_amount
                 JOIN v2.users u ON u.id=d.decider_id
                 WHERE r.id=$1 AND r.order_id=$2 AND r.kind='refund' AND d.decision='approve'",
                &[&id,&order]).await?.ok_or_else(not_ready)?.get(0);
            refund_details(&mut s, "cận lâm sàng", id, &refund)?;
        }
        Ok(s)
    }

    async fn service_refund_print(&self, bill: i64) -> Result<Source> {
        // One terminal adjustment per visit. A void or discount is not a refund.
        let row = self.tx.query_opt(
            "SELECT b.visit_id,jsonb_build_object('patient_code',b.patient_code,'patient_name',b.patient_name,
                'amount',a.amount_before-a.amount_after,'method',a.method,'transaction_code',a.transaction_code,
                'reason',a.reason,'actor',u.display_name,'receipt_id',b.id,
                'at',to_char(a.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS'))
             FROM v2.bills b JOIN v2.payments p ON p.bill_id=b.id
             JOIN v2.bill_adjustments a ON a.bill_id=b.id AND a.amount_before=p.amount
             JOIN v2.users u ON u.id=a.actor_id WHERE b.id=$1 AND a.kind='refund' FOR UPDATE OF a",
            &[&bill]).await?.ok_or_else(not_ready)?;
        let visit = row.get(0);
        let refund: Value = row.get(1);
        let mut s = Source::new(visit, bill.to_string());
        patient(&mut s.lines, &refund);
        s.lines.push(format!("Lượt khám #{visit}"));
        refund_details(&mut s, "dịch vụ", bill, &refund)?;
        Ok(s)
    }

    async fn drug_refund_print(&self, id: i64) -> Result<Source> {
        // K15 serializes cancellation and returns on the sale, not the request.
        self.tx
            .query_opt(
                "SELECT s.id FROM v2.drug_refunds f JOIN v2.drug_sales s ON s.id=f.sale_id
            WHERE f.id=$1 FOR NO KEY UPDATE OF s",
                &[&id],
            )
            .await?
            .ok_or_else(not_ready)?;
        let row = self.tx.query_opt(
            "SELECT s.visit_id,jsonb_build_object('patient_code',s.patient_code,'patient_name',s.patient_name,
                'amount',f.amount,'method',f.method,'transaction_code',f.transaction_code,
                'reason',f.reason,'actor',u.display_name,'receipt_id',s.id,'lines',f.lines,
                'at',to_char(f.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS'))
             FROM v2.drug_refunds f JOIN v2.drug_sales s ON s.id=f.sale_id
             JOIN v2.users u ON u.id=f.actor_id WHERE f.id=$1
             AND NOT EXISTS (SELECT FROM v2.drug_cancellations WHERE sale_id=s.id)
             AND NOT EXISTS (SELECT FROM v2.drug_rejections WHERE request_id=f.request_id)",
             &[&id]).await?.ok_or_else(not_ready)?;
        let visit = row.get(0);
        let refund: Value = row.get(1);
        let mut s = Source::new(visit, id.to_string());
        patient(&mut s.lines, &refund);
        s.lines.push(format!("Lượt khám #{visit}"));
        for item in array(&refund["lines"]) {
            s.lines.push(format!(
                "{} · {} {} · {} đồng",
                show(&item["name"]),
                number(&item["quantity"])?,
                show(&item["unit"]),
                number(&item["amount"])?
            ));
            for lot in array(&item["lots"]) {
                s.lines.push(format!(
                    "Lô {} · Hạn {} · SL {}",
                    show(&lot["lot_number"]),
                    show(&lot["expires_on"]),
                    number(&lot["quantity"])?
                ));
            }
        }
        refund_details(&mut s, "bán thuốc", id, &refund)?;
        Ok(s)
    }

    pub(super) async fn settlement_has_cancelled_visits(&self, id: i64) -> Result<bool> {
        // Settlement has no one visit: use only the IDs pinned by the immutable
        // K16 closure. Lock them in ID order before locking the closing row.
        let linked = self
            .tx
            .query(
                "SELECT v.status FROM v2.visits v
             WHERE v.id IN (
               SELECT (entry->>'visit_id')::bigint FROM v2.settlement_closures c
               CROSS JOIN LATERAL jsonb_array_elements(c.snapshot->'rows') entry
               WHERE c.handover_id=$1
             )
             ORDER BY v.id FOR NO KEY UPDATE OF v",
                &[&id],
            )
            .await?;
        Ok(linked.iter().any(|r| r.get::<_, &str>(0) == "cancelled"))
    }

    async fn settlement_print(&self, id: i64) -> Result<Source> {
        // A closure spans the entire day and has no single patient/visit.
        // Lock the immutable closing row to serialize issue numbers. Never
        // calculate this print from current ledger activity or a handover alone.
        let row = self.tx.query_opt(
            "SELECT c.snapshot,jsonb_build_object('day',c.day,'counted',h.counted_cash,
                'cash_difference',c.cash_difference,'unmatched',c.unmatched,'reason',c.reason,
                'handover_by',h.actor_id,'closed_by',c.actor_id,
                'closed_at',to_char(c.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS'))
             FROM v2.settlement_closures c JOIN v2.settlement_handovers h ON (h.day,h.id)=(c.day,c.handover_id)
             WHERE c.handover_id=$1 FOR UPDATE OF c", &[&id]).await?.ok_or_else(not_ready)?;
        let ledger: Value = row.get(0);
        let record: Value = row.get(1);
        let mut s = Source::without_visit(id.to_string());
        s.lines.push(format!(
            "Ngày quyết toán: {} · Đã chốt · Giờ Việt Nam",
            show(&record["day"])
        ));
        s.lines.push(format!(
            "Bàn giao #{id} · TK #{} · Người chốt: TK #{} · {}",
            show(&record["handover_by"]),
            show(&record["closed_by"]),
            show(&record["closed_at"])
        ));
        let total = number(&ledger["service_revenue"])?
            .checked_add(number(&ledger["drug_revenue"])?)
            .ok_or(Error::SettlementCheck)?;
        s.lines.push(format!("Doanh thu thuần: {total} đồng"));
        pairs(
            &mut s.lines,
            &ledger,
            &[
                ("service_revenue", "Dịch vụ gồm CLS (đồng)"),
                ("drug_revenue", "Bán thuốc (đồng)"),
                ("discount", "Giảm khi thu (đồng)"),
                ("cancel", "Hủy (đồng)"),
                ("refund", "Hoàn (đồng)"),
                ("correction", "Điều chỉnh (đồng)"),
                ("no_charge", "Không thu (đồng)"),
                ("no_charge_count", "Số khoản không thu"),
                ("pending", "Chờ thu đã có giá (đồng)"),
                ("pending_count", "Số khoản chờ thu"),
                ("pending_unpriced_count", "Số lượt chưa có giá"),
                ("cash", "Tiền mặt theo sổ (đồng)"),
                ("transfer", "Chuyển khoản (đồng)"),
            ],
        );
        pairs(
            &mut s.lines,
            &record,
            &[
                ("counted", "Tiền mặt thực đếm (đồng)"),
                ("cash_difference", "Chênh lệch (đồng)"),
                ("unmatched", "Số mã chưa khớp"),
                ("reason", "Lý do"),
            ],
        );
        settlement_detail(&mut s.lines, &ledger)?;
        Ok(s)
    }
}

fn payment_details(lines: &mut Vec<String>, data: &Value) -> Result<()> {
    let method = match data["method"].as_str() {
        Some("cash") => "Tiền mặt",
        Some("transfer") => "Chuyển khoản",
        _ => return Err(not_ready()),
    };
    lines.push(format!("Phương thức: {method}"));
    pairs(lines, data, &[("transaction_code", "Mã chuyển khoản")]);
    Ok(())
}

fn refund_details(s: &mut Source, label: &str, id: i64, data: &Value) -> Result<()> {
    s.lines.push(format!(
        "Hoàn {label} #{id} · Biên lai gốc #{}",
        number(&data["receipt_id"])?
    ));
    s.lines
        .push(format!("Số tiền hoàn: {} đồng", number(&data["amount"])?));
    payment_details(&mut s.lines, data)?;
    pairs(
        &mut s.lines,
        data,
        &[
            ("reason", "Lý do"),
            ("actor", "Người duyệt"),
            ("at", "Thời điểm hoàn"),
        ],
    );
    Ok(())
}

fn settlement_detail(lines: &mut Vec<String>, ledger: &Value) -> Result<()> {
    lines.push("CHI TIẾT CHỨNG TỪ · Đơn vị: đồng".into());
    for row in array(&ledger["rows"]) {
        let source = match row["source"].as_str() {
            Some("service") => "Dịch vụ",
            Some("drug") => "Thuốc",
            Some("cls") => "CLS",
            Some("ksk") => "Khám đoàn",
            _ => return Err(not_ready()),
        };
        let action = match row["kind"].as_str() {
            Some("payment") => "Thu",
            Some("discount") => "Duyệt giảm",
            Some("cancel") => "Hủy",
            Some("refund") => "Hoàn",
            Some("no_charge") => "Không thu",
            Some("pending") => "Chờ thu",
            Some("correction") => "Điều chỉnh",
            _ => return Err(not_ready()),
        };
        let visit = if row["visit_id"].is_null() {
            String::new()
        } else {
            format!(" · Lượt #{}", show(&row["visit_id"]))
        };
        lines.push(format!(
            "{source} #{}{visit} · {action} · {}",
            show(&row["record_id"]),
            value(&row["amount"]).unwrap_or_else(|| "Chưa có giá".into())
        ));
        if !row["method"].is_null() {
            payment_details(lines, row)?;
        }
        pairs(
            lines,
            row,
            &[
                ("event_id", "Mã nghiệp vụ"),
                ("applied_discount", "Giảm khi thu"),
                ("actor_id", "Tài khoản ghi nhận"),
                ("original_day", "Ngày gốc"),
                ("reason", "Lý do"),
            ],
        );
    }
    lines.push("ĐỐI CHIẾU CHUYỂN KHOẢN".into());
    for t in array(&ledger["transfers"]) {
        let state = if t["matched"] == true {
            "Đã khớp"
        } else if t["actor_id"].is_null() {
            "Chưa đối chiếu"
        } else {
            "Chưa khớp"
        };
        let source = match t["source"].as_str() {
            Some("service_payment") => "Thu dịch vụ",
            Some("service_refund") => "Hoàn dịch vụ",
            Some("drug_sale") => "Bán thuốc",
            Some("drug_refund") => "Hoàn thuốc",
            Some("cls_payment") => "Thu CLS",
            Some("cls_refund") => "Hoàn CLS",
            Some("ksk_payment") => "Thu khám đoàn",
            Some("ksk_refund") => "Hoàn khám đoàn",
            _ => return Err(not_ready()),
        };
        lines.push(format!(
            "{} · {source} #{} · {} đồng · {state}{}{}",
            show(&t["transaction_code"]),
            show(&t["record_id"]),
            number(&t["amount"])?,
            if t["cancelled"] == true {
                " · Đã hủy"
            } else {
                ""
            },
            if t["duplicate"] == true {
                " · Trùng mã"
            } else {
                ""
            }
        ));
        pairs(
            lines,
            t,
            &[
                ("actor_id", "Tài khoản đối chiếu"),
                ("matched_at", "Giờ đối chiếu UTC"),
            ],
        );
    }
    lines.push("CHI TIẾT THEO LÔ".into());
    for lot in array(&ledger["lots"]) {
        let action = match lot["kind"].as_str() {
            Some("sale") => "Bán",
            Some("return") => "Trả",
            Some("disposal") => "Hủy thuốc trả",
            Some("cancel") => "Hủy phiếu bán",
            Some("stock_disposal") => "Hủy kho",
            Some("stock_disposal_reversal") => "Đảo hủy kho",
            _ => return Err(not_ready()),
        };
        lines.push(format!(
            "{action} · CT #{} · {} · Lô {} · Hạn {} · {} {}",
            show(&lot["document_id"]),
            show(&lot["name"]),
            show(&lot["lot_number"]),
            show(&lot["expires_on"]),
            number(&lot["quantity"])?,
            show(&lot["unit"])
        ));
    }
    Ok(())
}

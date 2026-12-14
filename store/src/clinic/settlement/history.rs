use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectionQuery {
    source: String,
    record_id: i64,
    after_id: Option<i64>,
}

impl Session<'_> {
    /// A separate view, never spliced into a frozen report. Reconstruct even
    /// pre-KN1 entries from the original amount and immutable signed journal.
    pub async fn settlement_corrections(&self, query: CorrectionQuery) -> Result<Value> {
        self.require(Permission::BillManage)?;
        let after = query.after_id.unwrap_or(0);
        if !matches!(query.source.as_str(), "service" | "drug") || query.record_id <= 0 || after < 0
        {
            return Err(Error::SettlementReference("record_id"));
        }
        self.settlement_read_fence().await?;
        let rows = self.tx.query(
            "WITH history AS (
                SELECT c.*, (coalesce(p.amount,s.total) +
                    sum(c.amount) OVER (ORDER BY c.id ROWS UNBOUNDED PRECEDING))::bigint AS new_amount
                FROM v2.settlement_corrections c
                LEFT JOIN v2.payments p ON c.source='service' AND p.bill_id=c.record_id
                LEFT JOIN v2.drug_sales s ON c.source='drug' AND s.id=c.record_id
                WHERE c.source=$1 AND c.record_id=$2
             )
             SELECT jsonb_build_object('id',id,'original_day',original_day,'day',day,'amount',amount,
                'actor_id',actor_id,'reason',reason,'amount_before',new_amount-amount,'amount_after',new_amount,
                'at',to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'))
             FROM history WHERE id>$3 ORDER BY id LIMIT 101",
            &[&query.source,&query.record_id,&after],
        ).await?;
        let mut entries = Vec::new();
        for row in rows.iter().take(100) {
            entries.push(row.try_get::<_, Value>(0)?);
        }
        Ok(json!({"entries":entries,"more":rows.len()>100}))
    }
}

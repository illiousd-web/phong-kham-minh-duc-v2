use super::*;

fn reason(raw: Option<String>, required: bool) -> Result<Option<String>> {
    let text = clean(raw.as_deref().unwrap_or_default());
    if text.is_empty() && !required {
        return Ok(None);
    }
    if !receipt_text(&text, 500) {
        return Err(Error::SettlementReason);
    }
    Ok(Some(text))
}

impl Session<'_> {
    pub(in crate::clinic) async fn change_settlement(&self, command: Command) -> Result<Value> {
        let (action, permission) = command.policy();
        self.require(permission)?;
        let (raw, version) = command.target();
        let day = parse_day(raw)?;
        // Lock before checking day ownership/closed state. A cashier must
        // not be able to distinguish a closed day of another desk from an
        // unassigned historical day by probing a write route.
        let today = self.settlement_write_fence().await?;
        let current = self
            .snapshot(day, today, matches!(command, Command::Handover(_)))
            .await?;
        self.tx
            .query_one("SELECT v2.settlement_gate($1)", &[&day])
            .await?;
        if current.info["version"] != version {
            return Err(Error::Stale);
        }
        let mut amounts = None;
        let id = match command {
            Command::Assign(a) => self.assign_cashier(&current, day, a).await?,
            Command::Handover(h) => self.submit_handover(&current, day, h.counted_cash).await?,
            Command::Match(m) => self.reconcile(&current, day, m).await?,
            Command::Return(r) => self.review_handover(&current, day, today, r, false).await?,
            Command::Close(r) => self.review_handover(&current, day, today, r, true).await?,
            Command::Correct(c) => {
                if day != today {
                    return Err(Error::SettlementDay);
                }
                let (id, before, after) = self.settlement_correction(day, c).await?;
                amounts = Some((before, after));
                id
            }
        };
        // Each action points at an immutable event in its own journal. For
        // return/close this is the handover PK; never copy bank codes to log.
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,settlement_id,amount_before,amount_after)
                 VALUES ($1,$2,$3,$4,$5)",
                &[
                    &self.user.id,
                    &action,
                    &id,
                    &amounts.map(|a| a.0),
                    &amounts.map(|a| a.1),
                ],
            )
            .await?;
        Ok(json!({"id":id}))
    }

    async fn assign_cashier(&self, current: &Snapshot, day: Date, a: Assignment) -> Result<i64> {
        let previous = current.info["responsible_id"].as_i64();
        if (current.info["status"] != "open" && current.info["status"] != "returned")
            || previous == Some(a.receptionist_id)
        {
            return Err(Error::SettlementState);
        }
        let why = reason(a.reason, true)?;
        // Admin changes take FOR UPDATE. Pin the target before a fresh
        // role/lock check but never wait behind an admin or cashier while
        // holding the exclusive ledger gate. KEY SHARE allows actor sessions.
        self.tx
            .query_opt(
                "SELECT id FROM v2.users WHERE id=$1 FOR KEY SHARE NOWAIT",
                &[&a.receptionist_id],
            )
            .await
            .map_err(|error| {
                if error.code() == Some(&tokio_postgres::error::SqlState::LOCK_NOT_AVAILABLE) {
                    Error::Stale
                } else {
                    Error::from(error)
                }
            })?
            .ok_or(Error::SettlementReference("receptionist_id"))?;
        let row = self
            .tx
            .query_opt(
                "INSERT INTO v2.settlement_assignments(day,receptionist_id,actor_id,reason,previous_receptionist_id)
             SELECT $1,u.id,$3,$4,$5 FROM v2.users u JOIN v2.user_roles r ON r.user_id=u.id
             WHERE u.id=$2 AND u.id<>$3 AND r.role_code='reception' AND NOT u.locked
               AND (u.locked_until IS NULL OR u.locked_until<=clock_timestamp())
             RETURNING id",
                &[&day, &a.receptionist_id, &self.user.id, &why,&previous],
            )
            .await?
            .ok_or(Error::SettlementReference("receptionist_id"))?;
        Ok(row.try_get(0)?)
    }

    async fn submit_handover(&self, current: &Snapshot, day: Date, actual: i64) -> Result<i64> {
        if current.info["status"] != "open" && current.info["status"] != "returned" {
            return Err(Error::SettlementState);
        }
        difference(actual, &current.ledger)?;
        Ok(self
            .tx
            .query_one(
                "INSERT INTO v2.settlement_handovers(day,actor_id,counted_cash,snapshot)
             VALUES ($1,$2,$3,$4) RETURNING id",
                &[&day, &self.user.id, &actual, &current.ledger],
            )
            .await?
            .try_get(0)?)
    }

    async fn reconcile(&self, current: &Snapshot, day: Date, m: Match) -> Result<i64> {
        let mut matches = current.ledger["transfers"]
            .as_array()
            .ok_or(Error::SettlementCheck)?
            .iter()
            .filter(|r| r["code_key"] == m.code_key);
        let row = matches
            .next()
            .ok_or(Error::SettlementReference("code_key"))?;
        if matches.next().is_some() || row["duplicate"] != false {
            return Err(Error::SettlementReference("code_key"));
        }
        if !row["actor_id"].is_null() && row["matched"] == m.matched {
            return Err(Error::SettlementState);
        }
        Ok(self
            .tx
            .query_one(
                "INSERT INTO v2.settlement_matches(day,code_key,matched,actor_id)
             VALUES ($1,$2,$3,$4) RETURNING id",
                &[&day, &m.code_key, &m.matched, &self.user.id],
            )
            .await?
            .try_get(0)?)
    }

    async fn review_handover(
        &self,
        current: &Snapshot,
        day: Date,
        today: Date,
        r: Review,
        close: bool,
    ) -> Result<i64> {
        let info = &current.info;
        if info["status"] != "submitted" || info["handover_id"] != r.handover_id {
            return Err(Error::SettlementState);
        }
        if info["handover_by"] == self.user.id {
            return Err(Error::Forbidden);
        }
        if close {
            if day >= today {
                return Err(Error::SettlementNotEnded);
            }
            if info["stale"] != false {
                return Err(Error::SettlementState);
            }
            let diff = number(&info["cash_difference"])?;
            let unmatched = number(&info["unmatched"])?;
            let why = reason(r.reason, diff != 0 || unmatched != 0)?;
            self.tx
                .execute(
                    "INSERT INTO v2.settlement_closures(day,handover_id,actor_id,cash_difference,
                  unmatched,reason,snapshot) VALUES ($1,$2,$3,$4,$5,$6,$7)",
                    &[
                        &day,
                        &r.handover_id,
                        &self.user.id,
                        &diff,
                        &unmatched,
                        &why,
                        &current.ledger,
                    ],
                )
                .await?;
        } else {
            let why = reason(r.reason, true)?;
            self.tx
                .execute(
                    "INSERT INTO v2.settlement_returns(handover_id,actor_id,reason)
                 VALUES ($1,$2,$3)",
                    &[&r.handover_id, &self.user.id, &why],
                )
                .await?;
        }
        Ok(r.handover_id)
    }

    // Separate non-cash entry, never a second way to refund, issue stock,
    // collect money or change a transfer code. Total reductions on a payment
    // cannot exceed the original receipt. Positive = reverse a prior reduction.
    async fn settlement_correction(&self, today: Date, c: Correction) -> Result<(i64, i64, i64)> {
        let original = parse_day(&c.original_day)?;
        let why = reason(c.reason, true)?;
        if original >= today || !matches!(c.source.as_str(), "service" | "drug") {
            return Err(Error::SettlementReference("record_id"));
        }
        let original_receipt = self
            .tx
            .query_opt(
                "SELECT snapshot FROM v2.settlement_closures WHERE day=$1",
                &[&original],
            )
            .await?
            .ok_or(Error::SettlementReference("record_id"))?;
        let source: Value = original_receipt.try_get(0)?;
        let row = source["rows"]
            .as_array()
            .ok_or(Error::SettlementCheck)?
            .iter()
            .find(|r| {
                r["kind"] == "payment" && r["source"] == c.source && r["record_id"] == c.record_id
            })
            .ok_or(Error::SettlementReference("record_id"))?;
        let paid = number(&row["amount"])?;
        let eligibility=self.tx.query_one(
            "SELECT CASE WHEN $1::text='service' THEN
                 NOT EXISTS (SELECT FROM v2.bill_adjustments WHERE bill_id=$2 AND kind IN ('cancel','refund'))
             ELSE NOT EXISTS (SELECT FROM v2.drug_cancellations WHERE sale_id=$2)
                 AND NOT EXISTS (SELECT FROM v2.drug_return_requests r
                   WHERE sale_id=$2 AND NOT EXISTS (
                     SELECT FROM v2.drug_rejections x WHERE x.request_id=r.id))
             END, coalesce((SELECT sum(amount)::bigint FROM v2.settlement_corrections
                   WHERE source=$1 AND record_id=$2),0)",&[&c.source,&c.record_id]
        ).await?;
        if !eligibility.try_get::<_, bool>(0)? {
            return Err(Error::SettlementReference("record_id"));
        }
        let prior = eligibility.try_get(1)?;
        let net = Money::from_dong(prior)
            .checked_add(Money::from_dong(c.amount))
            .map_err(|_| Error::SettlementAmount("amount"))?
            .dong();
        if paid <= 0 || c.amount == 0 || !(-paid..=0).contains(&net) {
            return Err(Error::SettlementAmount("amount"));
        }
        // The day supplied for preview is only an expectation, never the
        // accounting date. Recheck on this statement at the midnight edge.
        let id=self.tx.query_opt(
            "INSERT INTO v2.settlement_corrections(day,original_day,source,record_id,amount,reason,actor_id)
             SELECT $1,$2,$3,$4,$5,$6,$7
             WHERE $1=(v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date RETURNING id",
            &[&today,&original,&c.source,&c.record_id,&c.amount,&why,&self.user.id]
        ).await?.ok_or(Error::Stale)?.try_get(0)?;
        // Roll back if this entry would make today's aggregate overflow.
        report::report(&self.tx, today).await?;
        let before = paid.checked_add(prior).ok_or(Error::SettlementCheck)?;
        let after = paid.checked_add(net).ok_or(Error::SettlementCheck)?;
        Ok((id, before, after))
    }
}

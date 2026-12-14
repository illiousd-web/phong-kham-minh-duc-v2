-- Exactly one MVCC snapshot per day. Bind a calendar date, never a time
-- interpreted in the workstation or connection time zone. Upper bound is
-- exclusive (even the last microsecond before local midnight belongs here).
WITH period AS (
    SELECT $1::date::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh' AS lo,
           ($1::date+1)::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh' AS hi
),
-- Pending is a closing balance, NOT a flow to sum across days. Both K3 and
-- K4 log queue.complete. The registration day is not the completion day!
-- Use only events known at the cutoff, including carried-over visits.
waiting AS (
    SELECT a.visit_id,a.occurred_at,a.actor_id
    FROM v2.audit_log a JOIN v2.visits v ON v.id=a.visit_id CROSS JOIN period p
    WHERE a.action='queue.complete' AND NOT v.completed_before_k13 AND a.occurred_at<p.hi
      -- Group debts are restricted to K25, not individual pending bills.
      AND NOT EXISTS (SELECT FROM v2.ksk_members m WHERE m.visit_id=a.visit_id)
      AND NOT EXISTS (SELECT FROM v2.payments x WHERE x.visit_id=a.visit_id AND x.paid_at<p.hi)
      AND NOT EXISTS (SELECT FROM v2.bill_adjustments x WHERE x.visit_id=a.visit_id
                       AND x.kind='no_charge' AND x.created_at<p.hi)
),
-- Validate only the K13 documents needed by today's movements and closing
-- balance. A visit may have any number of obsolete selection snapshots.
relevant AS (
    SELECT visit_id FROM waiting
    UNION SELECT visit_id FROM v2.payments,period WHERE paid_at>=lo AND paid_at<hi
    UNION SELECT visit_id FROM v2.bill_adjustments,period WHERE created_at>=lo AND created_at<hi
),
service AS (
    SELECT r.visit_id,b.id AS bill_id,b.actor_id,b.created_at,b.total,
           coalesce(d.amount_after,b.total) AS due,
           (b.id IS NULL OR (b.total=coalesce((SELECT sum(i.price) FROM v2.bill_items i
                          WHERE i.bill_id=b.id),0) AND (b.total>0 OR t.kind='no_charge')))
           AND (d.bill_id IS NULL OR (d.bill_id=b.id AND d.amount_before=b.total))
           AND (x.bill_id IS NULL OR (x.bill_id=b.id AND x.amount=coalesce(d.amount_after,b.total)))
           AND (t.bill_id IS NULL OR (t.bill_id=b.id AND CASE WHEN t.kind='no_charge'
                THEN x.bill_id IS NULL AND t.amount_before=coalesce(d.amount_after,b.total)
                ELSE t.amount_before=x.amount END)) AS valid,
           coalesce(t.kind='cancel',false) AS cancelled,
           (x.paid_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date AS payment_day
    FROM relevant r CROSS JOIN period p
    LEFT JOIN LATERAL (SELECT * FROM v2.bills b WHERE b.visit_id=r.visit_id
                       AND b.created_at<p.hi ORDER BY b.version DESC LIMIT 1) b ON true
    LEFT JOIN v2.bill_adjustments d ON d.visit_id=r.visit_id AND d.kind='discount' AND d.created_at<p.hi
    LEFT JOIN v2.payments x ON x.visit_id=r.visit_id AND x.paid_at<p.hi
    LEFT JOIN v2.bill_adjustments t ON t.visit_id=r.visit_id AND t.kind<>'discount' AND t.created_at<p.hi
),
-- CLS requests and rejections never post. Only an approval known at
-- the cutoff changes a balance, on its decision day (not request day).
cls_approved AS (
    SELECT r.*,d.decided_at,d.decider_id
    FROM v2.cls_adjustment_requests r JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
    CROSS JOIN period p
    WHERE d.decision='approve' AND d.decided_at<p.hi
),
cls_balance AS (
    -- All pre-payment adjustments strictly reduce the due amount (cancel
    -- and no_charge reduce it to zero). Refunds never reopen an order.
    SELECT o.*,coalesce(a.due,o.total) AS due
    FROM v2.cls_orders o CROSS JOIN period p
    LEFT JOIN (SELECT order_id,min(after_amount) AS due FROM cls_approved
               WHERE kind IN ('discount','cancel','no_charge') GROUP BY order_id) a ON a.order_id=o.id
    WHERE o.created_at<p.hi
),
-- One row per event. Keep discount decisions (possibly superseded or never
-- used) separate from the reduction actually applied to each paid receipt.
events(source,record_id,visit_id,kind,amount,method,transaction_code,booked_at,actor_id,
       event_id,reason,original_day,applied_discount,cancelled,valid) AS (
    SELECT 'service',x.bill_id,x.visit_id,'payment',x.amount,x.method,x.transaction_code,
           x.paid_at,x.collector_id,NULL::bigint,NULL::text,NULL::date,
           b.total-b.due,b.cancelled,b.valid
    FROM v2.payments x JOIN service b USING(visit_id) CROSS JOIN period
    WHERE x.paid_at>=lo AND x.paid_at<hi
    UNION ALL
    SELECT 'service',a.bill_id,a.visit_id,a.kind,a.amount_before-a.amount_after,
           a.method,a.transaction_code,a.created_at,a.actor_id,NULL,a.reason,
           CASE WHEN a.kind IN ('cancel','refund') THEN b.payment_day END,NULL,false,b.valid
    FROM v2.bill_adjustments a JOIN service b USING(visit_id) CROSS JOIN period
    WHERE a.created_at>=lo AND a.created_at<hi
    UNION ALL
    SELECT 'service',b.bill_id,w.visit_id,'pending',b.due,NULL,NULL,
           coalesce(b.created_at,w.occurred_at),coalesce(b.actor_id,w.actor_id),
           NULL,NULL,NULL,NULL,false,b.valid
    FROM waiting w JOIN service b USING(visit_id)
    UNION ALL
    SELECT 'cls',o.id,o.visit_id,'pending',o.due,NULL,NULL,
           o.created_at,o.actor_id,NULL,NULL,NULL,NULL,false,o.due BETWEEN 1 AND o.total
    FROM cls_balance o CROSS JOIN period p
    WHERE o.due>0 AND NOT EXISTS (SELECT FROM v2.cls_payments x WHERE x.order_id=o.id AND x.paid_at<p.hi)
    UNION ALL
    SELECT 'cls',o.id,o.visit_id,'payment',x.amount,x.method,x.transaction_code,
           x.paid_at,x.actor_id,x.id,NULL,NULL,o.total-x.amount,false,x.amount=o.due
    FROM v2.cls_payments x JOIN cls_balance o ON o.id=x.order_id CROSS JOIN period p
    WHERE x.paid_at>=p.lo AND x.paid_at<p.hi
    UNION ALL
    SELECT 'cls',o.id,o.visit_id,a.kind,a.before_amount-a.after_amount,a.method,a.transaction_code,
           a.decided_at,a.decider_id,a.id,a.reason,
           CASE WHEN a.kind='refund' THEN (x.paid_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date END,
           NULL,false,a.kind<>'refund' OR x.id IS NOT NULL
    FROM cls_approved a JOIN cls_balance o ON o.id=a.order_id CROSS JOIN period p
    LEFT JOIN v2.cls_payments x ON x.order_id=a.order_id AND x.paid_at<p.hi
    WHERE a.decided_at>=p.lo
    UNION ALL
    SELECT 'drug',s.id,s.visit_id,'payment',s.total,s.method,s.transaction_code,
           s.paid_at,s.actor_id,NULL,NULL,NULL,s.discount,c.sale_id IS NOT NULL,true
    FROM v2.drug_sales s CROSS JOIN period p
    LEFT JOIN v2.drug_cancellations c ON c.sale_id=s.id AND c.created_at<p.hi
    WHERE s.paid_at>=p.lo AND s.paid_at<p.hi
    UNION ALL
    SELECT 'drug',s.id,d.visit_id,'discount',d.amount,NULL,NULL,d.created_at,d.actor_id,
           d.id,d.reason,NULL,NULL,false,true
    FROM v2.drug_discounts d CROSS JOIN period p
    LEFT JOIN v2.drug_sales s ON s.discount_id=d.id AND s.paid_at<p.hi
    WHERE d.created_at>=p.lo AND d.created_at<p.hi
    UNION ALL
    SELECT 'drug',s.id,s.visit_id,'cancel',s.total,NULL,NULL,c.created_at,c.actor_id,
           NULL,c.reason,(s.paid_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date,NULL,false,true
    FROM v2.drug_cancellations c JOIN v2.drug_sales s ON s.id=c.sale_id CROSS JOIN period
    WHERE c.created_at>=lo AND c.created_at<hi
    UNION ALL
    SELECT 'drug',s.id,s.visit_id,'refund',r.amount,r.method,r.transaction_code,
           r.created_at,r.actor_id,r.id,r.reason,(s.paid_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date,NULL,false,true
    FROM v2.drug_refunds r JOIN v2.drug_sales s ON s.id=r.sale_id CROSS JOIN period
    WHERE r.created_at>=lo AND r.created_at<hi
    UNION ALL
    -- Real K25 cash movements are services. The batch's outstanding balance
    -- and company identifiers never enter a receptionist's K16 handover.
    SELECT 'ksk',coalesce(k.original_id,k.id),NULL,
           CASE WHEN k.kind='pay' THEN 'payment' ELSE k.kind END,
           k.amount,k.method,k.transaction_code,k.created_at,k.actor_id,k.id,
           CASE WHEN k.kind<>'pay' THEN k.note END,
           (original.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date,
           CASE WHEN k.kind='pay' THEN 0 END,
           EXISTS (SELECT FROM v2.ksk_postings rev
                   WHERE rev.original_id=k.id AND rev.kind='cancel' AND rev.created_at<p.hi),
           true
    FROM v2.ksk_postings k CROSS JOIN period p
    LEFT JOIN v2.ksk_postings original ON original.id=k.original_id
    WHERE k.created_at>=p.lo AND k.created_at<p.hi
    UNION ALL
    SELECT a.source,a.record_id,coalesce(b.visit_id,s.visit_id),'correction',a.amount,NULL,NULL,
           a.created_at,a.actor_id,a.id,a.reason,a.original_day,NULL,false,
           coalesce(b.visit_id,s.visit_id) IS NOT NULL
    FROM v2.settlement_corrections a
    LEFT JOIN v2.payments b ON a.source='service' AND b.bill_id=a.record_id
    LEFT JOIN v2.drug_sales s ON a.source='drug' AND s.id=a.record_id
    WHERE a.day=$1
),
-- Never multiply the financial events by the number of lots. A cancellation
-- voids a document, NOT its stock issue. Physical disposal acknowledgments
-- are separate from returns and from K14 stock destruction.
movements(kind,sale_id,refund_id,document_id,lot_id,quantity,booked_at) AS (
    SELECT CASE WHEN e.kind='payment' THEN 'sale' ELSE 'cancel' END,
           i.sale_id,NULL::bigint,i.document_id,x.lot_id,-x.delta,e.booked_at
    FROM events e JOIN v2.stock_sale_issues i ON i.sale_id=e.record_id
    JOIN v2.stock_entries x USING(document_id)
    WHERE e.source='drug' AND e.kind IN ('payment','cancel')
    UNION ALL
    SELECT 'return',d.sale_id,d.refund_id,d.document_id,d.lot_id,d.quantity,e.booked_at
    FROM events e JOIN v2.stock_return_disposals d ON d.refund_id=e.event_id
    WHERE e.source='drug' AND e.kind='refund'
    UNION ALL
    SELECT 'disposal',d.sale_id,d.refund_id,d.document_id,d.lot_id,d.quantity,a.created_at
    FROM v2.stock_disposal_acknowledgments a JOIN v2.stock_return_disposals d USING(refund_id)
    CROSS JOIN period WHERE a.created_at>=lo AND a.created_at<hi
    UNION ALL
    SELECT CASE WHEN d.kind='dispose' THEN 'stock_disposal' ELSE 'stock_disposal_reversal' END,
           NULL,NULL,x.document_id,x.lot_id,abs(x.delta),x.created_at
    FROM v2.stock_entries x JOIN v2.stock_documents d ON d.id=x.document_id
    LEFT JOIN v2.stock_entries z ON z.id=x.original_id
    LEFT JOIN v2.stock_documents prior ON prior.id=z.document_id CROSS JOIN period
    WHERE x.created_at>=lo AND x.created_at<hi
      AND (d.kind='dispose' OR (d.kind='reverse' AND prior.kind='dispose'))
),
-- Reconcile the precise K15 namespace (including the refund ID, not the
-- sale ID). Manual checks may be recorded after midnight until day close.
bank AS (
    SELECT e.*,CASE WHEN e.source IN ('cls','ksk') OR (e.source='drug' AND e.kind='refund') THEN e.event_id
                    ELSE e.record_id END AS ref_id,
           CASE WHEN e.source='drug' AND e.kind='payment' THEN 'drug_sale'
                ELSE e.source||'_'||e.kind END AS ref_source
    FROM events e WHERE e.method='transfer'
),
output AS (
    SELECT 'rows' AS section,e.booked_at,
           jsonb_build_object('source',e.source,'record_id',e.record_id,'visit_id',e.visit_id,
             'kind',e.kind,'amount',e.amount,'method',e.method,'actor_id',e.actor_id,
             'event_id',e.event_id,'reason',e.reason,'original_day',e.original_day,
             'applied_discount',e.applied_discount,
             'at',to_char(e.booked_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"')) AS data,e.valid
    FROM events e
    UNION ALL
    SELECT 'transfers',e.booked_at,
           jsonb_build_object('source',e.ref_source,'record_id',e.ref_id,'receipt_id',e.record_id,
             'transaction_code',e.transaction_code,'code_key',t.code_key,
             'amount',CASE WHEN e.kind='refund' THEN -e.amount ELSE e.amount END,
             'matched',coalesce(m.matched,false),'actor_id',m.actor_id,
             'matched_at',to_char(m.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
             'cancelled',e.cancelled,'duplicate',count(*) OVER (PARTITION BY t.code_key)>1),
           t.original=e.transaction_code COLLATE "C"
    FROM bank e LEFT JOIN v2.transfer_references t ON t.source=e.ref_source AND t.record_id=e.ref_id
    LEFT JOIN LATERAL (SELECT * FROM v2.settlement_matches m
                       WHERE m.day=$1 AND m.code_key=t.code_key ORDER BY id DESC LIMIT 1) m ON true
    UNION ALL
    SELECT 'lots',m.booked_at,
           jsonb_build_object('kind',m.kind,'sale_id',m.sale_id,'refund_id',m.refund_id,
             'document_id',m.document_id,'lot_id',m.lot_id,'drug_code',l.drug_code,'name',d.name,
             'lot_number',l.lot_number,'expires_on',l.expires_on,'quantity',m.quantity,'unit',u.unit,
             'at',to_char(m.booked_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"')),true
    FROM movements m JOIN v2.stock_documents d ON d.id=m.document_id
    JOIN v2.stock_lots l ON l.id=m.lot_id JOIN v2.stock_units u ON u.drug_code=l.drug_code
)
-- Tie-break unchanged snapshots deterministically for handover comparison.
SELECT section,data,valid IS TRUE FROM output ORDER BY booked_at,section COLLATE "C",(data->>'code_key') COLLATE "C",data::text COLLATE "C"

-- Test only, synthetic data. Sessions in different time zones must agree.
SET LOCAL TIME ZONE 'America/Los_Angeles';
INSERT INTO v2.users(id,username,display_name,password_hash) OVERRIDING SYSTEM VALUE
VALUES (16000,'k16_fixture','Tài khoản giả','$argon2id$fixture');
INSERT INTO v2.patients(id,full_name,search_name) OVERRIDING SYSTEM VALUE
VALUES (16000,'Mẫu K16','mau k16');
INSERT INTO v2.visits(id,patient_id,registered_at,status,queue_number) OVERRIDING SYSTEM VALUE
SELECT n,16000,'2000-12-30 08:00:00+07','completed',n FROM generate_series(16001,16004) n;
INSERT INTO v2.audit_log(occurred_at,actor_id,action,visit_id)
SELECT '2001-01-01 20:00:00+07',16000,'queue.complete',n FROM generate_series(16001,16004) n;
INSERT INTO v2.price_books(version,created_by) VALUES(16000,16000);
INSERT INTO v2.bills(id,visit_id,patient_id,patient_code,patient_name,price_version,version,
                     total,actor_id,created_at) OVERRIDING SYSTEM VALUE
SELECT id,visit,16000,'FAKE','Mẫu K16',16000,version,amount,16000,t::timestamptz
FROM (VALUES
    (16001,16001,1,100,'2001-01-01 20:01+07'),
    (16002,16002,1,90, '2001-01-01 20:02+07'),
    (16003,16003,1,170,'2001-01-01 20:03+07'),
    (16004,16004,1,80, '2001-01-02 07:00+07'),
    (16005,16003,2,200,'2001-01-02 07:01+07')
) data(id,visit,version,amount,t);
INSERT INTO v2.bill_items(bill_id,position,code,name,price)
SELECT id,1,'FAKE','Giá giả',total FROM v2.bills WHERE id BETWEEN 16001 AND 16005;

INSERT INTO v2.transfer_references(code_key,original,source,record_id) VALUES
    ('k16fake1','K16-FAKE-1','service_payment',16001),
    ('k16fake2','K16-FAKE-2','service_payment',16002),
    ('k16fake3','K16-FAKE-3','service_refund',16001);
INSERT INTO v2.payments(visit_id,bill_id,amount,method,transaction_code,collector_id,collector_name,paid_at) VALUES
    (16001,16001,100,'transfer','K16-FAKE-1',16000,'Mẫu','2001-01-01 16:59:59.999999+00'),
    (16002,16002,90,'transfer','K16-FAKE-2',16000,'Mẫu','2001-01-01 17:00:00+00'),
    (16003,16005,180,'cash',NULL,16000,'Mẫu','2001-01-02 17:00:00+00');
INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason,
                                method,transaction_code,created_at) VALUES
    (16001,16001,'refund',16000,100,70,'Mẫu','transfer','K16-FAKE-3','2001-01-02 16:59:59.999999+00'),
    (16002,16002,'cancel',16000,90,0,'Mẫu',NULL,NULL,'2001-01-02 07:02+07'),
    (16003,16005,'discount',16000,200,180,'Mẫu',NULL,NULL,'2001-01-02 07:03+07'),
    (16004,16004,'no_charge',16000,80,0,'Mẫu',NULL,NULL,'2001-01-02 07:04+07');
INSERT INTO v2.settlement_matches(day,code_key,matched,actor_id) VALUES
    ('2001-01-02','k16fake3',true,16000),('2001-01-02','k16fake3',false,16000);
-- One sale allocated to two lots. Superseded discount approval is not
-- realized money. Return and acknowledgment occur on later days.
INSERT INTO v2.drugs(code,name,name_key,strength,ingredients_verified)
VALUES ('K16','Thuốc giả','k16fake','Giả',true);
INSERT INTO v2.drug_ingredients VALUES ('K16',1,'Chất giả','fake16');
INSERT INTO v2.stock_units VALUES ('K16','viên',1);
INSERT INTO v2.stock_lots(id,drug_code,lot_number,expires_on) OVERRIDING SYSTEM VALUE VALUES
    (16101,'K16','A','2002-02-01'),(16102,'K16','B','2002-03-01');
INSERT INTO v2.stock_documents(id,document,document_key,kind,actor_id,drug_code,name,lot_id,
    delta,received_on,source,pack_unit,pack_count,units_per_pack,created_at) OVERRIDING SYSTEM VALUE
SELECT l.id,'K16-'||l.id,'k16'||l.id,'receive',16000,'K16','Thuốc giả',l.id,
    5,'2001-01-01','Nguồn giả','vỉ',1,5,'2001-01-01 06:00+07'
FROM v2.stock_lots l WHERE drug_code='K16';
INSERT INTO v2.stock_documents(id,document,document_key,kind,actor_id,drug_code,name,delta,created_at)
OVERRIDING SYSTEM VALUE VALUES (16103,'K16-X','k16x','issue',16000,'K16','Thuốc giả',-10,'2001-01-02 00:00+07');
INSERT INTO v2.stock_entries(id,document_id,drug_code,lot_id,delta,balance,previous_id,prior_balance,created_at)
OVERRIDING SYSTEM VALUE VALUES
    (16101,16101,'K16',16101, 5,5,NULL,0,'2001-01-01 06:00+07'),
    (16102,16102,'K16',16102, 5,5,NULL,0,'2001-01-01 06:00+07'),
    (16103,16103,'K16',16101,-5,0,16101,5,'2001-01-02 00:00+07'),
    (16104,16103,'K16',16102,-5,0,16102,5,'2001-01-02 00:00+07');
INSERT INTO v2.exam_snapshots(visit_id,revision,doctor_id,content,recorded_at)
VALUES (16002,1,16000,'{}','2001-01-01 20:00+07');
INSERT INTO v2.prescriptions VALUES(16002,1,'[{"drug_code":"K16","quantity":10}]');
INSERT INTO v2.drug_price_books(version,actor_id) VALUES(16000,16000);
INSERT INTO v2.drug_prices VALUES(16000,'K16',1,10);
INSERT INTO v2.drug_discounts(id,visit_id,cart_hash,lines,gross,amount,actor_id,reason,created_at)
OVERRIDING SYSTEM VALUE
SELECT n,16002,decode(repeat('01',32),'hex'),
    '[{"drug_code":"K16","quantity":10,"lots":[{"lot_id":16101,"quantity":5},{"lot_id":16102,"quantity":5}]}]',
    100,CASE WHEN n=16001 THEN 25 ELSE 10 END,16000,'Mẫu','2001-01-01 23:59:50+07'
FROM generate_series(16001,16002) n;
INSERT INTO v2.drug_sales(id,visit_id,patient_id,patient_name,patient_code,rx_version,exam_revision,
    price_version,cart_hash,discount_id,lines,gross,discount,total,actor_id,seller,paid_at,method,transaction_code)
OVERRIDING SYSTEM VALUE
SELECT 16002,16002,16000,'Mẫu K16','FAKE',1,1,16000,cart_hash,id,lines,100,10,90,16000,
       'Mẫu','2001-01-02 00:00+07','transfer','K16-FAKE-9'
FROM v2.drug_discounts WHERE id=16002;
INSERT INTO v2.stock_sale_issues VALUES (16002,'K16',16103);
INSERT INTO v2.drug_return_requests(id,sale_id,actor_id,reason,lines,amount,created_at)
OVERRIDING SYSTEM VALUE VALUES (16001,16002,16000,'Mẫu',
    '[{"drug_code":"K16","quantity":6,"lots":[{"lot_id":16101,"quantity":5},{"lot_id":16102,"quantity":1}]}]',
    54,'2001-01-03 06:00+07');
INSERT INTO v2.drug_refunds(id,request_id,sale_id,actor_id,lines,amount,reason,created_at,method,transaction_code)
OVERRIDING SYSTEM VALUE
SELECT 16001,id,sale_id,16000,lines,amount,'Mẫu','2001-01-03 08:00+07','transfer','K16-FAKE-4'
FROM v2.drug_return_requests WHERE id=16001;
INSERT INTO v2.transfer_references(code_key,original,source,record_id) VALUES
    ('k16fake9','K16-FAKE-9','drug_sale',16002), ('k16fake4','K16-FAKE-4','drug_refund',16001);
INSERT INTO v2.stock_return_disposals VALUES
    (16001,16002,16103,16101,5,'2001-01-03 08:00+07'), (16001,16002,16103,16102,1,'2001-01-03 08:00+07');
INSERT INTO v2.stock_disposal_acknowledgments VALUES (16001,16000,'Mẫu','2001-01-04 08:00+07');
-- CLS: cross-day approvals, one full payment, then a partial refund.
-- Deliberately use different IDs for the order, payment, and refund request.
INSERT INTO v2.users(id,username,display_name,password_hash) OVERRIDING SYSTEM VALUE
VALUES (18000,'k18_manager_fake','Quản lý giả','$argon2id$fixture');
INSERT INTO v2.service_prices VALUES
    (16000,'CLS_9900001','CLS giả 1',100),(16000,'CLS_9900002','CLS giả 2',60),
    (16000,'CLS_9900003','CLS giả 3',80),(16000,'CLS_9900004','CLS giả 4',45);
INSERT INTO v2.cls_orders(id,visit_id,code,name,price_version,price_key,total,actor_id,created_at)
OVERRIDING SYSTEM VALUE VALUES
    (18001,16003,'9900001','CLS giả 1',16000,'CLS_9900001',100,16000,'2001-01-04 23:50+07'),
    (18002,16003,'9900002','CLS giả 2',16000,'CLS_9900002',60,16000,'2001-01-04 23:51+07'),
    (18003,16003,'9900003','CLS giả 3',16000,'CLS_9900003',80,16000,'2001-01-04 23:52+07'),
    (18004,16003,'9900004','CLS giả 4',16000,'CLS_9900004',45,16000,'2001-01-07 08:00+07');
INSERT INTO v2.cls_adjustment_requests(id,order_id,kind,reason,before_amount,after_amount,requester_id,requested_at)
OVERRIDING SYSTEM VALUE VALUES
    (18201,18001,'discount','Giảm giả',100,70,16000,'2001-01-04 23:53+07'),
    (18202,18002,'cancel','Hủy giả',60,0,16000,'2001-01-04 23:54+07'),
    (18203,18003,'no_charge','Miễn giả',80,0,16000,'2001-01-04 23:55+07');
INSERT INTO v2.cls_adjustment_decisions(request_id,decision,reason,decider_id,decided_at) VALUES
    (18201,'approve',NULL,18000,'2001-01-04 16:59:59.999999+00'),
    (18202,'approve',NULL,18000,'2001-01-05 10:00+07'),
    (18203,'reject','Chưa đủ căn cứ giả',18000,'2001-01-04 23:57+07');
INSERT INTO v2.cls_payments(id,order_id,amount,method,transaction_code,actor_id,paid_at)
OVERRIDING SYSTEM VALUE VALUES
    (18102,18001,70,'transfer','K18-GIA-01',16000,'2001-01-04 17:00+00'),
    (18103,18004,45,'cash',NULL,16000,'2001-01-07 08:30+07');
INSERT INTO v2.cls_performed VALUES (18001,16000,'2001-01-05 07:00+07');
INSERT INTO v2.cls_adjustment_requests(id,order_id,kind,reason,before_amount,after_amount,
    method,transaction_code,requester_id,requested_at) OVERRIDING SYSTEM VALUE VALUES
    (18204,18003,'no_charge','Miễn giả lần 2',80,0,NULL,NULL,16000,'2001-01-05 08:00+07'),
    (18205,18001,'refund','Hoàn giả',70,40,'transfer','K18-GIA-02',16000,'2001-01-05 20:00+07'),
    (18206,18004,'refund','Hoàn tiền mặt giả',45,0,'cash',NULL,16000,'2001-01-07 09:00+07');
INSERT INTO v2.transfer_references VALUES
    ('k18gia01','K18-GIA-01','cls_payment',18102),('k18gia02','K18-GIA-02','cls_refund',18205);
INSERT INTO v2.cls_adjustment_decisions(request_id,decision,reason,decider_id,decided_at) VALUES
    (18204,'approve',NULL,18000,'2001-01-06 08:00+07'),
    (18205,'approve',NULL,18000,'2001-01-06 09:00+07'),
    (18206,'approve',NULL,18000,'2001-01-08 07:00+07');
INSERT INTO v2.settlement_matches(day,code_key,matched,actor_id)
VALUES ('2001-01-05','k18gia01',true,16000),('2001-01-06','k18gia02',true,16000);
SET CONSTRAINTS ALL IMMEDIATE;

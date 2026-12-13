-- Only fill missing defaults; never overwrite a manager's choice.
INSERT INTO v2.print_paper_defaults(kind,paper) VALUES
    ('exam','A4'), ('prescription','A5'), ('lab','A4'), ('imaging','A4'),
    ('service_receipt','A4'), ('drug_receipt','A4'), ('cls_order','A5'),
    ('cls_receipt','A4'), ('refund','A4'), ('settlement','A4')
ON CONFLICT(kind) DO NOTHING;

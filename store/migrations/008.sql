-- Preserve K8's original single value and key, including display spelling.
-- Don't guess how to parse an old free-form compound name. Require an
-- explicit catalog reimport before relying on any legacy record.
LOCK TABLE v2.drugs IN ACCESS EXCLUSIVE MODE;
ALTER TABLE v2.drugs
    ADD COLUMN ingredients_verified boolean NOT NULL DEFAULT false,
    ADD COLUMN ingredient_count integer NOT NULL DEFAULT 1 CHECK (ingredient_count BETWEEN 1 AND 150);

CREATE TABLE v2.drug_ingredients (
    drug_code text NOT NULL REFERENCES v2.drugs(code),
    position integer NOT NULL CHECK (position BETWEEN 1 AND 150),
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 300),
    name_key text NOT NULL CHECK (octet_length(name_key) BETWEEN 1 AND 1024),
    PRIMARY KEY (drug_code, position),
    UNIQUE (drug_code, name_key)
);
INSERT INTO v2.drug_ingredients(drug_code, position, name, name_key)
    SELECT code, 1, ingredient, ingredient_key FROM v2.drugs;
ALTER TABLE v2.drugs DROP COLUMN ingredient, DROP COLUMN ingredient_key;

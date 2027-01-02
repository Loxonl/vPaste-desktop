CREATE TABLE owner (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    owner_epoch INTEGER NOT NULL
) STRICT;
INSERT INTO owner VALUES(1,0);

CREATE TABLE run (
    run_id BLOB PRIMARY KEY,
    install_id BLOB NOT NULL,
    package_digest BLOB NOT NULL,
    policy_epoch INTEGER NOT NULL,
    owner_epoch INTEGER NOT NULL
) STRICT;
CREATE TABLE intent (
    intent_id BLOB PRIMARY KEY,
    run_id BLOB NOT NULL REFERENCES run,
    purpose TEXT NOT NULL CHECK(purpose='content'),
    ui_nonce BLOB NOT NULL UNIQUE,
    scope_rev INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX single_content ON intent(run_id) WHERE purpose='content';

-- Action schema
CREATE TABLE action (
    action_id BLOB PRIMARY KEY DEFAULT (randomblob(16)),
    intent_id BLOB NOT NULL REFERENCES intent,
    child_no INTEGER NOT NULL CHECK(child_no >= 0),
    step TEXT NOT NULL CHECK(step IN ('system_dns','doh_a','doh_aaaa','service_resolve','https')),
    service_ref INTEGER NOT NULL,
    grant_rev INTEGER NOT NULL,
    payload_tag BLOB NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','committed','failed','unknown')),
    evidence_code TEXT,
    row_rev INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE(intent_id, child_no, step)
) STRICT;
CREATE UNIQUE INDEX single_route ON action(intent_id, child_no)
    WHERE step IN ('system_dns','doh_a','service_resolve');

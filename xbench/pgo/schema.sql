-- Tables for the profile run: an event-ingest schema shaped like a typical
-- error tracker (an upsert, a counter and a JSON payload per event), plus a
-- wide table for scans and aggregates.
CREATE TABLE projects (id uuid PRIMARY KEY, name text NOT NULL);
CREATE TABLE issues (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects (id),
    fingerprint text NOT NULL,
    kind text NOT NULL,
    group_title text NOT NULL,
    status text NOT NULL DEFAULT 'open',
    first_seen timestamptz NOT NULL,
    last_seen timestamptz NOT NULL,
    last_environment text,
    last_release text,
    resolved_in_release text,
    resolved_at timestamptz,
    event_count bigint NOT NULL DEFAULT 0,
    users_count integer NOT NULL DEFAULT 0,
    max_per_user integer NOT NULL DEFAULT 0,
    UNIQUE (project_id, fingerprint)
);
CREATE TABLE issue_user_hits (
    issue_id uuid NOT NULL REFERENCES issues (id),
    user_key text NOT NULL,
    hit_count integer NOT NULL,
    last_hit timestamptz NOT NULL,
    PRIMARY KEY (issue_id, user_key)
);
CREATE TABLE events (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL,
    issue_id uuid NOT NULL REFERENCES issues (id),
    kind text NOT NULL,
    platform text NOT NULL,
    occurred_at timestamptz NOT NULL,
    release text,
    environment text,
    user_key text,
    payload jsonb NOT NULL
);
CREATE INDEX events_issue ON events (issue_id, occurred_at DESC);
CREATE INDEX events_release ON events (project_id, release, environment);
CREATE VIEW open_issues AS
    SELECT id, fingerprint, event_count FROM issues WHERE status = 'open';

INSERT INTO projects VALUES ('00000000-0000-0000-0000-000000000001', 'profile');
INSERT INTO issues (id, project_id, fingerprint, kind, group_title, first_seen, last_seen)
SELECT ('00000000-0000-0000-0001-' || lpad(g::text, 12, '0'))::uuid,
       '00000000-0000-0000-0000-000000000001', 'fp' || g, 'error', 'TypeError ' || g, now(), now()
FROM generate_series(1, 200) g;

CREATE TABLE wide AS
SELECT g AS id, g % 100 AS bucket, 'name ' || g AS label, g * 1.5 AS amount,
       DATE '2026-01-01' + (g % 365) AS day
FROM generate_series(1, 100000) g;
CREATE INDEX wide_bucket ON wide (bucket);
ANALYZE;

-- Reads: scans, aggregates, joins, sorts, window functions, JSON access and
-- the catalog queries clients and dump tools send.
SELECT count(*) FROM wide WHERE bucket > 97;
SELECT bucket, count(*), sum(amount), avg(amount) FROM wide GROUP BY bucket ORDER BY bucket;
SELECT label FROM wide ORDER BY label DESC LIMIT 20;
SELECT day, count(*) FROM wide WHERE id BETWEEN 1000 AND 60000 GROUP BY day ORDER BY 2 DESC LIMIT 5;
SELECT count(*) FROM wide WHERE label LIKE 'name 1%5';
SELECT id, amount, rank() OVER (PARTITION BY bucket ORDER BY amount DESC) FROM wide WHERE bucket < 3 ORDER BY id LIMIT 50;
SELECT i.fingerprint, count(e.id) FROM issues i LEFT JOIN events e ON e.issue_id = i.id GROUP BY i.fingerprint ORDER BY 2 DESC LIMIT 10;
SELECT payload -> 'exception' ->> 'type', count(*) FROM events GROUP BY 1;
SELECT * FROM open_issues ORDER BY event_count DESC LIMIT 5;
SELECT c.relname, a.attname, format_type(a.atttypid, a.atttypmod)
FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = 'public' AND a.attnum > 0 ORDER BY 1, a.attnum;
SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE connamespace = 'public'::regnamespace ORDER BY 1;
SELECT indexrelid::regclass, pg_get_indexdef(indexrelid) FROM pg_index WHERE indrelid = 'events'::regclass ORDER BY 1;
SELECT pg_get_viewdef('open_issues'::regclass);

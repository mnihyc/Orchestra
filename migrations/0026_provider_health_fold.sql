-- The provider health of a request is folded into the sixteen nodes of its timestamp tree by triggers on `usage_events`.
-- The fold made a JSON part for every request and each of its sixteen nodes and merged the parts one by one, and each
-- merge (also the merge into a node that was already there) ran four nested SQL functions that were planned anew for
-- every call. Measured on PostgreSQL 18, each statement in a transaction of its own: a statement of a thousand requests
-- took 3.9 s, a statement of one request 6.3 ms (0.5 ms without the fold), and an update or a delete of one request
-- 12 ms. Every model call writes a usage row, and the ledger of a large installation is written a thousand rows at a
-- time: seeding a million requests spent 80 minutes of its time in this fold.
--
-- Four functions are replaced in place; the triggers, the tree and what it holds stay as they are, node for node: the
-- same figures as before were checked on mixed statements, updates and deletes. The fold now counts before it builds
-- JSON: one grouping pass over the observations and their sixteen nodes gives each node its totals and, beside them,
-- the count of each outcome and of each speed and first-token bucket, and the JSON of a node is built once from
-- those. The merge of two parts is written in PL/pgSQL, which keeps its statements planned, and leaves a map that has
-- nothing to add alone. Afterwards: 0.6 to 0.9 s for a thousand requests, 3 ms for one, and 5.5 ms for an update or a
-- delete of one.

CREATE OR REPLACE FUNCTION public.usage_health_counts_add(state jsonb, part jsonb) RETURNS jsonb
    LANGUAGE plpgsql IMMUTABLE
    AS $$
DECLARE merged jsonb:=COALESCE(state,'{}'::jsonb);
BEGIN
    IF part IS NULL OR part='{}'::jsonb THEN RETURN merged; END IF;
    SELECT merged||jsonb_object_agg(e.key,COALESCE((merged->>e.key)::bigint,0)+e.value::bigint) INTO merged
    FROM jsonb_each_text(part) e;
    RETURN merged;
END
$$;

CREATE OR REPLACE FUNCTION public.usage_health_add(state jsonb, part jsonb) RETURNS jsonb
    LANGUAGE plpgsql IMMUTABLE
    AS $$
BEGIN
    RETURN jsonb_build_object(
        'requests',COALESCE((state->>'requests')::bigint,0)+COALESCE((part->>'requests')::bigint,0),
        'hidden_requests',COALESCE((state->>'hidden_requests')::bigint,0)+COALESCE((part->>'hidden_requests')::bigint,0),
        'short_requests',COALESCE((state->>'short_requests')::bigint,0)+COALESCE((part->>'short_requests')::bigint,0),
        'speed_tokens',COALESCE((state->>'speed_tokens')::bigint,0)+COALESCE((part->>'speed_tokens')::bigint,0),
        'generation_ms_sum',COALESCE((state->>'generation_ms_sum')::bigint,0)+COALESCE((part->>'generation_ms_sum')::bigint,0),
        'errors',usage_health_counts_add(state->'errors',part->'errors'),
        'speed_buckets',usage_health_counts_add(state->'speed_buckets',part->'speed_buckets'),
        'first_token_buckets',usage_health_counts_add(state->'first_token_buckets',part->'first_token_buckets'));
END
$$;

CREATE OR REPLACE FUNCTION public.usage_health_inserted() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    INSERT INTO usage_health_tree(provider_id,level,prefix,totals)
        WITH observations AS MATERIALIZED (
            SELECT e.provider_id,(extract(epoch FROM e.at)*1000000)::bigint AS ticks,e.outcome,
                CASE WHEN e.measurement_states->>'reasoning_hidden'='true' THEN 1 ELSE 0 END AS hidden,
                CASE WHEN e.measurement_states->'speed_milli'->>'state'='empty' THEN 1 ELSE 0 END AS short,
                CASE WHEN e.speed_milli IS NOT NULL THEN COALESCE(e.streamed_output_tokens,0) ELSE 0 END AS speed_tokens,
                CASE WHEN e.speed_milli IS NOT NULL THEN COALESCE(e.generation_ms,0) ELSE 0 END AS generation_ms,
                (SELECT x.key FROM jsonb_each_text(usage_hist_add('{}'::jsonb,e.speed_milli::double precision/1000)) x) AS speed_bucket,
                (SELECT x.key FROM jsonb_each_text(usage_hist_add('{}'::jsonb,e.first_token_ms::double precision)) x) AS first_bucket
            FROM inserted_health e WHERE e.outcome IS NOT NULL
        ), keyed AS (
            SELECT o.*,levels.level,usage_health_prefix(o.ticks,levels.level) AS prefix
            FROM observations o CROSS JOIN generate_series(0,15) AS levels(level)
        ), grouped AS (
            -- One pass: the totals of each node, and beside them the count of each outcome and of each bucket.
            -- `kind` says which grouping a row belongs to: 7 the node, 3 an outcome, 5 a speed bucket, 6 a first-token bucket.
            SELECT provider_id,level,prefix,outcome,speed_bucket,first_bucket,GROUPING(outcome,speed_bucket,first_bucket) AS kind,
                count(*) AS n,sum(hidden) AS hidden,sum(short) AS short,sum(speed_tokens) AS speed_tokens,sum(generation_ms) AS generation_ms
            FROM keyed
            GROUP BY GROUPING SETS ((provider_id,level,prefix),(provider_id,level,prefix,outcome),
                (provider_id,level,prefix,speed_bucket),(provider_id,level,prefix,first_bucket))
        )
        SELECT provider_id,level,prefix,jsonb_build_object(
            'requests',max(n) FILTER (WHERE kind=7),'hidden_requests',max(hidden) FILTER (WHERE kind=7),
            'short_requests',max(short) FILTER (WHERE kind=7),'speed_tokens',max(speed_tokens) FILTER (WHERE kind=7),
            'generation_ms_sum',max(generation_ms) FILTER (WHERE kind=7),
            'errors',COALESCE(jsonb_object_agg(outcome,n) FILTER (WHERE kind=3),'{}'::jsonb),
            'speed_buckets',COALESCE(jsonb_object_agg(speed_bucket,n) FILTER (WHERE kind=5 AND speed_bucket IS NOT NULL),'{}'::jsonb),
            'first_token_buckets',COALESCE(jsonb_object_agg(first_bucket,n) FILTER (WHERE kind=6 AND first_bucket IS NOT NULL),'{}'::jsonb))
        FROM grouped GROUP BY 1,2,3 ORDER BY 1,2,3
        ON CONFLICT(provider_id,level,prefix) DO UPDATE SET totals=usage_health_add(usage_health_tree.totals,EXCLUDED.totals);
    RETURN NULL;
END;
$$;

-- An update or a delete of a request takes its old observation out (weight -1) and puts its new one in (weight +1),
-- and is folded the same way: both observations are weighed, grouped by node, and a node's JSON is built once.
CREATE OR REPLACE FUNCTION public.usage_health_changed() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE before_event usage_events; after_event usage_events;
BEGIN
    IF TG_OP<>'INSERT' THEN before_event:=OLD; END IF;
    IF TG_OP<>'DELETE' THEN after_event:=NEW; END IF;
    IF TG_OP='UPDATE' AND OLD.provider_id=NEW.provider_id AND OLD.at=NEW.at
       AND usage_health_projection(OLD,1) IS NOT DISTINCT FROM usage_health_projection(NEW,1) THEN RETURN NULL; END IF;
    INSERT INTO usage_health_tree(provider_id,level,prefix,totals)
        WITH observations AS MATERIALIZED (
            SELECT (entry.observation).provider_id AS provider_id,
                (extract(epoch FROM (entry.observation).at)*1000000)::bigint AS ticks,entry.direction,(entry.observation).outcome AS outcome,
                CASE WHEN (entry.observation).measurement_states->>'reasoning_hidden'='true' THEN 1 ELSE 0 END AS hidden,
                CASE WHEN (entry.observation).measurement_states->'speed_milli'->>'state'='empty' THEN 1 ELSE 0 END AS short,
                CASE WHEN (entry.observation).speed_milli IS NOT NULL THEN COALESCE((entry.observation).streamed_output_tokens,0) ELSE 0 END AS speed_tokens,
                CASE WHEN (entry.observation).speed_milli IS NOT NULL THEN COALESCE((entry.observation).generation_ms,0) ELSE 0 END AS generation_ms,
                (SELECT x.key FROM jsonb_each_text(usage_hist_add('{}'::jsonb,(entry.observation).speed_milli::double precision/1000)) x) AS speed_bucket,
                (SELECT x.key FROM jsonb_each_text(usage_hist_add('{}'::jsonb,(entry.observation).first_token_ms::double precision)) x) AS first_bucket
            FROM (VALUES(before_event,-1::bigint),(after_event,1::bigint)) AS entry(observation,direction)
            WHERE (entry.observation).outcome IS NOT NULL
        ), keyed AS (
            SELECT o.*,levels.level,usage_health_prefix(o.ticks,levels.level) AS prefix
            FROM observations o CROSS JOIN generate_series(0,15) AS levels(level)
        ), grouped AS (
            SELECT provider_id,level,prefix,outcome,speed_bucket,first_bucket,GROUPING(outcome,speed_bucket,first_bucket) AS kind,
                sum(direction) AS n,sum(direction*hidden) AS hidden,sum(direction*short) AS short,
                sum(direction*speed_tokens) AS speed_tokens,sum(direction*generation_ms) AS generation_ms
            FROM keyed
            GROUP BY GROUPING SETS ((provider_id,level,prefix),(provider_id,level,prefix,outcome),
                (provider_id,level,prefix,speed_bucket),(provider_id,level,prefix,first_bucket))
        )
        SELECT provider_id,level,prefix,jsonb_build_object(
            'requests',max(n) FILTER (WHERE kind=7),'hidden_requests',max(hidden) FILTER (WHERE kind=7),
            'short_requests',max(short) FILTER (WHERE kind=7),'speed_tokens',max(speed_tokens) FILTER (WHERE kind=7),
            'generation_ms_sum',max(generation_ms) FILTER (WHERE kind=7),
            'errors',COALESCE(jsonb_object_agg(outcome,n) FILTER (WHERE kind=3),'{}'::jsonb),
            'speed_buckets',COALESCE(jsonb_object_agg(speed_bucket,n) FILTER (WHERE kind=5 AND speed_bucket IS NOT NULL),'{}'::jsonb),
            'first_token_buckets',COALESCE(jsonb_object_agg(first_bucket,n) FILTER (WHERE kind=6 AND first_bucket IS NOT NULL),'{}'::jsonb))
        FROM grouped GROUP BY 1,2,3 ORDER BY 1,2,3
        ON CONFLICT(provider_id,level,prefix) DO UPDATE SET totals=usage_health_add(usage_health_tree.totals,EXCLUDED.totals);
    RETURN NULL;
END;
$$;

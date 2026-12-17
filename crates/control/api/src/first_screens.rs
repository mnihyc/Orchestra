//! The statements the first screens of the team fixture send, each with the parameter types its read binds: a new
//! connection of the API prepares and plans them before it serves (`orch_db::pool::Db::warm`). Written by the case
//! `everything_scale::simultaneous::new_connections_plan_what_the_first_screens_send` with
//! `ORCH_WRITE_FIRST_SCREENS=1`, which fails while the first screens send other statements. Not edited by hand.

/// Each statement's parameter types, as PostgreSQL names them, and its text.
#[rustfmt::skip]
pub static STATEMENTS: orch_db::first_screens::Statements = &[
(&[], r#"SELECT DISTINCT ON (harness_kind) harness_kind,
                    COALESCE(descriptor #> '{capabilities,import_neutral}' = 'true'::jsonb, false)
               FROM agents
              WHERE deleted_at IS NULL AND jsonb_typeof(descriptor) = 'object' AND descriptor <> '{}'::jsonb
              ORDER BY harness_kind, (org_id IS NULL AND machine_id IS NULL) DESC, updated_at DESC,
                       created_at, id"#),
(&[], r#"SELECT DISTINCT ON (kind) manifest FROM agent_program_reports
          WHERE NOT builtin AND jsonb_typeof(manifest)='object'
          ORDER BY kind,reported_at,machine_id"#),
(&[], r#"SELECT DISTINCT kind FROM machine_program_adapters ORDER BY kind"#),
(&[], r#"SELECT DISTINCT kind,version FROM machine_harness_builds ORDER BY kind,version"#),
(&[], r#"SELECT EXISTS (SELECT 1 FROM notification_channels
                         WHERE org_id IS NULL AND user_id IS NULL AND kind = 'email' AND enabled)"#),
(&[], r#"SELECT EXISTS (SELECT 1 FROM settings
                         WHERE key = 'auth.second_step' AND value = '"required"'::jsonb)"#),
(&[], r#"SELECT NOT EXISTS (SELECT 1 FROM users)"#),
(&[], r#"SELECT id FROM notification_channels
          WHERE org_id IS NULL AND user_id IS NULL AND kind = 'email' AND enabled
          LIMIT 1"#),
(&[], r#"SELECT key, name, auto_register FROM identity_providers WHERE enabled ORDER BY name, key"#),
(&[], r#"SELECT node_id, floor((value #>> '{}')::numeric)::bigint
           FROM settings
          WHERE key = 'sharing.external_max_minutes' AND jsonb_typeof(value) = 'number'"#),
(&[], r#"SELECT to_regclass('port_openings') IS NOT NULL"#),
(&[], r#"SET CONSTRAINTS ALL IMMEDIATE"#),
(&[], r#"SET TRANSACTION ISOLATION LEVEL REPEATABLE READ"#),
(&[], r#"WITH live AS (
                SELECT id, harness_kind, name, (org_id IS NULL AND machine_id IS NULL) AS of_the_system,
                       descriptor, updated_at, created_at,
                       (jsonb_typeof(descriptor) = 'object' AND descriptor <> '{}'::jsonb) AS declared
                  FROM agents WHERE deleted_at IS NULL
             ), picked AS (
                (SELECT DISTINCT ON (harness_kind) * FROM live
                  ORDER BY harness_kind, created_at, id)
                UNION
                (SELECT DISTINCT ON (harness_kind) * FROM live WHERE of_the_system
                  ORDER BY harness_kind, created_at, id)
                UNION
                (SELECT DISTINCT ON (harness_kind) * FROM live WHERE of_the_system AND declared
                  ORDER BY harness_kind, created_at, id)
                UNION
                (SELECT DISTINCT ON (harness_kind) * FROM live WHERE declared
                  ORDER BY harness_kind, updated_at DESC, created_at, id)
             )
             SELECT harness_kind, name, of_the_system, descriptor, updated_at FROM picked
              ORDER BY created_at, id"#),
(&[], r#"WITH was AS MATERIALIZED (SELECT current_setting('plan_cache_mode') AS mode)
         SELECT was.mode FROM was,
           LATERAL (SELECT set_config('plan_cache_mode', 'force_custom_plan', true) WHERE was.mode IS NOT NULL) kept"#),
(&[], r#"WITH was AS MATERIALIZED (SELECT current_setting('plan_cache_mode') AS mode)
         SELECT was.mode FROM was,
           LATERAL (SELECT set_config('plan_cache_mode', 'force_generic_plan', true) WHERE was.mode IS NOT NULL) kept"#),
(&["bigint"], r#"SELECT id FROM users WHERE is_system_admin AND status = 'active' ORDER BY id LIMIT $1"#),
(&["boolean", "uuid[]"], r#"SELECT node_id, key FROM settings WHERE ($1 AND node_id IS NULL) OR node_id = ANY($2)"#),
(&["bytea"], r#"SELECT u.*, s.id AS session_id, s.as_admin, LEAST(a.expires_at,s.expires_at) AS credential_expires_at
         FROM access_tokens a JOIN sessions s ON s.id=a.session_id JOIN users u ON u.id=s.user_id
         WHERE a.token_hash=$1 AND s.revoked_at IS NULL"#),
(&["bytea"], r#"SELECT u.*,s.id AS session_id,s.user_id,s.expires_at,s.revoked_at
        FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.refresh_hash=$1"#),
(&["bytea", "timestamp with time zone"], r#"SELECT s.id AS session_id, s.user_id, s.as_admin
           FROM access_tokens a JOIN sessions s ON s.id = a.session_id
          WHERE a.token_hash = $1 AND a.expires_at > $2 AND s.expires_at > $2 AND s.revoked_at IS NULL"#),
(&["bytea", "uuid", "timestamp with time zone"], r#"INSERT INTO access_tokens (token_hash, session_id, expires_at) VALUES ($1, $2, $3)"#),
(&["bytea", "uuid", "timestamp with time zone"], r#"SELECT id, first_at, last_at FROM known_devices
          WHERE mark_hash = $1 AND user_id = $2 AND last_at > $3"#),
(&["date", "date", "uuid"], r#"SELECT NULL::timestamptz AS bucket, CASE WHEN d.service IS NULL THEN d.model END AS key, false AS tier_unknown, COALESCE(sum(d.requests),0)::bigint AS requests,
        COALESCE(sum(d.hidden_requests),0)::bigint AS hidden_requests,COALESCE(sum(d.short_requests),0)::bigint AS short_requests,
        usage_merge_counts(d.errors) AS errors, COALESCE(sum(d.speed_tokens),0)::bigint AS speed_tokens,
        COALESCE(sum(d.generation_ms_sum),0)::bigint AS generation_ms_sum,
        usage_merge_counts(d.speed_buckets) AS speed_buckets, usage_merge_counts(d.first_token_buckets) AS first_token_buckets,
        COALESCE(sum(d.turns), 0)::bigint AS turns,
        COALESCE(sum(d.input_tokens), 0)::bigint AS input_tokens,
        COALESCE(sum(d.cached_input_tokens), 0)::bigint AS cached_input_tokens,
        COALESCE(sum(d.cache_write_tokens), 0)::bigint AS cache_write_tokens,
        COALESCE(sum(d.output_tokens), 0)::bigint AS output_tokens,
        COALESCE(sum(d.reasoning_tokens), 0)::bigint AS reasoning_tokens,
        COALESCE(sum(d.total_tokens), 0)::bigint AS total_tokens,
        COALESCE(sum(d.credits), 0)::text AS credits,
        COALESCE(sum(d.estimated_credits), 0)::text AS estimated_credits,
        COALESCE(sum(d.unrated_tokens), 0)::bigint AS unrated_tokens,
        COALESCE(sum(d.unrated_services),0)::bigint AS unrated_services,
        usage_merge_unit_counts(d.service_units) AS service_units FROM usage_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 GROUP BY 2"#),
(&["date", "date", "uuid"], r#"SELECT NULL::timestamptz AS bucket, CASE WHEN d.service IS NULL THEN d.model END AS key, false AS tier_unknown, count(DISTINCT d.turn_id)::bigint AS turns FROM usage_turn_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 GROUP BY 2"#),
(&["date", "date", "uuid"], r#"SELECT NULL::timestamptz AS bucket, NULL::text AS key, false AS tier_unknown, COALESCE(sum(d.requests),0)::bigint AS requests,
        COALESCE(sum(d.hidden_requests),0)::bigint AS hidden_requests,COALESCE(sum(d.short_requests),0)::bigint AS short_requests,
        usage_merge_counts(d.errors) AS errors, COALESCE(sum(d.speed_tokens),0)::bigint AS speed_tokens,
        COALESCE(sum(d.generation_ms_sum),0)::bigint AS generation_ms_sum,
        usage_merge_counts(d.speed_buckets) AS speed_buckets, usage_merge_counts(d.first_token_buckets) AS first_token_buckets,
        COALESCE(sum(d.turns), 0)::bigint AS turns,
        COALESCE(sum(d.input_tokens), 0)::bigint AS input_tokens,
        COALESCE(sum(d.cached_input_tokens), 0)::bigint AS cached_input_tokens,
        COALESCE(sum(d.cache_write_tokens), 0)::bigint AS cache_write_tokens,
        COALESCE(sum(d.output_tokens), 0)::bigint AS output_tokens,
        COALESCE(sum(d.reasoning_tokens), 0)::bigint AS reasoning_tokens,
        COALESCE(sum(d.total_tokens), 0)::bigint AS total_tokens,
        COALESCE(sum(d.credits), 0)::text AS credits,
        COALESCE(sum(d.estimated_credits), 0)::text AS estimated_credits,
        COALESCE(sum(d.unrated_tokens), 0)::bigint AS unrated_tokens,
        COALESCE(sum(d.unrated_services),0)::bigint AS unrated_services,
        usage_merge_unit_counts(d.service_units) AS service_units FROM usage_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3"#),
(&["date", "date", "uuid"], r#"SELECT NULL::timestamptz AS bucket, NULL::text AS key, false AS tier_unknown, count(DISTINCT d.turn_id)::bigint AS turns FROM usage_turn_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3"#),
(&["date", "date", "uuid"], r#"SELECT NULL::timestamptz AS bucket, d.user_id::text AS key, false AS tier_unknown, COALESCE(sum(d.requests),0)::bigint AS requests,
        COALESCE(sum(d.hidden_requests),0)::bigint AS hidden_requests,COALESCE(sum(d.short_requests),0)::bigint AS short_requests,
        usage_merge_counts(d.errors) AS errors, COALESCE(sum(d.speed_tokens),0)::bigint AS speed_tokens,
        COALESCE(sum(d.generation_ms_sum),0)::bigint AS generation_ms_sum,
        usage_merge_counts(d.speed_buckets) AS speed_buckets, usage_merge_counts(d.first_token_buckets) AS first_token_buckets,
        COALESCE(sum(d.turns), 0)::bigint AS turns,
        COALESCE(sum(d.input_tokens), 0)::bigint AS input_tokens,
        COALESCE(sum(d.cached_input_tokens), 0)::bigint AS cached_input_tokens,
        COALESCE(sum(d.cache_write_tokens), 0)::bigint AS cache_write_tokens,
        COALESCE(sum(d.output_tokens), 0)::bigint AS output_tokens,
        COALESCE(sum(d.reasoning_tokens), 0)::bigint AS reasoning_tokens,
        COALESCE(sum(d.total_tokens), 0)::bigint AS total_tokens,
        COALESCE(sum(d.credits), 0)::text AS credits,
        COALESCE(sum(d.estimated_credits), 0)::text AS estimated_credits,
        COALESCE(sum(d.unrated_tokens), 0)::bigint AS unrated_tokens,
        COALESCE(sum(d.unrated_services),0)::bigint AS unrated_services,
        usage_merge_unit_counts(d.service_units) AS service_units FROM usage_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 GROUP BY 2"#),
(&["date", "date", "uuid"], r#"SELECT NULL::timestamptz AS bucket, d.user_id::text AS key, false AS tier_unknown, count(DISTINCT d.turn_id)::bigint AS turns FROM usage_turn_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 GROUP BY 2"#),
(&["date", "date", "uuid"], r#"SELECT d.model,d.tier,d.effort,d.access_program AS program,false AS tier_unknown, COALESCE(sum(d.requests),0)::bigint AS requests,
        COALESCE(sum(d.hidden_requests),0)::bigint AS hidden_requests,COALESCE(sum(d.short_requests),0)::bigint AS short_requests,
        usage_merge_counts(d.errors) AS errors, COALESCE(sum(d.speed_tokens),0)::bigint AS speed_tokens,
        COALESCE(sum(d.generation_ms_sum),0)::bigint AS generation_ms_sum,
        usage_merge_counts(d.speed_buckets) AS speed_buckets, usage_merge_counts(d.first_token_buckets) AS first_token_buckets,
        COALESCE(sum(d.turns), 0)::bigint AS turns,
        COALESCE(sum(d.input_tokens), 0)::bigint AS input_tokens,
        COALESCE(sum(d.cached_input_tokens), 0)::bigint AS cached_input_tokens,
        COALESCE(sum(d.cache_write_tokens), 0)::bigint AS cache_write_tokens,
        COALESCE(sum(d.output_tokens), 0)::bigint AS output_tokens,
        COALESCE(sum(d.reasoning_tokens), 0)::bigint AS reasoning_tokens,
        COALESCE(sum(d.total_tokens), 0)::bigint AS total_tokens,
        COALESCE(sum(d.credits), 0)::text AS credits,
        COALESCE(sum(d.estimated_credits), 0)::text AS estimated_credits,
        COALESCE(sum(d.unrated_tokens), 0)::bigint AS unrated_tokens,
        COALESCE(sum(d.unrated_services),0)::bigint AS unrated_services,
        usage_merge_unit_counts(d.service_units) AS service_units FROM usage_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 GROUP BY d.model,d.tier,d.effort,d.access_program,tier_unknown ORDER BY d.model,d.tier,tier_unknown,d.effort,d.access_program"#),
(&["date", "date", "uuid"], r#"SELECT date_trunc('day', d.day::timestamp) AT TIME ZONE 'UTC' AS bucket, NULL::text AS key, false AS tier_unknown, COALESCE(sum(d.requests),0)::bigint AS requests,
        COALESCE(sum(d.hidden_requests),0)::bigint AS hidden_requests,COALESCE(sum(d.short_requests),0)::bigint AS short_requests,
        usage_merge_counts(d.errors) AS errors, COALESCE(sum(d.speed_tokens),0)::bigint AS speed_tokens,
        COALESCE(sum(d.generation_ms_sum),0)::bigint AS generation_ms_sum,
        usage_merge_counts(d.speed_buckets) AS speed_buckets, usage_merge_counts(d.first_token_buckets) AS first_token_buckets,
        COALESCE(sum(d.turns), 0)::bigint AS turns,
        COALESCE(sum(d.input_tokens), 0)::bigint AS input_tokens,
        COALESCE(sum(d.cached_input_tokens), 0)::bigint AS cached_input_tokens,
        COALESCE(sum(d.cache_write_tokens), 0)::bigint AS cache_write_tokens,
        COALESCE(sum(d.output_tokens), 0)::bigint AS output_tokens,
        COALESCE(sum(d.reasoning_tokens), 0)::bigint AS reasoning_tokens,
        COALESCE(sum(d.total_tokens), 0)::bigint AS total_tokens,
        COALESCE(sum(d.credits), 0)::text AS credits,
        COALESCE(sum(d.estimated_credits), 0)::text AS estimated_credits,
        COALESCE(sum(d.unrated_tokens), 0)::bigint AS unrated_tokens,
        COALESCE(sum(d.unrated_services),0)::bigint AS unrated_services,
        usage_merge_unit_counts(d.service_units) AS service_units FROM usage_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 GROUP BY 1"#),
(&["date", "date", "uuid"], r#"SELECT date_trunc('day',d.at AT TIME ZONE 'UTC') AT TIME ZONE 'UTC' AS bucket, NULL::text AS key, false AS tier_unknown, count(DISTINCT d.turn_id)::bigint AS turns FROM usage_turn_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 GROUP BY 1"#),
(&["date", "date", "uuid", "uuid"], r#"SELECT NULL::timestamptz AS bucket, NULL::text AS key, false AS tier_unknown, COALESCE(sum(d.requests),0)::bigint AS requests,
        COALESCE(sum(d.hidden_requests),0)::bigint AS hidden_requests,COALESCE(sum(d.short_requests),0)::bigint AS short_requests,
        usage_merge_counts(d.errors) AS errors, COALESCE(sum(d.speed_tokens),0)::bigint AS speed_tokens,
        COALESCE(sum(d.generation_ms_sum),0)::bigint AS generation_ms_sum,
        usage_merge_counts(d.speed_buckets) AS speed_buckets, usage_merge_counts(d.first_token_buckets) AS first_token_buckets,
        COALESCE(sum(d.turns), 0)::bigint AS turns,
        COALESCE(sum(d.input_tokens), 0)::bigint AS input_tokens,
        COALESCE(sum(d.cached_input_tokens), 0)::bigint AS cached_input_tokens,
        COALESCE(sum(d.cache_write_tokens), 0)::bigint AS cache_write_tokens,
        COALESCE(sum(d.output_tokens), 0)::bigint AS output_tokens,
        COALESCE(sum(d.reasoning_tokens), 0)::bigint AS reasoning_tokens,
        COALESCE(sum(d.total_tokens), 0)::bigint AS total_tokens,
        COALESCE(sum(d.credits), 0)::text AS credits,
        COALESCE(sum(d.estimated_credits), 0)::text AS estimated_credits,
        COALESCE(sum(d.unrated_tokens), 0)::bigint AS unrated_tokens,
        COALESCE(sum(d.unrated_services),0)::bigint AS unrated_services,
        usage_merge_unit_counts(d.service_units) AS service_units FROM usage_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 AND d.user_id = $4"#),
(&["date", "date", "uuid", "uuid"], r#"SELECT NULL::timestamptz AS bucket, NULL::text AS key, false AS tier_unknown, count(DISTINCT d.turn_id)::bigint AS turns FROM usage_turn_daily d WHERE d.day >= $1 AND d.day <= $2 AND d.org_id = $3 AND d.user_id = $4"#),
(&["text"], r#"SELECT * FROM users
          WHERE kind = 'human' AND (username = lower($1) OR lower(email) = lower($1))
          LIMIT 1"#),
(&["text"], r#"SELECT node_id, key, value, locked, revision, updated_by, updated_at FROM settings WHERE node_id IS NULL AND key = $1"#),
(&["text"], r#"SELECT o.node_id FROM orgs o JOIN nodes n ON n.id = o.node_id
                  WHERE o.parent_id IS NULL AND o.slug = $1 AND n.deleted_at IS NULL"#),
(&["text"], r#"SELECT set_config('orch.guard_epoch', $1, true)"#),
(&["text"], r#"SELECT set_config('plan_cache_mode', $1, true)"#),
(&["text", "text"], r#"SELECT key, value FROM settings
              WHERE node_id IS NULL AND (starts_with(key, $1) OR starts_with(key, $2) OR starts_with(key, 'harness_release:')) ORDER BY key"#),
(&["text", "timestamp with time zone"], r#"UPDATE login_throttle SET times = ARRAY(
              SELECT u.x FROM unnest(times) WITH ORDINALITY AS u(x, i)
               WHERE u.i <> (SELECT min(v.i) FROM unnest(times) WITH ORDINALITY AS v(x, i) WHERE v.x = $2::timestamptz)
               ORDER BY u.i)
          WHERE bucket = $1"#),
(&["text", "timestamp with time zone", "bigint", "double precision", "double precision"], r#"INSERT INTO login_throttle AS t (bucket, times) VALUES ($1, ARRAY[$2::timestamptz])
         ON CONFLICT (bucket) DO UPDATE
            SET times = ARRAY(SELECT x FROM unnest(
                           array_append(ARRAY(SELECT y FROM unnest(t.times) AS y
                                               WHERE y > $2::timestamptz - make_interval(secs => $4::float8)),
                                        $2::timestamptz)) AS x
                         ORDER BY x)
          WHERE cardinality(ARRAY(SELECT y FROM unnest(t.times) AS y
                                   WHERE y > $2::timestamptz - make_interval(secs => $4::float8))) < $3::int8
            AND ($5::float8 IS NULL
                 OR NOT EXISTS (SELECT 1 FROM unnest(t.times) AS y
                                 WHERE y > $2::timestamptz - make_interval(secs => $5::float8)))
      RETURNING cardinality(t.times)"#),
(&["text", "uuid", "uuid", "uuid", "uuid"], r#"SELECT id,kind,node_id,document_id,chat_id,viewer_id,own_options,options_revision,options_updated_by,text,producer,result_facts,source_snapshot,source_refs,completed_request_id,completed_at,revision,dirty_revision,completed_dirty_revision,created_at,updated_at FROM resource_summaries WHERE kind=$1 AND node_id IS NOT DISTINCT FROM $2 AND document_id IS NOT DISTINCT FROM $3 AND chat_id IS NOT DISTINCT FROM $4 AND viewer_id IS NOT DISTINCT FROM $5"#),
(&["text[]", "text", "uuid", "uuid", "uuid", "bigint"], r#"SELECT id, kind, state, node_id, object_kind, object_id, thread_id, turn_id, item_id,
        environment_id, requester_user_id, requester_thread_id, title, request, required_permission, approver_node_id,
        approver_scope, batch_id, native_ref, decided_by, decided_at, decision, decision_delivery, decision_delivery_sync, expires_at, requested_expires_at, created_at, updated_at
   FROM approvals WHERE state = ANY($1)
            AND ($2::text IS NULL OR kind = $2)
            AND ($3::uuid IS NULL OR requester_user_id = $3)
            AND ($4::uuid IS NULL OR node_id IN (SELECT id FROM nodes WHERE $4 = ANY(path)))
            AND ($5::uuid IS NULL OR id < $5)
          ORDER BY id DESC LIMIT $6"#),
(&["text[]", "uuid[]"], r#"SELECT e.id, e.object_kind, e.object_id, e.page, e.profile, e.permission, e.holder_kind, e.holder_id, e.holder_role,
         e.options, e.expires_at, e.note, e.source, e.created_by, e.created_at, e.renewed_at, e.removed_at, e.removed_by, e.revision FROM permission_entries e
           JOIN unnest($1::text[], $2::uuid[]) AS w(object_kind, object_id)
             ON e.object_kind = w.object_kind AND e.object_id = w.object_id
          WHERE e.page = 'live' AND e.permission = 'access.own' AND e.removed_at IS NULL
          ORDER BY e.created_at, e.id"#),
(&["text[]", "uuid[]"], r#"SELECT s.id, s.owner_kind, s.owner_id, s.name, s.created_at, s.rotated_at
           FROM secrets s
           JOIN unnest($1::text[], $2::uuid[]) AS o(kind, id) ON s.owner_kind = o.kind AND s.owner_id = o.id"#),
(&["text[]", "uuid[]"], r#"WITH wanted(kind,id) AS (SELECT DISTINCT * FROM unnest($1::text[],$2::uuid[]))
SELECT w.kind,e.id,e.home_node_id home_id,e.home_overridden_at,e.machine_id origin_machine_id,
       e.name,e.revision,NULL::uuid container_environment_id,e.owner_id owner_id
  FROM wanted w JOIN environments e ON w.kind='environment' AND e.id=w.id WHERE e.deleted_at IS NULL
UNION ALL
SELECT w.kind,p.id,p.home_id,p.home_overridden_at,COALESCE(p.key_machine_id,p.machine_id),p.name,p.revision,NULL::uuid,p.owner_id
  FROM wanted w JOIN providers p ON w.kind='provider' AND p.id=w.id WHERE p.deleted_at IS NULL
UNION ALL
SELECT w.kind,a.id,a.home_id,a.home_overridden_at,a.machine_id,a.name,a.revision,NULL::uuid,a.owner_id
  FROM wanted w JOIN agents a ON w.kind='agent' AND a.id=w.id WHERE a.deleted_at IS NULL
UNION ALL
SELECT w.kind,s.id,s.home_id,s.home_overridden_at,s.machine_id,s.name,s.revision,s.environment_id,s.owner_id
  FROM wanted w JOIN mcp_servers s ON w.kind='mcp_server' AND s.id=w.id WHERE s.deleted_at IS NULL
UNION ALL
SELECT w.kind,h.id,h.home_id,h.home_overridden_at,h.machine_id,h.name,h.revision,NULL::uuid,h.owner_id
  FROM wanted w JOIN hosts h ON w.kind='host' AND h.id=w.id JOIN machines m ON m.id=h.machine_id
 WHERE m.deleted_at IS NULL
UNION ALL
SELECT w.kind,m.id,CASE WHEN h.id IS NULL THEN m.home_id ELSE h.home_id END,
       CASE WHEN h.id IS NULL THEN m.home_overridden_at ELSE h.home_overridden_at END,NULL::uuid,
       m.name,m.revision,NULL::uuid,m.owner_id
  FROM wanted w JOIN machines m ON w.kind='machine' AND m.id=w.id LEFT JOIN hosts h ON h.machine_id=m.id
 WHERE m.runtime_id IS NULL AND m.deleted_at IS NULL
UNION ALL
SELECT w.kind,t.id,t.home_id,t.home_overridden_at,NULL::uuid,t.name,t.revision,NULL::uuid,t.owner_id
  FROM wanted w JOIN env_templates t ON w.kind='template' AND t.id=w.id WHERE t.deleted_at IS NULL
UNION ALL
SELECT w.kind,m.id,m.home_id,m.home_overridden_at,NULL::uuid,m.name,m.revision,NULL::uuid,m.owner_id
  FROM wanted w JOIN mounts m ON w.kind='mount' AND m.id=w.id WHERE m.deleted_at IS NULL
UNION ALL
SELECT w.kind,s.id,s.home_id,s.home_overridden_at,NULL::uuid,s.name,s.revision,NULL::uuid,s.owner_id
  FROM wanted w JOIN skills s ON w.kind='skill' AND s.id=w.id WHERE s.deleted_at IS NULL
UNION ALL
SELECT w.kind,p.id,p.home_id,p.home_overridden_at,NULL::uuid,p.name,p.revision,NULL::uuid,p.owner_id
  FROM wanted w JOIN pools p ON w.kind='pool' AND p.id=w.id WHERE p.deleted_at IS NULL
"#),
(&["text[]", "uuid[]", "text[]", "text[]"], r#"WITH wanted AS MATERIALIZED (
             SELECT * FROM unnest($1::text[], $2::uuid[], $3::text[]) w(object_kind,object_id,page)
         ), facts AS (
             SELECT r.object_kind,r.object_id,r.page,r.profile,r.permission,r.revision,
                    r.inherit,r.locked,r.updated_by,r.updated_at,NULL::permission_entries AS entry
               FROM wanted JOIN permission_rows r USING (object_kind,object_id,page)
              WHERE r.permission=ANY($4)
             UNION ALL
             SELECT e.object_kind,e.object_id,e.page,e.profile,e.permission,e.revision,
                    NULL,NULL,NULL,NULL,e
               FROM wanted JOIN permission_entries e USING (object_kind,object_id,page)
              WHERE e.removed_at IS NULL AND e.permission=ANY($4)
         )
         SELECT object_kind,object_id,page,profile,permission,revision,inherit,locked,updated_by,updated_at,
                (entry).id,(entry).holder_kind,(entry).holder_id,(entry).holder_role,(entry).options,
                (entry).expires_at,(entry).note,(entry).source,(entry).created_by,(entry).created_at,
                (entry).renewed_at,(entry).removed_at,(entry).removed_by
           FROM facts ORDER BY (entry).created_at,(entry).id"#),
(&["text[]", "uuid[]", "text[]", "timestamp with time zone"], r#"SELECT wanted, user_id FROM access_holder_people_many($1,$2,$3,$4,true) ORDER BY wanted,user_id"#),
(&["timestamp with time zone", "timestamp with time zone", "uuid"], r#"SELECT EXISTS(SELECT 1 FROM usage_events d WHERE (d.counted OR d.outcome IS NOT NULL) AND d.at >= $1 AND d.at < $2 AND d.org_id = $3 AND (usage_tier_unknown(d.tier,d.measurement_states) OR usage_tier_unavailable(d.tier,d.measurement_states)))"#),
(&["uuid"], r#"SELECT (SELECT count(*) FROM notifications WHERE user_id = $1 AND read_at IS NULL) AS unread,
                u.inbox_seq AS seq
           FROM user_inboxes u WHERE u.user_id = $1"#),
(&["uuid"], r#"SELECT * FROM users WHERE id = $1"#),
(&["uuid"], r#"SELECT * FROM users WHERE id = $1 FOR NO KEY UPDATE"#),
(&["uuid"], r#"SELECT COALESCE(p.seq, 0), i.inbox_seq, m.seq, a.epoch
           FROM user_inboxes i LEFT JOIN personal_feed_state p ON p.user_id = i.user_id
           CROSS JOIN public_meta_state m CROSS JOIN authz_state a
          WHERE i.user_id = $1 AND m.id AND a.id"#),
(&["uuid"], r#"SELECT basis,queue_revision,state_seq,result FROM thread_queue_eligibility WHERE thread_id=$1"#),
(&["uuid"], r#"SELECT chat_id FROM chat_members WHERE user_id = $1 AND left_at IS NULL"#),
(&["uuid"], r#"SELECT disabled_kinds, approvals_always, chat_node_level, chat_direct_level, quiet_start_minute, quiet_end_minute, pause_until, revision FROM notification_prefs WHERE user_id = $1"#),
(&["uuid"], r#"SELECT e.id AS environment_id, e.placement, t.spec AS template_spec
           FROM threads th
           JOIN environments e ON e.id = th.environment_id
           LEFT JOIN env_templates t ON t.id = e.template_id
          WHERE th.node_id = $1"#),
(&["uuid"], r#"SELECT e.placement='managed' OR e.template_id IS NOT NULL,
                EXISTS (SELECT 1 FROM runtimes r WHERE r.environment_id=e.id
                        AND r.state NOT IN ('retired','removed') AND r.successor_of IS NULL),
                e.machine_id, m.facts -> 'environment_descriptor', m.facts -> 'policy',
                e.config ->> 'env.runtime'
           FROM environments e LEFT JOIN machines m ON m.id=e.machine_id WHERE e.id=$1"#),
(&["uuid"], r#"SELECT host_id FROM machines WHERE id = $1 AND runtime_id IS NOT NULL AND host_id IS NOT NULL"#),
(&["uuid"], r#"SELECT id, kind, visibility, node_id, home_id, org_id, direct_key, name, created_by, next_seq, seq_state, last_message_seq, last_message_at, created_at FROM chats WHERE id = $1"#),
(&["uuid"], r#"SELECT id, kind, visibility, node_id, home_id, org_id, direct_key, name, created_by, next_seq, seq_state, last_message_seq, last_message_at, created_at FROM chats WHERE node_id = $1"#),
(&["uuid"], r#"SELECT id, name, owner_id, home_id, harness_kind, machine_id, profile, descriptor, descriptor_overrides,
                    disabled, deleted_at
               FROM agents WHERE id = $1"#),
(&["uuid"], r#"SELECT id, name, owner_id, org_id, home_id, kind, harness_kind, agent_id, protocols, provider_placement(machine_id) AS placement, machine_id,
                    key_machine_id, arrangements, held_by_environment_id, status, status_detail, sources, facts, revision, observation_revision, deleted_at
               FROM providers WHERE id = $1"#),
(&["uuid"], r#"SELECT id, revision, name, owner_id, placement, host_id, runtime_id, roles, platform_os, platform_arch,
         connector_version, protocol_version, cert_serial, cert_fingerprint, cert_not_after,
         cert_public_key, cert_next_fingerprint, cert_next_public_key, cert_next_serial,
         cert_next_not_after, cert_next_again, status, lost_at,
         online, last_seen_at, session_started_at, host(last_ip) AS last_ip, rate_up_bps, rate_down_bps, facts,
         created_at, updated_at, deleted_at FROM machines WHERE id = $1"#),
(&["uuid"], r#"SELECT id, user_id, channel_id, channel_snapshot, enabled, address, link_hash, link_expires_at, linked_at, kinds, unread_delay_minutes, min_interval_minutes, sent_seq, last_sent_at, last_ok_at, last_error, failure_episode, failed_at, health, held, created_at, updated_at FROM notification_routes WHERE user_id = $1 ORDER BY created_at, id"#),
(&["uuid"], r#"SELECT key, value FROM user_state WHERE user_id = $1 ORDER BY key"#),
(&["uuid"], r#"SELECT kind, parent_id FROM nodes WHERE id = $1"#),
(&["uuid"], r#"SELECT m.provider_id,m.model_name FROM provider_models m JOIN providers p ON p.id=m.provider_id
            WHERE p.kind='api' AND p.deleted_at IS NULL AND m.enabled
            ORDER BY (p.id=$1) DESC NULLS LAST,p.name,m.model_name,p.id"#),
(&["uuid"], r#"SELECT n.id, n.kind, n.parent_id, n.org_id, n.path, n.name, n.owner_id, n.archived_at, n.deleted_at,
                n.revision, e.placement, t.environment_id
           FROM nodes n
           LEFT JOIN threads t ON t.node_id = n.id
           LEFT JOIN environments e ON e.id = t.environment_id
          WHERE n.id = $1 AND n.deleted_at IS NULL"#),
(&["uuid"], r#"SELECT node_id, parent_id, slug, org_kind, closed, flat FROM orgs WHERE node_id = $1"#),
(&["uuid"], r#"SELECT p.key AS idp_key, p.name AS idp_name, i.email, i.linked_at
           FROM user_identities i JOIN identity_providers p ON p.id = i.identity_provider_id
          WHERE i.user_id = $1
          ORDER BY i.linked_at, p.key"#),
(&["uuid"], r#"SELECT path FROM nodes WHERE id = $1"#),
(&["uuid"], r#"SELECT revision, id, name, owner_id, org_id, placement, home_node_id, workspace_root, config, machine_id, template_id,
                    generation, status, status_detail, facts, remove_at, deleted_at
               FROM environments WHERE id = $1"#),
(&["uuid"], r#"SELECT s.*, c.org_id, c.last_message_seq FROM chat_states s
         JOIN chats c ON c.id = s.chat_id WHERE s.user_id = $1 ORDER BY s.chat_id"#),
(&["uuid"], r#"SELECT t.node_id, t.topic_id, t.environment_id, t.workspace_dir, t.state, t.blocked_reason,
        t.source, t.links, t.work_observed,
        t.blocked_detail, t.starting_step, t.starting_step_at, t.starting_command, t.starting_behind, t.agent_id, t.provider_id, t.arrangement, t.executor, t.tool_set,
        t.current_segment_id, t.current_turn_id, t.active_continuation_id, t.execution_revision, t.next_seq, t.seq_state, t.activity_seq,
        COALESCE((SELECT jsonb_agg(notice ORDER BY position) FROM
          (SELECT notice,position FROM thread_pending_notices WHERE thread_id=t.node_id ORDER BY position LIMIT 64) head),'[]'::jsonb) AS pending_notices,
        t.usage, t.last_activity_at, t.side_of, t.side_from_turn,
        t.queue_held, t.queue_held_by, t.queue_held_at, t.queue_revision, t.side_reading,
        n.name, n.owner_id, n.org_id, n.parent_id, n.archived_at, n.deleted_at FROM threads t JOIN nodes n ON n.id = t.node_id WHERE t.node_id = $1"#),
(&["uuid"], r#"SELECT tree_seq FROM orgs WHERE node_id = $1"#),
(&["uuid"], r#"SELECT u.status, u.is_system_admin,
                ARRAY(SELECT s.org_id FROM org_suspensions s WHERE s.user_id = u.id) AS suspended_in,
                COALESCE((SELECT json_agg(domain ORDER BY domain.org_id) FROM (SELECT m.org_id, m.domain_id, d.path AS domain_path
           FROM org_members m JOIN nodes d ON d.id = m.domain_id
          WHERE m.user_id = $1 AND d.deleted_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(d.path) AND gone.deleted_at IS NOT NULL)) domain), '[]'::json) AS memberships
           FROM users u WHERE u.id = $1"#),
(&["uuid", "bigint"], r#"SELECT * FROM (SELECT id, chat_id, kind, author_id, author_thread_id, author_agent, content, reply_to_id, mentions, mentions_all, mention_targets, asked_agents, reactions, client_id, search_text, edited_at, pinned_at, pinned_by, deleted_at, deleted_by, seq_created, seq_updated, created_at FROM chat_messages WHERE chat_id = $1 ORDER BY seq_created DESC LIMIT $2) newest ORDER BY seq_created"#),
(&["uuid", "bigint", "bigint"], r#"WITH words AS (SELECT m.id,m.seq_updated,m.seq_created,m.created_at AS at,
  (SELECT string_agg(p->>'text', E'\n' ORDER BY part_index)
   FROM jsonb_array_elements(CASE WHEN jsonb_typeof(m.content)='array' THEN m.content
        ELSE COALESCE(m.content->'parts','[]'::jsonb) END) WITH ORDINALITY AS part(p,part_index)
   WHERE p->>'type'='text') AS text FROM chat_messages m
  WHERE m.chat_id=$1 AND m.kind='message' AND m.deleted_at IS NULL AND m.seq_created>$2 AND m.seq_created<=$3) SELECT count(*) FROM words WHERE btrim(COALESCE(text,''))<>''"#),
(&["uuid", "bigint", "bigint", "bigint", "bigint"], r#"WITH words AS (SELECT m.id,m.seq_updated,m.seq_created,m.created_at AS at,
  (SELECT string_agg(p->>'text', E'\n' ORDER BY part_index)
   FROM jsonb_array_elements(CASE WHEN jsonb_typeof(m.content)='array' THEN m.content
        ELSE COALESCE(m.content->'parts','[]'::jsonb) END) WITH ORDINALITY AS part(p,part_index)
   WHERE p->>'type'='text') AS text FROM chat_messages m
  WHERE m.chat_id=$1 AND m.kind='message' AND m.deleted_at IS NULL AND m.seq_created>$2 AND m.seq_created<=$3) SELECT id,seq_updated,text,at,seq_created AS ordinal FROM words
      WHERE btrim(COALESCE(text,''))<>'' AND ($4::bigint IS NULL OR seq_created<$4)
      ORDER BY seq_created DESC,id DESC LIMIT $5"#),
(&["uuid", "bigint", "bigint", "uuid", "uuid", "text", "text", "uuid", "uuid[]", "boolean", "integer", "text", "timestamp with time zone", "bigint", "jsonb", "bigint", "uuid"], r#"WITH progress AS (SELECT $11::integer kind,$12::text name,$13::timestamptz stamp,$14::bigint seq,$15::jsonb custom,$16::bigint rank,$17::uuid parent),
         custom_order AS MATERIALIZED (
            SELECT p.key::uuid parent,e.id::uuid id,MIN(e.rank)::bigint rank FROM progress q
            CROSS JOIN LATERAL jsonb_each(q.custom) p CROSS JOIN LATERAL jsonb_array_elements_text(p.value) WITH ORDINALITY e(id,rank)
            GROUP BY p.key,e.id
         ), candidate_nodes AS MATERIALIZED (
            SELECT n.* FROM nodes n  CROSS JOIN progress q  WHERE n.org_id = $1
               AND (($2::bigint IS NULL AND NOT EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.deleted_at IS NOT NULL))
                    OR n.tree_seq > $2)
               AND ($4::uuid IS NULL OR (CASE n.kind WHEN 'org' THEN 0 WHEN 'project' THEN 1 WHEN 'topic' THEN 2 ELSE 3 END,n.name COLLATE orch_navigation_en,n.id)>(q.kind,q.name COLLATE orch_navigation_en,$4))
               AND n.parent_id = $5::uuid
               AND ($6::text IS NULL OR $6='' OR position(lower($6) in lower(n.name)) > 0
                    OR position(lower($6) in lower(array_to_string(ARRAY(SELECT a.name FROM unnest(n.path) WITH ORDINALITY p(id,ord) JOIN nodes a ON a.id=p.id ORDER BY p.ord),' / '))) > 0)
               AND ($7::text IS NULL OR n.kind = $7)
               AND ($8::uuid IS NULL OR $8 = ANY(n.path))
               AND ($9::uuid[] IS NULL OR n.id = ANY($9))
               AND (NOT $10::boolean OR n.kind<>'thread') ORDER BY CASE n.kind WHEN 'org' THEN 0 WHEN 'project' THEN 1 WHEN 'topic' THEN 2 ELSE 3 END,n.name COLLATE orch_navigation_en,n.id LIMIT $3
         ), document_counts AS (
            SELECT d.node_id, count(*) AS docs FROM documents d
             JOIN candidate_nodes selected ON selected.id = d.node_id
             WHERE d.org_id = $1 AND d.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM permission_rows r
                                WHERE r.object_kind = 'document' AND r.object_id = d.id
                                  AND r.page = 'live' AND r.permission = 'doc.view' AND NOT r.inherit)
             GROUP BY d.node_id
         ), shortcut_counts AS (
            SELECT s.node_id, count(*) AS shortcuts FROM shortcuts s
             JOIN candidate_nodes selected ON selected.id = s.node_id
             GROUP BY s.node_id
         )
         SELECT n.id, n.kind, n.parent_id, n.name, n.owner_id, n.color, n.custom_color, COALESCE(dc.docs, 0) AS docs,
                COALESCE(sc.shortcuts, 0) AS shortcuts,
                COALESCE(ds.seq, 0) AS docs_seq,
                CASE WHEN n.kind = 'org' THEN (SELECT string_agg(o.slug, '.' ORDER BY p.ord) FROM unnest(n.path) WITH ORDINALITY p(id, ord) JOIN orgs o ON o.node_id = p.id) END AS address,
                EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
                EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.deleted_at IS NOT NULL) AS deleted,
                n.tree_seq, GREATEST(n.activity_at,n.updated_at,n.created_at,th.last_activity_at) AS activity_at,
                t.status AS topic_status,
                COALESCE((SELECT array_agg(tt.tag_id ORDER BY tt.tag_id) FROM node_tags tt WHERE tt.node_id = n.id),
                         ARRAY[]::uuid[]) AS tag_ids,
                th.state, th.blocked_reason, th.blocked_detail,
                CASE WHEN th.node_id IS NOT NULL THEN jsonb_build_object(
    'uncommitted', th.work_observed -> 'uncommitted', 'unpushed', th.work_observed -> 'unpushed',
    'as_of', th.work_observed -> 'as_of',
    'stale', COALESCE((th.work_observed ->> 'stale')::boolean, false) OR
        (th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)),
    'reason', CASE WHEN th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)
        THEN to_jsonb('source_offline'::text) ELSE th.work_observed -> 'reason' END,
    'failed', COALESCE((SELECT CASE WHEN last_turn.state = 'failed' THEN
        NOT COALESCE((SELECT max(i.seq_created) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created>0)
            > COALESCE(NULLIF(last_turn.completed_seq,0),last_turn.seq_updated),false)
        AND NOT COALESCE((SELECT max(i.created_at) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created=0)
            > last_turn.completed_at,false) ELSE false END
        FROM turns last_turn WHERE last_turn.thread_id = th.node_id ORDER BY last_turn.ordinal DESC LIMIT 1), false)) END AS attention,
                (SELECT count(*) FROM approvals a WHERE a.thread_id = n.id AND a.state = 'pending') AS pending_approvals,
                th.activity_seq, th.last_activity_at,
                c.id AS chat_id, COALESCE(c.last_message_seq, 0) AS chat_seq
           FROM candidate_nodes n
           LEFT JOIN topics t ON t.node_id = n.id
           LEFT JOIN threads th ON th.node_id = n.id
           LEFT JOIN chats c ON c.node_id = n.id
           LEFT JOIN document_counts dc ON dc.node_id = n.id
           LEFT JOIN shortcut_counts sc ON sc.node_id = n.id
           LEFT JOIN document_tree_scopes ds ON ds.node_id = n.id
            CROSS JOIN progress q 
          ORDER BY CASE n.kind WHEN 'org' THEN 0 WHEN 'project' THEN 1 WHEN 'topic' THEN 2 ELSE 3 END,n.name COLLATE orch_navigation_en,n.id"#),
(&["uuid", "bigint", "bigint", "uuid", "uuid", "text", "text", "uuid", "uuid[]", "boolean", "integer", "text", "timestamp with time zone", "bigint", "jsonb", "bigint", "uuid"], r#"WITH progress AS (SELECT $11::integer kind,$12::text name,$13::timestamptz stamp,$14::bigint seq,$15::jsonb custom,$16::bigint rank,$17::uuid parent),
         custom_order AS MATERIALIZED (
            SELECT p.key::uuid parent,e.id::uuid id,MIN(e.rank)::bigint rank FROM progress q
            CROSS JOIN LATERAL jsonb_each(q.custom) p CROSS JOIN LATERAL jsonb_array_elements_text(p.value) WITH ORDINALITY e(id,rank)
            GROUP BY p.key,e.id
         ), candidate_nodes AS MATERIALIZED (
            SELECT n.* FROM nodes n  CROSS JOIN progress q  WHERE n.org_id = $1
               AND (($2::bigint IS NULL AND NOT EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.deleted_at IS NOT NULL))
                    OR n.tree_seq > $2)
               AND ($4::uuid IS NULL OR (CASE n.kind WHEN 'org' THEN 0 WHEN 'project' THEN 1 WHEN 'topic' THEN 2 ELSE 3 END>q.kind OR (CASE n.kind WHEN 'org' THEN 0 WHEN 'project' THEN 1 WHEN 'topic' THEN 2 ELSE 3 END=q.kind AND (GREATEST(n.activity_at,n.updated_at,n.created_at)<q.stamp OR (GREATEST(n.activity_at,n.updated_at,n.created_at)=q.stamp AND (n.tree_seq<q.seq OR (n.tree_seq=q.seq AND (n.name COLLATE orch_navigation_en,n.id)>(q.name COLLATE orch_navigation_en,$4))))))))
               AND n.parent_id = $5::uuid
               AND ($6::text IS NULL OR $6='' OR position(lower($6) in lower(n.name)) > 0
                    OR position(lower($6) in lower(array_to_string(ARRAY(SELECT a.name FROM unnest(n.path) WITH ORDINALITY p(id,ord) JOIN nodes a ON a.id=p.id ORDER BY p.ord),' / '))) > 0)
               AND ($7::text IS NULL OR n.kind = $7)
               AND ($8::uuid IS NULL OR $8 = ANY(n.path))
               AND ($9::uuid[] IS NULL OR n.id = ANY($9))
               AND (NOT $10::boolean OR n.kind<>'thread') ORDER BY CASE n.kind WHEN 'org' THEN 0 WHEN 'project' THEN 1 WHEN 'topic' THEN 2 ELSE 3 END,GREATEST(n.activity_at,n.updated_at,n.created_at) DESC,n.tree_seq DESC,n.name COLLATE orch_navigation_en,n.id LIMIT $3
         ), document_counts AS (
            SELECT d.node_id, count(*) AS docs FROM documents d
             JOIN candidate_nodes selected ON selected.id = d.node_id
             WHERE d.org_id = $1 AND d.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM permission_rows r
                                WHERE r.object_kind = 'document' AND r.object_id = d.id
                                  AND r.page = 'live' AND r.permission = 'doc.view' AND NOT r.inherit)
             GROUP BY d.node_id
         ), shortcut_counts AS (
            SELECT s.node_id, count(*) AS shortcuts FROM shortcuts s
             JOIN candidate_nodes selected ON selected.id = s.node_id
             GROUP BY s.node_id
         )
         SELECT n.id, n.kind, n.parent_id, n.name, n.owner_id, n.color, n.custom_color, COALESCE(dc.docs, 0) AS docs,
                COALESCE(sc.shortcuts, 0) AS shortcuts,
                COALESCE(ds.seq, 0) AS docs_seq,
                CASE WHEN n.kind = 'org' THEN (SELECT string_agg(o.slug, '.' ORDER BY p.ord) FROM unnest(n.path) WITH ORDINALITY p(id, ord) JOIN orgs o ON o.node_id = p.id) END AS address,
                EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
                EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.deleted_at IS NOT NULL) AS deleted,
                n.tree_seq, GREATEST(n.activity_at,n.updated_at,n.created_at,th.last_activity_at) AS activity_at,
                t.status AS topic_status,
                COALESCE((SELECT array_agg(tt.tag_id ORDER BY tt.tag_id) FROM node_tags tt WHERE tt.node_id = n.id),
                         ARRAY[]::uuid[]) AS tag_ids,
                th.state, th.blocked_reason, th.blocked_detail,
                CASE WHEN th.node_id IS NOT NULL THEN jsonb_build_object(
    'uncommitted', th.work_observed -> 'uncommitted', 'unpushed', th.work_observed -> 'unpushed',
    'as_of', th.work_observed -> 'as_of',
    'stale', COALESCE((th.work_observed ->> 'stale')::boolean, false) OR
        (th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)),
    'reason', CASE WHEN th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)
        THEN to_jsonb('source_offline'::text) ELSE th.work_observed -> 'reason' END,
    'failed', COALESCE((SELECT CASE WHEN last_turn.state = 'failed' THEN
        NOT COALESCE((SELECT max(i.seq_created) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created>0)
            > COALESCE(NULLIF(last_turn.completed_seq,0),last_turn.seq_updated),false)
        AND NOT COALESCE((SELECT max(i.created_at) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created=0)
            > last_turn.completed_at,false) ELSE false END
        FROM turns last_turn WHERE last_turn.thread_id = th.node_id ORDER BY last_turn.ordinal DESC LIMIT 1), false)) END AS attention,
                (SELECT count(*) FROM approvals a WHERE a.thread_id = n.id AND a.state = 'pending') AS pending_approvals,
                th.activity_seq, th.last_activity_at,
                c.id AS chat_id, COALESCE(c.last_message_seq, 0) AS chat_seq
           FROM candidate_nodes n
           LEFT JOIN topics t ON t.node_id = n.id
           LEFT JOIN threads th ON th.node_id = n.id
           LEFT JOIN chats c ON c.node_id = n.id
           LEFT JOIN document_counts dc ON dc.node_id = n.id
           LEFT JOIN shortcut_counts sc ON sc.node_id = n.id
           LEFT JOIN document_tree_scopes ds ON ds.node_id = n.id
            CROSS JOIN progress q 
          ORDER BY CASE n.kind WHEN 'org' THEN 0 WHEN 'project' THEN 1 WHEN 'topic' THEN 2 ELSE 3 END,GREATEST(n.activity_at,n.updated_at,n.created_at) DESC,n.tree_seq DESC,n.name COLLATE orch_navigation_en,n.id"#),
(&["uuid", "bigint", "bigint", "uuid", "uuid", "text", "text", "uuid", "uuid[]", "boolean", "integer", "text", "timestamp with time zone", "bigint", "jsonb", "bigint", "uuid"], r#"WITH progress AS (SELECT $11::integer kind,$12::text name,$13::timestamptz stamp,$14::bigint seq,$15::jsonb custom,$16::bigint rank,$17::uuid parent),
         custom_order AS MATERIALIZED (
            SELECT p.key::uuid parent,e.id::uuid id,MIN(e.rank)::bigint rank FROM progress q
            CROSS JOIN LATERAL jsonb_each(q.custom) p CROSS JOIN LATERAL jsonb_array_elements_text(p.value) WITH ORDINALITY e(id,rank)
            GROUP BY p.key,e.id
         ), candidate_nodes AS MATERIALIZED (
            SELECT n.* FROM nodes n  CROSS JOIN progress q  WHERE n.org_id = $1
               AND (($2::bigint IS NULL AND NOT EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.deleted_at IS NOT NULL))
                    OR n.tree_seq > $2)
               AND ($4::uuid IS NULL OR n.id>$4)
               AND $5::uuid IS NULL
               AND ($6::text IS NULL OR $6='' OR position(lower($6) in lower(n.name)) > 0
                    OR position(lower($6) in lower(array_to_string(ARRAY(SELECT a.name FROM unnest(n.path) WITH ORDINALITY p(id,ord) JOIN nodes a ON a.id=p.id ORDER BY p.ord),' / '))) > 0)
               AND ($7::text IS NULL OR n.kind = $7)
               AND ($8::uuid IS NULL OR $8 = ANY(n.path))
               AND ($9::uuid[] IS NULL OR n.id = ANY($9))
               AND (NOT $10::boolean OR n.kind<>'thread') ORDER BY n.id LIMIT $3
         ), document_counts AS (
            SELECT d.node_id, count(*) AS docs FROM documents d
             JOIN candidate_nodes selected ON selected.id = d.node_id
             WHERE d.org_id = $1 AND d.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM permission_rows r
                                WHERE r.object_kind = 'document' AND r.object_id = d.id
                                  AND r.page = 'live' AND r.permission = 'doc.view' AND NOT r.inherit)
             GROUP BY d.node_id
         ), shortcut_counts AS (
            SELECT s.node_id, count(*) AS shortcuts FROM shortcuts s
             JOIN candidate_nodes selected ON selected.id = s.node_id
             GROUP BY s.node_id
         )
         SELECT n.id, n.kind, n.parent_id, n.name, n.owner_id, n.color, n.custom_color, COALESCE(dc.docs, 0) AS docs,
                COALESCE(sc.shortcuts, 0) AS shortcuts,
                COALESCE(ds.seq, 0) AS docs_seq,
                CASE WHEN n.kind = 'org' THEN (SELECT string_agg(o.slug, '.' ORDER BY p.ord) FROM unnest(n.path) WITH ORDINALITY p(id, ord) JOIN orgs o ON o.node_id = p.id) END AS address,
                EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
                EXISTS (SELECT 1 FROM nodes a WHERE a.id = ANY(n.path) AND a.deleted_at IS NOT NULL) AS deleted,
                n.tree_seq, GREATEST(n.activity_at,n.updated_at,n.created_at,th.last_activity_at) AS activity_at,
                t.status AS topic_status,
                COALESCE((SELECT array_agg(tt.tag_id ORDER BY tt.tag_id) FROM node_tags tt WHERE tt.node_id = n.id),
                         ARRAY[]::uuid[]) AS tag_ids,
                th.state, th.blocked_reason, th.blocked_detail,
                CASE WHEN th.node_id IS NOT NULL THEN jsonb_build_object(
    'uncommitted', th.work_observed -> 'uncommitted', 'unpushed', th.work_observed -> 'unpushed',
    'as_of', th.work_observed -> 'as_of',
    'stale', COALESCE((th.work_observed ->> 'stale')::boolean, false) OR
        (th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)),
    'reason', CASE WHEN th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)
        THEN to_jsonb('source_offline'::text) ELSE th.work_observed -> 'reason' END,
    'failed', COALESCE((SELECT CASE WHEN last_turn.state = 'failed' THEN
        NOT COALESCE((SELECT max(i.seq_created) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created>0)
            > COALESCE(NULLIF(last_turn.completed_seq,0),last_turn.seq_updated),false)
        AND NOT COALESCE((SELECT max(i.created_at) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created=0)
            > last_turn.completed_at,false) ELSE false END
        FROM turns last_turn WHERE last_turn.thread_id = th.node_id ORDER BY last_turn.ordinal DESC LIMIT 1), false)) END AS attention,
                (SELECT count(*) FROM approvals a WHERE a.thread_id = n.id AND a.state = 'pending') AS pending_approvals,
                th.activity_seq, th.last_activity_at,
                c.id AS chat_id, COALESCE(c.last_message_seq, 0) AS chat_seq
           FROM candidate_nodes n
           LEFT JOIN topics t ON t.node_id = n.id
           LEFT JOIN threads th ON th.node_id = n.id
           LEFT JOIN chats c ON c.node_id = n.id
           LEFT JOIN document_counts dc ON dc.node_id = n.id
           LEFT JOIN shortcut_counts sc ON sc.node_id = n.id
           LEFT JOIN document_tree_scopes ds ON ds.node_id = n.id
            CROSS JOIN progress q 
          ORDER BY n.id"#),
(&["uuid", "boolean"], r#"SELECT n.id FROM nodes n
          WHERE n.parent_id IS NULL AND n.kind = 'org' AND n.deleted_at IS NULL
            AND ($2 OR EXISTS (SELECT 1 FROM org_members m WHERE m.org_id = n.id AND m.user_id = $1)
                 OR n.owner_id = $1
                 OR EXISTS (SELECT 1 FROM permission_entries e
                             WHERE e.object_kind = 'node' AND e.object_id = n.id AND e.page = 'live'
                               AND e.permission = 'access.own' AND e.removed_at IS NULL
                               AND e.holder_kind = 'user' AND e.holder_id = $1))
          ORDER BY (n.id IS NOT DISTINCT FROM (SELECT personal_org_id FROM users WHERE id = $1)) DESC,
                   n.created_at, n.id"#),
(&["uuid", "bytea", "uuid", "timestamp with time zone"], r#"INSERT INTO known_devices (id, mark_hash, user_id, first_at, last_at)
         VALUES ($1, $2, $3, $4, $4)
         ON CONFLICT (mark_hash, user_id) DO UPDATE SET last_at = EXCLUDED.last_at
         RETURNING id"#),
(&["uuid", "text"], r#"SELECT model_name, display_name, parameters, provider_option_layers(provider_id, groups) AS option_layers, groups, enabled FROM provider_models
              WHERE provider_id = $1 AND model_name = $2"#),
(&["uuid", "text"], r#"SELECT pm.provider_id, pm.display_name, pm.parameters, pm.groups, provider_option_layers(pm.provider_id, pm.groups)
           FROM threads th
           JOIN provider_models pm ON pm.provider_id = th.provider_id AND pm.model_name = $2
          WHERE th.node_id = $1"#),
(&["uuid", "text"], r#"SELECT value FROM user_state WHERE user_id=$1 AND key=$2"#),
(&["uuid", "text", "jsonb", "boolean", "uuid", "timestamp with time zone"], r#"INSERT INTO settings (node_id, key, value, locked, revision, updated_by, updated_at)
         VALUES ($1, $2, $3, $4, 1, $5, $6)
         ON CONFLICT DO NOTHING
         RETURNING node_id, key, value, locked, revision, updated_by, updated_at"#),
(&["uuid", "text", "uuid", "bigint", "text[]"], r#"SELECT n.id, n.kind, n.parent_id, n.org_id, n.path, n.name, n.owner_id, n.archived_at,
                n.deleted_at, n.revision, e.placement, t.environment_id
           FROM nodes n LEFT JOIN threads t ON t.node_id=n.id
           LEFT JOIN environments e ON e.id=t.environment_id
          WHERE n.parent_id=$1 AND n.deleted_at IS NULL
            AND (($2::text IS NULL AND NOT n.unlisted) OR n.kind=$2)
            AND ($3::uuid IS NULL OR n.id>$3) AND -- The direct predicate exposes one selective index condition; the array predicate keeps every literal term.
(cardinality($5::text[])=0 OR
 (n.name ILIKE ($5::text[])[1] AND n.name ILIKE ALL($5::text[])))

          ORDER BY n.id LIMIT $4"#),
(&["uuid", "text[]"], r#"-- $2 is every kind (NULL) or only the resource kinds a resource list shows: then neither places, documents nor chats are
-- seeds; the homes of those resources and the places above them come with the resources, and the places of their tags here.
SELECT 'node'::text kind, n.id FROM nodes n WHERE $2::text[] IS NULL AND n.kind <> 'thread' AND n.deleted_at IS NULL
  AND ($1::uuid IS NULL OR n.path @> ARRAY[$1::uuid])
UNION
SELECT 'node', id FROM nodes WHERE $2::text[] IS NULL AND id = $1 AND deleted_at IS NULL
UNION
SELECT 'node', n.id FROM (
  SELECT object_id FROM permission_rows WHERE object_kind = 'node' AND page = 'live'
  UNION SELECT object_id FROM permission_entries WHERE object_kind = 'node' AND page = 'live'
    AND permission <> 'access.own' AND removed_at IS NULL
) custom JOIN nodes n ON n.id = custom.object_id WHERE $2::text[] IS NULL AND n.kind = 'thread' AND n.deleted_at IS NULL
  AND ($1::uuid IS NULL OR n.path @> ARRAY[$1::uuid])
UNION
SELECT seed.kind, seed.id FROM documents d JOIN nodes n ON n.id = d.node_id
  CROSS JOIN LATERAL (VALUES ('node', d.node_id), ('document', d.id)) seed(kind,id)
  WHERE $2::text[] IS NULL AND d.deleted_at IS NULL AND ($1::uuid IS NULL OR n.path @> ARRAY[$1::uuid])
UNION
SELECT 'node', n.id FROM resource_tags rt JOIN tags tag ON tag.id = rt.tag_id JOIN nodes n ON n.id = tag.node_id
  WHERE rt.resource_kind = ANY($2::text[]) AND n.deleted_at IS NULL
UNION
SELECT 'environment', e.id FROM environments e WHERE ($2::text[] IS NULL OR 'environment' = ANY($2::text[]))
  AND e.deleted_at IS NULL AND ($1::uuid IS NULL
  OR EXISTS (SELECT 1 FROM threads t JOIN nodes n ON n.id=t.node_id
      WHERE t.environment_id=e.id AND n.path @> ARRAY[$1::uuid] AND n.deleted_at IS NULL))
UNION
SELECT 'provider', id FROM providers WHERE ($2::text[] IS NULL OR 'provider' = ANY($2::text[])) AND $1::uuid IS NULL AND deleted_at IS NULL
UNION
SELECT 'host', h.id FROM hosts h JOIN machines m ON m.id = h.machine_id WHERE ($2::text[] IS NULL OR 'host' = ANY($2::text[]))
  AND $1::uuid IS NULL AND m.deleted_at IS NULL
UNION
SELECT 'template', id FROM env_templates WHERE ($2::text[] IS NULL OR 'template' = ANY($2::text[])) AND $1::uuid IS NULL AND deleted_at IS NULL
UNION
SELECT 'mount', id FROM mounts WHERE ($2::text[] IS NULL OR 'mount' = ANY($2::text[])) AND $1::uuid IS NULL AND deleted_at IS NULL
UNION
SELECT 'machine', id FROM machines WHERE ($2::text[] IS NULL OR 'machine' = ANY($2::text[])) AND $1::uuid IS NULL AND deleted_at IS NULL
UNION
SELECT 'agent', id FROM agents WHERE ($2::text[] IS NULL OR 'agent' = ANY($2::text[])) AND $1::uuid IS NULL AND deleted_at IS NULL
UNION
SELECT 'mcp_server', id FROM mcp_servers WHERE ($2::text[] IS NULL OR 'mcp_server' = ANY($2::text[])) AND $1::uuid IS NULL
  AND deleted_at IS NULL AND environment_id IS NULL
UNION
SELECT 'skill', id FROM skills WHERE ($2::text[] IS NULL OR 'skill' = ANY($2::text[])) AND $1::uuid IS NULL AND deleted_at IS NULL
UNION
SELECT 'chat', c.id FROM chats c JOIN nodes home ON home.id=COALESCE(c.home_id,c.org_id) WHERE $2::text[] IS NULL
  AND c.node_id IS NULL AND ($1::uuid IS NULL OR home.path @> ARRAY[$1::uuid])

UNION
SELECT 'pool', id FROM pools WHERE ($2::text[] IS NULL OR 'pool' = ANY($2::text[])) AND $1::uuid IS NULL AND deleted_at IS NULL
"#),
(&["uuid", "text[]"], r#"SELECT id, user_id, node_id, kind, target_id, position::text AS position, view FROM shortcuts
          WHERE user_id = $1 AND node_id IS NULL AND kind = ANY($2) ORDER BY position, kind, target_id"#),
(&["uuid", "timestamp with time zone"], r#"SELECT CASE WHEN u.is_system_admin THEN true
         ELSE EXISTS (SELECT 1 FROM access_holders(u.id, $2, false) h JOIN nodes n ON n.id=h.id
           WHERE h.kind = 'role' AND h.role = 'admin'
             AND NOT COALESCE(u.personal_org_id=ANY(n.path),false)
             AND NOT COALESCE(u.service_org_id=ANY(n.path),false)) END
         FROM users u WHERE u.id = $1 AND u.status = 'active'"#),
(&["uuid", "timestamp with time zone"], r#"SELECT DISTINCT origin.id FROM chats c LEFT JOIN nodes place ON place.id=c.node_id
           JOIN permission_entries e ON e.holder_kind='agents' AND e.removed_at IS NULL
             AND (e.expires_at IS NULL OR e.expires_at>$2) AND e.permission IN ('chat.view','chat.interact')
             AND (e.object_kind='chat' AND e.object_id=c.id OR e.object_kind='node' AND e.object_id=ANY(place.path))
           JOIN nodes origin ON origin.kind='thread' AND origin.deleted_at IS NULL AND e.holder_id=ANY(origin.path)
          WHERE c.id=$1
         UNION SELECT author_thread_id FROM chat_messages WHERE chat_id=$1 AND author_thread_id IS NOT NULL
         UNION SELECT thread_id FROM chat_agent_posting WHERE chat_id=$1 ORDER BY 1"#),
(&["uuid", "timestamp with time zone"], r#"SELECT t.email FROM email_tokens t JOIN users u ON u.id = t.user_id
          WHERE t.user_id = $1 AND t.purpose = 'verify_email' AND t.used_at IS NULL AND t.expires_at > $2
            AND (u.email IS NULL OR lower(u.email) <> lower(t.email))
          ORDER BY t.created_at DESC, t.id DESC
          LIMIT 1"#),
(&["uuid", "timestamp with time zone"], r#"WITH available AS (SELECT id FROM users WHERE id=$1 FOR NO KEY UPDATE SKIP LOCKED)
                 UPDATE users SET last_seen_at=GREATEST(last_seen_at,$2) WHERE id IN(SELECT id FROM available)"#),
(&["uuid", "timestamp with time zone"], r#"WITH expired AS MATERIALIZED (
        SELECT token_hash FROM access_tokens WHERE session_id=$1 AND expires_at<=$2
        FOR UPDATE SKIP LOCKED
    ) DELETE FROM access_tokens a USING expired e WHERE a.token_hash=e.token_hash"#),
(&["uuid", "timestamp with time zone", "bigint"], r#"DELETE FROM known_devices
          WHERE user_id = $1
            AND (last_at <= $2
                 OR id IN (SELECT id FROM known_devices WHERE user_id = $1
                            ORDER BY last_at DESC, id DESC OFFSET $3))"#),
(&["uuid", "timestamp with time zone", "boolean"], r#"/* Effective holder identities and their validity interval. */
         
         SELECT
                COALESCE(array_agg(kind ORDER BY kind, id), '{}') AS kinds,
                COALESCE(array_agg(id ORDER BY kind, id), '{}') AS ids,
                COALESCE(array_agg(role ORDER BY kind, id), '{}') AS roles,
                (SELECT oid::int8 FROM pg_database WHERE datname = current_database()) AS database,
                pg_current_snapshot()::text AS snapshot,
                -- Kept unless this transaction has changed a row the sets come from (its triggers have recorded that
                -- before this statement; such a change is visible here and nowhere else), or unless a later change of
                -- it could go unseen by the check above. A row lock (a request locks its own credential first) gives a
                -- transaction an identifier without changing anything; an identifier at or past the horizon of the
                -- snapshot is one by which the check above sees every later change of this transaction.
                (pg_current_xact_id_if_assigned() IS NULL
                 OR (pg_current_xact_id_if_assigned() >= pg_snapshot_xmax(pg_current_snapshot())
                     AND NOT EXISTS (SELECT 1 FROM access_changes c
                                      WHERE c.xid = pg_current_xact_id_if_assigned()))) AS keepable,
                greatest(
                  (SELECT max(expires_at) FROM node_roles
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND expires_at <= $2),
                  (SELECT max(expires_at) FROM permission_entries
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND object_kind IN ('system','node')
                      AND expires_at <= $2)) AS valid_from,
                least(
                  (SELECT min(expires_at) FROM node_roles
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND expires_at > $2),
                  (SELECT min(expires_at) FROM permission_entries
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND object_kind IN ('system','node')
                      AND expires_at > $2)) AS valid_until
           FROM access_holders($1, $2, $3) "#),
(&["uuid", "timestamp with time zone", "boolean", "text", "bigint"], r#"/* Effective holder identities and their validity interval. */
         WITH kept AS MATERIALIZED (
             SELECT $4::text IS NOT NULL
                AND COALESCE((SELECT oid::int8 FROM pg_database WHERE datname = current_database()) = $5, false)
                AND pg_snapshot_xmin($4::pg_snapshot) > COALESCE((SELECT floor FROM access_changes_floor WHERE id), '0'::xid8)
                AND pg_snapshot_xmax($4::pg_snapshot) <= pg_snapshot_xmax(pg_current_snapshot())
                AND NOT EXISTS (SELECT 1 FROM pg_snapshot_xip(pg_current_snapshot()) AS running(xid)
                                 WHERE pg_visible_in_snapshot(running.xid, $4::pg_snapshot))
                AND NOT EXISTS (SELECT 1 FROM access_changes c WHERE c.xid >= pg_snapshot_xmax($4::pg_snapshot))
                AND NOT EXISTS (SELECT 1 FROM access_changes c
                                 WHERE c.xid = ANY (ARRAY(SELECT pg_snapshot_xip($4::pg_snapshot)))) AS holds
         )
         SELECT
                COALESCE(array_agg(kind ORDER BY kind, id), '{}') AS kinds,
                COALESCE(array_agg(id ORDER BY kind, id), '{}') AS ids,
                COALESCE(array_agg(role ORDER BY kind, id), '{}') AS roles,
                (SELECT oid::int8 FROM pg_database WHERE datname = current_database()) AS database,
                pg_current_snapshot()::text AS snapshot,
                -- Kept unless this transaction has changed a row the sets come from (its triggers have recorded that
                -- before this statement; such a change is visible here and nowhere else), or unless a later change of
                -- it could go unseen by the check above. A row lock (a request locks its own credential first) gives a
                -- transaction an identifier without changing anything; an identifier at or past the horizon of the
                -- snapshot is one by which the check above sees every later change of this transaction.
                (pg_current_xact_id_if_assigned() IS NULL
                 OR (pg_current_xact_id_if_assigned() >= pg_snapshot_xmax(pg_current_snapshot())
                     AND NOT EXISTS (SELECT 1 FROM access_changes c
                                      WHERE c.xid = pg_current_xact_id_if_assigned()))) AS keepable,
                greatest(
                  (SELECT max(expires_at) FROM node_roles
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND expires_at <= $2),
                  (SELECT max(expires_at) FROM permission_entries
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND object_kind IN ('system','node')
                      AND expires_at <= $2)) AS valid_from,
                least(
                  (SELECT min(expires_at) FROM node_roles
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND expires_at > $2),
                  (SELECT min(expires_at) FROM permission_entries
                    WHERE removed_at IS NULL AND expires_at IS NOT NULL AND object_kind IN ('system','node')
                      AND expires_at > $2)) AS valid_until
           FROM access_holders($1, $2, $3) LIMIT (SELECT CASE WHEN holds THEN 0 ELSE 1 END FROM kept)"#),
(&["uuid", "timestamp with time zone", "text", "uuid", "text", "boolean", "boolean", "text", "uuid", "uuid", "uuid", "uuid", "text", "jsonb", "text", "text", "text", "text", "uuid[]", "uuid", "boolean"], r#"INSERT INTO audit_log (id, at, actor_kind, actor_id, action, history, override, object_kind, object_id,
                                node_id, org_id, environment_id, summary, details, ip, user_agent, request_id,object_name,scope_node_ids,for_user_id,as_admin)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15::inet, $16, $17,$18,$19,$20,$21)
         ON CONFLICT (actor_id,object_kind,object_id,((at AT TIME ZONE 'UTC')::date)) WHERE action='deleted.inspected' DO NOTHING"#),
(&["uuid", "timestamp with time zone", "text[]", "uuid[]", "text[]", "boolean", "uuid[]"], r#"WITH held AS MATERIALIZED (
        SELECT * FROM unnest($3::text[],$4::uuid[],$5::text[]) AS given(kind,id,role) WHERE $6
        UNION ALL SELECT * FROM access_holders($1,$2,false) WHERE NOT $6
      ), entries AS MATERIALIZED (
        SELECT e.object_kind,e.object_id,e.holder_kind,e.holder_id,e.holder_role
          FROM held h CROSS JOIN LATERAL (
            -- Keep the lookup on each held identity instead of scanning other teams' entries.
            SELECT e.object_kind,e.object_id,e.holder_kind,e.holder_id,e.holder_role
              FROM permission_entries e WHERE e.holder_kind=h.kind AND e.holder_id=h.id
               AND e.removed_at IS NULL AND (e.expires_at IS NULL OR e.expires_at>$2)
               AND (NOT $6 OR e.holder_id=ANY($7::uuid[]))
             OFFSET 0
          ) e WHERE h.kind IN ('user','group','members')
        UNION
        SELECT e.object_kind,e.object_id,e.holder_kind,e.holder_id,e.holder_role
          FROM permission_entries e WHERE e.holder_kind IN ('role','everyone') AND e.removed_at IS NULL
           AND (e.expires_at IS NULL OR e.expires_at>$2)
      ), objects AS (
        SELECT 'node'::text kind,id,id place,org_id,owner_id FROM nodes WHERE deleted_at IS NULL
        UNION ALL SELECT 'document',id,node_id,org_id,owner_id FROM documents WHERE deleted_at IS NULL
        UNION ALL SELECT 'document_container',id,node_id,org_id,owner_id FROM document_containers WHERE deleted_at IS NULL
        UNION ALL SELECT 'chat',id,COALESCE(node_id,home_id,org_id),org_id,NULL FROM chats
        UNION ALL SELECT 'provider',id,home_id,org_id,owner_id FROM providers WHERE deleted_at IS NULL
        UNION ALL SELECT 'agent',id,home_id,org_id,owner_id FROM agents WHERE deleted_at IS NULL
        UNION ALL SELECT 'environment',id,home_node_id,org_id,owner_id FROM environments WHERE deleted_at IS NULL
        UNION ALL SELECT 'host',h.id,h.home_id,h.org_id,h.owner_id FROM hosts h JOIN machines m ON m.id=h.machine_id WHERE m.deleted_at IS NULL
        UNION ALL SELECT 'template',id,home_id,org_id,owner_id FROM env_templates WHERE deleted_at IS NULL
        UNION ALL SELECT 'mcp_server',id,home_id,org_id,owner_id FROM mcp_servers WHERE deleted_at IS NULL
        UNION ALL SELECT 'mount',id,home_id,org_id,owner_id FROM mounts WHERE deleted_at IS NULL
        UNION ALL SELECT 'skill',id,home_id,org_id,owner_id FROM skills WHERE deleted_at IS NULL
        UNION ALL SELECT 'pool',id,home_id,org_id,owner_id FROM pools WHERE deleted_at IS NULL
        UNION ALL SELECT 'machine',id,home_id,org_id,owner_id FROM machines WHERE deleted_at IS NULL
      ), seeds AS (
        SELECT m.org_id place FROM org_members m WHERE m.user_id=$1
        UNION SELECT n.id FROM held h JOIN nodes n ON n.id=h.id WHERE h.kind IN ('role','visible','reachable')
        UNION SELECT COALESCE(o.place,o.org_id) FROM objects o WHERE o.owner_id=$1
        UNION SELECT COALESCE(o.place,o.org_id) FROM entries e JOIN objects o ON o.kind=e.object_kind AND o.id=e.object_id
          WHERE (EXISTS (SELECT 1 FROM held h WHERE
                 (e.holder_kind=h.kind AND e.holder_id=h.id AND e.holder_kind IN ('user','group','members'))
                 OR (e.holder_kind='role' AND h.kind IN ('role','visible') AND h.id=COALESCE(e.holder_id,o.place)
                     AND array_position(ARRAY['viewer','interactor','developer','admin'],h.role)>=array_position(ARRAY['viewer','interactor','developer','admin'],e.holder_role)))
                 OR e.holder_kind='everyone')
        UNION SELECT c.org_id FROM chat_members cm JOIN chats c ON c.id=cm.chat_id WHERE cm.user_id=$1 AND cm.left_at IS NULL
      ), roots AS (
        SELECT DISTINCT n.path[1] root FROM seeds s JOIN nodes n ON n.id=s.place WHERE n.deleted_at IS NULL
      )
      SELECT DISTINCT n.id FROM nodes n JOIN roots r ON n.path[1]=r.root
        WHERE n.kind='org' AND n.deleted_at IS NULL
"#),
(&["uuid", "timestamp with time zone", "timestamp with time zone"], r#"UPDATE sessions s SET last_used_at=GREATEST(s.last_used_at,$2),expires_at=GREATEST(s.expires_at,$3)
          FROM users u WHERE s.id=$1 AND u.id=s.user_id AND u.status='active'
            AND s.revoked_at IS NULL AND s.expires_at>$2"#),
(&["uuid", "timestamp with time zone", "uuid", "timestamp with time zone", "boolean", "text[]", "bigint"], r#"WITH scoped AS (
            SELECT a.*, COALESCE(n.parent_id, s.home_node_id) AS parent_id,
                   COALESCE(n.kind, NULLIF(a.object_kind, 'node'), 'thread') AS node_kind,
                   (n.id IS NULL OR EXISTS (SELECT 1 FROM nodes d WHERE d.id = ANY(n.path) AND d.deleted_at IS NOT NULL)) AS node_removed
              FROM audit_log a
              LEFT JOIN nodes n ON n.id = a.node_id
              LEFT JOIN audit_object_state s ON s.object_kind = 'node' AND s.object_id = a.node_id
             WHERE (a.node_id = $1 OR COALESCE(n.parent_id, s.home_node_id) = $1
                    OR (a.action='thread.moved' AND (a.details->>'from'=$1::text OR a.details->>'to'=$1::text))
                    OR n.parent_id IN (SELECT f.id FROM nodes f JOIN nodes p ON p.id = $1 AND p.kind = 'project'
                                        WHERE f.kind = 'project' AND f.deleted_at IS NULL AND f.path @> ARRAY[$1]::uuid[]))
               AND ($2::timestamptz IS NULL OR a.at > $2)
               AND a.action = ANY($6)
               AND (NOT $5 OR COALESCE(a.details->>'page', '') <> 'defaults')
         ), grouped AS (
            SELECT scoped.*,
                   row_number() OVER acts AS ordinal,
                   count(*) OVER acts AS count
              FROM scoped
              WINDOW acts AS (PARTITION BY
                CASE WHEN $5 THEN actor_kind ELSE id::text END,
                CASE WHEN $5 THEN actor_id END,
                CASE WHEN $5 THEN action END,
                CASE WHEN $5 THEN COALESCE(CASE WHEN action LIKE 'permission.%' THEN node_id ELSE object_id END, node_id) END,
                CASE WHEN $5 THEN date_trunc('hour', at AT TIME ZONE 'UTC') END
                ORDER BY at DESC, id DESC ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING)
         )
         SELECT id, at, actor_kind, actor_id, action, history, override, object_kind, object_id,
                node_id, summary, CASE WHEN jsonb_typeof(a.details #> '{upload,files}')='array' THEN jsonb_set(a.details,'{upload}',(a.details->'upload') || jsonb_build_object('file_count',COALESCE((a.details #>> '{upload,file_count}')::bigint,jsonb_array_length(a.details #> '{upload,files}')),'files_paged',true,'files',COALESCE((SELECT jsonb_agg((a.details #> '{upload,files}')->i ORDER BY i) FROM generate_series(0,LEAST(jsonb_array_length(a.details #> '{upload,files}')-1,(0)+(2)-1)) AS i), '[]'::jsonb))) ELSE a.details END AS details, host(ip) AS ip, count, parent_id, node_kind, node_removed
           FROM grouped a
          WHERE ordinal = 1 AND ($3::uuid IS NULL OR (at, id) < ($4, $3))
          ORDER BY at DESC, id DESC LIMIT $7"#),
(&["uuid", "uuid"], r#"SELECT content, delivery, review_comments, native_action, updated_at FROM drafts WHERE user_id = $1 AND thread_id = $2"#),
(&["uuid", "uuid"], r#"SELECT draft, draft_reply_to, updated_at FROM chat_states
          WHERE user_id = $1 AND chat_id = $2 AND draft IS NOT NULL"#),
(&["uuid", "uuid"], r#"SELECT s.*, c.org_id, c.last_message_seq FROM chat_states s
         JOIN chats c ON c.id = s.chat_id WHERE s.user_id = $1 AND s.chat_id = $2"#),
(&["uuid", "uuid"], r#"SELECT s.node_id, s.level, s.source FROM subscriptions s JOIN nodes n ON n.id = s.node_id
          WHERE s.user_id = $1 AND n.deleted_at IS NULL AND ($2::uuid IS NULL OR n.org_id = $2)
          ORDER BY s.node_id"#),
(&["uuid", "uuid"], r#"SELECT t.node_id, t.topic_id, t.environment_id, t.workspace_dir, t.state, t.blocked_reason,
        t.source, t.links, t.work_observed,
        t.blocked_detail, t.starting_step, t.starting_step_at, t.starting_command, t.starting_behind, t.agent_id, t.provider_id, t.arrangement, t.executor, t.tool_set,
        t.current_segment_id, t.current_turn_id, t.active_continuation_id, t.execution_revision, t.next_seq, t.seq_state, t.activity_seq,
        COALESCE((SELECT jsonb_agg(notice ORDER BY position) FROM
          (SELECT notice,position FROM thread_pending_notices WHERE thread_id=t.node_id ORDER BY position LIMIT 64) head),'[]'::jsonb) AS pending_notices,
        t.usage, t.last_activity_at, t.side_of, t.side_from_turn,
        t.queue_held, t.queue_held_by, t.queue_held_at, t.queue_revision, t.side_reading,
        n.name, n.owner_id, n.org_id, n.parent_id, n.archived_at, n.deleted_at,t.node_id AS thread_id,c.id AS viewed_continuation_id,
    CASE WHEN $2::uuid IS NULL THEN t.execution_revision ELSE c.projection_revision END AS projection_revision,
    ($2::uuid IS NULL) AS follows_active,c.current_segment_id AS viewed_segment_id,c.queue_revision AS viewed_queue_revision,NOT EXISTS (SELECT 1 FROM thread_continuation_spans s WHERE s.continuation_id=c.id) AS no_spans,
         EXISTS (SELECT 1 FROM turns x WHERE x.thread_id=t.node_id) AS has_turns,
         EXISTS (SELECT 1 FROM thread_inputs x WHERE x.thread_id=t.node_id AND x.continuation_id=c.id
             AND x.state IN ('pending','delivering','failed')) AS has_open_inputs,
         EXISTS (SELECT 1 FROM thread_inputs x WHERE x.thread_id=t.node_id AND x.source='user' AND x.state='cancelled') AS has_retained_inputs,
         EXISTS (SELECT 1 FROM thread_prompt_versions x WHERE x.continuation_id=c.id AND x.input_id<>x.group_id) AS has_edited_prompt,
        (SELECT count(*) FROM threads neighbor JOIN nodes n ON n.id=neighbor.node_id
          WHERE neighbor.environment_id=t.environment_id AND neighbor.workspace_dir=t.workspace_dir
            AND neighbor.node_id<>t.node_id AND n.deleted_at IS NULL AND neighbor.side_of IS NULL) AS directory_threads,
        (SELECT count(*) FROM threads child JOIN nodes n ON n.id=child.node_id
          WHERE child.side_of=t.node_id AND n.deleted_at IS NULL AND n.archived_at IS NULL) AS open_sides,
        (SELECT s.orch_tools_offer FROM segments s WHERE s.id=t.current_segment_id AND s.thread_id=t.node_id
            AND s.continuation_id=t.active_continuation_id) AS accepted_tools,
        COALESCE(
                (SELECT j.id FROM jobs j WHERE (j.state IN ('queued','running') OR
                (j.kind = 'workspace_restore' AND j.state = 'failed' AND j.plan ->> 'restore_recovery_required' = 'true')) AND
             ((j.kind = 'thread_fork' AND ((j.node_id = $1 AND j.plan ->> 'result' = 'replace')
                OR j.plan ->> 'new_thread' = ($1)::text))
              OR (j.kind='thread_continuation' AND j.node_id=$1)
              OR (j.kind IN ('environment_move','environment_recreate','environment_restart','workspace_restore') AND EXISTS
                  (SELECT 1 FROM threads t WHERE t.node_id = $1 AND t.environment_id = j.environment_id))
              OR (j.kind = 'provider_recreate' AND EXISTS
                  (SELECT 1 FROM threads t WHERE t.node_id = $1 AND t.provider_id = j.provider_id))) ORDER BY j.created_at, j.id LIMIT 1),
                (SELECT preparation_job FROM thread_native_guards WHERE thread_id=$1 AND NOT ready)) AS holding_job,
        EXISTS (SELECT 1 FROM thread_goals g WHERE g.thread_id=t.node_id) AS has_goals,
        (t.provider_id IS NOT NULL AND t.agent_id IS NOT NULL
    AND EXISTS (SELECT 1 FROM usage_caps c WHERE c.enabled
        AND (c.node_id IS NULL OR c.node_id=ANY(n.path))
        AND (c.provider_id IS NULL OR c.provider_id=t.provider_id))) AS may_have_caps, (SELECT count(*) FROM input_schedules s WHERE s.state='active' AND s.deleted_at IS NULL
        AND s.target->>'kind'='thread' AND s.target->>'thread_id'=t.node_id::text) AS active_schedules,
        (SELECT topic_seq FROM topics WHERE node_id=t.topic_id) AS schedule_topic_seq,
        NOT EXISTS (SELECT 1 FROM model_call_recovery r WHERE r.node_id=t.node_id) AS no_call_recovery
        FROM threads t JOIN nodes n ON n.id = t.node_id
        JOIN thread_continuations c ON c.thread_id=t.node_id AND c.id=COALESCE($2,t.active_continuation_id)
        WHERE t.node_id=$1"#),
(&["uuid", "uuid"], r#"WITH days AS (
           SELECT CASE WHEN sum(rated_rows) > 0 THEN sum(credits) END AS credits,
                  COALESCE(sum(estimated_credits),0) AS estimated_credits,
                  COALESCE(sum(unrated_tokens),0)::bigint AS unrated_tokens
             FROM usage_daily WHERE thread_id=$1),
         turn AS (
           SELECT CASE WHEN sum(rated_rows)>0 THEN sum(credits) END AS credits,
                  COALESCE(sum(estimated_credits),0) AS estimated_credits,
                  COALESCE(sum(unrated_tokens),0)::bigint AS unrated_tokens
             FROM usage_turn_daily WHERE turn_id=$2 AND thread_id=$1)
         SELECT days.credits::text AS credits, days.estimated_credits::text AS estimated_credits,
                days.unrated_tokens, turn.credits::text AS turn_credits,
                turn.estimated_credits::text AS turn_estimated_credits, turn.unrated_tokens AS turn_unrated_tokens
           FROM days, turn"#),
(&["uuid", "uuid"], r#"WITH known AS (SELECT DISTINCT thread_id FROM thread_reads WHERE user_id=$1)
         SELECT t.node_id,t.active_continuation_id,COALESCE(r.last_read_seq,0)::bigint
         FROM known k JOIN threads t ON t.node_id=k.thread_id JOIN nodes n ON n.id=t.node_id
         JOIN thread_continuations c ON c.id=t.active_continuation_id AND c.thread_id=t.node_id
         LEFT JOIN thread_reads r ON r.user_id=$1 AND r.thread_id=t.node_id AND r.continuation_id=c.id
         WHERE n.deleted_at IS NULL AND ($2::uuid IS NULL OR n.org_id=$2) ORDER BY t.node_id"#),
(&["uuid", "uuid"], r#"WITH memberships AS (SELECT m.org_id, m.domain_id, d.path AS domain_path
           FROM org_members m JOIN nodes d ON d.id = m.domain_id
          WHERE m.user_id = $1 AND d.deleted_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(d.path) AND gone.deleted_at IS NOT NULL)),
             roots AS (SELECT ARRAY(SELECT org_id FROM memberships WHERE org_id IS DISTINCT FROM $2::uuid) AS ids),
             watched AS MATERIALIZED (
                SELECT orch_authz_saw(orch_authz_epochs(ids)) FROM roots
                 WHERE cardinality(ids)>0 AND COALESCE(current_setting('orch.authz_seen',true),'')<>''
             )
             SELECT roots.ids, (SELECT COALESCE(jsonb_agg(to_jsonb(s)), '[]'::jsonb)
               FROM settings s WHERE s.key='auth.email_code' AND (s.node_id IS NULL OR s.node_id=ANY(roots.ids)))
               FROM roots, (SELECT count(*) FROM watched) w"#),
(&["uuid", "uuid", "bigint"], r#"WITH owners AS (SELECT $2::uuid AS owner,1 AS first_turn,2147483647 AS last_turn,
                0::bigint AS first_seq,9223372036854775807::bigint AS last_seq,NULL::bigint AS frozen_at), recent AS MATERIALIZED (
          SELECT pick.id,pick.seq_created,pick.stream,o.frozen_at
          FROM owners o CROSS JOIN LATERAL (
            SELECT i.id,i.seq_created,i.stream FROM items i WHERE i.thread_id=$1 AND i.continuation_id=o.owner
    AND i.seq_created BETWEEN o.first_seq AND o.last_seq
    AND (i.turn_id IS NULL OR (SELECT t.ordinal BETWEEN o.first_turn AND o.last_turn
      FROM turns t WHERE t.id=i.turn_id))
            ORDER BY i.seq_created DESC LIMIT $3
          ) pick ORDER BY pick.seq_created DESC LIMIT $3
        ), need AS (
          SELECT min(seq_created) AS oldest,$3::bigint-count(*) FILTER (WHERE stream='main') AS missing
          FROM recent
        ), older AS MATERIALIZED (
          SELECT pick.id,pick.seq_created,o.frozen_at FROM owners o CROSS JOIN need
          CROSS JOIN LATERAL (
            SELECT i.id,i.seq_created FROM items i WHERE i.thread_id=$1 AND i.continuation_id=o.owner
    AND i.seq_created BETWEEN o.first_seq AND o.last_seq
    AND (i.turn_id IS NULL OR (SELECT t.ordinal BETWEEN o.first_turn AND o.last_turn
      FROM turns t WHERE t.id=i.turn_id))
              AND i.stream='main' AND i.seq_created<need.oldest
            ORDER BY i.seq_created DESC LIMIT (need.missing+1)
          ) pick ORDER BY pick.seq_created DESC LIMIT (SELECT missing+1 FROM need)
        ), candidates AS (
          SELECT id,frozen_at FROM recent UNION ALL
          SELECT id,frozen_at FROM (SELECT id,frozen_at FROM older ORDER BY seq_created DESC
            LIMIT (SELECT missing FROM need)) fill
        ) SELECT shown.*, (SELECT count(*) FROM older)>(SELECT missing FROM need) AS has_older
          FROM (SELECT i.* FROM candidates c JOIN items i ON i.id=c.id) shown ORDER BY shown.seq_created"#),
(&["uuid", "uuid", "bytea", "text", "text", "timestamp with time zone", "timestamp with time zone"], r#"INSERT INTO sessions (id, user_id, refresh_hash, user_agent, ip, created_at, last_used_at, expires_at)
         VALUES ($1, $2, $3, $4, $5::inet, $6, $6, $7)"#),
(&["uuid", "uuid", "bytea", "uuid", "uuid", "boolean", "text", "uuid", "uuid", "boolean"], r#"WITH watched AS MATERIALIZED (SELECT $4::uuid IS NULL OR $5::uuid IS NULL OR $6::boolean OR $7::text IS NULL
                     OR $8::uuid IS NULL OR $9::uuid IS NULL OR $10::boolean OR true), marked AS MATERIALIZED (
             SELECT set_config('orch.guard_epoch',
                 CASE WHEN current_setting('orch.guard_epoch', true) IN ('write','birth','personal')
                      THEN current_setting('orch.guard_epoch', true) ELSE 'read' END, true) FROM watched
         ) SELECT u.*, s.as_admin, NULL::text[] AS scopes, NULL::jsonb AS operation_scope, NULL::uuid AS node_id,
                    LEAST(a.expires_at, s.expires_at) AS expires_at
               FROM marked CROSS JOIN users u
               JOIN sessions s ON s.user_id = u.id
               JOIN access_tokens a ON a.session_id = s.id
              WHERE u.id = $1 AND s.id = $2 AND a.token_hash = $3
                AND s.revoked_at IS NULL
              "#),
(&["uuid", "uuid", "timestamp with time zone"], r#"SELECT COALESCE(bool_and(EXISTS (
                    SELECT 1 FROM org_user_activity s
                     WHERE s.org_id = o.id AND s.user_id = $2 AND s.last_seen_at >= $3)),
                 true)
           FROM nodes n
           CROSS JOIN LATERAL unnest(n.path) AS a(id)
           JOIN nodes o ON o.id = a.id AND o.kind = 'org' AND o.deleted_at IS NULL
          WHERE n.id = $1"#),
(&["uuid", "uuid", "timestamp with time zone", "timestamp with time zone"], r#"INSERT INTO org_user_activity (org_id, user_id, last_seen_at)
         SELECT o.id, $2, $3
           FROM nodes n
           CROSS JOIN LATERAL unnest(n.path) AS a(id)
           JOIN nodes o ON o.id = a.id AND o.kind = 'org' AND o.deleted_at IS NULL
          WHERE n.id = $1
         ON CONFLICT (org_id, user_id) DO UPDATE SET last_seen_at = EXCLUDED.last_seen_at
          WHERE org_user_activity.last_seen_at < $4"#),
(&["uuid", "uuid", "uuid", "bigint", "boolean"], r#"SELECT n.id FROM nodes n WHERE n.org_id=$1 AND n.id<>$2 AND TRUE
        AND ($3::uuid IS NULL OR n.id>$3)
        AND ($5::boolean IS NULL OR $5=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL))
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        ORDER BY n.id LIMIT $4"#),
(&["uuid", "uuid", "uuid[]"], r#"WITH owners AS (SELECT $2::uuid AS owner,1 AS first_turn,2147483647 AS last_turn,
                0::bigint AS first_seq,9223372036854775807::bigint AS last_seq,NULL::bigint AS frozen_at) SELECT id, thread_id, continuation_id, ordinal, agent_id, provider_id, environment_id, machine_id, env_generation,
        arrangement, executor, tool_set, credential_path, native_session_ref, started_by, started_at, ended_at,
        end_reason, import_fidelity, import_report, session_skills, session_outcome, sandbox_resolution, program_commands, seq_updated,
        CASE WHEN native_session_ref IS NULL THEN NULL ELSE jsonb_build_object(
            'state',CASE WHEN agent_history_removed_at IS NOT NULL THEN 'removed' WHEN agent_history_measured_at IS NOT NULL THEN 'retained' ELSE 'unreported' END,
            'idle_eligible_at',COALESCE(agent_history_policy->'eligible_at','{"state":"unreported"}'::jsonb),
            'policy_days',agent_history_policy->'days','policy_source',agent_history_policy->'source',
            'policy_observed_at',agent_history_policy->'observed_at','removed_at',agent_history_removed_at,
            'observed_at',agent_history_measured_at) END AS native_history
   FROM segments WHERE thread_id=$1 AND id=ANY($3) AND EXISTS(
      SELECT 1 FROM owners o WHERE o.owner=segments.continuation_id AND (o.frozen_at IS NULL
        OR EXISTS(SELECT 1 FROM turns t WHERE t.segment_id=segments.id AND t.ordinal BETWEEN o.first_turn AND o.last_turn)
        OR EXISTS(SELECT 1 FROM items i WHERE i.segment_id=segments.id AND i.turn_id IS NULL
          AND i.seq_created BETWEEN o.first_seq AND o.last_seq))) ORDER BY ordinal"#),
(&["uuid", "uuid[]"], r#"SELECT c.id, c.org_id, cm.guest, cm.manager, cm.expires_at FROM chats c JOIN chat_members cm ON cm.chat_id = c.id JOIN nodes home ON home.id=COALESCE(c.node_id,c.home_id,c.org_id) WHERE cm.user_id = $1 AND cm.left_at IS NULL AND c.id = ANY($2) AND (SELECT path_state.live FROM orch_path_state(home.path) path_state)"#),
(&["uuid", "uuid[]"], r#"SELECT concat_ws('.', (
             SELECT string_agg(o.slug, '.' ORDER BY p.ord)
               FROM unnest(n.path) WITH ORDINALITY p(id, ord)
               JOIN orgs o ON o.node_id=p.id
              WHERE $2::uuid[] IS NULL OR o.node_id=ANY($2)
         ), u.username, COALESCE(NULLIF(btrim(regexp_replace(lower(r.name), '[^[:alnum:]_-]+', '-', 'g'), '-'), ''), 'environment-' || r.id::text))
         FROM environments r
         LEFT JOIN nodes n ON n.id=r.home_node_id
         LEFT JOIN users u ON u.id=r.owner_id
         WHERE r.id=$1"#),
(&["uuid", "uuid[]"], r#"SELECT node_id, level, source FROM subscriptions WHERE user_id = $1 AND node_id = ANY($2)"#),
(&["uuid", "uuid[]"], r#"SELECT parent.id FROM unnest($2::uuid[]) parent(id)
        CROSS JOIN LATERAL (SELECT 1 FROM nodes child WHERE child.org_id=$1 AND child.parent_id=parent.id LIMIT 1) witness"#),
(&["uuid", "uuid[]"], r#"SELECT parent.id, class.archived, first.id FROM unnest($2::uuid[]) parent(id)
         CROSS JOIN (VALUES (false), (true)) class(archived)
         CROSS JOIN LATERAL (SELECT n.id FROM nodes n WHERE n.org_id=$1 AND n.id<>parent.id AND n.parent_id=parent.id
           AND class.archived=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL)
           AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
           ORDER BY n.id LIMIT 1) first"#),
(&["uuid", "uuid[]"], r#"SELECT user_id FROM org_members WHERE org_id = $1 AND user_id = ANY($2)"#),
(&["uuid", "uuid[]", "boolean", "text", "text", "text[]", "uuid", "text[]", "bigint", "bigint", "uuid[]", "uuid[]", "boolean", "timestamp with time zone", "text[]", "bigint"], r#"WITH picker_recent AS MATERIALIZED (
            SELECT kind, choice, position FROM user_state state
              CROSS JOIN LATERAL jsonb_each(state.value) kinds(kind,choices)
              CROSS JOIN LATERAL jsonb_array_elements_text(choices) WITH ORDINALITY keys(choice,position)
             WHERE state.user_id=$1 AND state.key='picker_recents' AND $4='' AND $16::bigint IS NOT NULL AND position<=$16
        ), document_hits AS MATERIALIZED (
            -- A title that is only a title is matched here, by its own trigram index, under the same kind, org
            -- and root tests the batch applies below, before any place is read.
            SELECT d.id, d.title, d.node_id, d.org_id, d.owner_id, d.updated_at FROM documents d
             WHERE d.deleted_at IS NULL AND ($4 = '' OR $12::uuid[] IS NOT NULL OR -- The direct predicate exposes one selective index condition; the array predicate keeps every literal term.
(cardinality($8::text[])=0 OR
 (d.title ILIKE ($8::text[])[1] AND d.title ILIKE ALL($8::text[])))
) AND 'document' = ANY($6) AND ($7::uuid IS NULL OR d.org_id = $7)
               AND ($12::uuid[] IS NULL OR d.id = ANY($12))
               AND ($3 OR $12::uuid[] IS NOT NULL OR d.org_id IS NULL OR d.org_id = ANY($11::uuid[]) OR d.owner_id = $1)
        ), document_places AS MATERIALIZED (
            -- Each live place of those documents is read once, not once for every document in it.
            SELECT n.id, (SELECT path_state.archived FROM orch_path_state(n.path) path_state) archived
              FROM nodes n WHERE n.id IN (SELECT node_id FROM document_hits)
               AND (SELECT path_state.live FROM orch_path_state(n.path) path_state)
        ), document_pool AS MATERIALIZED (
            -- The documents this batch can show: the best and newest matches in the order the batch is ranked
            -- by, and every match the reader visited (which ranks by its visits), starred or named. A word in a
            -- hundred thousand titles ranks no more of them than the batch needs.
            (SELECT h.* FROM document_hits h
              WHERE $4 <> '' AND $12::uuid[] IS NULL AND NOT $13 AND h.node_id IN (SELECT id FROM document_places)
              ORDER BY CASE WHEN lower(h.title)=lower($4) THEN 4
      WHEN starts_with(lower(h.title),lower($4)) THEN 3
      WHEN NOT EXISTS (SELECT 1 FROM unnest($15::text[]) part(term)
        WHERE h.title !~* ('(^|[^[:alnum:]])' || regexp_replace(part.term,'([^[:alnum:]])','\\\1','g'))) THEN 2
      ELSE 1 END DESC, h.updated_at DESC, h.id LIMIT $9 + $10)
            UNION
            SELECT h.* FROM document_hits h
             WHERE h.node_id IN (SELECT id FROM document_places)
               AND (h.id = ANY($12::uuid[])
                 OR ($13 AND h.id IN (SELECT f.target_id FROM shortcuts f WHERE f.user_id = $1 AND f.node_id IS NULL AND f.kind = 'document'))
                 OR (NOT $13 AND $12::uuid[] IS NULL
                     AND h.id IN (SELECT r.id FROM recents r WHERE r.user_id = $1 AND r.kind = 'document')))
        ), resource_names AS (
            SELECT 'provider'::text kind, id, name, owner_id, home_id node_id, org_id, updated_at FROM providers WHERE deleted_at IS NULL
            UNION ALL SELECT 'agent', id, name, owner_id, home_id, org_id, updated_at FROM agents WHERE deleted_at IS NULL
            UNION ALL SELECT 'environment', id, name, owner_id, home_node_id, org_id, GREATEST(last_activity_at,updated_at) FROM environments WHERE deleted_at IS NULL
            UNION ALL SELECT 'host', h.id, h.name, h.owner_id, h.home_id, h.org_id, h.updated_at FROM hosts h JOIN machines m ON m.id = h.machine_id WHERE m.deleted_at IS NULL
            UNION ALL SELECT 'template', id, name, owner_id, home_id, org_id, updated_at FROM env_templates WHERE deleted_at IS NULL
            UNION ALL SELECT 'mcp_server', id, name, owner_id, home_id, org_id, updated_at FROM mcp_servers WHERE deleted_at IS NULL AND environment_id IS NULL
            UNION ALL SELECT 'mount', id, name, owner_id, home_id, org_id, updated_at FROM mounts WHERE deleted_at IS NULL
            UNION ALL SELECT 'skill', id, name, owner_id, home_id, org_id, updated_at FROM skills WHERE deleted_at IS NULL
            UNION ALL SELECT 'pool', id, name, owner_id, home_id, org_id, updated_at FROM pools WHERE deleted_at IS NULL
        ), all_names AS (
            SELECT n.kind, n.id, n.name,
                   CASE WHEN n.kind = 'org' THEN (SELECT string_agg(o.slug, '.' ORDER BY p.ord) FROM unnest(n.path) WITH ORDINALITY p(id, ord) JOIN orgs o ON o.node_id = p.id) END address,
                   n.id node_id, n.org_id, NULL::uuid owner_id, GREATEST(n.activity_at,n.updated_at,n.created_at,th.last_activity_at) AS updated_at, NULL::timestamptz old_visited_at,
                   (SELECT path_state.archived FROM orch_path_state(n.path) path_state) archived,
                   NULL::text username
              FROM nodes n
              LEFT JOIN threads th ON th.node_id = n.id
             WHERE n.deleted_at IS NULL AND NOT n.unlisted AND th.side_of IS NULL AND (n.kind = 'org' OR ($4 = '' OR $12::uuid[] IS NOT NULL OR -- The direct predicate exposes one selective index condition; the array predicate keeps every literal term.
(cardinality($8::text[])=0 OR
 (n.name ILIKE ($8::text[])[1] AND n.name ILIKE ALL($8::text[])))
))
               AND (SELECT path_state.live FROM orch_path_state(n.path) path_state)
            UNION ALL
            SELECT 'document', d.id, d.title, NULL, d.node_id, d.org_id, d.owner_id, d.updated_at, NULL, p.archived, NULL
              FROM document_pool d JOIN document_places p ON p.id = d.node_id
            UNION ALL
            SELECT 'document_container', c.id, c.name, NULL, c.node_id, c.org_id, c.owner_id, c.updated_at, NULL,
                   (SELECT path_state.archived FROM orch_path_state(n.path) path_state), NULL
              FROM document_containers c JOIN nodes n ON n.id=c.node_id
             WHERE c.deleted_at IS NULL AND ($4 = '' OR $12::uuid[] IS NOT NULL OR -- The direct predicate exposes one selective index condition; the array predicate keeps every literal term.
(cardinality($8::text[])=0 OR
 (c.name ILIKE ($8::text[])[1] AND c.name ILIKE ALL($8::text[])))
) AND (SELECT path_state.live FROM orch_path_state(n.path) path_state)
            UNION ALL
            SELECT 'chat', c.id,
                   COALESCE(c.name, n.name, (SELECT string_agg(u.display_name, ', ' ORDER BY u.username) FROM chat_members cm JOIN users u ON u.id = cm.user_id WHERE cm.chat_id = c.id AND cm.left_at IS NULL)),
                   NULL, c.node_id, c.org_id, NULL, COALESCE(c.last_message_at, c.created_at), NULL,
                   (SELECT path_state.archived FROM orch_path_state(COALESCE(n.path, root.path)) path_state), NULL
              FROM chats c LEFT JOIN nodes n ON n.id = c.node_id JOIN nodes root ON root.id = c.org_id
             WHERE (n.id IS NULL OR (SELECT path_state.live FROM orch_path_state(n.path) path_state))
               -- A search finds a direct or group chat by the people in it (inspecting one is an audited
               -- opening, never a hit); an exact lookup of one is asked as the reader may open it.
               AND (c.node_id IS NOT NULL OR (c.kind='group' AND c.visibility='public' AND c.org_id=ANY($2::uuid[])) OR EXISTS (SELECT 1 FROM chat_members cm WHERE cm.chat_id = c.id AND cm.user_id = $1 AND cm.left_at IS NULL)
                    OR ($12::uuid[] IS NOT NULL AND ($3 OR c.org_id=ANY($2::uuid[]))))
               AND (c.node_id IS NULL OR $12::uuid[] IS NOT NULL
                    OR EXISTS (SELECT 1 FROM recents seen WHERE seen.user_id=$1 AND seen.kind='chat' AND seen.id=c.id)
                    OR EXISTS (SELECT 1 FROM shortcuts saved WHERE saved.user_id=$1 AND saved.node_id IS NULL AND saved.kind='chat' AND saved.target_id=c.id)
                    OR EXISTS (SELECT 1 FROM chat_messages m
                    WHERE m.chat_id = c.id AND m.kind = 'message' AND m.deleted_at IS NULL))
               AND (SELECT path_state.live FROM orch_path_state(root.path) path_state)
            UNION ALL
            SELECT 'tag', t.id, t.name, NULL, n.id, n.org_id, NULL, t.created_at, NULL,
                   (SELECT path_state.archived FROM orch_path_state(n.path) path_state), NULL
              FROM tags t JOIN nodes n ON n.id = t.node_id
             WHERE ($4 = '' OR $12::uuid[] IS NOT NULL OR -- The direct predicate exposes one selective index condition; the array predicate keeps every literal term.
(cardinality($8::text[])=0 OR
 (t.name ILIKE ($8::text[])[1] AND t.name ILIKE ALL($8::text[])))
) AND (SELECT path_state.live FROM orch_path_state(n.path) path_state)
            UNION ALL
            SELECT 'user', u.id, u.display_name,
                   (SELECT string_agg(o.slug, '.' ORDER BY p.ord) FROM unnest(n.path) WITH ORDINALITY p(id, ord) JOIN orgs o ON o.node_id = p.id) || '.' || u.username,
                   n.id, n.org_id, NULL, u.updated_at, NULL, false, u.username
              FROM users u JOIN org_members m ON m.user_id = u.id JOIN nodes n ON n.id = m.domain_id
             WHERE m.org_id = ANY($2) AND (SELECT path_state.live FROM orch_path_state(n.path) path_state)
            UNION ALL
            SELECT 'user', u.id, u.display_name,
                   (SELECT string_agg(o.slug, '.' ORDER BY p.ord) FROM unnest(n.path) WITH ORDINALITY p(id, ord) JOIN orgs o ON o.node_id = p.id) || '.' || u.username,
                   n.id, n.org_id, NULL, u.updated_at, NULL, false, u.username
              FROM users u JOIN nodes n ON n.id = u.service_org_id
             WHERE n.org_id = ANY($2) AND u.kind = 'service' AND u.status = 'active' AND (SELECT path_state.live FROM orch_path_state(n.path) path_state)
            UNION ALL
            SELECT 'group', g.id, g.name, NULL, n.id, n.org_id, NULL, g.updated_at, NULL, false, NULL
              FROM groups g JOIN nodes n ON n.id = g.org_id
             WHERE n.org_id = ANY($2) AND (SELECT path_state.live FROM orch_path_state(n.path) path_state)
            UNION ALL
            SELECT r.kind, r.id, r.name,
                   CASE WHEN r.node_id IS NULL THEN 'system.' || CASE WHEN r.kind='environment' THEN COALESCE(NULLIF(btrim(regexp_replace(lower(r.name), '[^[:alnum:]_-]+', '-', 'g'), '-'), ''), 'environment-' || r.id::text) ELSE r.name END ELSE
                     (SELECT string_agg(o.slug, '.' ORDER BY p.ord) FROM unnest(n.path) WITH ORDINALITY p(id, ord) JOIN orgs o ON o.node_id = p.id) || '.' || u.username || '.' || CASE WHEN r.kind='environment' THEN COALESCE(NULLIF(btrim(regexp_replace(lower(r.name), '[^[:alnum:]_-]+', '-', 'g'), '-'), ''), 'environment-' || r.id::text) ELSE r.name END END,
                   r.node_id, r.org_id, r.owner_id, r.updated_at, NULL, false, NULL
              FROM resource_names r LEFT JOIN nodes n ON n.id = r.node_id LEFT JOIN users u ON u.id = r.owner_id
             WHERE n.id IS NULL OR (SELECT path_state.live FROM orch_path_state(n.path) path_state)
            UNION ALL
            SELECT 'machine', m.id, m.name, NULL,
                   CASE WHEN h.id IS NULL THEN m.home_id ELSE h.home_id END,
                   CASE WHEN h.id IS NULL THEN m.org_id ELSE h.org_id END,
                   m.owner_id, m.updated_at, NULL, false, NULL
              FROM machines m LEFT JOIN hosts h ON h.machine_id=m.id
             WHERE m.runtime_id IS NULL AND m.deleted_at IS NULL
               AND (m.owner_id=$1 OR $3 OR (CASE WHEN h.id IS NULL THEN m.org_id ELSE h.org_id END)=ANY($2::uuid[]))
        ), matched AS (
            SELECT a.*, r.visited_at, p.position picker_position, f.position favorite_position, (f.target_id IS NOT NULL) starred,
                   name ILIKE $5 ESCAPE '\' starts_name, CASE WHEN $4::text='' THEN 0
      WHEN NOT (name ILIKE ALL($8::text[])) THEN 0
      WHEN lower(name)=lower($4) THEN 4
      WHEN starts_with(lower(name),lower($4)) THEN 3
      WHEN NOT EXISTS (SELECT 1 FROM unnest($8::text[]) part(pattern)
        WHERE NOT EXISTS (SELECT 1 FROM generate_series(1,char_length(name)) pos(at)
          WHERE (pos.at=1 OR substr(name,pos.at-1,1) !~ '[[:alnum:]]')
            AND substr(name,pos.at) ILIKE substr(part.pattern,2))) THEN 2
      ELSE 1 END match_rank, COALESCE(r.visit_count,0) * power(0.5,greatest(0,extract(epoch FROM ($14::timestamptz-r.visited_at)))/604800) visit_score
              FROM all_names a LEFT JOIN recents r ON r.user_id=$1 AND r.kind=a.kind AND r.id=a.id
              LEFT JOIN shortcuts f ON f.user_id=$1 AND f.node_id IS NULL AND f.kind=a.kind AND f.target_id=a.id
              LEFT JOIN picker_recent p ON p.kind=a.kind AND p.choice=a.id::text
             WHERE a.kind = ANY($6) AND ($7::uuid IS NULL OR a.org_id = $7)
               AND ($3 OR $12::uuid[] IS NOT NULL OR a.org_id IS NULL OR a.org_id = ANY($11::uuid[]) OR a.owner_id = $1)
               AND ($12::uuid[] IS NULL OR a.id=ANY($12)) AND (NOT $13::boolean OR f.target_id IS NOT NULL)
               AND ($12 IS NOT NULL OR ($4 = '' AND (r.visited_at IS NOT NULL OR $13 OR $16::bigint IS NOT NULL)) OR ($4 <> '' AND (-- The direct predicate exposes one selective index condition; the array predicate keeps every literal term.
(cardinality($8::text[])=0 OR
 (concat_ws(E'\n',name,username,address) ILIKE ($8::text[])[1] AND concat_ws(E'\n',name,username,address) ILIKE ALL($8::text[])))
)))
        ), unique_names AS (
            SELECT DISTINCT ON (kind, id) * FROM matched ORDER BY kind, id, match_rank DESC, address
        )
        SELECT kind, id, name, address, node_id, org_id, owner_id, visited_at, archived, starred,
               updated_at AS last_activity,
               CASE WHEN archived THEN 'archived' ELSE CASE kind
                 WHEN 'thread' THEN (SELECT state FROM threads WHERE node_id=unique_names.id)
                 WHEN 'topic' THEN (SELECT status FROM topics WHERE node_id=unique_names.id)
                 WHEN 'environment' THEN (SELECT status FROM environments WHERE id=unique_names.id)
                 WHEN 'provider' THEN (SELECT status FROM providers WHERE id=unique_names.id)
                 WHEN 'agent' THEN (SELECT CASE WHEN disabled THEN 'disabled' END FROM agents WHERE id=unique_names.id)
                 WHEN 'machine' THEN (SELECT CASE WHEN online THEN 'online' ELSE 'offline' END FROM machines WHERE id=unique_names.id)
                 WHEN 'host' THEN (SELECT CASE WHEN m.online THEN 'online' ELSE 'offline' END FROM hosts h JOIN machines m ON m.id=h.machine_id WHERE h.id=unique_names.id)
               END END AS state
          FROM unique_names
         ORDER BY match_rank DESC,
                  CASE WHEN $4 = '' AND $16::bigint IS NOT NULL THEN picker_position END ASC NULLS LAST,
                  CASE WHEN $4 = '' AND $13 THEN favorite_position END ASC NULLS LAST,
                  CASE WHEN $4 = '' AND NOT $13 THEN visited_at END DESC NULLS LAST,
                  visit_score DESC, updated_at DESC, kind, id
         OFFSET $9 LIMIT $10"#),
(&["uuid", "uuid[]", "timestamp with time zone", "boolean", "uuid", "bigint", "boolean"], r#"SELECT c.id AS chat_id,n.path,
        EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
        c.last_message_seq > COALESCE(s.last_read_seq,0) AND COALESCE(s.level,p.chat_direct_level,'all') <> 'off' AS unread,
        COALESCE(s.mentions_unread,0)::bigint AS mentions
        FROM chats c JOIN nodes n ON n.id=COALESCE(c.home_id,c.org_id)
        JOIN chat_members m ON m.chat_id=c.id AND m.user_id=$1 AND m.left_at IS NULL AND (m.expires_at IS NULL OR m.expires_at>$3)
        LEFT JOIN chat_states s ON s.chat_id=c.id AND s.user_id=$1
        LEFT JOIN notification_prefs p ON p.user_id=$1
        WHERE c.kind='group' AND n.path && $2::uuid[] AND NOT COALESCE(s.hidden,false)
        AND (($4 AND COALESCE(s.mentions_unread,0)>0) OR (NOT $4 AND c.last_message_seq>COALESCE(s.last_read_seq,0) AND COALESCE(s.level,p.chat_direct_level,'all')<>'off'))
        AND ($5::uuid IS NULL OR c.id>$5)
        AND ($7::boolean IS NULL OR $7=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL))
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        ORDER BY c.id LIMIT $6"#),
(&["uuid", "uuid[]", "timestamp with time zone", "text"], r#"WITH wanted AS (
             SELECT c.id,c.node_id,n.org_id FROM chats c JOIN nodes n ON n.id=c.node_id
              WHERE n.kind='thread' AND n.deleted_at IS NULL AND ($2::uuid[] IS NULL OR c.id=ANY($2))
                AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id=ANY(n.path) AND gone.deleted_at IS NOT NULL)
         ), reasons AS (
             SELECT s.user_id,c.id AS chat_id,false AS owner,true AS following
              FROM wanted c JOIN subscriptions s ON s.node_id=c.node_id AND s.level='all'
              JOIN users u ON u.id=s.user_id AND u.status='active'
              WHERE $1::uuid IS NULL OR s.user_id=$1
             UNION ALL
             SELECT u.id,c.id,true,false FROM wanted c
              JOIN permission_entries e ON e.object_kind='node' AND e.object_id=c.node_id
                AND e.page='live' AND e.permission='access.own' AND e.removed_at IS NULL
                AND (e.expires_at IS NULL OR e.expires_at > $3)
              CROSS JOIN LATERAL (
                SELECT e.holder_id AS user_id WHERE e.holder_kind='user'
                UNION SELECT user_id FROM access_holder_people('group',e.holder_id,'',$3,false)
                  WHERE e.holder_kind='group'
              ) holders
              JOIN org_members m ON m.org_id=c.org_id AND m.user_id=holders.user_id
              JOIN users u ON u.id=holders.user_id AND u.status='active'
              WHERE $1::uuid IS NULL OR u.id=$1
         )
         SELECT r.user_id,r.chat_id,bool_or(r.owner) AS owner,bool_or(r.following) AS following,
                COALESCE(p.chat_direct_level,$4) AS default_level,
                COALESCE(s.level,p.chat_direct_level,$4) AS level
          FROM reasons r LEFT JOIN chat_states s ON s.user_id=r.user_id AND s.chat_id=r.chat_id
          LEFT JOIN notification_prefs p ON p.user_id=r.user_id
          GROUP BY r.user_id,r.chat_id,s.level,p.chat_direct_level ORDER BY r.chat_id,r.user_id"#),
(&["uuid", "uuid[]", "timestamp with time zone", "text[]", "uuid[]", "uuid[]", "uuid[]", "uuid", "uuid[]"], r#"-- Direct participation for selected resource pages; permission evaluation stays in the caller's frame.
WITH wanted AS MATERIALIZED (
 SELECT * FROM unnest($4::text[],$5::uuid[]) w(kind,id)
), subjects AS MATERIALIZED (
 SELECT 'user'::text kind,$1::uuid id UNION SELECT 'group',id FROM unnest($2::uuid[]) g(id)
), direct_subjects AS MATERIALIZED (
 SELECT subject.* FROM subjects subject CROSS JOIN LATERAL (
  SELECT 1 FROM participation_direct_counts c
   WHERE c.subject_kind=subject.kind AND c.subject_id=subject.id AND c.total>0 LIMIT 1 OFFSET 0
 ) present
), expiry_keys AS MATERIALIZED (
 SELECT * FROM orch_participation_after_keys($3)
), direct_requests AS MATERIALIZED (
 SELECT w.kind,w.id,subject.kind AS subject_kind,subject.id AS subject_id
 FROM wanted w CROSS JOIN direct_subjects subject CROSS JOIN LATERAL (
  SELECT 1 FROM participation_direct_counts c
   WHERE c.subject_kind=subject.kind AND c.subject_id=subject.id
    AND c.object_kind=w.kind AND c.object_id=w.id AND c.total>0 LIMIT 1 OFFSET 0
 ) present
), direct AS (
 SELECT w.kind,w.id FROM direct_requests w
 CROSS JOIN LATERAL (
  SELECT o.* FROM participation_object_facts o WHERE o.object_kind=w.kind AND o.object_id=w.id AND o.live OFFSET 0
 ) o LEFT JOIN participation_paths p ON p.node_id=o.home_id
 WHERE (o.home_id IS NULL OR p.live)
  AND NOT COALESCE(p.path,'{}'::uuid[]) && $7::uuid[]
  AND ($8::uuid IS NULL OR $8=ANY(p.path))
  AND (cardinality(COALESCE(p.path,'{}'::uuid[]))=0 OR p.path[1]=ANY($9::uuid[]))
  AND EXISTS (
   SELECT 1 FROM expiry_keys t CROSS JOIN LATERAL (
    SELECT 1 FROM participation_direct_counts c
    WHERE c.subject_kind=w.subject_kind AND c.subject_id=w.subject_id
     AND c.object_kind=w.kind AND c.object_id=w.id AND c.time_shift=t.time_shift AND c.time_bucket=t.time_bucket
     AND (c.owner_org IS NULL OR c.owner_org=ANY($6::uuid[])) AND c.total>0 LIMIT 1 OFFSET 0
   ) held
  )
)
SELECT DISTINCT kind,id FROM direct
"#),
(&["uuid", "uuid[]", "timestamp with time zone", "uuid", "bigint", "boolean"], r#"WITH candidates AS MATERIALIZED (SELECT id FROM ((SELECT DISTINCT a.thread_id id FROM approvals a JOIN nodes n ON n.id=a.thread_id
             WHERE a.state='pending' AND (a.expires_at IS NULL OR a.expires_at>$3) AND n.path && $2::uuid[] AND ($4::uuid IS NULL OR n.id>$4)
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        AND ($6::boolean IS NULL OR $6=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL)) ORDER BY id LIMIT $5) UNION (SELECT c.node_id id FROM chat_states cs JOIN chats c ON c.id=cs.chat_id JOIN nodes n ON n.id=c.node_id
             WHERE cs.user_id=$1 AND cs.mentions_unread>0 AND n.path && $2::uuid[] AND ($4::uuid IS NULL OR n.id>$4)
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        AND ($6::boolean IS NULL OR $6=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL)) ORDER BY id LIMIT $5)) ids ORDER BY id LIMIT $5)
        SELECT n.id,n.path,n.kind,
            EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
            (t.node_id IS NOT NULL AND t.activity_seq > COALESCE(r.last_read_seq,0)
                 AND (r.last_read_seq IS NOT NULL OR COALESCE((SELECT level FROM subscriptions s WHERE s.user_id=$1
                     AND s.node_id=ANY(n.path) ORDER BY array_position(n.path,s.node_id) DESC LIMIT 1),'off') <> 'off')) AS unread,
            c.id AS chat_id,
            (c.id IS NOT NULL AND c.last_message_seq > COALESCE(cs.last_read_seq,0)
             AND COALESCE(cs.level,CASE WHEN cs.engaged THEN COALESCE(np.chat_node_level,'all') ELSE 'off' END) <> 'off') AS chat_unread,
            COALESCE(cs.mentions_unread,0)::bigint AS mentions,
            (SELECT count(*) FROM approvals a WHERE a.thread_id=n.id AND a.state='pending' AND (a.expires_at IS NULL OR a.expires_at>$3)) AS waiting
         FROM candidates selected JOIN nodes n ON n.id=selected.id LEFT JOIN threads t ON t.node_id=n.id
         LEFT JOIN thread_reads r ON r.thread_id=n.id AND r.user_id=$1 AND r.continuation_id=t.active_continuation_id
         LEFT JOIN chats c ON c.node_id=n.id
         LEFT JOIN chat_states cs ON cs.chat_id=c.id AND cs.user_id=$1
         LEFT JOIN notification_prefs np ON np.user_id=$1 ORDER BY n.id"#),
(&["uuid", "uuid[]", "timestamp with time zone", "uuid", "bigint", "boolean"], r#"WITH candidates AS MATERIALIZED (SELECT id FROM ((SELECT th.node_id id FROM threads th JOIN nodes n ON n.id=th.node_id
             LEFT JOIN thread_reads r ON r.thread_id=th.node_id AND r.user_id=$1 AND r.continuation_id=th.active_continuation_id
             WHERE EXISTS(SELECT 1 FROM turns t WHERE t.thread_id=th.node_id AND t.continuation_id=th.active_continuation_id
               AND t.state='completed' AND t.completed_seq>COALESCE(r.last_read_seq,0))
              AND n.path && $2::uuid[] AND ($4::uuid IS NULL OR n.id>$4)
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        AND ($6::boolean IS NULL OR $6=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL)) ORDER BY id LIMIT $5)) ids ORDER BY id LIMIT $5)
        SELECT n.id,n.path,n.kind,
            EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
            (t.node_id IS NOT NULL AND t.activity_seq > COALESCE(r.last_read_seq,0)
                 AND (r.last_read_seq IS NOT NULL OR COALESCE((SELECT level FROM subscriptions s WHERE s.user_id=$1
                     AND s.node_id=ANY(n.path) ORDER BY array_position(n.path,s.node_id) DESC LIMIT 1),'off') <> 'off')) AS unread,
            c.id AS chat_id,
            (c.id IS NOT NULL AND c.last_message_seq > COALESCE(cs.last_read_seq,0)
             AND COALESCE(cs.level,CASE WHEN cs.engaged THEN COALESCE(np.chat_node_level,'all') ELSE 'off' END) <> 'off') AS chat_unread,
            COALESCE(cs.mentions_unread,0)::bigint AS mentions,
            (SELECT count(*) FROM approvals a WHERE a.thread_id=n.id AND a.state='pending' AND (a.expires_at IS NULL OR a.expires_at>$3)) AS waiting
         FROM candidates selected JOIN nodes n ON n.id=selected.id LEFT JOIN threads t ON t.node_id=n.id
         LEFT JOIN thread_reads r ON r.thread_id=n.id AND r.user_id=$1 AND r.continuation_id=t.active_continuation_id
         LEFT JOIN chats c ON c.node_id=n.id
         LEFT JOIN chat_states cs ON cs.chat_id=c.id AND cs.user_id=$1
         LEFT JOIN notification_prefs np ON np.user_id=$1 ORDER BY n.id"#),
(&["uuid", "uuid[]", "timestamp with time zone", "uuid", "bigint", "boolean"], r#"WITH candidates AS MATERIALIZED (SELECT id FROM ((SELECT th.node_id id FROM threads th JOIN nodes n ON n.id=th.node_id
             LEFT JOIN thread_reads r ON r.thread_id=th.node_id AND r.user_id=$1 AND r.continuation_id=th.active_continuation_id
             WHERE th.activity_seq>COALESCE(r.last_read_seq,0)
              AND (r.last_read_seq IS NOT NULL OR COALESCE((SELECT level FROM subscriptions s
                WHERE s.user_id=$1 AND s.node_id=ANY(n.path) ORDER BY array_position(n.path,s.node_id) DESC LIMIT 1),'off')<>'off')
              AND n.path && $2::uuid[] AND ($4::uuid IS NULL OR n.id>$4)
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        AND ($6::boolean IS NULL OR $6=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL)) ORDER BY id LIMIT $5) UNION (SELECT c.node_id id FROM chat_states cs JOIN chats c ON c.id=cs.chat_id JOIN nodes n ON n.id=c.node_id
             LEFT JOIN notification_prefs p ON p.user_id=$1
             WHERE cs.user_id=$1 AND c.last_message_seq>COALESCE(cs.last_read_seq,0)
              AND COALESCE(cs.level,CASE WHEN cs.engaged THEN COALESCE(p.chat_node_level,'all') ELSE 'off' END)<>'off'
              AND n.path && $2::uuid[] AND ($4::uuid IS NULL OR n.id>$4)
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        AND ($6::boolean IS NULL OR $6=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL)) ORDER BY id LIMIT $5)) ids ORDER BY id LIMIT $5)
        SELECT n.id,n.path,n.kind,
            EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
            (t.node_id IS NOT NULL AND t.activity_seq > COALESCE(r.last_read_seq,0)
                 AND (r.last_read_seq IS NOT NULL OR COALESCE((SELECT level FROM subscriptions s WHERE s.user_id=$1
                     AND s.node_id=ANY(n.path) ORDER BY array_position(n.path,s.node_id) DESC LIMIT 1),'off') <> 'off')) AS unread,
            c.id AS chat_id,
            (c.id IS NOT NULL AND c.last_message_seq > COALESCE(cs.last_read_seq,0)
             AND COALESCE(cs.level,CASE WHEN cs.engaged THEN COALESCE(np.chat_node_level,'all') ELSE 'off' END) <> 'off') AS chat_unread,
            COALESCE(cs.mentions_unread,0)::bigint AS mentions,
            (SELECT count(*) FROM approvals a WHERE a.thread_id=n.id AND a.state='pending' AND (a.expires_at IS NULL OR a.expires_at>$3)) AS waiting
         FROM candidates selected JOIN nodes n ON n.id=selected.id LEFT JOIN threads t ON t.node_id=n.id
         LEFT JOIN thread_reads r ON r.thread_id=n.id AND r.user_id=$1 AND r.continuation_id=t.active_continuation_id
         LEFT JOIN chats c ON c.node_id=n.id
         LEFT JOIN chat_states cs ON cs.chat_id=c.id AND cs.user_id=$1
         LEFT JOIN notification_prefs np ON np.user_id=$1 ORDER BY n.id"#),
(&["uuid", "uuid[]", "timestamp with time zone", "uuid", "bigint", "boolean"], r#"WITH candidates AS MATERIALIZED (SELECT id FROM ((SELECT th.node_id id FROM threads th JOIN nodes n ON n.id=th.node_id
             WHERE (th.state<>'idle' OR th.blocked_reason IS NOT NULL OR th.queue_held
               OR (SELECT t.state='failed' FROM turns t WHERE t.thread_id=th.node_id ORDER BY t.ordinal DESC LIMIT 1)
               OR EXISTS(SELECT 1 FROM approvals a WHERE a.thread_id=th.node_id AND a.state='pending' AND (a.expires_at IS NULL OR a.expires_at>$3))
               OR EXISTS(SELECT 1 FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.continuation_id=th.active_continuation_id AND i.state IN ('pending','delivering'))
               OR EXISTS(SELECT 1 FROM input_schedules s WHERE s.state='active' AND s.deleted_at IS NULL
                  AND s.target->>'kind'='thread' AND s.target->>'thread_id'=th.node_id::text))
              AND n.path && $2::uuid[] AND ($4::uuid IS NULL OR n.id>$4)
        AND NOT EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.deleted_at IS NOT NULL)
        AND ($6::boolean IS NULL OR $6=EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL)) ORDER BY id LIMIT $5)) ids ORDER BY id LIMIT $5)
        SELECT n.id,n.path,n.kind,
            EXISTS(SELECT 1 FROM nodes a WHERE a.id=ANY(n.path) AND a.archived_at IS NOT NULL) AS archived,
            (t.node_id IS NOT NULL AND t.activity_seq > COALESCE(r.last_read_seq,0)
                 AND (r.last_read_seq IS NOT NULL OR COALESCE((SELECT level FROM subscriptions s WHERE s.user_id=$1
                     AND s.node_id=ANY(n.path) ORDER BY array_position(n.path,s.node_id) DESC LIMIT 1),'off') <> 'off')) AS unread,
            c.id AS chat_id,
            (c.id IS NOT NULL AND c.last_message_seq > COALESCE(cs.last_read_seq,0)
             AND COALESCE(cs.level,CASE WHEN cs.engaged THEN COALESCE(np.chat_node_level,'all') ELSE 'off' END) <> 'off') AS chat_unread,
            COALESCE(cs.mentions_unread,0)::bigint AS mentions,
            (SELECT count(*) FROM approvals a WHERE a.thread_id=n.id AND a.state='pending' AND (a.expires_at IS NULL OR a.expires_at>$3)) AS waiting
         FROM candidates selected JOIN nodes n ON n.id=selected.id LEFT JOIN threads t ON t.node_id=n.id
         LEFT JOIN thread_reads r ON r.thread_id=n.id AND r.user_id=$1 AND r.continuation_id=t.active_continuation_id
         LEFT JOIN chats c ON c.node_id=n.id
         LEFT JOIN chat_states cs ON cs.chat_id=c.id AND cs.user_id=$1
         LEFT JOIN notification_prefs np ON np.user_id=$1 ORDER BY n.id"#),
(&["uuid", "uuid[]", "uuid[]", "jsonb", "text", "boolean", "text[]", "text[]", "uuid", "timestamp with time zone", "timestamp with time zone", "text", "boolean", "boolean", "text", "text", "text", "bigint", "timestamp with time zone", "boolean", "boolean", "boolean", "boolean", "text", "integer", "timestamp with time zone", "double precision", "timestamp with time zone", "timestamp with time zone", "text", "text", "text", "boolean", "uuid", "boolean", "text", "boolean", "boolean", "boolean", "uuid"], r#"-- Keep the reader's large projection in one parameter source, rather than expanding it in every branch.
WITH reader_projection AS MATERIALIZED (SELECT $4::jsonb AS grants), reader_owned AS MATERIALIZED (
  SELECT object_id FROM permission_entries
   WHERE object_kind = 'node' AND page = 'live' AND permission = 'access.own'
     AND removed_at IS NULL AND (expires_at IS NULL OR expires_at > $19)
     AND ((holder_kind = 'user' AND holder_id = $1)
       OR (holder_kind = 'group' AND holder_id = ANY($2::uuid[])))
), participating_nodes AS MATERIALIZED (
  SELECT jsonb_array_elements_text(COALESCE((SELECT grants FROM reader_projection)::jsonb->'participating_nodes','[]'::jsonb))::uuid id
), participating_chats AS MATERIALIZED (
  SELECT jsonb_array_elements_text(COALESCE((SELECT grants FROM reader_projection)::jsonb->'participating_chats','[]'::jsonb))::uuid id
), node_access AS NOT MATERIALIZED (
  SELECT n.*, t.state AS thread_state, t.last_activity_at AS thread_activity_at,
         CASE WHEN pn.id IS NULL AND pc.id IS NULL THEN page.value ELSE
           jsonb_set(jsonb_set(page.value,'{participating}',
             to_jsonb(COALESCE((page.value->>'scope_main')::boolean,true)
               AND (pn.id IS NOT NULL OR COALESCE((page.value->>'participating')::boolean,false)))),
             '{chat,participating}',to_jsonb(COALESCE((page.value->>'scope_chat')::boolean,true)
               AND (pc.id IS NOT NULL OR COALESCE((page.value->'chat'->>'participating')::boolean,false)))) END AS "grant"
    -- node_id is unique. Keep this lookup parameterized when a parent probes its first visible child;
    -- flattening it lets the planner scan the whole thread table once per parent.
    FROM nodes n LEFT JOIN LATERAL (
      SELECT t.state,t.last_activity_at,t.environment_id,t.side_of FROM threads t
       WHERE n.kind='thread' AND t.node_id=n.id LIMIT 1
    ) t ON true
    LEFT JOIN environments e ON e.id = t.environment_id
    LEFT JOIN participating_nodes pn ON pn.id=n.id
    LEFT JOIN participating_chats pc ON pc.id=n.id
    -- Extract the final small grant directly, without copying the full projection's intermediate maps.
    CROSS JOIN LATERAL (SELECT COALESCE((SELECT grants FROM reader_projection)::jsonb #> ARRAY['objects',n.id::text],
           (SELECT grants FROM reader_projection)::jsonb #> ARRAY['threads',n.parent_id::text,
             COALESCE((SELECT grants FROM reader_projection)::jsonb #>> ARRAY['environments',e.id::text], e.placement, 'managed'),
             CASE WHEN n.archived_at IS NOT NULL THEN 'archived' ELSE 'live' END,
             CASE WHEN n.org_id = ANY($3::uuid[]) AND n.id IN (SELECT object_id FROM reader_owned)
               THEN 'owned' ELSE 'ordinary' END],
           '{"view":false,"named":false,"access":"path_only","share":false,"settings":false}'::jsonb) value) page
   WHERE n.deleted_at IS NULL AND NOT n.unlisted AND t.side_of IS NULL
     AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(n.path) AND gone.deleted_at IS NOT NULL)
)
, stored_sizes AS MATERIALIZED (
  -- Only recorded readable document storage is aggregated; private bytes never contribute.
  SELECT ancestor.id, sum(d.bytes + d.files_bytes)::bigint size_bytes
    FROM documents d JOIN nodes n ON n.id = d.node_id
    CROSS JOIN LATERAL unnest(n.path) ancestor(id)
   WHERE d.deleted_at IS NULL AND COALESCE(((SELECT grants FROM reader_projection)->'objects'->d.id::text->>'view')::boolean,false)
     AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(n.path) AND gone.deleted_at IS NOT NULL)
   GROUP BY ancestor.id
), node_rows AS NOT MATERIALIZED (
  SELECT n.kind, n.id::text id, n.name, n.parent_id::text parent_id, n.path, n.org_id,
         n.created_by, n.owner_id, n.created_at,
         GREATEST(n.activity_at,n.updated_at,n.created_at,n.thread_activity_at) last_activity,
         n.thread_state state, (SELECT measured.size_bytes FROM stored_sizes measured WHERE measured.id = n.id) size_bytes, NULL::jsonb takes,
         n."grant",
         n.id uuid_key
    FROM node_access n
   -- Only resources stand under the Resources group: its list reads no place, document or chat at all.
   WHERE false
), resource_rows AS NOT MATERIALIZED (
  SELECT 'environment'::text kind, e.id, e.name, e.home_node_id home, e.org_id, e.owner_id,
         e.created_at, e.last_activity_at last_activity, e.status state, e.retained_bytes size_bytes,
         -- The route uses the existing needs/limits resolver over these non-secret recorded fields.
         CASE WHEN e.placement = 'managed' AND t.id IS NOT NULL AND COALESCE(((SELECT grants FROM reader_projection)->'objects'->e.id::text->>'view')::boolean,false)
           THEN jsonb_build_object('spec',jsonb_build_object('needs',t.spec->'needs','resources',t.spec->'resources','resources_max',t.spec->'resources_max'),
             'config',(SELECT COALESCE(jsonb_object_agg(own.key,own.value),'{}'::jsonb) FROM jsonb_each(e.config) own WHERE own.key IN ('env.needs','env.resources')),
             'revision',e.revision) END takes
    FROM environments e LEFT JOIN env_templates t ON t.id = e.template_id WHERE e.deleted_at IS NULL
  UNION ALL SELECT 'provider', id, name, home_id, org_id, owner_id, created_at, updated_at, status, NULL, NULL FROM providers WHERE deleted_at IS NULL
  UNION ALL SELECT 'agent', id, name, home_id, org_id, owner_id, created_at, updated_at, CASE WHEN disabled THEN 'disabled' ELSE 'enabled' END, NULL, NULL FROM agents WHERE deleted_at IS NULL
  UNION ALL SELECT 'mcp_server', id, name, home_id, org_id, owner_id, created_at, updated_at, CASE WHEN enabled THEN 'enabled' ELSE 'disabled' END, NULL, NULL FROM mcp_servers WHERE deleted_at IS NULL AND environment_id IS NULL
  UNION ALL SELECT 'host', h.id, h.name, h.home_id, h.org_id, h.owner_id, h.created_at, h.load_at, CASE WHEN h.schedulable AND NOT h.disabled THEN 'open' ELSE 'closed' END, NULL, NULL FROM hosts h JOIN machines m ON m.id = h.machine_id WHERE m.deleted_at IS NULL
  UNION ALL SELECT 'template', id, name, home_id, org_id, owner_id, created_at, updated_at, CASE WHEN enabled THEN 'enabled' ELSE 'disabled' END, NULL, NULL FROM env_templates WHERE deleted_at IS NULL
  UNION ALL SELECT 'mount', id, name, home_id, org_id, owner_id, created_at, updated_at, CASE WHEN enabled THEN 'enabled' ELSE 'disabled' END, NULL, NULL FROM mounts WHERE deleted_at IS NULL
  UNION ALL SELECT 'skill', id, name, home_id, org_id, owner_id, created_at, updated_at, CASE WHEN enabled THEN 'enabled' ELSE 'disabled' END, NULL, NULL FROM skills WHERE deleted_at IS NULL
  UNION ALL SELECT 'pool', id, name, home_id, org_id, owner_id, created_at, updated_at, CASE WHEN (definition->>'enabled')::boolean THEN 'enabled' ELSE 'disabled' END, NULL, NULL FROM pools WHERE deleted_at IS NULL
), inventory AS NOT MATERIALIZED (
  SELECT kind,id,name,parent_id,path,org_id,created_by,owner_id,created_at,last_activity,state,size_bytes,takes,"grant" FROM node_rows
  UNION ALL
  SELECT 'document', d.id::text, d.title, d.node_id::text, n.path, d.org_id,
         d.created_by, d.owner_id, d.created_at, d.updated_at, NULL, d.bytes + d.files_bytes, NULL,
         COALESCE((SELECT grants FROM reader_projection)->'objects'->d.id::text, '{}'::jsonb)
    FROM documents d JOIN nodes n ON n.id = d.node_id
   WHERE d.deleted_at IS NULL AND false
     AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(n.path) AND gone.deleted_at IS NOT NULL)
  UNION ALL
  -- Keep node paths plain and the shared parent expression intact, so both existing indexes remain usable.
  SELECT 'chat', c.id::text,
         COALESCE(c.name, CASE WHEN COALESCE((n."grant"->'chat'->>'scope_name_fallback')::boolean,true) THEN n.name ELSE '' END),
         COALESCE(c.node_id, c.home_id, c.org_id)::text, n.path, c.org_id,
         c.created_by, NULL, c.created_at, c.last_message_at, NULL, NULL, NULL,
         CASE WHEN COALESCE((n."grant"->'chat'->>'scope_name_fallback')::boolean,true) OR c.name IS NOT NULL
           THEN COALESCE(n."grant"->'chat', '{}'::jsonb)
           ELSE jsonb_set(COALESCE(n."grant"->'chat', '{}'::jsonb),'{named}','false'::jsonb) END
    FROM chats c JOIN nodes root ON root.id = c.org_id JOIN node_rows n ON n.uuid_key = c.node_id
   WHERE c.node_id IS NOT NULL AND false
     AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(n.path) AND gone.deleted_at IS NOT NULL)
  UNION ALL
  SELECT 'chat', c.id::text,
         COALESCE(c.name, (SELECT string_agg(u.display_name, ', ' ORDER BY u.username) FROM chat_members cm JOIN users u ON u.id = cm.user_id WHERE cm.chat_id = c.id AND cm.left_at IS NULL), ''),
         COALESCE(c.node_id, c.home_id, c.org_id)::text, home.path, c.org_id,
         c.created_by, NULL, c.created_at, c.last_message_at, NULL, NULL, NULL,
         COALESCE((SELECT grants FROM reader_projection)->'objects'->c.id::text, '{}'::jsonb)
    FROM chats c JOIN nodes root ON root.id = c.org_id JOIN nodes home ON home.id=COALESCE(c.home_id,c.org_id)
   WHERE c.node_id IS NULL AND false
     AND NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(home.path) AND gone.deleted_at IS NOT NULL)
  UNION ALL
  SELECT r.kind, r.id::text, r.name, 'resources', COALESCE(n.path, '{}'::uuid[]), r.org_id,
         NULL, r.owner_id, r.created_at, r.last_activity, r.state, r.size_bytes, r.takes,
         COALESCE((SELECT grants FROM reader_projection)->'objects'->r.id::text, '{}'::jsonb)
    FROM resource_rows r LEFT JOIN nodes n ON n.id = r.home
   WHERE n.id IS NULL OR NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id = ANY(n.path) AND gone.deleted_at IS NOT NULL)
  UNION ALL
  SELECT 'machine', m.id::text, m.name, 'resources', COALESCE(n.path,'{}'::uuid[]), CASE WHEN h.id IS NULL THEN m.org_id ELSE h.org_id END,
         NULL, m.owner_id, m.created_at, m.last_seen_at, CASE WHEN m.status = 'revoked' THEN 'revoked' WHEN m.online THEN 'online' ELSE 'offline' END, NULL, NULL,
         CASE WHEN (SELECT grants FROM reader_projection) ? 'inventory_machines'
           THEN COALESCE((SELECT grants FROM reader_projection)->'inventory_machines'->m.id::text,'{}'::jsonb)
           ELSE COALESCE((SELECT grants FROM reader_projection)->'objects'->COALESCE(h.id,m.id)::text,'{}'::jsonb) END
    FROM machines m LEFT JOIN hosts h ON h.machine_id=m.id
    LEFT JOIN nodes n ON n.id=CASE WHEN h.id IS NULL THEN m.home_id ELSE h.home_id END
   WHERE m.runtime_id IS NULL AND m.deleted_at IS NULL
      AND (n.id IS NULL OR NOT EXISTS (SELECT 1 FROM nodes gone WHERE gone.id=ANY(n.path) AND gone.deleted_at IS NOT NULL))
), authorized AS NOT MATERIALIZED (
  SELECT i.*, ((COALESCE((i."grant"->>'view')::boolean,false)
      OR (COALESCE((i."grant"->>'listed')::boolean,false) AND $9::uuid IS NULL AND $10::timestamptz IS NULL AND $11::timestamptz IS NULL AND $29::timestamptz IS NULL
        AND $30::text IS NULL AND $31::text IS NULL AND $32::text IS NULL AND NOT $33::boolean AND $34::uuid IS NULL))
    AND (cardinality($8::text[]) = 0 OR i.kind = ANY($8))
    AND ($9::uuid IS NULL OR i.owner_id = $9)
    AND ($10::timestamptz IS NULL OR i.created_at >= $10)
    AND ($11::timestamptz IS NULL OR i.created_at <= $11)
    AND ($29::timestamptz IS NULL OR i.last_activity >= $29)
    AND ($30::text IS NULL OR i.state = $30)
    AND ($31::text IS NULL OR i.kind = 'agent' AND EXISTS (SELECT 1 FROM agents a WHERE a.id=i.id::uuid AND a.harness_kind=$31))
    AND ($32::text IS NULL OR CASE i.kind
      WHEN 'template' THEN EXISTS (SELECT 1 FROM env_templates t WHERE t.id=i.id::uuid AND t.kind=$32)
      WHEN 'environment' THEN EXISTS (SELECT 1 FROM environments e WHERE e.id=i.id::uuid AND CASE WHEN e.template_id IS NULL THEN 'machine' ELSE 'template' END=$32)
      WHEN 'pool' THEN EXISTS(SELECT 1 FROM pools p WHERE p.id=i.id::uuid AND p.kind=$32)
      WHEN 'agent' THEN $32='system' AND EXISTS (SELECT 1 FROM agents a WHERE a.id=i.id::uuid AND a.home_id IS NULL)
      ELSE false END)
    AND (NOT $33::boolean OR COALESCE((i."grant"->>'library_scope')::boolean,false))
    AND ($34::uuid IS NULL OR i.path @> ARRAY[$34])) fits
    FROM inventory i WHERE cardinality($8::text[]) = 0 OR i.kind = ANY($8)
), filter_paths AS MATERIALIZED (
  -- A match itself uses its direct filter flag; only ancestors need a separate reachability set.
  SELECT DISTINCT ancestor.id FROM authorized i CROSS JOIN LATERAL unnest(i.path) ancestor(id)
   WHERE $21 AND i.fits AND i.kind IN ('org','project','topic','thread','document','chat')
     AND (i.kind IN ('document','chat') OR ancestor.id::text <> i.id)
), reachable AS MATERIALIZED (
  SELECT DISTINCT jsonb_array_elements_text((SELECT grants FROM reader_projection)->'reachable')::uuid id
  UNION
  SELECT DISTINCT unnest(topic.path)
    FROM nodes topic
   WHERE topic.kind = 'topic' AND topic.deleted_at IS NULL
     AND NOT COALESCE(((SELECT grants FROM reader_projection)->'objects'->topic.id::text->>'view')::boolean, false) AND EXISTS (
     SELECT 1 FROM node_rows child WHERE child.parent_id = topic.id::text
       AND (COALESCE((child."grant"->>'view')::boolean, false) OR COALESCE((child."grant"->'chat'->>'view')::boolean, false))
   )
), focus_paths AS MATERIALIZED (
  SELECT DISTINCT unnest(i.path) id FROM authorized i
   WHERE COALESCE((i."grant"->>'participating')::boolean,false)
      OR COALESCE((i."grant"->'chat'->>'participating')::boolean,false)
), admin_paths AS MATERIALIZED (
  SELECT DISTINCT unnest(i.path) id FROM authorized i
   WHERE $23 IS TRUE AND i."grant"->'admin_access' IS NOT NULL AND i."grant"->'admin_access' <> 'null'::jsonb
), kept_path AS MATERIALIZED (
  -- A locator keeps only a path its reader may already learn through current content.
  SELECT DISTINCT unnest(i.path) id FROM authorized i
   WHERE $40::uuid IS NOT NULL AND COALESCE((i."grant"->>'view')::boolean,false)
     AND i.kind IN ('org','project','topic','thread','document','chat')
     AND (i.id=$40::text OR i.kind IN ('document','chat') AND i.parent_id=$40::text)
), hidden_topics AS MATERIALIZED (
  -- Done topics retain exactly the work that makes their tree row need attention.
  SELECT n.id FROM node_access n JOIN topics topic ON topic.node_id=n.id
   WHERE $39::boolean AND topic.status='done' AND n.deleted_at IS NULL
     AND COALESCE((n."grant"->>'view')::boolean,false)
     AND NOT EXISTS (SELECT 1 FROM kept_path current WHERE current.id=n.id)
     AND NOT EXISTS (
       SELECT 1 FROM node_access child JOIN threads th ON th.node_id=child.id
       LEFT JOIN thread_reads seen ON seen.thread_id=th.node_id AND seen.user_id=$1 AND seen.continuation_id=th.active_continuation_id
       WHERE n.id=ANY(child.path) AND child.archived_at IS NULL
         AND COALESCE((child."grant"->>'view')::boolean,false)
         AND (EXISTS (SELECT 1 FROM approvals a WHERE a.thread_id=child.id AND a.state='pending')
           OR th.activity_seq>COALESCE(seen.last_read_seq,0) AND (seen.thread_id IS NOT NULL OR COALESCE((
             SELECT s.level<>'off' FROM subscriptions s WHERE s.user_id=$1 AND s.node_id=ANY(child.path)
             ORDER BY array_position(child.path,s.node_id) DESC LIMIT 1),false))))
     AND NOT EXISTS (
       SELECT 1 FROM node_access child JOIN chats c ON c.node_id=child.id JOIN chat_states cs ON cs.chat_id=c.id AND cs.user_id=$1
       LEFT JOIN notification_prefs prefs ON prefs.user_id=cs.user_id
       WHERE n.id=ANY(child.path) AND COALESCE((child."grant"->'chat'->>'view')::boolean,false)
         AND (cs.mentions_unread>0 OR c.last_message_seq>cs.last_read_seq AND COALESCE(cs.level, CASE WHEN cs.engaged THEN COALESCE(prefs.chat_node_level, 'mentions') ELSE 'off' END)<>'off'))
), candidates AS MATERIALIZED (
  SELECT i.* FROM authorized i
   WHERE (NOT $22 OR COALESCE((i."grant"->>'participating')::boolean,false)
        OR (false AND $20 AND i.kind IN ('org','project','topic','thread') AND EXISTS (SELECT 1 FROM focus_paths p WHERE p.id::text=i.id)))
     AND (NOT $35::boolean OR COALESCE((i."grant"->>'view')::boolean,false))
     AND ($36::text IS NULL OR COALESCE((i."grant"->>'view')::boolean,false)
       AND CASE $36 WHEN 'opened' THEN EXISTS (SELECT 1 FROM recents visit WHERE visit.user_id=$1 AND visit.kind=i.kind AND visit.id=i.id::uuid)
         WHEN 'active' THEN i.kind IN ('thread','document') END)
     AND (NOT $37::boolean OR i.kind IN ('org','project','topic','thread','document','chat')
       AND ('thread'=ANY($8::text[]) OR EXISTS (SELECT 1 WHERE cardinality($8::text[])=0)
         OR NOT EXISTS (SELECT 1 FROM nodes ancestor WHERE ancestor.id=ANY(i.path) AND ancestor.kind='thread')))
     AND ($38::boolean OR NOT EXISTS (SELECT 1 FROM nodes ancestor WHERE ancestor.id=ANY(i.path) AND ancestor.archived_at IS NOT NULL))
     AND (NOT $39::boolean OR NOT EXISTS (SELECT 1 FROM hidden_topics hidden WHERE hidden.id=ANY(i.path)))
     AND ($23::boolean IS NULL
       OR $23 = (i."grant"->'admin_access' IS NOT NULL AND i."grant"->'admin_access' <> 'null'::jsonb)
       OR (false AND $23 AND $20 AND i.kind IN ('org','project','topic','thread') AND EXISTS (SELECT 1 FROM admin_paths p WHERE p.id::text=i.id)))
     AND (COALESCE((i."grant"->>'listed')::boolean, (i."grant"->>'view')::boolean, false)
      OR ($20 AND i.kind = 'thread' AND COALESCE((i."grant"->'chat'->>'view')::boolean,false))
      OR (false AND $20 AND i.kind IN ('org','project','topic','thread') AND
          ($6 OR EXISTS (SELECT 1 FROM reachable r WHERE r.id::text = i.id))))
), selected AS (
  SELECT i.*, CASE WHEN false AND $20 AND i.kind IN ('org','project','topic','thread') THEN EXISTS (
      SELECT 1 FROM candidates child WHERE child.parent_id = i.id
        AND (NOT $21 OR child.fits OR (child.kind IN ('org','project','topic','thread')
          AND child.id IN (SELECT id::text FROM filter_paths)))
    ) ELSE false END has_children
    FROM candidates i
   WHERE (NOT $20 AND COALESCE((i."grant"->>'listed')::boolean, (i."grant"->>'view')::boolean, false) AND -- The direct predicate exposes one selective index condition; the array predicate keeps every literal term.
(cardinality($7::text[])=0 OR
 (CASE WHEN $35::boolean THEN concat_ws(' ',i.name,
      (SELECT concat_ws(' ',u.display_name,u.username) FROM users u WHERE u.id=i.owner_id),
      (SELECT string_agg((SELECT grants FROM reader_projection)->'resource_names'->>n.id::text,' ') FROM unnest(i.path) n(id))) ELSE i.name END ILIKE ($7::text[])[1] AND CASE WHEN $35::boolean THEN concat_ws(' ',i.name,
      (SELECT concat_ws(' ',u.display_name,u.username) FROM users u WHERE u.id=i.owner_id),
      (SELECT string_agg((SELECT grants FROM reader_projection)->'resource_names'->>n.id::text,' ') FROM unnest(i.path) n(id))) ELSE i.name END ILIKE ALL($7::text[])))

     AND CASE WHEN $5::text IS NULL THEN true WHEN $5 = 'resources' THEN i.parent_id = 'resources'
       WHEN $5 = 'shared' THEN NOT (i.org_id = ANY($3::uuid[])) ELSE ($36::text IS NULL OR i.id<>$5) AND (i.path @> ARRAY[$5::uuid]
         OR $37::boolean AND i.kind='chat' AND i.org_id=$5::uuid
           AND EXISTS (SELECT 1 FROM chats c WHERE c.id=i.id::uuid AND c.kind='group' AND c.node_id IS NULL)) END)
      OR ($20 AND CASE
        WHEN $5::text IS NULL THEN i.kind = 'org' AND i.parent_id IS NULL AND ($6 OR i.org_id = ANY($3::uuid[]))
        WHEN $5 = 'shared' THEN i.kind = 'org' AND i.parent_id IS NULL AND NOT (i.org_id = ANY($3::uuid[]))
        ELSE i.parent_id = $5 END)
), filtered AS (
  -- Only nodes can be ancestors of a matching item. A filtered-out leaf must not force the whole path set.
  SELECT * FROM selected i WHERE ($20 AND NOT $21)
    OR i.fits OR (false AND $20 AND i.kind IN ('org','project','topic','thread')
      AND i.id IN (SELECT id::text FROM filter_paths))
), groups AS (
  SELECT 'group'::text kind, g.id, g.id name, NULL::text parent_id, '{}'::uuid[] path, NULL::uuid org_id,
         NULL::uuid created_by, NULL::uuid owner_id, NULL::timestamptz created_at, NULL::timestamptz last_activity,
         NULL::text state, NULL::bigint size_bytes, NULL::jsonb takes,
         '{"view":false,"named":true,"access":"path_only","share":false,"settings":false}'::jsonb AS "grant",
         false fits,
         CASE WHEN g.id = 'resources' THEN EXISTS (SELECT 1 FROM candidates c WHERE parent_id = 'resources'
                AND (NOT $21 OR c.fits))
              ELSE EXISTS (SELECT 1 FROM candidates c WHERE kind = 'org' AND parent_id IS NULL AND NOT (org_id = ANY($3::uuid[]))
                AND (NOT $21 OR c.fits OR c.id IN (SELECT id::text FROM filter_paths))) END has_children
    FROM (VALUES ('resources'), ('shared')) g(id)
   WHERE false AND $5::text IS NULL AND $20 AND (NOT $6 OR g.id <> 'shared')
), keyed AS (
  SELECT i.*, CASE WHEN $36::text IS NULL THEN CASE WHEN $24::text='' THEN 0
      WHEN NOT (i.name ILIKE ALL($7::text[])) THEN 0
      WHEN lower(i.name)=lower($24) THEN 4
      WHEN starts_with(lower(i.name),lower($24)) THEN 3
      WHEN NOT EXISTS (SELECT 1 FROM unnest($7::text[]) part(pattern)
        WHERE NOT EXISTS (SELECT 1 FROM generate_series(1,char_length(i.name)) pos(at)
          WHERE (pos.at=1 OR substr(i.name,pos.at-1,1) !~ '[[:alnum:]]')
            AND substr(i.name,pos.at) ILIKE substr(part.pattern,2))) THEN 2
      ELSE 1 END ELSE 0 END AS relevance, $26::timestamptz AS score_at,
  CASE WHEN $20 OR $36::text IS NOT NULL THEN 0::double precision ELSE COALESCE(r.visit_count,0) * power(0.5,greatest(0,extract(epoch FROM ($26::timestamptz-r.visited_at)))/604800) END AS visit_score,
  CASE WHEN NOT $20 AND $36::text IS NULL AND COALESCE((i."grant"->>'view')::boolean,false) THEN i.last_activity END AS search_activity,
  CASE WHEN COALESCE((i."grant"->>'view')::boolean,false) THEN r.visited_at END AS last_opened,
  CASE WHEN i.kind = 'group' THEN '[]'::jsonb ELSE COALESCE((
    SELECT jsonb_agg(jsonb_build_object('id', tag.id, 'name', tag.name, 'color', tag.color, 'node',
      jsonb_build_object('id', place.id, 'kind', place.kind,
        'name', CASE WHEN COALESCE(((SELECT grants FROM reader_projection)->'objects'->place.id::text->>'named')::boolean,false) THEN place.name END,
        'redacted', NOT COALESCE(((SELECT grants FROM reader_projection)->'objects'->place.id::text->>'named')::boolean,false))) ORDER BY tag.name, tag.id)
      FROM (
        SELECT tag_id FROM node_tags WHERE node_id=CASE WHEN i.kind IN ('org','project','topic','thread') THEN i.id::uuid END
        UNION ALL
        SELECT tag_id FROM resource_tags WHERE resource_kind=i.kind
          AND resource_id=CASE WHEN i.kind IN ('provider','agent','environment','host','machine','template','mcp_server','mount','skill','pool') THEN i.id::uuid END
      ) tt JOIN tags tag ON tag.id=tt.tag_id JOIN nodes place ON place.id=tag.node_id
     WHERE COALESCE((i."grant"->>'view')::boolean, false)
  ), '[]'::jsonb) END tags,
  CASE WHEN COALESCE((i."grant"->>'view')::boolean, false) OR i.kind = 'group' THEN CASE $12
    WHEN 'name' THEN lower(i.name)
    WHEN 'kind' THEN i.kind
    WHEN 'created' THEN to_char(i.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US')
    WHEN 'last_activity' THEN to_char(i.last_activity AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US')
    WHEN 'opened' THEN to_char(r.visited_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US')
    WHEN 'where' THEN (SELECT string_agg(CASE WHEN COALESCE(((SELECT grants FROM reader_projection)->'objects'->n.id::text->>'named')::boolean,false) THEN lower(n.name) ELSE '…' END,' / ' ORDER BY array_position(i.path,n.id)) FROM nodes n WHERE n.id=ANY(i.path) AND n.id::text<>i.id)
    WHEN 'size' THEN lpad(i.size_bytes::text, 20, '0')
    -- Nonnegative IEEE bytes preserve numeric load order without rounding cursor boundaries.
    WHEN 'load' THEN encode(float8send(((SELECT grants FROM reader_projection)->'host_loads'->>i.id)::double precision),'hex')
    WHEN 'use' THEN lpad((SELECT grants FROM reader_projection)->'resource_uses'->>i.id,20,'0')
    WHEN 'running' THEN CASE WHEN i.kind='host' THEN lpad((SELECT count(*) FROM runtimes r WHERE r.host_id=i.id::uuid AND r.state IN ('creating','running') AND r.successor_of IS NULL)::text,20,'0') END
    WHEN 'owner' THEN (SELECT lower(u.display_name) FROM users u WHERE u.id = i.owner_id)
    WHEN 'created_by' THEN (SELECT lower(u.display_name) FROM users u WHERE u.id = i.created_by)
    WHEN 'activity_by' THEN (SELECT lower(u.display_name) FROM documents d JOIN users u ON u.id=d.updated_by WHERE d.id=CASE WHEN i.kind='document' THEN i.id::uuid END)
    WHEN 'state' THEN i.state
    WHEN 'my_access' THEN CASE i."grant"->>'access' WHEN 'view' THEN '1' WHEN 'take_part' THEN '2' WHEN 'manage' THEN '3' END
    WHEN 'tags' THEN (SELECT string_agg(lower(t.name), ',' ORDER BY lower(t.name)) FROM (
      SELECT tag_id FROM node_tags WHERE node_id=CASE WHEN i.kind IN ('org','project','topic','thread') THEN i.id::uuid END
      UNION ALL
      SELECT tag_id FROM resource_tags WHERE resource_kind=i.kind
        AND resource_id=CASE WHEN i.kind IN ('provider','agent','environment','host','machine','template','mcp_server','mount','skill','pool') THEN i.id::uuid END
    ) tt JOIN tags t ON t.id=tt.tag_id)
  END ELSE CASE WHEN $12 = 'name' AND (i."grant"->>'named')::boolean THEN lower(i.name) END END sort_key
  FROM (SELECT * FROM filtered UNION ALL SELECT * FROM groups) i
  LEFT JOIN recents r ON (NOT $20 OR $12='opened') AND r.user_id=$1 AND r.kind=i.kind
    AND r.id=CASE WHEN i.kind<>'group' THEN i.id::uuid END
), page AS MATERIALIZED (
SELECT * FROM keyed
 WHERE NOT $14 OR relevance < $25::integer OR (relevance = $25::integer AND (
   visit_score < $27::double precision OR (visit_score = $27::double precision AND (
   ($28::timestamptz IS NOT NULL AND (search_activity IS NULL OR search_activity < $28)) OR
   (search_activity IS NOT DISTINCT FROM $28::timestamptz AND (
   ($15::text IS NOT NULL AND (sort_key IS NULL OR (CASE WHEN $13 THEN sort_key < $15 ELSE sort_key > $15 END))) OR
   (sort_key IS NOT DISTINCT FROM $15::text AND (kind, id) > ($16::text, $17::text))))))))
 ORDER BY relevance DESC, visit_score DESC, search_activity DESC NULLS LAST, CASE WHEN NOT $13 THEN sort_key END ASC NULLS LAST,
          CASE WHEN $13 THEN sort_key END DESC NULLS LAST, kind, id
 LIMIT $18
)
SELECT page.*,
  (SELECT d.updated_by IS DISTINCT FROM $1 AND d.doc_seq>COALESCE(seen.seen_seq,-1)
    FROM documents d LEFT JOIN document_states seen ON seen.document_id=d.id AND seen.user_id=$1
    WHERE d.id=CASE WHEN page.kind='document' THEN page.id::uuid END AND COALESCE((page."grant"->>'view')::boolean,false)) document_unread,
  (SELECT jsonb_build_object('id',u.id,'kind',u.kind,'username',u.username,'display_name',u.display_name,'avatar_color',u.avatar_color)
    FROM documents d JOIN users u ON u.id=d.updated_by WHERE d.id=CASE WHEN page.kind='document' THEN page.id::uuid END
      AND COALESCE((page."grant"->>'view')::boolean,false)) activity_by_brief,
  (SELECT jsonb_build_object('id',u.id,'kind',u.kind,'username',u.username,'display_name',u.display_name,'avatar_color',u.avatar_color)
     FROM users u WHERE u.id = page.owner_id AND COALESCE((page."grant"->>'view')::boolean,false)) owner_brief,
  (SELECT jsonb_build_object('id',u.id,'kind',u.kind,'username',u.username,'display_name',u.display_name,'avatar_color',u.avatar_color)
     FROM users u WHERE u.id = page.created_by AND COALESCE((page."grant"->>'view')::boolean,false)) creator_brief,
  COALESCE((SELECT jsonb_agg(to_jsonb(s)) FROM settings s
    WHERE s.key IN ('sharing.allow_holders','env.needs','env.resources') AND (s.node_id IS NULL OR s.node_id = ANY(page.path))
      AND COALESCE((page."grant"->>'view')::boolean,false)), '[]'::jsonb) sharing_rows,
  (SELECT o.slug FROM orgs o WHERE o.node_id = CASE WHEN page.kind = 'org' THEN page.id::uuid END
     AND page.parent_id IS NULL AND COALESCE((page."grant"->>'view')::boolean,false)) root_address,
  (SELECT jsonb_build_object('id',n.uuid_key,'kind',n.kind,
      'name',CASE WHEN COALESCE((n."grant"->>'named')::boolean,false) THEN n.name END,
      'redacted',NOT COALESCE((n."grant"->>'named')::boolean,false))
    FROM node_rows n WHERE page.kind = 'chat' AND n.uuid_key = page.path[cardinality(page.path)]) path_tail,
  (SELECT c.node_id FROM chats c WHERE c.id=CASE WHEN page.kind='chat' THEN page.id::uuid END) chat_node_id
 FROM page
 ORDER BY relevance DESC, visit_score DESC, search_activity DESC NULLS LAST, CASE WHEN NOT $13 THEN sort_key END ASC NULLS LAST,
          CASE WHEN $13 THEN sort_key END DESC NULLS LAST, kind, id
"#),
(&["uuid", "uuid[]", "uuid[]", "timestamp with time zone", "uuid[]", "text[]", "uuid[]", "uuid[]", "uuid[]", "uuid", "uuid[]"], r#"-- Ordinary assignment summaries and current role/follow facts; never authorization.
WITH wanted AS MATERIALIZED (
 SELECT * FROM unnest($6::text[],$7::uuid[]) w(kind,id)
), sources(kind,id,home,followed) AS (
  SELECT 'node'::text,r.node_id,r.node_id,false FROM node_roles r
   WHERE r.removed_at IS NULL AND (r.expires_at IS NULL OR r.expires_at>$4)
     AND ((r.subject_kind = 'user' AND r.subject_id = $1)
      OR (r.subject_kind = 'group' AND r.subject_id = ANY($2))
      OR (r.subject_kind = 'members' AND r.subject_id = ANY($3))
      OR (r.subject_kind = 'role' AND EXISTS (
        SELECT 1 FROM access_holders($1, $4, false) h
         WHERE h.kind IN ('role','visible') AND h.id = r.subject_id
           AND (r.subject_role <> 'viewer' OR h.kind = 'visible')
           AND array_position(ARRAY['viewer','interactor','developer','admin'], h.role)
               >= array_position(ARRAY['viewer','interactor','developer','admin'], r.subject_role))))
  UNION ALL
  SELECT 'node',s.node_id,s.node_id,true FROM subscriptions s
   WHERE s.user_id=$1 AND s.level<>'off'
  UNION ALL
  SELECT 'chat',n.id,n.id,true
    FROM subscriptions sub JOIN nodes n ON n.id=sub.node_id AND n.kind='thread'
    JOIN chats c ON c.node_id=n.id
    LEFT JOIN chat_states s ON s.chat_id=c.id AND s.user_id=sub.user_id
    LEFT JOIN notification_prefs p ON p.user_id=sub.user_id
   WHERE sub.user_id=$1 AND sub.level='all' AND COALESCE(s.level, p.chat_direct_level, 'all')<>'off'
  UNION ALL
  SELECT 'chat',COALESCE(c.node_id,c.id),COALESCE(c.node_id,c.home_id,c.org_id),true
    FROM chat_states s JOIN chats c ON c.id=s.chat_id
    LEFT JOIN notification_prefs p ON p.user_id=s.user_id
   WHERE s.user_id=$1 AND c.kind='node' AND COALESCE(s.level, CASE WHEN s.engaged THEN COALESCE(p.chat_node_level, 'mentions') ELSE 'off' END)<>'off'
  UNION ALL
  SELECT 'chat',c.id,c.org_id,true
    FROM chat_members m JOIN chats c ON c.id=m.chat_id
    LEFT JOIN chat_states s ON s.chat_id=c.id AND s.user_id=m.user_id
    LEFT JOIN notification_prefs p ON p.user_id=m.user_id
   WHERE m.user_id=$1 AND m.left_at IS NULL AND (c.org_id=ANY($8::uuid[]) OR m.guest)
     AND COALESCE(s.level, p.chat_direct_level, 'all')<>'off'
), live AS MATERIALIZED (
  SELECT s.kind,s.id,p.path,s.followed FROM sources s JOIN participation_paths p ON p.node_id=s.home
   WHERE p.live AND NOT p.path && $9::uuid[]
     AND ($10::uuid IS NULL OR $10=ANY(p.path))
     AND (cardinality(p.path)=0 OR p.path[1]=ANY($11::uuid[]))
)
, subjects AS (
 SELECT 'user'::text AS kind,$1::uuid AS id UNION ALL SELECT 'group',id FROM unnest($2::uuid[]) g(id)
), candidates AS MATERIALIZED (
 -- Probe the subject/node/root prefix before asking which expiry buckets are current.
 SELECT p.node_id,subject.kind,subject.id,root.id AS scope_root
 FROM participation_paths p CROSS JOIN subjects subject CROSS JOIN unnest($11::uuid[]) root(id)
 CROSS JOIN LATERAL (
  SELECT 1 FROM participation_node_counts c
  WHERE c.subject_kind=subject.kind AND c.subject_id=subject.id AND c.node_id=p.node_id
   AND c.scope_root=root.id AND c.total>0 LIMIT 1
 ) present
 WHERE p.node_id=ANY($5::uuid[]) AND p.live
), expiry_keys AS MATERIALIZED (
 SELECT * FROM orch_participation_after_keys($4)
)
SELECT 'node' AS kind,p.node_id AS id FROM candidates p WHERE EXISTS (
 SELECT 1 FROM expiry_keys t JOIN participation_node_counts c
 ON c.subject_kind=p.kind AND c.subject_id=p.id AND c.node_id=p.node_id AND c.scope_root=p.scope_root
 AND c.time_shift=t.time_shift AND c.time_bucket=t.time_bucket
 WHERE (c.owner_org IS NULL OR c.owner_org=ANY($8::uuid[])) AND c.total>0
)

UNION
SELECT s.kind,s.id FROM live s
   WHERE EXISTS (SELECT 1 FROM wanted w WHERE w.kind=s.kind AND w.id=s.id)
      OR (s.kind IN ('node','chat') AND s.followed)
  UNION
  SELECT 'node',ancestor.id FROM live s CROSS JOIN LATERAL unnest(s.path) ancestor(id)
   WHERE ancestor.id=ANY($5::uuid[])
"#),
(&["uuid", "uuid[]", "uuid[]", "timestamp with time zone", "uuid[]", "text[]", "uuid[]", "uuid[]", "uuid[]", "uuid", "uuid[]"], r#"-- Ordinary assignment summaries and current role/follow facts; never authorization.
WITH wanted AS MATERIALIZED (
 SELECT * FROM unnest($6::text[],$7::uuid[]) w(kind,id)
), sources(kind,id,home,followed) AS (
  SELECT 'node'::text,r.node_id,r.node_id,false FROM node_roles r
   WHERE r.removed_at IS NULL AND (r.expires_at IS NULL OR r.expires_at>$4)
     AND ((r.subject_kind = 'user' AND r.subject_id = $1)
      OR (r.subject_kind = 'group' AND r.subject_id = ANY($2))
      OR (r.subject_kind = 'members' AND r.subject_id = ANY($3))
      OR (r.subject_kind = 'role' AND EXISTS (
        SELECT 1 FROM access_holders($1, $4, false) h
         WHERE h.kind IN ('role','visible') AND h.id = r.subject_id
           AND (r.subject_role <> 'viewer' OR h.kind = 'visible')
           AND array_position(ARRAY['viewer','interactor','developer','admin'], h.role)
               >= array_position(ARRAY['viewer','interactor','developer','admin'], r.subject_role))))
  UNION ALL
  SELECT 'node',s.node_id,s.node_id,true FROM subscriptions s
   WHERE s.user_id=$1 AND s.level<>'off'
  UNION ALL
  SELECT 'chat',n.id,n.id,true
    FROM subscriptions sub JOIN nodes n ON n.id=sub.node_id AND n.kind='thread'
    JOIN chats c ON c.node_id=n.id
    LEFT JOIN chat_states s ON s.chat_id=c.id AND s.user_id=sub.user_id
    LEFT JOIN notification_prefs p ON p.user_id=sub.user_id
   WHERE sub.user_id=$1 AND sub.level='all' AND COALESCE(s.level, p.chat_direct_level, 'all')<>'off'
  UNION ALL
  SELECT 'chat',COALESCE(c.node_id,c.id),COALESCE(c.node_id,c.home_id,c.org_id),true
    FROM chat_states s JOIN chats c ON c.id=s.chat_id
    LEFT JOIN notification_prefs p ON p.user_id=s.user_id
   WHERE s.user_id=$1 AND c.kind='node' AND COALESCE(s.level, CASE WHEN s.engaged THEN COALESCE(p.chat_node_level, 'mentions') ELSE 'off' END)<>'off'
  UNION ALL
  SELECT 'chat',c.id,c.org_id,true
    FROM chat_members m JOIN chats c ON c.id=m.chat_id
    LEFT JOIN chat_states s ON s.chat_id=c.id AND s.user_id=m.user_id
    LEFT JOIN notification_prefs p ON p.user_id=m.user_id
   WHERE m.user_id=$1 AND m.left_at IS NULL AND (c.org_id=ANY($8::uuid[]) OR m.guest)
     AND COALESCE(s.level, p.chat_direct_level, 'all')<>'off'
), live AS MATERIALIZED (
  SELECT s.kind,s.id,p.path,s.followed FROM sources s JOIN participation_paths p ON p.node_id=s.home
   WHERE p.live AND NOT p.path && $9::uuid[]
     AND ($10::uuid IS NULL OR $10=ANY(p.path))
     AND (cardinality(p.path)=0 OR p.path[1]=ANY($11::uuid[]))
)
, subjects AS MATERIALIZED (
 SELECT 'user'::text kind,$1::uuid id UNION SELECT 'group',id FROM unnest($2::uuid[]) g(id)
), direct_subjects AS MATERIALIZED (
 -- Test a subject's indexed prefix once before expanding absent object/expiry keys.
 SELECT subject.* FROM subjects subject CROSS JOIN LATERAL (
  SELECT 1 FROM participation_direct_counts c
   WHERE c.subject_kind=subject.kind AND c.subject_id=subject.id AND c.total>0 LIMIT 1 OFFSET 0
 ) present
), summary_subjects AS MATERIALIZED (
 SELECT subject.* FROM subjects subject CROSS JOIN LATERAL (
  SELECT 1 FROM participation_node_counts c
   WHERE c.subject_kind=subject.kind AND c.subject_id=subject.id AND c.total>0 LIMIT 1 OFFSET 0
 ) present
), expiry_keys AS MATERIALIZED (
 SELECT * FROM orch_participation_after_keys($4)
), direct_requests AS MATERIALIZED (
 -- An assignment elsewhere must not cause an expiry-key probe for every requested page.
 SELECT w.kind,w.id,subject.kind AS subject_kind,subject.id AS subject_id
 FROM wanted w CROSS JOIN direct_subjects subject CROSS JOIN LATERAL (
  SELECT 1 FROM participation_direct_counts c
   WHERE c.subject_kind=subject.kind AND c.subject_id=subject.id
    AND c.object_kind=w.kind AND c.object_id=w.id AND c.total>0 LIMIT 1 OFFSET 0
 ) present
), direct AS (
 SELECT w.kind,w.id FROM direct_requests w
 CROSS JOIN LATERAL (
  SELECT o.* FROM participation_object_facts o WHERE o.object_kind=w.kind AND o.object_id=w.id AND o.live OFFSET 0
 ) o LEFT JOIN participation_paths p ON p.node_id=o.home_id
 WHERE (o.home_id IS NULL OR p.live)
  AND NOT COALESCE(p.path,'{}'::uuid[]) && $9::uuid[]
  AND ($10::uuid IS NULL OR $10=ANY(p.path))
  AND (cardinality(COALESCE(p.path,'{}'::uuid[]))=0 OR p.path[1]=ANY($11::uuid[]))
  AND EXISTS (
   SELECT 1 FROM expiry_keys t CROSS JOIN LATERAL (
    SELECT 1 FROM participation_direct_counts c
    WHERE c.subject_kind=w.subject_kind AND c.subject_id=w.subject_id
     AND c.object_kind=w.kind AND c.object_id=w.id AND c.time_shift=t.time_shift AND c.time_bucket=t.time_bucket
     AND (c.owner_org IS NULL OR c.owner_org=ANY($8::uuid[])) AND c.total>0 LIMIT 1 OFFSET 0
   ) held
  )
), intersections AS (
 SELECT a.id marker,CASE
  WHEN $10::uuid IS NULL OR p.path @> ARRAY[$10::uuid] THEN a.id
  WHEN token.path @> ARRAY[a.id] THEN token.node_id END target
 FROM unnest($5::uuid[]) a(id) JOIN participation_paths p ON p.node_id=a.id AND p.live
 LEFT JOIN participation_paths token ON token.node_id=$10::uuid AND token.live
), targets AS MATERIALIZED (
 SELECT DISTINCT i.marker,i.target FROM intersections i JOIN participation_paths p ON p.node_id=i.target AND p.live
 WHERE NOT p.path && $9::uuid[]
), blockers AS MATERIALIZED (
 SELECT DISTINCT t.marker,p.node_id FROM targets t JOIN participation_paths p
  ON p.node_id=ANY($9::uuid[]) AND p.path @> ARRAY[t.target] AND p.live
 WHERE NOT EXISTS(SELECT 1 FROM unnest($9::uuid[]) other(id)
  WHERE other.id<>p.node_id AND p.path @> ARRAY[other.id])
), count_requests AS MATERIALIZED (
 SELECT target id FROM targets UNION SELECT node_id FROM blockers
), summary_requests AS MATERIALIZED (
 SELECT r.id,subject.kind AS subject_kind,subject.id AS subject_id,root.id AS scope_root
 FROM count_requests r CROSS JOIN summary_subjects subject CROSS JOIN unnest($11::uuid[]) root(id)
 CROSS JOIN LATERAL (
  SELECT 1 FROM participation_node_counts c
   WHERE c.subject_kind=subject.kind AND c.subject_id=subject.id
    AND c.node_id=r.id AND c.scope_root=root.id AND c.total>0 LIMIT 1 OFFSET 0
 ) present
), summary_cache_capacity AS (
 -- A tiny relation fits in one bounded cache and avoids repeated scans for absent expiry keys.
 SELECT 64 AS rows
), summary_sample AS MATERIALIZED (
 SELECT * FROM participation_node_counts LIMIT (SELECT rows+1 FROM summary_cache_capacity)
), summary_cache_mode AS MATERIALIZED (
 SELECT count(*)<=(SELECT rows FROM summary_cache_capacity) cached FROM summary_sample
), totals AS MATERIALIZED (
 SELECT r.id,coalesce(sum(held.total),0)::bigint total FROM summary_requests r CROSS JOIN expiry_keys t
 LEFT JOIN LATERAL (
  SELECT c.total FROM summary_sample c
  WHERE (SELECT cached FROM summary_cache_mode)
   AND c.subject_kind=r.subject_kind AND c.subject_id=r.subject_id AND c.node_id=r.id AND c.scope_root=r.scope_root
   AND c.time_shift=t.time_shift AND c.time_bucket=t.time_bucket
   AND (c.owner_org IS NULL OR c.owner_org=ANY($8::uuid[])) AND c.total>0
  UNION ALL
  SELECT c.total FROM participation_node_counts c
  WHERE NOT (SELECT cached FROM summary_cache_mode)
   AND c.subject_kind=r.subject_kind AND c.subject_id=r.subject_id AND c.node_id=r.id AND c.scope_root=r.scope_root
   AND c.time_shift=t.time_shift AND c.time_bucket=t.time_bucket
   AND (c.owner_org IS NULL OR c.owner_org=ANY($8::uuid[])) AND c.total>0
   -- Keep each complete summary-key lookup correlated instead of scanning unrelated homes.
   OFFSET 0
 ) held ON true GROUP BY r.id
), assigned_nodes AS (
 SELECT t.marker FROM targets t JOIN totals all_sources ON all_sources.id=t.target
 LEFT JOIN blockers b ON b.marker=t.marker LEFT JOIN totals blocked ON blocked.id=b.node_id
 GROUP BY t.marker,all_sources.total HAVING all_sources.total-coalesce(sum(blocked.total),0)>0
)
SELECT kind,id FROM direct
UNION SELECT 'node',marker FROM assigned_nodes

UNION
SELECT s.kind,s.id FROM live s
   WHERE EXISTS (SELECT 1 FROM wanted w WHERE w.kind=s.kind AND w.id=s.id)
      OR (s.kind IN ('node','chat') AND s.followed)
  UNION
  SELECT 'node',ancestor.id FROM live s CROSS JOIN LATERAL unnest(s.path) ancestor(id)
   WHERE ancestor.id=ANY($5::uuid[])
"#),
(&["uuid[]"], r#"SELECT 'environment'::text AS kind, x.id, x.name, x.owner_id, x.home_node_id AS home_id,
        x.org_id AS org_id, (x.status = 'disabled') AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        x.placement AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM environments x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1)"#),
(&["uuid[]"], r#"SELECT 'machine'::text AS kind,x.id,x.name,x.owner_id,x.home_id,x.org_id,
        (x.status='revoked') AS disabled,(x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement,false AS subscription,NULL::text AS harness_kind,
        '{}'::text[] AS arrangements,x.id AS machine_id,x.owner_id AS machine_owner_id
       FROM machines x WHERE x.runtime_id IS NULL AND NOT EXISTS (SELECT 1 FROM hosts h WHERE h.machine_id=x.id) AND x.id = ANY($1)"#),
(&["uuid[]"], r#"SELECT 'provider'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (x.status = 'disabled') AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        provider_placement(x.machine_id) AS placement, (x.kind = 'subscription') AS subscription, x.harness_kind AS harness_kind,
        x.arrangements AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM providers x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'agent'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        x.disabled AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, x.harness_kind AS harness_kind,
        '{}'::text[] AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM agents x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'environment'::text AS kind, x.id, x.name, x.owner_id, x.home_node_id AS home_id,
        x.org_id AS org_id, (x.status = 'disabled') AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        x.placement AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM environments x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'host'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        x.disabled AS disabled, (m.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM hosts x JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'machine'::text AS kind,x.id,x.name,x.owner_id,x.home_id,x.org_id,
        (x.status='revoked') AS disabled,(x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement,false AS subscription,NULL::text AS harness_kind,
        '{}'::text[] AS arrangements,x.id AS machine_id,x.owner_id AS machine_owner_id
       FROM machines x WHERE x.runtime_id IS NULL AND NOT EXISTS (SELECT 1 FROM hosts h WHERE h.machine_id=x.id) AND x.id = ANY($1) UNION ALL SELECT 'template'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM env_templates x WHERE x.id = ANY($1) UNION ALL SELECT 'mcp_server'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM mcp_servers x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.environment_id IS NULL AND x.id = ANY($1) UNION ALL SELECT 'mount'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM mounts x WHERE x.id = ANY($1) UNION ALL SELECT 'skill'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM skills x WHERE x.id = ANY($1) UNION ALL SELECT 'pool'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT (x.definition->>'enabled')::boolean) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM pools x WHERE x.id = ANY($1)"#),
(&["uuid[]"], r#"SELECT 'provider'::text AS subject_kind,t.provider_id AS subject_id,'thread'::text AS kind,
                    t.node_id AS id,n.name,'binding'::text AS relation,NULL::timestamptz AS until
               FROM threads t JOIN nodes n ON n.id=t.node_id WHERE t.provider_id=ANY($1)"#),
(&["uuid[]"], r#"SELECT * FROM port_openings WHERE environment_id=ANY($1) AND state NOT IN ('closed','refused','waiting') ORDER BY environment_id,opened_at,id"#),
(&["uuid[]"], r#"SELECT DISTINCT ON (chat_id) id, chat_id, kind, author_id, author_thread_id, author_agent, content, reply_to_id, mentions, mentions_all, mention_targets, asked_agents, reactions, client_id, search_text, edited_at, pinned_at, pinned_by, deleted_at, deleted_by, seq_created, seq_updated, created_at FROM chat_messages WHERE chat_id = ANY($1) AND kind = 'message'
          ORDER BY chat_id, seq_created DESC, id DESC"#),
(&["uuid[]"], r#"SELECT d.id, d.node_id, d.org_id, d.owner_id, d.created_by, d.created_by_thread, d.created_by_agent,
    d.title, d.description, d.doc_seq, d.seq_updated, d.purged_seq, d.block_count, d.bytes, d.files_bytes, d.version, d.version_at,
    d.span, d.told, d.created_at, d.updated_at, d.updated_by, d.deleted_at, d.deleted_by FROM documents d WHERE d.id = ANY($1)"#),
(&["uuid[]"], r#"SELECT d.id, d.node_id, d.org_id, d.owner_id, d.created_by, d.created_by_thread, d.created_by_agent,
    d.title, d.description, d.doc_seq, d.seq_updated, d.purged_seq, d.block_count, d.bytes, d.files_bytes, d.version, d.version_at,
    d.span, d.told, d.created_at, d.updated_at, d.updated_by, d.deleted_at, d.deleted_by FROM nodes n
           JOIN documents d ON d.id = n.readme_document_id AND d.node_id = n.id AND d.deleted_at IS NULL
          WHERE n.id = ANY($1)"#),
(&["uuid[]"], r#"SELECT e.id, e.object_kind, e.object_id, e.page, e.profile, e.permission, e.holder_kind, e.holder_id, e.holder_role,
         e.options, e.expires_at, e.note, e.source, e.created_by, e.created_at, e.renewed_at, e.removed_at, e.removed_by, e.revision FROM permission_entries e WHERE e.id = ANY($1) ORDER BY e.created_at, e.id"#),
(&["uuid[]"], r#"SELECT e.id,CASE WHEN h.id IS NULL THEN 'machine' ELSE 'host' END,COALESCE(h.id,m.id)
         FROM environments e JOIN machines m ON m.id=e.machine_id
         LEFT JOIN hosts h ON h.machine_id=m.id
         WHERE e.id=ANY($1) AND e.placement='connected' AND e.template_id IS NULL
           AND e.deleted_at IS NULL AND m.placement='connected' AND m.runtime_id IS NULL
           AND m.deleted_at IS NULL AND m.status='active'"#),
(&["uuid[]"], r#"SELECT e.id,CASE WHEN r.id IS NOT NULL OR e.template_id IS NOT NULL THEN h.machine_id ELSE e.machine_id END AS machine_id,
                CASE WHEN r.id IS NOT NULL THEN jsonb_build_object('lifecycle','unit') || COALESCE(h.drivers -> r.driver,'{}'::jsonb)
                     WHEN e.template_id IS NULL THEN m.facts -> 'environment_descriptor'
                     ELSE jsonb_build_object('lifecycle','unit') ||
                         COALESCE(CASE WHEN h.id IS NOT NULL THEN h.drivers -> t.driver ELSE offered.descriptor END,'{}'::jsonb) END AS descriptor,
                m.facts -> 'policy' AS policy,
                COALESCE((SELECT c.body #>> '{spec,runtime}' FROM commands c WHERE r.id IS NOT NULL AND c.kind = 'node.runtime.create'
                           AND c.body ->> 'runtime_id' = r.id::text AND c.state IN ('queued','sent','accepted','succeeded')
                         ORDER BY c.created_at DESC, c.id DESC LIMIT 1),
                         e.config ->> 'env.runtime', t.spec ->> 'runtime') AS runtime
           FROM environments e
           LEFT JOIN env_templates t ON t.id=e.template_id
           LEFT JOIN LATERAL (SELECT r.id,r.host_id,r.driver FROM runtimes r
               WHERE r.environment_id=e.id AND r.state NOT IN ('retired','removed') AND r.successor_of IS NULL
                 AND NOT (e.status='moving' AND e.machine_id IS NOT NULL AND r.generation>e.generation)
               ORDER BY r.created_at DESC LIMIT 1) r ON true
           LEFT JOIN nodes home ON home.id=e.home_node_id
           LEFT JOIN LATERAL (SELECT CASE WHEN s.value->>'type'='single' AND s.value#>>'{resource,kind}'='host' THEN s.value#>>'{resource,id}' END AS host_id,s.locked FROM settings s
               WHERE s.key='env.host_id' AND (s.node_id IS NULL OR s.node_id=ANY(home.path))
               ORDER BY s.locked DESC,
                   CASE WHEN s.locked THEN COALESCE(array_position(home.path,s.node_id),0) END ASC,
                   COALESCE(array_position(home.path,s.node_id),0) DESC LIMIT 1) scoped ON true
           LEFT JOIN LATERAL (SELECT j.plan->>'host' AS host_id FROM jobs j
               WHERE j.environment_id=e.id AND j.plan ? 'host' ORDER BY j.created_at DESC LIMIT 1) planned ON true
           LEFT JOIN LATERAL (SELECT target.* FROM hosts target
               WHERE CASE WHEN r.id IS NOT NULL THEN target.id=r.host_id ELSE
                   target.id::text=COALESCE(planned.host_id,CASE WHEN scoped.locked THEN scoped.host_id
                        WHEN e.config ? 'env.host_id' THEN CASE WHEN e.config->'env.host_id'->>'type'='single' AND e.config#>>'{env.host_id,resource,kind}'='host' THEN e.config#>>'{env.host_id,resource,id}' END ELSE scoped.host_id END) END
               ORDER BY target.schedulable DESC,target.id LIMIT 1) h ON true
           LEFT JOIN LATERAL (SELECT target.drivers -> t.driver AS descriptor FROM hosts target
               WHERE r.id IS NULL AND e.template_id IS NOT NULL AND h.id IS NULL
                 AND target.drivers ? t.driver AND NOT target.disabled
               ORDER BY target.schedulable DESC,target.id LIMIT 1) offered ON true
           LEFT JOIN machines m ON m.id=CASE WHEN r.id IS NOT NULL OR e.template_id IS NOT NULL THEN h.machine_id ELSE e.machine_id END
          WHERE e.id=ANY($1)"#),
(&["uuid[]"], r#"SELECT id FROM nodes WHERE org_id=ANY($1) AND kind='org' AND deleted_at IS NULL ORDER BY array_length(path,1),id"#),
(&["uuid[]"], r#"SELECT id, kind, host_id, machine_id, unit_name, successor_of, provider_id, loss_missing,
        environment_id, driver, template_id, spec_hash, generation, state, state_detail, remove_at, volumes,
        last_active_at, created_at, updated_at FROM runtimes
              WHERE provider_id = ANY($1) AND kind = 'provider' AND successor_of IS NULL
                AND state NOT IN ('retired', 'removed')"#),
(&["uuid[]"], r#"SELECT id, kind, username, display_name, avatar_color FROM users WHERE id = ANY($1)"#),
(&["uuid[]"], r#"SELECT id, kind, visibility, node_id, home_id, org_id, direct_key, name, created_by, next_seq, seq_state, last_message_seq, last_message_at, created_at FROM chats WHERE id = ANY($1)"#),
(&["uuid[]"], r#"SELECT id, name FROM agents WHERE id = ANY($1)"#),
(&["uuid[]"], r#"SELECT id, name, owner_id, org_id, home_id, kind, harness_kind, agent_id, protocols, provider_placement(machine_id) AS placement, machine_id,
                    key_machine_id, arrangements, held_by_environment_id, status, status_detail, sources, facts, revision, observation_revision, deleted_at
               FROM providers WHERE id = ANY($1)"#),
(&["uuid[]"], r#"SELECT id, name, owner_id, org_id, home_id, kind, harness_kind, agent_id, upstreams,
        config, model_group_options, service_offerings, protocols, provider_placement(machine_id) AS placement, machine_id, key_machine_id, arrangements, held_by_environment_id, held_since,
        runtime_config, status, status_detail, runtime_unavailable, sources, facts,
        (SELECT catalogue.listed FROM provider_model_lists catalogue WHERE catalogue.provider_id = providers.id) AS listed_models,
        facts_overrides, facts_at, revision, observation_revision, created_at, updated_at FROM providers WHERE id = ANY($1) AND deleted_at IS NULL
              ORDER BY created_at, id"#),
(&["uuid[]"], r#"SELECT id, node_id, name, color FROM tags WHERE id = ANY($1)"#),
(&["uuid[]"], r#"SELECT id, node_id, provider_id, subject_kind, subject_id, subject_role, split, models, services, purposes,
        tiers, harness_kinds, meter, period, counted_from, amount::text AS amount, at_limit, warn_percent, uncounted, note,
        enabled, revision, created_by, created_at, updated_at FROM usage_caps WHERE enabled AND provider_id = ANY($1) ORDER BY created_at, id"#),
(&["uuid[]"], r#"SELECT id, placement='managed' OR template_id IS NOT NULL FROM environments WHERE id=ANY($1)"#),
(&["uuid[]"], r#"SELECT id, revision, name, owner_id, placement, host_id, runtime_id, roles, platform_os, platform_arch,
         connector_version, protocol_version, cert_serial, cert_fingerprint, cert_not_after,
         cert_public_key, cert_next_fingerprint, cert_next_public_key, cert_next_serial,
         cert_next_not_after, cert_next_again, status, lost_at,
         online, last_seen_at, session_started_at, host(last_ip) AS last_ip, rate_up_bps, rate_down_bps, facts,
         created_at, updated_at, deleted_at FROM machines WHERE id=ANY($1) AND runtime_id IS NULL AND deleted_at IS NULL ORDER BY id"#),
(&["uuid[]"], r#"SELECT id, username FROM users WHERE id = ANY($1)"#),
(&["uuid[]"], r#"SELECT id,connector_version,roles FROM machines WHERE id=ANY($1)"#),
(&["uuid[]"], r#"SELECT id,credential_home FROM providers WHERE id=ANY($1) AND credential_home IS NOT NULL"#),
(&["uuid[]"], r#"SELECT id,disabled,
                jsonb_build_object('attach',jsonb_build_object('home',profile#>'{attach,home}')),
                jsonb_strip_nulls(jsonb_build_object(
                    'native_provider',CASE WHEN jsonb_typeof(d.value->'native_provider')='object' THEN
                        jsonb_build_object('title',d.value#>'{native_provider,title}',
                            'plans',COALESCE(d.value#>'{native_provider,plans}','{}'::jsonb)) ELSE NULL END,
                    'capabilities',d.value->'capabilities'))
             FROM agents CROSS JOIN LATERAL (SELECT descriptor || descriptor_overrides AS value) d
             WHERE id=ANY($1) AND deleted_at IS NULL"#),
(&["uuid[]"], r#"SELECT id,runtime_id,facts FROM machines WHERE id=ANY($1)"#),
(&["uuid[]"], r#"SELECT id,upstreams FROM providers WHERE id=ANY($1)"#),
(&["uuid[]"], r#"SELECT m.id,
                    CASE WHEN m.placement = 'managed' THEN COALESCE(h.name, m.name) ELSE m.name END AS name,
                    m.online, m.platform_os, m.placement, m.host_id
               FROM machines m LEFT JOIN hosts h ON h.id = m.host_id
              WHERE m.id = ANY($1) AND m.deleted_at IS NULL"#),
(&["uuid[]"], r#"SELECT m.id, plugin->>'name', plugin->'descriptor'
               FROM machines m
               CROSS JOIN LATERAL jsonb_array_elements(
                 CASE WHEN jsonb_typeof(m.facts->'plugins')='array' THEN m.facts->'plugins'
                      ELSE '[]'::jsonb END) plugin
              WHERE m.id=ANY($1) AND m.deleted_at IS NULL
                AND plugin->>'kind'='provider' AND plugin->>'name' IS NOT NULL"#),
(&["uuid[]"], r#"SELECT m.user_id, m.org_id, m.domain_id,
        string_agg(o.slug, '.' ORDER BY a.position) || '.' || u.username AS address
        FROM org_members m JOIN users u ON u.id = m.user_id JOIN nodes d ON d.id = m.domain_id
        CROSS JOIN LATERAL unnest(d.path) WITH ORDINALITY a(id, position) JOIN orgs o ON o.node_id = a.id
        WHERE m.user_id = ANY($1) AND d.deleted_at IS NULL GROUP BY m.user_id, m.org_id, m.domain_id, u.username"#),
(&["uuid[]"], r#"SELECT machine_id, id, name FROM hosts WHERE machine_id = ANY($1)
             UNION ALL
             SELECT m.id, h.id, h.name FROM machines m JOIN hosts h ON h.id = m.host_id
              WHERE m.id = ANY($1) AND m.runtime_id IS NOT NULL"#),
(&["uuid[]"], r#"SELECT machine_id,recommended_version,state,detail,command_id,requested_by FROM component_updates WHERE machine_id=ANY($1)"#),
(&["uuid[]"], r#"SELECT machine_id,subject,confirmed_by,confirmed_at FROM machine_execution_confirmations
         WHERE machine_id=ANY($1) ORDER BY id"#),
(&["uuid[]"], r#"SELECT n.id, (SELECT count(*) FROM nodes c
                        WHERE c.parent_id = n.id AND c.kind = 'project' AND c.deleted_at IS NULL AND NOT c.unlisted)
           FROM nodes n WHERE n.id = ANY($1) AND n.kind = 'project'"#),
(&["uuid[]"], r#"SELECT n.id, (SELECT count(*) FROM nodes c
                        WHERE c.parent_id = n.id AND c.kind = 'topic' AND c.deleted_at IS NULL AND NOT c.unlisted)
           FROM nodes n WHERE n.id = ANY($1) AND n.kind = 'project'"#),
(&["uuid[]"], r#"SELECT node_id, slug FROM orgs WHERE node_id = ANY($1)"#),
(&["uuid[]"], r#"SELECT p.id AS provider_id,COALESCE(h.machine_id,p.machine_id) AS machine_id,
            CASE WHEN r.id IS NOT NULL THEN jsonb_build_object('lifecycle','unit') || COALESCE(h.drivers -> r.driver,'{}'::jsonb) ELSE COALESCE(m.facts -> 'provider_runtime_descriptor',m.facts -> 'environment_descriptor') END AS descriptor,
            m.facts -> 'policy' AS policy
        FROM providers p
        LEFT JOIN LATERAL (SELECT r.id,r.host_id,r.driver FROM runtimes r
            WHERE r.provider_id=p.id AND r.state NOT IN ('retired','removed') AND r.successor_of IS NULL
            ORDER BY r.created_at DESC LIMIT 1) r ON true
        LEFT JOIN hosts h ON h.id=r.host_id
        LEFT JOIN machines m ON m.id=COALESCE(h.machine_id,p.machine_id)
        WHERE p.id=ANY($1) AND p.deleted_at IS NULL"#),
(&["uuid[]"], r#"SELECT p.id,physical.facts->'policy' FROM providers p
        LEFT JOIN machines keeper ON keeper.id=p.key_machine_id
        LEFT JOIN LATERAL (SELECT r.id,r.host_id FROM runtimes r WHERE r.provider_id=p.id
            AND r.state NOT IN ('retired','removed') AND r.successor_of IS NULL ORDER BY r.created_at DESC LIMIT 1) r
            ON keeper.id IS NULL OR keeper.runtime_id=r.id
        LEFT JOIN hosts h ON h.id=COALESCE(keeper.host_id,r.host_id)
        JOIN machines physical ON physical.id=COALESCE(h.machine_id,keeper.id)
        WHERE p.id=ANY($1) AND p.deleted_at IS NULL"#),
(&["uuid[]"], r#"SELECT path FROM nodes WHERE id=ANY($1)"#),
(&["uuid[]"], r#"SELECT provider_id,COUNT(*),COUNT(*) FILTER(WHERE enabled) FROM provider_models WHERE provider_id=ANY($1) GROUP BY provider_id"#),
(&["uuid[]"], r#"SELECT r.id,COALESCE(NULLIF(btrim(regexp_replace(lower(r.name), '[^[:alnum:]_-]+', '-', 'g'), '-'), ''), 'environment-' || r.id::text) FROM environments r WHERE r.id=ANY($1)"#),
(&["uuid[]"], r#"SELECT th.node_id, CASE WHEN th.node_id IS NOT NULL THEN jsonb_build_object(
    'uncommitted', th.work_observed -> 'uncommitted', 'unpushed', th.work_observed -> 'unpushed',
    'as_of', th.work_observed -> 'as_of',
    'stale', COALESCE((th.work_observed ->> 'stale')::boolean, false) OR
        (th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)),
    'reason', CASE WHEN th.work_observed IS NOT NULL AND COALESCE((SELECT e.status <> 'running' OR e.deleted_at IS NOT NULL
            OR m.id IS NULL OR NOT m.online OR m.status <> 'active' OR m.deleted_at IS NOT NULL
            FROM environments e LEFT JOIN machines m ON m.id = e.machine_id WHERE e.id = th.environment_id), true)
        THEN to_jsonb('source_offline'::text) ELSE th.work_observed -> 'reason' END,
    'failed', COALESCE((SELECT CASE WHEN last_turn.state = 'failed' THEN
        NOT COALESCE((SELECT max(i.seq_created) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created>0)
            > COALESCE(NULLIF(last_turn.completed_seq,0),last_turn.seq_updated),false)
        AND NOT COALESCE((SELECT max(i.created_at) FROM thread_inputs i WHERE i.thread_id=th.node_id AND i.seq_created=0)
            > last_turn.completed_at,false) ELSE false END
        FROM turns last_turn WHERE last_turn.thread_id = th.node_id ORDER BY last_turn.ordinal DESC LIMIT 1), false)) END FROM threads th WHERE th.node_id = ANY($1)"#),
(&["uuid[]"], r#"SELECT tt.node_id AS tagged_id, g.id, g.node_id, g.name, g.color
           FROM node_tags tt JOIN tags g ON g.id = tt.tag_id
          WHERE tt.node_id = ANY($1)
          ORDER BY g.created_at, g.id"#),
(&["uuid[]"], r#"WITH ancestors AS MATERIALIZED (
    SELECT n.id, n.kind, n.parent_id, n.org_id, n.path, n.name, n.owner_id, n.archived_at,
           n.deleted_at, n.revision, t.environment_id, t.node_id AS thread_id, t.ask_root_org_id
      FROM (SELECT DISTINCT unnest(path) AS id FROM nodes WHERE id = ANY($1)) a
      JOIN nodes n ON n.id=a.id LEFT JOIN threads t ON t.node_id=n.id
), governance AS MATERIALIZED (
    SELECT g.* FROM ancestor_ask_governance((
        SELECT array_agg(candidate.id) FROM (
            SELECT a.thread_id AS id FROM ancestors a WHERE a.ask_root_org_id IS NOT NULL
            UNION ALL
            SELECT w.helper_id FROM delegated_program_work w WHERE w.purpose='ask'
               AND w.helper_id=ANY(ARRAY(SELECT thread_id FROM ancestors WHERE thread_id IS NOT NULL))
        ) candidate
    )) g
)
SELECT a.id, a.kind, a.parent_id, a.org_id, a.path, a.name, a.owner_id, a.archived_at, a.deleted_at,
       a.revision, e.placement, a.environment_id, g.root_org_id AS ask_root_org_id,
       g.retention_days AS ask_retention_days, g.last_message_at AS ask_last_message_at,
       g.person_id AS ask_person_id, COALESCE(g.root_live,false) AS ask_root_live,
       COALESCE(g.inspectable,false) AS ask_inspectable
  FROM ancestors a LEFT JOIN environments e ON e.id=a.environment_id
  LEFT JOIN governance g ON g.thread_id=a.thread_id
"#),
(&["uuid[]"], r#"WITH found AS MATERIALIZED (SELECT 'provider'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (x.status = 'disabled') AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        provider_placement(x.machine_id) AS placement, (x.kind = 'subscription') AS subscription, x.harness_kind AS harness_kind,
        x.arrangements AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM providers x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'agent'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        x.disabled AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, x.harness_kind AS harness_kind,
        '{}'::text[] AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM agents x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'environment'::text AS kind, x.id, x.name, x.owner_id, x.home_node_id AS home_id,
        x.org_id AS org_id, (x.status = 'disabled') AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        x.placement AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM environments x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'host'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        x.disabled AS disabled, (m.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, x.machine_id AS machine_id, m.owner_id AS machine_owner_id
   FROM hosts x JOIN machines m ON m.id = x.machine_id WHERE x.id = ANY($1) UNION ALL SELECT 'machine'::text AS kind,x.id,x.name,x.owner_id,x.home_id,x.org_id,
        (x.status='revoked') AS disabled,(x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement,false AS subscription,NULL::text AS harness_kind,
        '{}'::text[] AS arrangements,x.id AS machine_id,x.owner_id AS machine_owner_id
       FROM machines x WHERE x.runtime_id IS NULL AND NOT EXISTS (SELECT 1 FROM hosts h WHERE h.machine_id=x.id) AND x.id = ANY($1) UNION ALL SELECT 'template'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM env_templates x WHERE x.id = ANY($1) UNION ALL SELECT 'mcp_server'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM mcp_servers x LEFT JOIN machines m ON m.id = x.machine_id WHERE x.environment_id IS NULL AND x.id = ANY($1) UNION ALL SELECT 'mount'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM mounts x WHERE x.id = ANY($1) UNION ALL SELECT 'skill'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT x.enabled) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM skills x WHERE x.id = ANY($1) UNION ALL SELECT 'pool'::text AS kind, x.id, x.name, x.owner_id, x.home_id, x.org_id,
        (NOT (x.definition->>'enabled')::boolean) AS disabled, (x.deleted_at IS NOT NULL) AS deleted,
        NULL::text AS placement, false AS subscription, NULL::text AS harness_kind,
        '{}'::text[] AS arrangements, NULL::uuid AS machine_id, NULL::uuid AS machine_owner_id
   FROM pools x WHERE x.id = ANY($1)), watched AS MATERIALIZED (
                 SELECT orch_authz_saw(orch_authz_epochs(ARRAY(SELECT DISTINCT org_id FROM found WHERE org_id IS NOT NULL)))
                  WHERE COALESCE(current_setting('orch.authz_seen', true), '') <> ''
             )
             SELECT found.* FROM found, (SELECT count(*) FROM watched) w"#),
(&["uuid[]"], r#"WITH found AS MATERIALIZED (WITH ancestors AS MATERIALIZED (
    SELECT n.id, n.kind, n.parent_id, n.org_id, n.path, n.name, n.owner_id, n.archived_at,
           n.deleted_at, n.revision, t.environment_id, t.node_id AS thread_id, t.ask_root_org_id
      FROM (SELECT DISTINCT unnest(path) AS id FROM nodes WHERE id = ANY($1)) a
      JOIN nodes n ON n.id=a.id LEFT JOIN threads t ON t.node_id=n.id
), governance AS MATERIALIZED (
    SELECT g.* FROM ancestor_ask_governance((
        SELECT array_agg(candidate.id) FROM (
            SELECT a.thread_id AS id FROM ancestors a WHERE a.ask_root_org_id IS NOT NULL
            UNION ALL
            SELECT w.helper_id FROM delegated_program_work w WHERE w.purpose='ask'
               AND w.helper_id=ANY(ARRAY(SELECT thread_id FROM ancestors WHERE thread_id IS NOT NULL))
        ) candidate
    )) g
)
SELECT a.id, a.kind, a.parent_id, a.org_id, a.path, a.name, a.owner_id, a.archived_at, a.deleted_at,
       a.revision, e.placement, a.environment_id, g.root_org_id AS ask_root_org_id,
       g.retention_days AS ask_retention_days, g.last_message_at AS ask_last_message_at,
       g.person_id AS ask_person_id, COALESCE(g.root_live,false) AS ask_root_live,
       COALESCE(g.inspectable,false) AS ask_inspectable
  FROM ancestors a LEFT JOIN environments e ON e.id=a.environment_id
  LEFT JOIN governance g ON g.thread_id=a.thread_id
),
        watched AS MATERIALIZED (
            SELECT orch_authz_saw(orch_authz_epochs(ARRAY(
                SELECT org_id FROM found UNION SELECT ask_root_org_id FROM found WHERE ask_root_org_id IS NOT NULL)))
             WHERE COALESCE(current_setting('orch.authz_seen', true), '') <> ''
        ) SELECT found.* FROM found, (SELECT count(*) FROM watched) w"#),
(&["uuid[]"], r#"WITH wanted AS (SELECT unnest($1::uuid[]) AS id),
         thread_counts AS (
           SELECT t.environment_id,
             count(*) FILTER (WHERE t.state = 'running') AS running_threads,
             count(*) FILTER (WHERE t.state = 'idle') AS idle_threads,
             count(*) FILTER (WHERE t.state = 'blocked') AS blocked_threads
           FROM threads t JOIN nodes n ON n.id = t.node_id
           WHERE t.environment_id = ANY($1) AND t.side_of IS NULL AND n.deleted_at IS NULL
           GROUP BY t.environment_id
         ), turn_counts AS (
           SELECT t.environment_id, count(*) AS active_turns
           FROM turns u JOIN threads t ON t.node_id = u.thread_id
           WHERE t.environment_id = ANY($1) AND u.state IN ('starting', 'running')
           GROUP BY t.environment_id
         ), shell_counts AS (
           SELECT environment_id, count(*) AS open_shells FROM terminal_sessions
           WHERE environment_id = ANY($1) AND state <> 'closed' GROUP BY environment_id
         )
         SELECT w.id AS environment_id,
           coalesce(t.running_threads, 0) AS running_threads,
           coalesce(t.idle_threads, 0) AS idle_threads,
           coalesce(t.blocked_threads, 0) AS blocked_threads,
           coalesce(u.active_turns, 0) AS active_turns,
           coalesce(s.open_shells, 0) AS open_shells
         FROM wanted w LEFT JOIN thread_counts t ON t.environment_id = w.id
         LEFT JOIN turn_counts u ON u.environment_id = w.id
         LEFT JOIN shell_counts s ON s.environment_id = w.id"#),
(&["uuid[]", "text[]"], r#"SELECT m.provider_id, m.model_name, m.display_name, m.parameters,
                    provider_option_layers(m.provider_id, m.groups) AS option_layers, m.groups, m.enabled
               FROM provider_models m
               JOIN unnest($1::uuid[], $2::text[]) AS wanted(provider_id, model_name)
                 ON m.provider_id = wanted.provider_id AND m.model_name = wanted.model_name"#),
(&["uuid[]", "text[]"], r#"SELECT node_id, key, value, locked, revision, updated_by, updated_at FROM settings
          WHERE (node_id IS NULL OR node_id = ANY($1)) AND ($2::text[] IS NULL OR key = ANY($2))"#),
(&["uuid[]", "timestamp with time zone"], r#"SELECT id, node_id, subject_kind, subject_id, subject_role, role, expires_at, note, created_by, created_at, removed_at, revision FROM node_roles
          WHERE node_id = ANY($1) AND removed_at IS NULL AND (expires_at IS NULL OR expires_at > $2)
          ORDER BY node_id, created_at, id"#),
(&["uuid[]", "timestamp with time zone"], r#"SELECT n.id, n.kind, n.parent_id, n.org_id, n.path, n.name, n.readme_document_id, n.description, n.color, n.custom_color, n.title_source,
                n.auto_updated_at, ns.automatic_fields,
                CASE WHEN ns.node_id IS NOT NULL THEN jsonb_build_object('due_at',ns.due_at,'next_at',ns.next_at,'last_at',ns.last_at,'failures',ns.failures,'reason_code',ns.reason_code,'has_reason',ns.reason IS NOT NULL,'run_id',ns.run_id,'retry_policy',ns.retry_policy) END AS automatic_schedule,
                n.owner_id, n.archived_at, n.archived_by,
                n.deleted_at, n.deleted_by, n.revision, n.created_at, n.updated_at, n.tree_seq,
                c.id AS chat_id, COALESCE(c.last_message_seq, 0) AS chat_seq,
                (SELECT count(DISTINCT x.person) FROM (
                    SELECT e.holder_id AS person FROM permission_entries e
                     WHERE e.object_kind = 'node' AND e.object_id = n.id AND e.page = 'live'
                       AND e.permission = 'access.own' AND e.removed_at IS NULL
                       AND (e.expires_at IS NULL OR e.expires_at > $2) AND e.holder_kind = 'user'
                    UNION ALL
                    SELECT gm.user_id FROM permission_entries e
                      JOIN group_members gm ON gm.group_id = e.holder_id
                     WHERE e.object_kind = 'node' AND e.object_id = n.id AND e.page = 'live'
                       AND e.permission = 'access.own' AND e.removed_at IS NULL
                       AND (e.expires_at IS NULL OR e.expires_at > $2) AND e.holder_kind = 'group') x) AS owners,
                o.slug, o.org_kind, o.closed, o.flat,
                t.status AS topic_status, t.done_at, n.tags_source, t.topic_seq
           FROM nodes n
           LEFT JOIN node_summary_state ns ON ns.node_id=n.id
           LEFT JOIN chats c ON c.node_id = n.id
           LEFT JOIN orgs o ON o.node_id = n.id
           LEFT JOIN topics t ON t.node_id = n.id
          WHERE n.id = ANY($1)"#),
(&["uuid[]", "timestamp with time zone"], r#"WITH owners AS (
                SELECT object_id, count(*) AS n FROM permission_entries
                 WHERE object_id = ANY($1) AND page = 'live' AND permission = 'access.own'
                   AND removed_at IS NULL AND (expires_at IS NULL OR expires_at > $2)
                 GROUP BY object_id
             ), running AS (
                SELECT t.provider_id, count(*) AS n FROM threads t JOIN nodes n ON n.id = t.node_id
                 WHERE t.provider_id = ANY($1) AND t.state = 'running' AND n.deleted_at IS NULL
                 GROUP BY t.provider_id
             ), configured AS (
                SELECT owner_id, array_agg(name ORDER BY name) AS names FROM secrets
                 WHERE owner_kind = 'provider' AND owner_id = ANY($1)
                 GROUP BY owner_id
             )
             SELECT p.id, p.status_at, p.facts_requested_at, COALESCE(o.n, 1) AS owners,
                    COALESCE(r.n, 0) AS running_threads, COALESCE(s.names, ARRAY[]::text[]) AS secret_names
             FROM providers p
             LEFT JOIN owners o ON o.object_id = p.id
             LEFT JOIN running r ON r.provider_id = p.id
             LEFT JOIN configured s ON s.owner_id = p.id
             WHERE p.id = ANY($1) AND p.deleted_at IS NULL"#),
(&["uuid[]", "timestamp with time zone"], r#"WITH people AS MATERIALIZED (
           SELECT requested.id, count(DISTINCT h.user_id) AS total
             FROM access_holder_people_many(
               array_fill('members'::text, ARRAY[cardinality($1::uuid[])]) || array_fill('role'::text, ARRAY[cardinality($1::uuid[])]),
               $1::uuid[] || $1::uuid[],
               array_fill(''::text, ARRAY[cardinality($1::uuid[])]) || array_fill('viewer'::text, ARRAY[cardinality($1::uuid[])]),
               $2, false) h
             JOIN users person ON person.id = h.user_id AND person.kind = 'human'
             JOIN unnest($1::uuid[]) WITH ORDINALITY AS requested(id, ord)
               ON ((h.wanted - 1) % cardinality($1::uuid[])) + 1 = requested.ord
            GROUP BY requested.id
         ) SELECT n.id AS node_id,
                COALESCE((SELECT string_agg(o.slug, '.' ORDER BY p.ord)
                            FROM unnest(n.path) WITH ORDINALITY AS p(id, ord)
                            JOIN orgs o ON o.node_id = p.id), '') AS address,
                (SELECT count(*) FROM unnest(n.path) AS p(id) JOIN orgs o ON o.node_id = p.id) - 1 AS depth,
                (SELECT count(*) FROM org_members m JOIN nodes d ON d.id = m.domain_id
                  WHERE m.org_id = n.org_id AND n.id = ANY(d.path)) AS member_count,
                COALESCE((SELECT total FROM people WHERE people.id = n.id), 0) AS people_count,
                (SELECT count(*) FROM nodes c
                  WHERE c.parent_id = n.id AND c.kind = 'org' AND c.deleted_at IS NULL) AS org_count,
                (SELECT count(*) FROM nodes c
                  WHERE c.parent_id = n.id AND c.kind = 'project' AND c.deleted_at IS NULL AND NOT c.unlisted) AS project_count,
                (SELECT r.tree_changed_at FROM orgs r WHERE r.node_id = n.org_id) AS changed_at
           FROM nodes n
          WHERE n.id = ANY($1) AND n.kind = 'org'"#),
(&["uuid[]", "timestamp with time zone", "timestamp with time zone"], r#"WITH facts AS (
          SELECT provider_id AS id,turn_id,user_id,at,thread_id FROM usage_events
          WHERE provider_id=ANY($1) AND turn_id IS NOT NULL AND at<=$2 
        ) SELECT id,count(DISTINCT turn_id)::bigint AS all_time,
          CASE WHEN bool_or(thread_id IS NULL) THEN NULL ELSE count(DISTINCT thread_id)::bigint END AS threads,
          count(DISTINCT turn_id) FILTER(WHERE at>=$3)::bigint AS last_30_days,
          CASE WHEN bool_or(user_id IS NULL) THEN NULL ELSE count(DISTINCT user_id)::bigint END AS people,
          CASE WHEN bool_or(user_id IS NULL AND at>=$3) THEN NULL ELSE count(DISTINCT user_id) FILTER(WHERE at>=$3)::bigint END AS people_30_days,
          max(at) AS last_at FROM facts GROUP BY id"#),
(&["uuid[]", "uuid", "text", "uuid", "text", "boolean", "timestamp with time zone"], r#"SELECT id, node_id, provider_id, subject_kind, subject_id, subject_role, split, models, services, purposes,
        tiers, harness_kinds, meter, period, counted_from, amount::text AS amount, at_limit, warn_percent, uncounted, note,
        enabled, revision, created_by, created_at, updated_at FROM usage_caps c
          WHERE c.enabled
            AND (c.node_id IS NULL OR c.node_id = ANY($1))
            AND (c.provider_id IS NULL OR c.provider_id = $2)
            AND (cardinality(c.harness_kinds) = 0 OR ($3::text IS NOT NULL AND $3 = ANY(c.harness_kinds)))
            AND ($6 OR cardinality(c.tiers) = 0 OR ($5::text IS NOT NULL AND $5 = ANY(c.tiers)))
            AND (c.subject_kind = 'everyone'
                 OR (c.subject_kind = 'role' AND $4::uuid IS NOT NULL AND (c.subject_id IS NULL OR EXISTS (
                     SELECT 1 FROM access_holders($4, $7, true) h WHERE h.kind IN ('role','visible') AND h.id = c.subject_id
                       AND (c.subject_role <> 'viewer' OR h.kind = 'visible')
                       AND array_position(ARRAY['viewer','interactor','developer','admin'], h.role)
                           >= array_position(ARRAY['viewer','interactor','developer','admin'], c.subject_role))))
                 OR (c.subject_kind = 'members' AND $4::uuid IS NOT NULL AND EXISTS (
                     SELECT 1 FROM access_holders($4, $7, false) h WHERE h.kind = 'members' AND h.id = c.subject_id))
                 OR (c.subject_kind = 'user' AND c.subject_id = $4)
                 OR (c.subject_kind = 'group' AND $4::uuid IS NOT NULL AND EXISTS (
                       SELECT 1 FROM access_holders($4, $7, true) h WHERE h.kind = 'group' AND h.id = c.subject_id)))
          ORDER BY c.created_at, c.id"#),
(&["uuid[]", "uuid", "timestamp with time zone", "bigint"], r#"SELECT th.node_id id, th.next_seq-1 seq, COALESCE(r.last_read_seq,0) read_seq, th.state, th.blocked_reason, th.blocked_detail, th.queue_held,
          false recovery_has_lock,
          call_recovery.state recovery_state,
          COALESCE((call_recovery.action->>'attempt')::bigint,0) recovery_attempt,
          call_recovery.due_at recovery_due_at, call_recovery.rule->>'id' recovery_rule_id,
          call_recovery.action#>>'{step,type}' recovery_step_type,
          (call_recovery.action#>>'{step,times}')::bigint recovery_step_times,
          COALESCE((call_recovery.context->>'effects')::boolean,false) recovery_continuing,
          call_recovery.failure->>'code' recovery_failure_kind,
          call_recovery.failure->>'reason' recovery_failure_reason,
          COALESCE(call_recovery.context->>'detail',call_recovery.context->>'skipped',call_recovery.action->>'detail') recovery_stop_reason,
          (call_recovery.action->>'count')::bigint recovery_count,
          (call_recovery.action->>'window_secs')::bigint recovery_window_secs,
          EXISTS(SELECT 1 FROM nodes ancestor WHERE ancestor.id=ANY(n.path) AND ancestor.archived_at IS NOT NULL) archived,
          pending.approvals, COALESCE(pending.waiting_for_answer,false) waiting_for_answer,
          inputs.queued_inputs + $4::bigint queued_inputs,
          inputs.held_inputs, inputs.waiting_inputs,
          false failed, false unread_completion, NULL::timestamptz finished_at , th.active_continuation_id, th.current_segment_id, inputs.pending_inputs, inputs.held_pending_inputs,
            NOT COALESCE(inputs.held_background,false)
            AND NOT EXISTS (SELECT 1 FROM items i WHERE i.thread_id=th.node_id AND i.kind='tool_call'
                AND i.payload @? '$.background_tasks.*.task.state ? (@ == "running")')
            AND NOT EXISTS (SELECT 1 FROM items i WHERE i.thread_id=th.node_id AND i.segment_id=th.current_segment_id
                AND i.kind='tool_call' AND i.payload @? '$.background_tasks.*.task.state ? (@ == "lost")') AS quiet_background,
            pending.harness_approvals,
            (SELECT to_jsonb(st) FROM (SELECT s.thread_id,s.version,COALESCE(waiting.since,s.requested_at) AS requested_at,
            waiting.since IS NOT NULL AS pending,t.next_seq-1 AS thread_seq,t.seq_state AS state_seq
        FROM thread_stop_states s JOIN threads t ON t.node_id=s.thread_id
        CROSS JOIN LATERAL (SELECT MIN(at) AS since FROM (
            SELECT r.requested_at AS at FROM thread_stops r WHERE r.thread_id=t.node_id AND r.work_done_at IS NULL
            UNION ALL SELECT interrupted_at AS at FROM turns WHERE thread_id=t.node_id
                AND interrupted_by IS NOT NULL AND ((id=t.current_turn_id AND state IN ('starting','running'))
                    OR (state='interrupted' AND error->>'code'='forced' AND NOT native_end_confirmed))
        ) pending) waiting WHERE s.thread_id=th.node_id) st) stopping,
            CASE WHEN strpos(answer.words,'http') > 0 THEN answer.words END answer_link_text
         FROM threads th JOIN nodes n ON n.id=th.node_id
         CROSS JOIN (SELECT NULL::text state, NULL::jsonb action, NULL::timestamptz due_at,
            NULL::jsonb rule, NULL::jsonb context, NULL::jsonb failure) call_recovery
         CROSS JOIN LATERAL (SELECT count(*) FILTER (WHERE visible) approvals,
                bool_or(request->>'request_kind' IN ('user_input','mcp_elicitation')) FILTER (WHERE visible) waiting_for_answer,
                count(*) FILTER (WHERE kind='harness') harness_approvals
            FROM (SELECT a.kind,a.request,(a.expires_at IS NULL OR a.expires_at>$3)
        AND (a.turn_id IS NULL OR EXISTS (SELECT 1 FROM turns t
            WHERE t.id=a.turn_id AND t.continuation_id=th.active_continuation_id)) AS visible
                FROM approvals a WHERE a.thread_id=th.node_id AND a.state='pending' OFFSET 0) reviews) pending
         LEFT JOIN thread_reads r ON r.user_id=$2 AND r.thread_id=th.node_id AND r.continuation_id=th.active_continuation_id
         
         CROSS JOIN (SELECT 0::bigint queued_inputs, 0::bigint held_inputs, 0::bigint waiting_inputs,
            0::bigint pending_inputs, 0::bigint held_pending_inputs, false held_background) inputs
         LEFT JOIN LATERAL (
             SELECT CASE WHEN jsonb_typeof(i.payload->'text')='string' THEN i.payload->>'text'
                         WHEN jsonb_typeof(i.payload->'data'->'text')='string' THEN i.payload->'data'->>'text'
                    END AS words
               FROM items i WHERE i.thread_id=th.node_id AND i.kind='agent_message'
                 AND i.status='completed' AND i.stream='main'
               ORDER BY i.seq_created DESC,i.id DESC LIMIT 1
           ) answer ON true
         WHERE th.node_id=ANY($1)"#),
(&["uuid[]", "uuid[]"], r#"SELECT id, name, harness_kind, descriptor #>> '{harness,name}' AS harness_name, machine_id, disabled FROM agents
              WHERE deleted_at IS NULL AND (id = ANY($1) OR machine_id = ANY($2))
              ORDER BY created_at, id"#),
(&["uuid[]", "uuid[]"], r#"SELECT id, name, kind, harness_kind,
                    (SELECT a.descriptor #>> '{harness,name}' FROM agents a WHERE a.id = providers.agent_id) AS harness_name,
                    provider_placement(machine_id) AS placement, status, machine_id FROM providers
              WHERE deleted_at IS NULL AND (id = ANY($1) OR machine_id = ANY($2))
              ORDER BY created_at, id"#),
(&["uuid[]", "uuid[]"], r#"SELECT id, name, owner_id, placement, status, machine_id FROM environments
              WHERE deleted_at IS NULL AND (id = ANY($1) OR machine_id = ANY($2))
              ORDER BY created_at, id"#),
(&["uuid[]", "uuid[]"], r#"SELECT u.id FROM users u
          WHERE u.id = ANY($1) AND u.status = 'active'
            AND NOT EXISTS (SELECT 1 FROM org_suspensions s WHERE s.user_id = u.id AND s.org_id = ANY($2))"#),
];

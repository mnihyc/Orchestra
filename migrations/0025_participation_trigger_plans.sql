-- Participation is kept by two statement triggers: one on `permission_entries` that refreshes
-- `participation_entries`, and one on `participation_entries` that keeps the three count tables. Both built their
-- statements as text and EXECUTEd them, and the second ran in full for every statement on its table, also one that
-- changed no row. Writing one permission entry cost 8 to 17 ms that way (three calls of the second trigger, each
-- planning four statements anew), and one creation of a thread writes twenty-six entries, each in a statement of its
-- own: 0.2 to 0.4 s of every creation, and of every preview of one. Measured on a database with rows, twenty entries
-- written one by one: 352 ms before, 46 ms after.
--
-- Both functions are replaced in place; their triggers stay as they are. Nothing is stored differently: the
-- statements are the ones of before, written out for each operation (INSERT, DELETE, UPDATE) so that their plans are
-- kept, and they differ only in the transition table they start from. A branch names only the tables its operation
-- has; a statement is planned when it first runs, so the other branches are never looked at.

CREATE OR REPLACE FUNCTION public.orch_participation_entries_changed() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
 IF TG_OP = 'INSERT' THEN
  -- Entry changes lock their objects before reading eligibility. Object triggers already hold these locks.
  PERFORM f.object_kind,f.object_id FROM participation_object_facts f
   WHERE EXISTS(SELECT 1 FROM permission_entries e WHERE e.id IN(SELECT id FROM participation_new_entries)
    AND e.object_kind=f.object_kind AND e.object_id=f.object_id)
   ORDER BY f.object_kind,f.object_id FOR SHARE OF f;
  DELETE FROM participation_entries s WHERE (s.entry_id IN(SELECT id FROM participation_new_entries))
   AND NOT EXISTS(SELECT 1 FROM permission_entries e JOIN participation_object_facts f
    ON f.object_kind=e.object_kind AND f.object_id=e.object_id AND f.live
    WHERE e.id=s.entry_id AND e.removed_at IS NULL AND e.holder_kind IN('user','group') AND e.holder_id IS NOT NULL
     AND (e.permission<>'access.own' OR f.org_id IS NOT NULL));
  MERGE INTO participation_entries s USING (
   SELECT e.id entry_id,e.object_kind,e.object_id,f.home_id,e.holder_kind subject_kind,e.holder_id subject_id,
    CASE WHEN e.permission='access.own' THEN f.org_id END owner_org,e.expires_at
   FROM permission_entries e JOIN participation_object_facts f
    ON f.object_kind=e.object_kind AND f.object_id=e.object_id AND f.live
   WHERE (e.id IN(SELECT id FROM participation_new_entries)) AND e.removed_at IS NULL AND e.holder_kind IN('user','group') AND e.holder_id IS NOT NULL
    AND (e.permission<>'access.own' OR f.org_id IS NOT NULL)
  ) a ON s.entry_id=a.entry_id
  WHEN MATCHED AND (s.object_kind,s.object_id,s.home_id,s.subject_kind,s.subject_id,s.owner_org,s.expires_at)
   IS DISTINCT FROM (a.object_kind,a.object_id,a.home_id,a.subject_kind,a.subject_id,a.owner_org,a.expires_at)
  THEN UPDATE SET object_kind=a.object_kind,object_id=a.object_id,home_id=a.home_id,
   subject_kind=a.subject_kind,subject_id=a.subject_id,owner_org=a.owner_org,expires_at=a.expires_at
  WHEN NOT MATCHED BY TARGET THEN INSERT(entry_id,object_kind,object_id,home_id,subject_kind,subject_id,owner_org,expires_at)
   VALUES(a.entry_id,a.object_kind,a.object_id,a.home_id,a.subject_kind,a.subject_id,a.owner_org,a.expires_at);
 ELSIF TG_OP = 'DELETE' THEN
  PERFORM f.object_kind,f.object_id FROM participation_object_facts f
   WHERE EXISTS(SELECT 1 FROM permission_entries e WHERE e.id IN(SELECT id FROM participation_old_entries)
    AND e.object_kind=f.object_kind AND e.object_id=f.object_id)
   ORDER BY f.object_kind,f.object_id FOR SHARE OF f;
  DELETE FROM participation_entries s WHERE (s.entry_id IN(SELECT id FROM participation_old_entries))
   AND NOT EXISTS(SELECT 1 FROM permission_entries e JOIN participation_object_facts f
    ON f.object_kind=e.object_kind AND f.object_id=e.object_id AND f.live
    WHERE e.id=s.entry_id AND e.removed_at IS NULL AND e.holder_kind IN('user','group') AND e.holder_id IS NOT NULL
     AND (e.permission<>'access.own' OR f.org_id IS NOT NULL));
  MERGE INTO participation_entries s USING (
   SELECT e.id entry_id,e.object_kind,e.object_id,f.home_id,e.holder_kind subject_kind,e.holder_id subject_id,
    CASE WHEN e.permission='access.own' THEN f.org_id END owner_org,e.expires_at
   FROM permission_entries e JOIN participation_object_facts f
    ON f.object_kind=e.object_kind AND f.object_id=e.object_id AND f.live
   WHERE (e.id IN(SELECT id FROM participation_old_entries)) AND e.removed_at IS NULL AND e.holder_kind IN('user','group') AND e.holder_id IS NOT NULL
    AND (e.permission<>'access.own' OR f.org_id IS NOT NULL)
  ) a ON s.entry_id=a.entry_id
  WHEN MATCHED AND (s.object_kind,s.object_id,s.home_id,s.subject_kind,s.subject_id,s.owner_org,s.expires_at)
   IS DISTINCT FROM (a.object_kind,a.object_id,a.home_id,a.subject_kind,a.subject_id,a.owner_org,a.expires_at)
  THEN UPDATE SET object_kind=a.object_kind,object_id=a.object_id,home_id=a.home_id,
   subject_kind=a.subject_kind,subject_id=a.subject_id,owner_org=a.owner_org,expires_at=a.expires_at
  WHEN NOT MATCHED BY TARGET THEN INSERT(entry_id,object_kind,object_id,home_id,subject_kind,subject_id,owner_org,expires_at)
   VALUES(a.entry_id,a.object_kind,a.object_id,a.home_id,a.subject_kind,a.subject_id,a.owner_org,a.expires_at);
 ELSE
  PERFORM f.object_kind,f.object_id FROM participation_object_facts f
   WHERE EXISTS(SELECT 1 FROM permission_entries e WHERE e.id IN(SELECT id FROM participation_new_entries UNION SELECT id FROM participation_old_entries)
    AND e.object_kind=f.object_kind AND e.object_id=f.object_id)
   ORDER BY f.object_kind,f.object_id FOR SHARE OF f;
  DELETE FROM participation_entries s WHERE (s.entry_id IN(SELECT id FROM participation_new_entries UNION SELECT id FROM participation_old_entries))
   AND NOT EXISTS(SELECT 1 FROM permission_entries e JOIN participation_object_facts f
    ON f.object_kind=e.object_kind AND f.object_id=e.object_id AND f.live
    WHERE e.id=s.entry_id AND e.removed_at IS NULL AND e.holder_kind IN('user','group') AND e.holder_id IS NOT NULL
     AND (e.permission<>'access.own' OR f.org_id IS NOT NULL));
  MERGE INTO participation_entries s USING (
   SELECT e.id entry_id,e.object_kind,e.object_id,f.home_id,e.holder_kind subject_kind,e.holder_id subject_id,
    CASE WHEN e.permission='access.own' THEN f.org_id END owner_org,e.expires_at
   FROM permission_entries e JOIN participation_object_facts f
    ON f.object_kind=e.object_kind AND f.object_id=e.object_id AND f.live
   WHERE (e.id IN(SELECT id FROM participation_new_entries UNION SELECT id FROM participation_old_entries)) AND e.removed_at IS NULL AND e.holder_kind IN('user','group') AND e.holder_id IS NOT NULL
    AND (e.permission<>'access.own' OR f.org_id IS NOT NULL)
  ) a ON s.entry_id=a.entry_id
  WHEN MATCHED AND (s.object_kind,s.object_id,s.home_id,s.subject_kind,s.subject_id,s.owner_org,s.expires_at)
   IS DISTINCT FROM (a.object_kind,a.object_id,a.home_id,a.subject_kind,a.subject_id,a.owner_org,a.expires_at)
  THEN UPDATE SET object_kind=a.object_kind,object_id=a.object_id,home_id=a.home_id,
   subject_kind=a.subject_kind,subject_id=a.subject_id,owner_org=a.owner_org,expires_at=a.expires_at
  WHEN NOT MATCHED BY TARGET THEN INSERT(entry_id,object_kind,object_id,home_id,subject_kind,subject_id,owner_org,expires_at)
   VALUES(a.entry_id,a.object_kind,a.object_id,a.home_id,a.subject_kind,a.subject_id,a.owner_org,a.expires_at);
 END IF;
 RETURN NULL;
END $$;

-- The statement trigger on `participation_entries` that keeps the three count tables. It ran for every statement on
-- the table, also one that changed no row (a refresh that deletes nothing, the branch of a MERGE that matched
-- nothing), and built its statements as text: about 4 ms a call, three calls for one permission entry. It now
-- returns at once where its transition tables are empty, and its statements are written out for each operation so
-- that their plans are kept. The statements are the ones of before but for the rows they start from; the order of
-- the tables' changes and the checks after them are unchanged.
CREATE OR REPLACE FUNCTION public.orch_participation_source_counts() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
 IF TG_OP = 'INSERT' THEN
  -- A statement that changed no row has nothing to count.
  IF NOT EXISTS(SELECT 1 FROM participation_new_sources) THEN RETURN NULL; END IF;
  -- Hold the kept placement while adjusting its counters; a concurrent move waits for this transaction.
  PERFORM p.node_id FROM participation_paths p
   WHERE p.node_id IN(SELECT home_id FROM (SELECT n.*,1::bigint delta FROM participation_new_sources n) changes) ORDER BY p.node_id FOR SHARE OF p;
  WITH changes AS (SELECT n.*,1::bigint delta FROM participation_new_sources n), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_direct_counts AS held(subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,sum(delta)::bigint total FROM timed GROUP BY subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
  WITH changes AS (SELECT n.*,1::bigint delta FROM participation_new_sources n), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_home_counts AS held(subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,sum(delta)::bigint total FROM timed WHERE home_id IS NOT NULL GROUP BY subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
  WITH changes AS (SELECT n.*,1::bigint delta FROM participation_new_sources n), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_node_counts AS held(subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,a.node_id,p.path[1] scope_root,time_shift,time_bucket,owner_org,
   sum(delta)::bigint total FROM timed c JOIN participation_paths p ON p.node_id=c.home_id AND p.live
   CROSS JOIN LATERAL unnest(p.path) a(node_id)
   GROUP BY subject_kind,subject_id,a.node_id,p.path[1],time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
 ELSIF TG_OP = 'DELETE' THEN
  -- A statement that changed no row has nothing to count.
  IF NOT EXISTS(SELECT 1 FROM participation_old_sources) THEN RETURN NULL; END IF;
  -- Hold the kept placement while adjusting its counters; a concurrent move waits for this transaction.
  PERFORM p.node_id FROM participation_paths p
   WHERE p.node_id IN(SELECT home_id FROM (SELECT o.*,-1::bigint delta FROM participation_old_sources o) changes) ORDER BY p.node_id FOR SHARE OF p;
  WITH changes AS (SELECT o.*,-1::bigint delta FROM participation_old_sources o), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_direct_counts AS held(subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,sum(delta)::bigint total FROM timed GROUP BY subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
  WITH changes AS (SELECT o.*,-1::bigint delta FROM participation_old_sources o), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_home_counts AS held(subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,sum(delta)::bigint total FROM timed WHERE home_id IS NOT NULL GROUP BY subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
  WITH changes AS (SELECT o.*,-1::bigint delta FROM participation_old_sources o), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_node_counts AS held(subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,a.node_id,p.path[1] scope_root,time_shift,time_bucket,owner_org,
   sum(delta)::bigint total FROM timed c JOIN participation_paths p ON p.node_id=c.home_id AND p.live
   CROSS JOIN LATERAL unnest(p.path) a(node_id)
   GROUP BY subject_kind,subject_id,a.node_id,p.path[1],time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
 ELSE
  -- A statement that changed no row has nothing to count.
  IF NOT EXISTS(SELECT 1 FROM participation_new_sources) AND NOT EXISTS(SELECT 1 FROM participation_old_sources) THEN RETURN NULL; END IF;
  -- Hold the kept placement while adjusting its counters; a concurrent move waits for this transaction.
  PERFORM p.node_id FROM participation_paths p
   WHERE p.node_id IN(SELECT home_id FROM (SELECT n.*,1::bigint delta FROM participation_new_sources n UNION ALL SELECT o.*,-1::bigint delta FROM participation_old_sources o) changes) ORDER BY p.node_id FOR SHARE OF p;
  WITH changes AS (SELECT n.*,1::bigint delta FROM participation_new_sources n UNION ALL SELECT o.*,-1::bigint delta FROM participation_old_sources o), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_direct_counts AS held(subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org,sum(delta)::bigint total FROM timed GROUP BY subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,object_kind,object_id,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
  WITH changes AS (SELECT n.*,1::bigint delta FROM participation_new_sources n UNION ALL SELECT o.*,-1::bigint delta FROM participation_old_sources o), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_home_counts AS held(subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org,sum(delta)::bigint total FROM timed WHERE home_id IS NOT NULL GROUP BY subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,home_id,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
  WITH changes AS (SELECT n.*,1::bigint delta FROM participation_new_sources n UNION ALL SELECT o.*,-1::bigint delta FROM participation_old_sources o), timed AS (
    SELECT c.*,t.time_shift,t.time_bucket FROM changes c
    CROSS JOIN LATERAL orch_participation_time_keys(c.expires_at) t) INSERT INTO participation_node_counts AS held(subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org,total)
  SELECT subject_kind,subject_id,a.node_id,p.path[1] scope_root,time_shift,time_bucket,owner_org,
   sum(delta)::bigint total FROM timed c JOIN participation_paths p ON p.node_id=c.home_id AND p.live
   CROSS JOIN LATERAL unnest(p.path) a(node_id)
   GROUP BY subject_kind,subject_id,a.node_id,p.path[1],time_shift,time_bucket,owner_org HAVING sum(delta)<>0 ORDER BY subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org
  ON CONFLICT(subject_kind,subject_id,node_id,scope_root,time_shift,time_bucket,owner_org) DO UPDATE SET total=held.total+EXCLUDED.total;
 END IF;
 DELETE FROM participation_direct_counts WHERE total=0;
 IF EXISTS(SELECT 1 FROM participation_direct_counts WHERE total<0)
 THEN RAISE EXCEPTION 'negative participation count'; END IF;
 DELETE FROM participation_home_counts WHERE total=0;
 IF EXISTS(SELECT 1 FROM participation_home_counts WHERE total<0)
 THEN RAISE EXCEPTION 'negative participation count'; END IF;
 DELETE FROM participation_node_counts WHERE total=0;
 IF EXISTS(SELECT 1 FROM participation_node_counts WHERE total<0)
 THEN RAISE EXCEPTION 'negative participation count'; END IF;
 RETURN NULL;
END $$;

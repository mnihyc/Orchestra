//! The identities a person holds (their groups and places of page-only viewing among them) with what they were worked
//! out under, so that they can be kept between requests and used again exactly while nothing they come from changed.
//!
//! `access_holders` reads every place and every page of the system, which is too much for each request. The
//! database records each transaction that writes a row it reads (`access_changes`). A row trigger on each table the
//! function reads writes the record when the statement that changed the row ends: for the people (made, removed,
//! their status or their flag of system admin changed), the places that are no threads, the memberships and
//! suspensions of orgs, the groups and their members, the roles in places, and the rows and entries of the pages of
//! the system and of those places. So no statement of an ordinary session can change what the function reads and
//! leave no record; a TRUNCATE and a session in the replica role run no row triggers, the product uses neither, and
//! how long a set is kept bounds what a restore that does could leave unseen. A set worked out under one snapshot
//! still holds under a later one when no such transaction is visible to the later snapshot that was not to the
//! earlier, and when no role or entry of a page begins or stops counting between the two moments it is asked at (the
//! only time the function compares).

use crate::{Conn, DbError};
use chrono::{DateTime, Utc};
use orch_types::Id;

/// What a holder set was worked out under: the database, the snapshot, and the moments between which no role or
/// entry of a page begins or stops counting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    database: i64,
    snapshot: String,
    /// The latest moment, at or before the one asked about, at which a role or an entry stopped counting.
    from: Option<DateTime<Utc>>,
    /// The first moment after the one asked about at which a role or an entry stops counting.
    until: Option<DateTime<Utc>>,
    keepable: bool,
}

impl Stamp {
    /// The first native role/page expiry that can change these holder sets.
    #[must_use]
    pub fn until(&self) -> Option<DateTime<Utc>> {
        self.until
    }

    /// Whether no role or entry begins or stops counting between the moment the set was worked out at and `at`.
    #[must_use]
    pub fn covers(&self, at: DateTime<Utc>) -> bool {
        self.from.is_none_or(|from| from <= at) && self.until.is_none_or(|until| at < until)
    }

    /// Whether the set may be used by other requests: the transaction that worked it out had recorded no change of a
    /// row the set comes from (such a change is seen by that transaction and by nobody else, and may never be
    /// committed), and a change it makes after this is seen by the check on a kept set, because its identifier, if it
    /// has one, is at or past the horizon of the snapshot the set is stamped with. A transaction that only locked
    /// rows, or wrote rows the function does not read, is neither.
    #[must_use]
    pub fn keepable(&self) -> bool {
        self.keepable
    }
}

/// The existing conservative read-projection deadline over actual page, role and chat rows.
pub async fn read_deadline(
    conn: &mut Conn,
    user: Id,
    groups: &[Id],
    member_of: &[Id],
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, DbError> {
    Ok(sqlx::query_scalar(
            "WITH reaching_roles AS (
                 SELECT expires_at FROM node_roles
                  WHERE removed_at IS NULL AND (expires_at IS NULL OR expires_at > $4)
                    AND ((subject_kind = 'user' AND subject_id = $1)
                      OR (subject_kind = 'group' AND subject_id = ANY($2))
                      OR (subject_kind = 'members' AND subject_id = ANY($3)))
             ), ends AS (
                 SELECT expires_at FROM permission_entries
                  WHERE removed_at IS NULL AND expires_at > $4
                    AND (holder_kind = 'everyone'
                      OR (holder_kind = 'user' AND holder_id = $1)
                      OR (holder_kind = 'group' AND holder_id = ANY($2))
                      OR holder_kind = 'role')
                 UNION ALL SELECT expires_at FROM reaching_roles
                 UNION ALL SELECT expires_at FROM chat_members WHERE user_id=$1 AND left_at IS NULL AND expires_at>$4
             ) SELECT min(expires_at) FROM ends",
        )
    .bind(user)
    .bind(groups)
    .bind(member_of)
    .bind(now)
    .fetch_one(conn)
    .await?)
}

/// The identities `access_holders` finds for a person now: their groups and places of page-only viewing (each sorted)
/// and all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HolderSets {
    /// The groups they are in, nested groups and groups of the roles and orgs they hold included.
    pub groups: Vec<Id>,
    /// The places whose pages let them view without giving them a role there.
    pub viewers: Vec<Id>,
    /// Every identity they hold, for a statement that needs them all.
    pub held: Held,
    /// What they were worked out under.
    pub stamp: Stamp,
}

/// Every identity `access_holders` finds for a person, ordered by kind and identifier, as arrays a statement binds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Held {
    /// `user`, `members`, `group`, `role`, `visible` or `reachable`.
    pub kinds: Vec<String>,
    /// The person, the org, the group or the place.
    pub ids: Vec<Id>,
    /// The highest role for a role, `viewer` for a place of page-only viewing, else empty.
    pub roles: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    kinds: Vec<String>,
    ids: Vec<Id>,
    roles: Vec<String>,
    database: i64,
    snapshot: String,
    keepable: bool,
    valid_from: Option<DateTime<Utc>>,
    valid_until: Option<DateTime<Utc>>,
}

/// The holder sets of `user` at `at` (`system`: whether their flag of system admin counts), in one statement:
/// none when the sets stamped `kept` still hold for it, else worked out now under its snapshot, which is the new
/// stamp's. Sets still hold when they were worked out in the same database; every transaction their snapshot saw is
/// seen now; and no transaction that wrote what they are worked out from (`access_changes`) is seen now that their
/// snapshot did not see, a running transaction's own writes included. A snapshot whose transactions' records may have
/// been removed (`access_changes_floor`) holds nothing. Whether nothing begins or stops counting between the two
/// moments is the caller's to ask first ([`Stamp::covers`]). One statement either way, as the one it replaces.
pub async fn holder_sets(
    conn: &mut Conn,
    user: Id,
    at: DateTime<Utc>,
    system: bool,
    kept: Option<&Stamp>,
) -> Result<Option<HolderSets>, DbError> {
    // A current stamp makes the replacement unnecessary. A zero limit checks
    // the stamp before reading any holders, expiry boundaries or new stamp.
    let (validation, limit) = if kept.is_some() {
        ("WITH kept AS MATERIALIZED (
             SELECT $4::text IS NOT NULL
                AND COALESCE((SELECT oid::int8 FROM pg_database WHERE datname = current_database()) = $5, false)
                AND pg_snapshot_xmin($4::pg_snapshot) > COALESCE((SELECT floor FROM access_changes_floor WHERE id), '0'::xid8)
                AND pg_snapshot_xmax($4::pg_snapshot) <= pg_snapshot_xmax(pg_current_snapshot())
                AND NOT EXISTS (SELECT 1 FROM pg_snapshot_xip(pg_current_snapshot()) AS running(xid)
                                 WHERE pg_visible_in_snapshot(running.xid, $4::pg_snapshot))
                AND NOT EXISTS (SELECT 1 FROM access_changes c WHERE c.xid >= pg_snapshot_xmax($4::pg_snapshot))
                AND NOT EXISTS (SELECT 1 FROM access_changes c
                                 WHERE c.xid = ANY (ARRAY(SELECT pg_snapshot_xip($4::pg_snapshot)))) AS holds
         )", "LIMIT (SELECT CASE WHEN holds THEN 0 ELSE 1 END FROM kept)")
    } else {
        ("", "")
    };
    let sql = format!("/* Effective holder identities and their validity interval. */
         {validation}
         SELECT
                COALESCE(array_agg(kind ORDER BY kind, id), '{{}}') AS kinds,
                COALESCE(array_agg(id ORDER BY kind, id), '{{}}') AS ids,
                COALESCE(array_agg(role ORDER BY kind, id), '{{}}') AS roles,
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
           FROM access_holders($1, $2, $3) {limit}");
    let mut query = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql))
        .bind(user)
        .bind(at)
        .bind(system);
    if let Some(stamp) = kept {
        query = query.bind(stamp.snapshot.as_str()).bind(stamp.database);
    }
    let Some(row) = query.fetch_optional(conn).await? else {
        return Ok(None);
    };
    // The aligned arrays are already ordered by kind and ID. Projecting these
    // two subsets here keeps the database from sorting and sending their IDs twice.
    let mut groups = Vec::new();
    let mut viewers = Vec::new();
    for (kind, &id) in row.kinds.iter().zip(&row.ids) {
        match kind.as_str() {
            "group" => groups.push(id),
            "visible" => viewers.push(id),
            _ => {}
        }
    }
    Ok(Some(HolderSets {
        groups,
        viewers,
        held: Held {
            kinds: row.kinds,
            ids: row.ids,
            roles: row.roles,
        },
        stamp: Stamp {
            database: row.database,
            snapshot: row.snapshot,
            from: row.valid_from,
            until: row.valid_until,
            keepable: row.keepable,
        },
    }))
}

/// One person asked of [`holder_sets_many`].
#[derive(Debug, Clone)]
pub struct Asked {
    /// The person.
    pub user: Id,
    /// Whether their flag of system admin counts.
    pub system: bool,
    /// What the sets kept for them were worked out under, if any are kept.
    pub kept: Option<Stamp>,
}

#[derive(sqlx::FromRow)]
struct ManyRow {
    holds: bool,
    kinds: Option<Vec<String>>,
    ids: Option<Vec<Id>>,
    roles: Option<Vec<String>>,
    database: Option<i64>,
    snapshot: Option<String>,
    keepable: Option<bool>,
    valid_from: Option<DateTime<Utc>>,
    valid_until: Option<DateTime<Utc>>,
}

/// [`holder_sets`] of several people at `at` in one statement, whatever their number, each answered as it would be alone:
/// none for a person whose kept sets still hold, else the sets worked out now under the snapshot of this statement,
/// which is their new stamp. What is kept is checked for every person at once, and only the people whose sets do not
/// hold are worked out. The answers are in the order of `asked`.
pub async fn holder_sets_many(
    conn: &mut Conn,
    at: DateTime<Utc>,
    asked: Vec<Asked>,
) -> Result<Vec<Option<HolderSets>>, DbError> {
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let people: Vec<Id> = asked.iter().map(|one| one.user).collect();
    let systems: Vec<bool> = asked.iter().map(|one| one.system).collect();
    let snapshots: Vec<Option<String>> = asked
        .iter()
        .map(|one| one.kept.as_ref().map(|stamp| stamp.snapshot.clone()))
        .collect();
    let databases: Vec<Option<i64>> = asked
        .iter()
        .map(|one| one.kept.as_ref().map(|stamp| stamp.database))
        .collect();
    let rows: Vec<ManyRow> = sqlx::query_as(
        "/* Effective holder identities of several people and their validity interval. */
         WITH asked AS MATERIALIZED (
             SELECT t.person, t.as_system, t.stamp_snapshot, t.stamp_database, t.ord
               FROM unnest($1::uuid[], $3::bool[], $4::text[], $5::int8[])
                    WITH ORDINALITY AS t(person, as_system, stamp_snapshot, stamp_database, ord)
         ), kept AS MATERIALIZED (
             SELECT a.*,
                    COALESCE(a.stamp_snapshot IS NOT NULL
                       AND COALESCE((SELECT oid::int8 FROM pg_database WHERE datname = current_database()) = a.stamp_database, false)
                       AND pg_snapshot_xmin(a.stamp_snapshot::pg_snapshot) > COALESCE((SELECT floor FROM access_changes_floor WHERE id), '0'::xid8)
                       AND pg_snapshot_xmax(a.stamp_snapshot::pg_snapshot) <= pg_snapshot_xmax(pg_current_snapshot())
                       AND NOT EXISTS (SELECT 1 FROM pg_snapshot_xip(pg_current_snapshot()) AS running(xid)
                                        WHERE pg_visible_in_snapshot(running.xid, a.stamp_snapshot::pg_snapshot))
                       AND NOT EXISTS (SELECT 1 FROM access_changes c WHERE c.xid >= pg_snapshot_xmax(a.stamp_snapshot::pg_snapshot))
                       AND NOT EXISTS (SELECT 1 FROM access_changes c
                                        WHERE c.xid = ANY (ARRAY(SELECT pg_snapshot_xip(a.stamp_snapshot::pg_snapshot)))), false) AS holds
               FROM asked a
         ), fresh AS MATERIALIZED (
             SELECT k.ord,
                    COALESCE(array_agg(h.kind ORDER BY h.kind, h.id), '{}') AS kinds,
                    COALESCE(array_agg(h.id ORDER BY h.kind, h.id), '{}') AS ids,
                    COALESCE(array_agg(h.role ORDER BY h.kind, h.id), '{}') AS roles
               FROM (SELECT * FROM kept WHERE NOT holds) k
              CROSS JOIN LATERAL access_holders(k.person, $2, k.as_system) h
              GROUP BY k.ord
         ), stamp AS MATERIALIZED (
             SELECT (SELECT oid::int8 FROM pg_database WHERE datname = current_database()) AS database,
                    pg_current_snapshot()::text AS snapshot,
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
              WHERE EXISTS (SELECT 1 FROM kept WHERE NOT holds)
         )
         SELECT k.holds, f.kinds, f.ids, f.roles, s.database, s.snapshot, s.keepable, s.valid_from, s.valid_until
           FROM kept k LEFT JOIN fresh f USING (ord) LEFT JOIN stamp s ON true
          ORDER BY k.ord",
    )
    .bind(&people)
    .bind(at)
    .bind(&systems)
    .bind(&snapshots)
    .bind(&databases)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            if row.holds {
                return None;
            }
            let kinds = row.kinds.unwrap_or_default();
            let ids = row.ids.unwrap_or_default();
            let mut groups = Vec::new();
            let mut viewers = Vec::new();
            for (kind, &id) in kinds.iter().zip(&ids) {
                match kind.as_str() {
                    "group" => groups.push(id),
                    "visible" => viewers.push(id),
                    _ => {}
                }
            }
            Some(HolderSets {
                groups,
                viewers,
                held: Held {
                    kinds,
                    ids,
                    roles: row.roles.unwrap_or_default(),
                },
                stamp: Stamp {
                    database: row.database.unwrap_or_default(),
                    snapshot: row.snapshot.unwrap_or_default(),
                    from: row.valid_from,
                    until: row.valid_until,
                    keepable: row.keepable.unwrap_or_default(),
                },
            })
        })
        .collect())
}

/// How long a record of a change is kept at least, by the database's clock that wrote it.
pub const RECORDS_KEPT_SECS: i64 = 86_400;

/// Removes the records of changes written over [`RECORDS_KEPT_SECS`] ago that every snapshot now sees, raising
/// the floor below which stamps hold nothing; returns how many were removed.
pub async fn prune(conn: &mut Conn) -> Result<i64, DbError> {
    Ok(
        sqlx::query_scalar("SELECT access_changes_prune(make_interval(secs => $1::float8))")
            .bind(RECORDS_KEPT_SECS)
            .fetch_one(conn)
            .await?,
    )
}

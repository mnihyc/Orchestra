//! Shared current account facts for permission decisions, without creating another credential.
use super::*;
use std::future::Future;
use std::pin::Pin;

/// Internal data only. An account-eligibility frame cannot become a requester Principal.
#[derive(Clone)]
pub(crate) struct AccountFacts {
    user: Id,
    now: Time,
    pub(super) suspension: Suspension,
    pub(super) flag: bool,
    pub(super) groups: Vec<Id>,
    pub(super) viewers: Vec<Id>,
    pub(super) memberships: Memberships,
    pub(super) member_of: Vec<Id>,
    pub(super) holder_deadline: Option<Time>,
    holder_stamp: access::kept::Stamp,
}

impl AccountFacts {
    /// Only its actual holder interval permits ordinary facts to be asked at another time.
    pub(crate) fn at(&self, now: Time) -> Option<Self> {
        if !self.holder_stamp.covers(now.get()) {
            return None;
        }
        let mut current = self.clone();
        current.now = now;
        Some(current)
    }

    /// A fixed dependency's ordinary account, with no browser mode or credential authority.
    pub(crate) async fn current(conn: &mut Conn, user: Id, now: Time) -> Result<Self, Error> {
        Self::for_caller(conn, user, now, false).await
    }

    // Only the real Principal loader supplies its actual native reach. Dependency
    // callers cannot select this mode; the account-only entry point above is fixed.
    pub(super) async fn for_caller(
        conn: &mut Conn,
        user: Id,
        now: Time,
        native_reach: bool,
    ) -> Result<Self, Error> {
        if let Some(facts) = crate::read_facts::account(conn, user, native_reach, now) {
            return Ok(facts);
        }
        let facts = access::account_memberships(conn, user)
            .await?
            .ok_or(Error::NoSuchUser(user))?;
        let sets =
            kept::holder_sets(conn, user, now, facts.is_system_admin && native_reach).await?;
        let facts = Self::of(user, now, &facts, &sets);
        crate::read_facts::remember_account(conn, user, native_reach, &facts);
        Ok(facts)
    }

    /// [`AccountFacts::for_caller`] for several people at once (each a person and whether the native reach of an
    /// administrator counts for them), in two statements however many they are: what the request has read already is
    /// used, the accounts of the others are read together, and so are their holder sets. The facts are in the order of
    /// `asked`.
    pub(super) async fn for_callers(
        conn: &mut Conn,
        asked: &[(Id, bool)],
        now: Time,
    ) -> Result<Vec<Self>, Error> {
        let mut facts: Vec<Option<Self>> = asked
            .iter()
            .map(|(user, native_reach)| crate::read_facts::account(conn, *user, *native_reach, now))
            .collect();
        let missing: Vec<Id> = {
            let mut missing: Vec<Id> = asked
                .iter()
                .zip(&facts)
                .filter(|(_, known)| known.is_none())
                .map(|((user, _), _)| *user)
                .collect();
            missing.sort_unstable();
            missing.dedup();
            missing
        };
        if missing.is_empty() {
            return Ok(facts.into_iter().flatten().collect());
        }
        let accounts: std::collections::HashMap<Id, _> =
            access::account_memberships_many(conn, &missing)
                .await?
                .into_iter()
                .collect();
        let mut wanted: Vec<(Id, bool)> = Vec::new();
        for ((user, native_reach), known) in asked.iter().zip(&facts) {
            if known.is_some() {
                continue;
            }
            let account = accounts.get(user).ok_or(Error::NoSuchUser(*user))?;
            let key = (*user, account.is_system_admin && *native_reach);
            if !wanted.contains(&key) {
                wanted.push(key);
            }
        }
        let sets = kept::holder_sets_many(conn, &wanted, now).await?;
        let sets: std::collections::HashMap<(Id, bool), _> = wanted.into_iter().zip(sets).collect();
        for ((user, native_reach), slot) in asked.iter().zip(&mut facts) {
            if slot.is_some() {
                continue;
            }
            let account = accounts.get(user).ok_or(Error::NoSuchUser(*user))?;
            let held = &sets[&(*user, account.is_system_admin && *native_reach)];
            let made = Self::of(*user, now, account, held);
            crate::read_facts::remember_account(conn, *user, *native_reach, &made);
            *slot = Some(made);
        }
        Ok(facts.into_iter().flatten().collect())
    }

    fn of(
        user: Id,
        now: Time,
        facts: &access::AccountMembershipsRow,
        sets: &access::kept::HolderSets,
    ) -> Self {
        let memberships = Memberships::from_rows(facts.memberships.0.clone());
        let member_of = memberships.member_of();
        Self {
            user,
            now,
            suspension: Suspension::new(facts.status == "suspended", facts.suspended_in.clone()),
            flag: facts.is_system_admin,
            groups: sets.groups.clone(),
            viewers: sets.viewers.clone(),
            memberships,
            member_of,
            holder_deadline: sets.stamp.until().map(Time::new),
            holder_stamp: sets.stamp.clone(),
        }
    }
}

/// Sealed to this crate: the public Frame keeps Principal as its default subject.
/// Fixed business dependencies may feed current account data to the same evaluator,
/// while no owner Caller, Principal or mode is manufactured or returned.
pub(crate) trait FrameSubject: Clone + Send + Sync {
    fn user(&self) -> Id;
    fn now(&self) -> Time;
    fn suspension(&self) -> &Suspension;
    fn groups(&self) -> &[Id];
    fn is_viewer_of(&self, place: Id) -> bool;
    fn memberships(&self) -> &Memberships;
    fn member_of(&self) -> &[Id];
    fn is_system_admin(&self) -> bool;
    fn private_admin(&self) -> bool;
    fn permits(&self, permission: Permission) -> bool;
    fn reaches(&self, path: Option<&[Id]>) -> bool;
    fn subtree(&self) -> Option<Id>;
    fn system_defaults(&self) -> bool {
        false
    }
    fn ordinary<'a>(
        &'a self,
        conn: &'a mut Conn,
    ) -> Pin<Box<dyn Future<Output = Result<Self, Error>> + Send + 'a>>;

    fn is_in_tree(&self, root: Id) -> bool {
        self.memberships().is_in_tree(root)
    }

    fn is_held_by(
        &self,
        holder: &Holder,
        role_at: impl FnOnce(Option<Id>) -> Option<Role>,
    ) -> bool {
        if let Holder::Role {
            role: Role::Viewer,
            at: Some(place),
        } = holder
        {
            return self.is_viewer_of(*place);
        }
        holder.matches(
            &Person {
                id: self.user(),
                groups: self.groups(),
                member_of: self.member_of(),
            },
            role_at,
        )
    }
}

impl FrameSubject for Principal {
    fn system_defaults(&self) -> bool {
        crate::system_administration::system_defaults(self)
    }
    fn user(&self) -> Id {
        Principal::user(self)
    }
    fn now(&self) -> Time {
        Principal::now(self)
    }
    fn suspension(&self) -> &Suspension {
        Principal::suspension(self)
    }
    fn groups(&self) -> &[Id] {
        Principal::groups(self)
    }
    fn is_viewer_of(&self, place: Id) -> bool {
        Principal::is_viewer_of(self, place)
    }
    fn memberships(&self) -> &Memberships {
        Principal::memberships(self)
    }
    fn member_of(&self) -> &[Id] {
        Principal::member_of(self)
    }
    fn is_system_admin(&self) -> bool {
        Principal::is_system_admin(self)
    }
    fn private_admin(&self) -> bool {
        self.caller().as_admin()
    }
    fn permits(&self, permission: Permission) -> bool {
        self.caller().permits(permission)
    }
    fn reaches(&self, path: Option<&[Id]>) -> bool {
        self.caller().reaches(path)
    }
    fn subtree(&self) -> Option<Id> {
        self.caller().grant().and_then(crate::TokenGrant::subtree)
    }
    fn ordinary<'a>(
        &'a self,
        conn: &'a mut Conn,
    ) -> Pin<Box<dyn Future<Output = Result<Self, Error>> + Send + 'a>> {
        Box::pin(Principal::ordinary(self, conn))
    }
}

impl FrameSubject for AccountFacts {
    fn user(&self) -> Id {
        self.user
    }
    fn now(&self) -> Time {
        self.now
    }
    fn suspension(&self) -> &Suspension {
        &self.suspension
    }
    fn groups(&self) -> &[Id] {
        &self.groups
    }
    fn is_viewer_of(&self, place: Id) -> bool {
        self.viewers.contains(&place)
    }
    fn memberships(&self) -> &Memberships {
        &self.memberships
    }
    fn member_of(&self) -> &[Id] {
        &self.member_of
    }
    fn is_system_admin(&self) -> bool {
        false
    }
    fn private_admin(&self) -> bool {
        false
    }
    // These facts describe the account before credential narrowing. No public
    // constructor or API exposes an account frame as a requester/effect principal.
    fn permits(&self, _permission: Permission) -> bool {
        true
    }
    fn reaches(&self, _path: Option<&[Id]>) -> bool {
        true
    }
    fn subtree(&self) -> Option<Id> {
        None
    }
    fn ordinary<'a>(
        &'a self,
        _conn: &'a mut Conn,
    ) -> Pin<Box<dyn Future<Output = Result<Self, Error>> + Send + 'a>> {
        Box::pin(async move { Ok(self.clone()) })
    }
}

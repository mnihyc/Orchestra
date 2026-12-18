//! One chat per node; direct and group chats within a root org, with guests from outside it.
//!
//! [`load`] is where every request about a chat begins: it reads the chat,
//! the people in it and the two settings that decide whether it takes
//! messages, and asks the access engine once what the caller may do in it.
//! A direct or a group chat that the caller may not read does not exist for
//! them. The rest is the making of direct and group chats, a group's name,
//! and who is in it: current managers change its name, home and membership,
//! and hand management to another member before the last manager leaves. Somebody from outside the
//! org comes in as a guest only when the caller may bring an outsider in, and
//! sees that chat and nothing else of the tree.

use crate::following;
use crate::messages;
use crate::notifications;
use crate::{Acting, Error, Why};
use chrono::{DateTime, Utc};
use orch_access_contract::audit::AuditAction;
use orch_access_contract::permissions::Permission;
use orch_api_contract::chats::{CHAT_NAME_MAX_CHARS, ChatSystemEvent, ChatVisibility};
use orch_authz::chats::{Cannot, ChatPolicy, Standing};
use orch_authz::epoch;
use orch_db::audit::{self, Actor, Entry};
use orch_db::queries::chats::{self as rows, After, ChatRow, MemberRow, NewChat, NewMember};
use orch_db::{Conn, sequences};
use orch_realtime_contract::feeds::UserEvent;
use orch_settings::Place;
use orch_types::{Id, Seq, Time};

/// How a chat is read: for looking at, or to be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Nothing is locked.
    Read,
    /// The chat's row is locked until the transaction ends, so that two
    /// changes of one chat are made one after the other.
    Write,
}

/// A chat with the people in it and what the caller may do in it.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The chat.
    pub row: ChatRow,
    /// Every person who ever was in a direct or a group chat; nobody for a
    /// node's.
    pub members: Vec<MemberRow>,
    /// What the caller may do in it.
    pub standing: Standing,
    /// What the settings say about it.
    pub policy: ChatPolicy,
}

impl Loaded {
    /// The chat's identifier.
    #[must_use]
    pub fn id(&self) -> Id {
        self.row.id
    }

    /// The people who are in a direct or a group chat now.
    #[must_use]
    pub fn present(&self) -> Vec<Id> {
        self.members
            .iter()
            .filter(|row| row.is_in())
            .map(|row| row.user_id)
            .collect()
    }

    /// Whether the person is in the chat now.
    #[must_use]
    pub fn has(&self, user: Id) -> bool {
        self.members
            .iter()
            .any(|row| row.user_id == user && row.is_in())
    }

    /// Whether the caller may write in the chat; if not, why.
    pub fn ensure_send(&self) -> Result<(), Error> {
        match self.standing.sending {
            Ok(()) => Ok(()),
            Err(Cannot::Archived { node }) => Err(Error::Archived { node }),
            Err(Cannot::Disabled) => Err(Error::NotAllowed(Why::Disabled)),
            Err(Cannot::DirectOff) => Err(Error::NotAllowed(Why::DirectOff)),
            Err(Cannot::Closed) => Err(Error::NotAllowed(Why::Closed)),
            Err(Cannot::NoPermission) => Err(Error::Lacks {
                // The node of a node's chat; the root org for the chats among its people.
                node: self.row.home(),
                permission: Permission::ChatInteract,
            }),
            Err(Cannot::Inspecting) => Err(Error::Inspecting),
        }
    }

    /// Locks the chat's row and reads it again, as a change needs it. A
    /// writer that also needs the thread's sequence takes that first.
    pub async fn lock(&mut self, conn: &mut Conn, act: &Acting<'_>) -> Result<(), Error> {
        let row = rows::lock(conn, self.row.id)
            .await?
            .ok_or(Error::NotFound)?;
        *self = read_selected(conn, act, row).await?;
        Ok(())
    }

    /// A live flag from the native membership snapshot, never the group's historic creator.
    #[must_use]
    pub fn is_manager(&self, user: Id) -> bool {
        self.row.kind == rows::KIND_GROUP
            && self
                .members
                .iter()
                .any(|row| row.user_id == user && row.is_in() && row.manager)
    }

    /// Group management through the current flag or existing native administrative reach.
    pub fn ensure_manager(&self, act: &Acting<'_>) -> Result<(), Error> {
        ensure_group(self)?;
        if self.is_manager(act.user()) || self.standing.manage {
            Ok(())
        } else {
            Err(Error::ManagerRequired)
        }
    }

    /// Management remains available to an administrative reader without silently joining them.
    pub fn ensure_manage_change(&self, act: &Acting<'_>) -> Result<(), Error> {
        self.ensure_manager(act)?;
        if self.standing.sending == Err(Cannot::Inspecting) {
            Ok(())
        } else {
            self.ensure_send()
        }
    }

    /// The people in the chat who are guests, who are not members of the org.
    #[must_use]
    pub fn guests(&self) -> Vec<Id> {
        self.members
            .iter()
            .filter(|row| row.is_in() && row.guest)
            .map(|row| row.user_id)
            .collect()
    }
}

/// What the settings say about a chat: whether the chats of its node take
/// messages (`chat.enabled`), and whether direct and group chats do in its
/// root org (`chat.direct` resolves to `members`).
pub async fn policy_of(conn: &mut Conn, chat: &ChatRow) -> Result<ChatPolicy, Error> {
    match chat.node_id {
        Some(node) => Ok(ChatPolicy {
            enabled: match orch_settings::get::<bool>(conn, Place::Node(node), "chat.enabled").await
            {
                Ok(enabled) => enabled.unwrap_or(true),
                // The place is gone (deleted, or one above it is), and its chat with it while it lies in the trash.
                Err(orch_settings::Error::NotFound) => return Err(Error::NotFound),
                Err(error) => return Err(error.into()),
            },
            direct: true,
        }),
        None => Ok(ChatPolicy {
            enabled: true,
            direct: direct_allowed(conn, chat.org_id).await?,
        }),
    }
}

/// Whether people of the root org may start direct and group chats and write
/// in them (`chat.direct` resolves to `members` there).
pub async fn direct_allowed(conn: &mut Conn, root: Id) -> Result<bool, Error> {
    Ok(
        orch_settings::get::<String>(conn, Place::Node(root), "chat.direct")
            .await?
            .is_none_or(|word| word == "members"),
    )
}

/// The chat `id` as the caller stands towards it. A direct or a group chat
/// that they may not read is [`Error::NotFound`]; the chat of a node that they
/// may not read lacks `chat.view` of the node.
pub async fn load(conn: &mut Conn, act: &Acting<'_>, id: Id, mode: Mode) -> Result<Loaded, Error> {
    let found = match mode {
        Mode::Read => rows::chat(conn, id).await?,
        Mode::Write => rows::lock(conn, id).await?,
    };
    let row = found.ok_or(Error::NotFound)?;
    read_selected(conn, act, row).await
}

/// The same native standing for an authoritative row already selected by a reader.
/// Mutating callers still obtain their serialization lock through `load` with Write.
pub async fn read_selected(
    conn: &mut Conn,
    act: &Acting<'_>,
    row: ChatRow,
) -> Result<Loaded, Error> {
    let id = row.id;
    let members = if row.is_people_chat() {
        rows::effective_members(&rows::members(conn, id).await?, act.now)
    } else {
        Vec::new()
    };
    let policy = policy_of(conn, &row).await?;
    let standing = orch_authz::chats::standing(conn, act.principal, &row, &members, policy).await?;
    if !standing.reads() {
        return Err(match row.node_id {
            Some(node) => Error::Lacks {
                node,
                permission: Permission::ChatView,
            },
            None => Error::NotFound,
        });
    }
    Ok(Loaded {
        row,
        members,
        standing,
        policy,
    })
}

/// The people of the chats `chats`, every row of each, by chat. A node's chat
/// has none.
pub async fn members_of(
    conn: &mut Conn,
    chats: &[Id],
    at: Time,
) -> Result<std::collections::HashMap<Id, Vec<MemberRow>>, Error> {
    let mut by_chat: std::collections::HashMap<Id, Vec<MemberRow>> =
        chats.iter().map(|chat| (*chat, Vec::new())).collect();
    for row in rows::effective_members(&rows::members_in(conn, chats).await?, at.get()) {
        by_chat.entry(row.chat_id).or_default().push(row);
    }
    Ok(by_chat)
}

// ------------------------------------------------------------------ making chats

/// A direct or a group chat that was opened.
#[derive(Debug, Clone)]
pub struct Opened {
    /// The chat.
    pub chat: ChatRow,
    /// Whether it was made now; a direct chat that existed is not.
    pub created: bool,
}

/// Immutable normalized operands after the existing ordinary opening checks.
#[derive(Debug, Clone)]
pub struct PreparedOpen {
    root: Id,
    actor: Id,
    others: Vec<Id>,
    name: Option<String>,
    home: Option<Id>,
    visibility: Option<ChatVisibility>,
    copy_source: Option<Id>,
}

impl PreparedOpen {
    /// The real keeping root org, never inferred from a returned Chat body.
    #[must_use]
    pub fn root(&self) -> Id {
        self.root
    }
    /// Actual native home used by the source producer, including the root fallback.
    #[must_use]
    pub fn home(&self) -> Id {
        self.home.unwrap_or(self.root)
    }
}

fn name_of(name: Option<&str>) -> Result<Option<String>, Error> {
    let Some(name) = name else { return Ok(None) };
    let name = name.trim();
    let wanted = usize::try_from(CHAT_NAME_MAX_CHARS).unwrap_or(usize::MAX);
    if name.is_empty() || name.chars().count() > wanted {
        return Err(Error::invalid(
            "name",
            format!("is a name of 1 to {CHAT_NAME_MAX_CHARS} characters"),
        ));
    }
    Ok(Some(name.to_owned()))
}

/// The key of the direct chat of two people: the smaller identifier, a colon,
/// the larger.
#[must_use]
pub fn direct_key(one: Id, other: Id) -> String {
    format!("{}:{}", one.min(other), one.max(other))
}

/// Tells the people of a chat, on all their screens, that it has a new message
/// or came to be.
pub(crate) async fn tell_members(
    conn: &mut Conn,
    chat: Id,
    at: DateTime<Utc>,
    members: &[Id],
) -> Result<(), Error> {
    let Some(row) = rows::chat(conn, chat).await? else {
        return Ok(());
    };
    notifications::tell_users(
        conn,
        members,
        &UserEvent::Chat {
            chat_id: chat,
            seq: row.last_message_seq,
            at: Time::new(row.last_message_at.unwrap_or(at)),
        },
    )
    .await?;
    let current = rows::effective_members(&rows::members(conn, chat).await?, at);
    let mut readers =
        orch_authz::chats::readers_among(conn, &row, &current, members, Time::new(at)).await?;
    readers.sort_unstable();
    readers.dedup();
    for (user, state) in following::member_states(conn, &row, &readers).await? {
        notifications::tell_users(conn, &[user], &UserEvent::ChatState { state }).await?;
    }
    Ok(())
}

async fn audit_chat(
    conn: &mut Conn,
    act: &Acting<'_>,
    chat: &ChatRow,
    action: AuditAction,
    summary: &str,
    details: serde_json::Value,
) -> Result<(), Error> {
    let mut entry = Entry::new(
        Actor::User(act.user()),
        action.as_str(),
        "chat",
        Some(chat.id),
        summary,
    );
    entry.org_id = Some(chat.org_id);
    if chat.kind == rows::KIND_GROUP {
        entry.node_id = Some(chat.home());
    }
    entry.details = details;
    audit::append(conn, &entry, act.origin, act.now).await?;
    Ok(())
}

/// Opens a chat of the caller with other people in a root org. With one other
/// person and no name it is the direct chat with them, which is the one they
/// have if they have one; otherwise it is a new group, named or named after
/// its members.
///
/// The caller and everybody named are members of the org, none is suspended,
/// and `chat.direct` allows it there; a group has at most
/// `chat.group_max_members` people, the caller among them.
pub async fn open(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    users: &[Id],
    name: Option<&str>,
) -> Result<Opened, Error> {
    let prepared = prepare_open(conn, act, root, users, name).await?;
    apply_open(conn, act, &prepared).await
}

/// Native preparation reads and validates without inserting a chat or changing personal state.
pub async fn prepare_open(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    users: &[Id],
    name: Option<&str>,
) -> Result<PreparedOpen, Error> {
    prepare_open_at(conn, act, root, users, name, None).await
}

/// Prepare the same group opening at a factual home within its keeping tree.
pub async fn prepare_open_at(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    users: &[Id],
    name: Option<&str>,
    home: Option<Id>,
) -> Result<PreparedOpen, Error> {
    prepare_open_visible(conn, act, root, users, name, home, None).await
}

/// The same prepared native opening, with an explicit group visibility.
#[allow(
    clippy::too_many_arguments,
    reason = "one native opening and its optional group choice"
)]
pub async fn prepare_open_visible(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    users: &[Id],
    name: Option<&str>,
    home: Option<Id>,
    visibility: Option<ChatVisibility>,
) -> Result<PreparedOpen, Error> {
    prepare_open_native(conn, act, root, users, name, home, visibility, None).await
}

/// A source-qualified copy starts with its maker alone, without copying the source roster.
/// Ordinary group creation retains its existing requirement to name another person.
pub async fn prepare_copy(
    conn: &mut Conn,
    act: &Acting<'_>,
    source: Id,
    root: Id,
    home: Id,
    name: &str,
) -> Result<PreparedOpen, Error> {
    prepare_open_native(
        conn,
        act,
        root,
        &[],
        Some(name),
        Some(home),
        None,
        Some(source),
    )
    .await
}
#[expect(
    clippy::too_many_arguments,
    reason = "one native opening and its exact current copy source"
)]
async fn prepare_open_native(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    users: &[Id],
    name: Option<&str>,
    home: Option<Id>,
    visibility: Option<ChatVisibility>,
    copy_source: Option<Id>,
) -> Result<PreparedOpen, Error> {
    if let Some(source) = copy_source {
        let source = load(conn, act, source, Mode::Read).await?;
        if source.row.kind != rows::KIND_GROUP {
            return Err(Error::Unsupported("only a group chat is duplicated"));
        }
    }
    check_opening_root(conn, act, root).await?;
    let me = act.user();
    if let Some(home) = home {
        check_home(conn, act, root, home).await?;
    }
    let name = name_of(name)?;
    let mut others: Vec<Id> = Vec::new();
    for user in users {
        if *user != me && !others.contains(user) {
            others.push(*user);
        }
    }
    if others.is_empty() && copy_source.is_none() {
        return Err(Error::invalid("user_ids", "name at least one other person"));
    }
    if !rows::lock_opening_root(conn, root).await? {
        return Err(Error::NotFound);
    }
    check_opening_root(conn, act, root).await?;
    let people = rows::standing(conn, root, &others).await?;
    for (at, user) in others.iter().enumerate() {
        let Some(person) = people.iter().find(|person| person.id == *user) else {
            return Err(Error::invalid(
                format!("user_ids[{at}]"),
                "is no person here",
            ));
        };
        if person.kind != "human" || !person.member {
            return Err(Error::NotAllowed(Why::NotMember));
        }
        if !person.is_present() {
            return Err(Error::NotAllowed(Why::Closed));
        }
    }
    if !(others.len() == 1 && name.is_none() && home.is_none() && visibility.is_none()) {
        let most = group_max(conn).await?;
        if i64::try_from(others.len() + 1).unwrap_or(i64::MAX) > most {
            return Err(Error::NotAllowed(Why::Full));
        }
    }
    Ok(PreparedOpen {
        root,
        actor: me,
        others,
        name,
        home,
        visibility,
        copy_source,
    })
}

/// The home is a live node of this keeping root; its chat View is the mover's ordinary right.
async fn check_home(conn: &mut Conn, act: &Acting<'_>, root: Id, home: Id) -> Result<(), Error> {
    let graph = orch_authz::engine::Graph::load(conn, &[home]).await?;
    let site = graph.site_of(home).ok_or(Error::NotFound)?;
    let decision = orch_authz::nodes::check(
        conn,
        act.principal,
        home,
        Permission::ChatView,
        orch_authz::Act::Use,
        orch_authz::Policy::default(),
    )
    .await?;
    if !decision.is_allowed() {
        return Err(Error::Lacks {
            node: home,
            permission: Permission::ChatView,
        });
    }
    if site.root != Some(root) {
        return Err(Error::MoveCrossesOrg);
    }
    if let Some(node) = site.archived_node {
        return Err(Error::Archived { node });
    }
    // A node cannot move or be removed while the same prepared group write is applied.
    rows::lock_homes(conn, &site.path.unwrap_or_default()).await?;
    Ok(())
}

async fn check_opening_root(conn: &mut Conn, act: &Acting<'_>, root: Id) -> Result<(), Error> {
    if !rows::is_root_org(conn, root).await? {
        return Err(Error::NotFound);
    }
    if let Some(closing) = act.principal.suspension().closing(&[root])
        && act.principal.is_in_tree(root)
    {
        return Err(Error::Suspended { org: closing.org() });
    }
    if !act.principal.is_in_tree(root) {
        return Err(Error::NotFound);
    }
    let graph = orch_authz::engine::Graph::load(conn, &[root]).await?;
    if let Some(node) = graph.site_of(root).and_then(|site| site.archived_node) {
        return Err(Error::Archived { node });
    }
    if !direct_allowed(conn, root).await? {
        return Err(Error::NotAllowed(Why::DirectOff));
    }
    Ok(())
}

/// The same ordinary checks for those immutable operands at the current native boundary.
pub async fn check_open_preparation(
    conn: &mut Conn,
    act: &Acting<'_>,
    prepared: &PreparedOpen,
) -> Result<(), Error> {
    if act.user() != prepared.actor {
        return Err(Error::NotFound);
    }
    let _ = prepare_open_native(
        conn,
        act,
        prepared.root,
        &prepared.others,
        prepared.name.as_deref(),
        prepared.home,
        prepared.visibility,
        prepared.copy_source,
    )
    .await?;
    Ok(())
}

/// All validation is prepared; the first awaited operation attempts the native chat insertion.
/// Callers keep their ordinary transaction and check current authority immediately before this.
pub async fn apply_open(
    conn: &mut Conn,
    act: &Acting<'_>,
    prepared: &PreparedOpen,
) -> Result<Opened, Error> {
    if act.user() != prepared.actor {
        return Err(Error::NotFound);
    }
    if prepared.others.len() == 1
        && prepared.name.is_none()
        && prepared.home.is_none()
        && prepared.visibility.is_none()
    {
        open_direct(conn, act, prepared.root, prepared.others[0]).await
    } else {
        open_group(
            conn,
            act,
            prepared.root,
            &prepared.others,
            prepared.name.as_deref(),
            prepared.home,
            prepared.visibility.unwrap_or_default(),
        )
        .await
    }
}

async fn open_direct(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    other: Id,
) -> Result<Opened, Error> {
    let me = act.user();
    let key = direct_key(me, other);
    let made = rows::insert_chat(
        conn,
        &NewChat {
            id: orch_types::new_id(),
            kind: rows::KIND_DIRECT,
            org_id: root,
            direct_key: Some(&key),
            name: None,
            created_by: me,
            at: act.now,
        },
    )
    .await?;
    let Some(chat) = made else {
        let chat = rows::direct_chat(conn, root, &key)
            .await?
            .ok_or_else(|| Error::Internal("a direct chat is neither there nor made".to_owned()))?;
        // Opening it again puts it back on the list of whoever took it off.
        if rows::state(conn, me, chat.id)
            .await?
            .is_some_and(|state| state.hidden)
        {
            rows::set_hidden(conn, me, chat.id, false, act.now).await?;
        }
        return Ok(Opened {
            chat,
            created: false,
        });
    };
    let seq = take(conn, chat.id).await?;
    for user in [me, other] {
        rows::add_member(
            conn,
            &NewMember {
                expires_at: None,
                chat_id: chat.id,
                user_id: user,
                added_by: Some(me),
                guest: false,
                seq,
                at: act.now,
            },
        )
        .await?;
    }
    rows::stamp_state(conn, chat.id, seq).await?;
    rows::notify(conn, chat.id, seq).await?;
    tell_members(conn, chat.id, act.now, &[me, other]).await?;
    Ok(Opened {
        chat: rows::chat(conn, chat.id).await?.unwrap_or(chat),
        created: true,
    })
}

async fn open_group(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    others: &[Id],
    name: Option<&str>,
    home: Option<Id>,
    visibility: ChatVisibility,
) -> Result<Opened, Error> {
    let me = act.user();
    let chat = rows::insert_chat_at(
        conn,
        &NewChat {
            id: orch_types::new_id(),
            kind: rows::KIND_GROUP,
            org_id: root,
            direct_key: None,
            name,
            created_by: me,
            at: act.now,
        },
        home,
    )
    .await?
    .ok_or_else(|| Error::Internal("a group chat was not made".to_owned()))?;
    rows::set_visibility(conn, chat.id, visibility.as_str()).await?;
    let page = orch_db::queries::access::PageKey::new("chat", chat.id, "live");
    orch_db::queries::access::insert_entry(
        conn,
        &orch_db::queries::access::NewEntry {
            id: orch_types::new_id(),
            page: &page,
            profile: "any",
            permission: "access.own",
            holder_kind: "user",
            holder_id: Some(me),
            holder_role: None,
            options: &serde_json::json!({}),
            expires_at: None,
            note: "",
            source: "creation",
            created_by: Some(me),
            at: act.now,
        },
    )
    .await?;
    let seq = take(conn, chat.id).await?;
    let mut everyone = vec![me];
    everyone.extend_from_slice(others);
    for user in &everyone {
        rows::add_member(
            conn,
            &NewMember {
                expires_at: None,
                chat_id: chat.id,
                user_id: *user,
                added_by: Some(me),
                guest: false,
                seq,
                at: act.now,
            },
        )
        .await?;
    }
    rows::set_manager(conn, chat.id, me, true, seq, act.now).await?;
    rows::stamp_state(conn, chat.id, seq).await?;
    let line = messages::system(
        conn,
        &chat,
        seq,
        &messages::Line {
            event: ChatSystemEvent::Created,
            by: Some(me),
            user: None,
            name,
        },
        act.now,
    )
    .await?;
    audit_chat(
        conn,
        act,
        &chat,
        orch_db::audit::action!(AuditAction::ChatCreated),
        "started a group chat",
        serde_json::json!({ "people": everyone, "name": name }),
    )
    .await?;
    rows::notify(conn, chat.id, line.seq_created).await?;
    tell_members(conn, chat.id, act.now, &everyone).await?;
    Ok(Opened {
        chat: rows::chat(conn, chat.id).await?.unwrap_or(chat),
        created: true,
    })
}

/// The next number of a chat's sequence.
pub(crate) async fn take(conn: &mut Conn, chat: Id) -> Result<Seq, Error> {
    rows::next_seq(conn, chat).await?.ok_or(Error::NotFound)
}

/// The most people one group has: `chat.group_max_members`, a setting of the
/// system.
pub async fn group_max(conn: &mut Conn) -> Result<i64, Error> {
    Ok(
        orch_settings::get::<i64>(conn, Place::System, "chat.group_max_members")
            .await?
            .unwrap_or(
                orch_settings_contract::registry::get("chat.group_max_members")
                    .and_then(|definition| definition.default_value())
                    .and_then(|value| value.as_i64())
                    .ok_or_else(|| {
                        Error::Internal("the group size default is not declared".into())
                    })?,
            ),
    )
}

// ------------------------------------------------------------------ a group's name and people

fn ensure_group(loaded: &Loaded) -> Result<(), Error> {
    if loaded.row.kind == rows::KIND_GROUP {
        Ok(())
    } else {
        Err(Error::invalid(
            "",
            "only a group chat has a name and people to add or take out",
        ))
    }
}

/// A person leaves only a group they currently belong to.
fn ensure_in(loaded: &Loaded, act: &Acting<'_>) -> Result<(), Error> {
    if loaded.has(act.user()) || loaded.standing.moderate {
        Ok(())
    } else {
        Err(Error::NotFound)
    }
}

/// The effect-free operands of the existing group rename rule.
#[derive(Debug, Clone)]
pub struct PreparedRename {
    name: Option<String>,
    home: Option<Id>,
    unchanged: bool,
    visibility: String,
}

/// The complete native rename prefix, with no sequence or persistent mutation.
pub async fn prepare_rename(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    name: Option<&str>,
) -> Result<PreparedRename, Error> {
    prepare_update(conn, act, loaded, Some(name), None).await
}

/// The native group patch, with explicit absent/null fields and actual destination authority.
pub async fn prepare_update(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    name: Option<Option<&str>>,
    home: Option<Option<Id>>,
) -> Result<PreparedRename, Error> {
    prepare_update_visible(conn, act, loaded, name, home, None).await
}

/// All group controls share the same fresh manager and locked native patch.
pub async fn prepare_update_visible(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    name: Option<Option<&str>>,
    home: Option<Option<Id>>,
    visibility: Option<ChatVisibility>,
) -> Result<PreparedRename, Error> {
    ensure_group(loaded)?;
    loaded.ensure_manage_change(act)?;
    loaded.lock(conn, act).await?;
    loaded.ensure_manage_change(act)?;
    let name = match name {
        Some(name) => name_of(name)?,
        None => loaded.row.name.clone(),
    };
    let home = match home {
        None => loaded.row.home_id,
        Some(home) => {
            check_home(
                conn,
                act,
                loaded.row.org_id,
                home.unwrap_or(loaded.row.org_id),
            )
            .await?;
            home.filter(|id| *id != loaded.row.org_id)
        }
    };
    let visibility = visibility
        .map(|value| value.as_str().to_owned())
        .unwrap_or_else(|| loaded.row.visibility.clone());
    Ok(PreparedRename {
        unchanged: loaded.row.name == name
            && loaded.row.home_id == home
            && loaded.row.visibility == visibility,
        name,
        home,
        visibility,
    })
}

/// Apply an already checked native rename; its first SQL is the sequence mutation.
pub async fn apply_rename(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    prepared: PreparedRename,
) -> Result<ChatRow, Error> {
    if prepared.unchanged {
        return Ok(loaded.row.clone());
    }
    let visibility_changed = loaded.row.visibility != prepared.visibility;
    let name = prepared.name;
    let moved = loaded.row.home_id != prepared.home;
    let renamed = loaded.row.name != name;
    let old_home = loaded.row.home();
    let seq = take(conn, loaded.id()).await?;
    rows::update_group(conn, loaded.id(), name.as_deref(), prepared.home).await?;
    rows::set_visibility(conn, loaded.id(), &prepared.visibility).await?;
    rows::stamp_state(conn, loaded.id(), seq).await?;
    if visibility_changed {
        audit_chat(
            conn,
            act,
            &loaded.row,
            orch_db::audit::action!(AuditAction::ChatVisibilityChanged),
            "changed a group chat visibility",
            serde_json::json!({"visibility":prepared.visibility}),
        )
        .await?;
        let epoch = epoch::bump(conn).await?;
        sequences::notify_epoch(conn, epoch).await?;
        orch_db::queries::hierarchy::stamp(conn, loaded.row.home()).await?;
    }
    if renamed {
        messages::system(
            conn,
            &loaded.row,
            seq,
            &messages::Line {
                event: ChatSystemEvent::Renamed,
                by: Some(act.user()),
                user: None,
                name: name.as_deref(),
            },
            act.now,
        )
        .await?;
        audit_chat(
            conn,
            act,
            &loaded.row,
            orch_db::audit::action!(AuditAction::ChatRenamed),
            "renamed a group chat",
            serde_json::json!({"name":name}),
        )
        .await?;
    }
    if moved {
        let new_home = prepared.home.unwrap_or(loaded.row.org_id);
        audit_chat(
            conn,
            act,
            &loaded.row,
            orch_db::audit::action!(AuditAction::ChatMoved),
            "moved a group chat",
            serde_json::json!({"from":old_home,"to":new_home}),
        )
        .await?;
        for home in std::collections::BTreeSet::from([old_home, new_home]) {
            orch_db::queries::hierarchy::stamp(conn, home).await?;
        }
        let epoch = epoch::bump(conn).await?;
        sequences::notify_epoch(conn, epoch).await?;
    }
    rows::notify(conn, loaded.id(), seq).await?;
    tell_members(conn, loaded.id(), act.now, &loaded.present()).await?;
    let row = rows::chat(conn, loaded.id())
        .await?
        .ok_or(Error::NotFound)?;
    loaded.row = row.clone();
    Ok(row)
}

/// Gives a group a name, or names it after its members again.
pub async fn rename(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    name: Option<&str>,
) -> Result<ChatRow, Error> {
    let prepared = prepare_rename(conn, act, loaded, name).await?;
    apply_rename(conn, act, loaded, prepared).await
}

/// Puts a person in a group through its current manager; somebody from outside it comes in as a guest
/// only when the caller may bring an outsider in
/// ([`orch_authz::chats::may_bring_in_outsider`], with `owners_name_outsiders`
/// the policy `sharing.allow_external` there).
pub async fn add_member(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    user: Id,
    owners_name_outsiders: bool,
) -> Result<(), Error> {
    add_member_until(conn, act, loaded, user, owners_name_outsiders, None).await
}

/// Checks the ordinary add-member rule without changing membership. Returns whether the newcomer is a guest.
pub async fn can_add_member(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &Loaded,
    user: Id,
    owners_name_outsiders: bool,
) -> Result<bool, Error> {
    ensure_group(loaded)?;
    loaded.ensure_manage_change(act)?;
    let people = rows::standing(conn, loaded.row.org_id, &[user]).await?;
    let person = people
        .first()
        .ok_or_else(|| Error::invalid("user_id", "is no person here"))?;
    if person.kind != "human" || person.suspended {
        return Err(Error::NotAllowed(Why::NotMember));
    }
    if person.member && person.suspended_in_org {
        return Err(Error::NotAllowed(Why::Closed));
    }
    let guest = !person.member;
    if guest {
        let naming = orch_authz::chats::may_bring_in_outsider(
            conn,
            act.principal,
            &loaded.row,
            owners_name_outsiders,
        )
        .await?;
        if !naming.allowed() {
            return Err(Error::Outsider {
                ask: naming.ask,
                ask_more: naming.ask_more,
            });
        }
    }
    Ok(guest)
}

/// Effect-free operands of the existing group-add rule, including duplicate outcome.
#[derive(Debug, Clone)]
pub struct PreparedAddMember {
    user: Id,
    guest: bool,
    expires_at: Option<DateTime<Utc>>,
    members: Vec<MemberRow>,
    already_present: bool,
}

/// The complete ordinary add prefix, preserving validation before duplicate and capacity.
pub async fn prepare_add_member(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    user: Id,
    owners_name_outsiders: bool,
    expires_at: Option<DateTime<Utc>>,
) -> Result<PreparedAddMember, Error> {
    if expires_at.is_some_and(|end| end <= act.now) {
        return Err(Error::invalid("expires_at", "must be in the future"));
    }
    let _ = can_add_member(conn, act, loaded, user, owners_name_outsiders).await?;
    loaded.lock(conn, act).await?;
    let guest = can_add_member(conn, act, loaded, user, owners_name_outsiders).await?;
    let members = rows::effective_members(&rows::members(conn, loaded.id()).await?, act.now);
    let already_present = members.iter().any(|row| row.user_id == user && row.is_in());
    if !already_present {
        let present = members.iter().filter(|row| row.is_in()).count();
        if i64::try_from(present).unwrap_or(i64::MAX) >= group_max(conn).await? {
            return Err(Error::NotAllowed(Why::Full));
        }
    }
    Ok(PreparedAddMember {
        user,
        guest,
        expires_at,
        members,
        already_present,
    })
}

/// Apply the existing checked add; its first SQL is the sequence mutation.
pub async fn apply_add_member(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    prepared: PreparedAddMember,
) -> Result<(), Error> {
    if prepared.already_present {
        loaded.members = prepared.members;
        return Ok(());
    }
    let PreparedAddMember {
        user,
        guest,
        expires_at,
        ..
    } = prepared;
    let seq = take(conn, loaded.id()).await?;
    rows::add_member(
        conn,
        &NewMember {
            expires_at,
            chat_id: loaded.id(),
            user_id: user,
            added_by: Some(act.user()),
            guest,
            seq,
            at: act.now,
        },
    )
    .await?;
    rows::stamp_state(conn, loaded.id(), seq).await?;
    messages::system(
        conn,
        &loaded.row,
        seq,
        &messages::Line {
            event: ChatSystemEvent::MemberAdded,
            by: Some(act.user()),
            user: Some(user),
            name: None,
        },
        act.now,
    )
    .await?;
    audit_chat(
        conn,
        act,
        &loaded.row,
        orch_db::audit::action!(AuditAction::ChatMemberAdded),
        "added somebody to a group chat",
        serde_json::json!({ "user": user, "guest": guest, "expires_at": expires_at }),
    )
    .await?;
    changed_people(conn, loaded.id(), seq, act.now, &[user]).await?;
    let members = rows::effective_members(&rows::members(conn, loaded.id()).await?, act.now);
    loaded.members = members;
    Ok(())
}

/// The same prepared native membership write with its caller's cut immediately before
/// the sequence mutation. Duplicate native outcomes consume no first-effect check.
pub async fn apply_add_member_before<E, F>(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    prepared: PreparedAddMember,
    before: F,
) -> Result<(), orch_authz::pages::EffectFailure<Error, E>>
where
    F: FnOnce() -> Result<(), E> + Send,
    E: Send,
{
    if !prepared.already_present {
        before().map_err(orch_authz::pages::EffectFailure::BeforeEffect)?;
    }
    apply_add_member(conn, act, loaded, prepared)
        .await
        .map_err(orch_authz::pages::EffectFailure::Native)
}

/// Adds the same ordinary membership with an optional deadline. Existing live membership is never shortened.
pub async fn add_member_until(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    user: Id,
    owners_name_outsiders: bool,
    expires_at: Option<DateTime<Utc>>,
) -> Result<(), Error> {
    let prepared =
        prepare_add_member(conn, act, loaded, user, owners_name_outsiders, expires_at).await?;
    apply_add_member(conn, act, loaded, prepared).await
}

/// Effect-free operands of the existing self-leave or group-removal rule.
#[derive(Debug, Clone)]
pub struct PreparedRemoveMember {
    user: Id,
    leaving: bool,
}

/// The native remove prefix; its archive-only send exception remains unchanged.
pub async fn prepare_remove_member(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    user: Id,
) -> Result<PreparedRemoveMember, Error> {
    ensure_group(loaded)?;
    loaded.lock(conn, act).await?;
    let leaving = user == act.user();
    if leaving {
        ensure_in(loaded, act)?;
    } else {
        loaded.ensure_manager(act)?;
    }
    if let Err(archived @ Error::Archived { .. }) = loaded.ensure_send() {
        return Err(archived);
    }
    let target = loaded
        .members
        .iter()
        .find(|row| row.user_id == user && row.is_in())
        .ok_or(Error::NotFound)?;
    if target.manager
        && !loaded
            .members
            .iter()
            .any(|row| row.user_id != user && row.is_in() && row.manager)
    {
        return Err(Error::LastManager);
    }
    Ok(PreparedRemoveMember { user, leaving })
}

/// Apply the existing checked removal, starting at its transactional sequence mutation.
pub async fn apply_remove_member(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    prepared: PreparedRemoveMember,
) -> Result<(), Error> {
    let PreparedRemoveMember { user, leaving } = prepared;
    let seq = take(conn, loaded.id()).await?;
    if !rows::remove_member(conn, loaded.id(), user, seq, act.now).await? {
        return Err(Error::NotFound);
    }
    rows::stamp_state(conn, loaded.id(), seq).await?;
    messages::system(
        conn,
        &loaded.row,
        seq,
        &messages::Line {
            event: if leaving {
                ChatSystemEvent::MemberLeft
            } else {
                ChatSystemEvent::MemberRemoved
            },
            by: Some(act.user()),
            user: (!leaving).then_some(user),
            name: None,
        },
        act.now,
    )
    .await?;
    audit_chat(
        conn,
        act,
        &loaded.row,
        orch_db::audit::action!(AuditAction::ChatMemberRemoved),
        if leaving {
            "left a group chat"
        } else {
            "took somebody out of a group chat"
        },
        serde_json::json!({ "user": user }),
    )
    .await?;
    changed_people(conn, loaded.id(), seq, act.now, &[user]).await?;
    loaded.members = rows::members(conn, loaded.id()).await?;
    Ok(())
}

/// Takes a person out of a group: the person themself, to leave, or a current manager.
pub async fn remove_member(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    user: Id,
) -> Result<(), Error> {
    let prepared = prepare_remove_member(conn, act, loaded, user).await?;
    apply_remove_member(conn, act, loaded, prepared).await
}

/// Native prepared promotion or demotion on the same serialized group membership.
#[derive(Debug, Clone)]
pub struct PreparedManager {
    user: Id,
    manager: bool,
    unchanged: bool,
}

/// A manager acts on an existing member and cannot leave the group without a manager.
pub async fn prepare_manager(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    user: Id,
    manager: bool,
) -> Result<PreparedManager, Error> {
    loaded.lock(conn, act).await?;
    loaded.ensure_manage_change(act)?;
    let target = loaded
        .members
        .iter()
        .find(|row| row.user_id == user && row.is_in())
        .ok_or(Error::NotFound)?;
    if !manager
        && target.manager
        && !loaded
            .members
            .iter()
            .any(|row| row.user_id != user && row.is_in() && row.manager)
    {
        return Err(Error::LastManager);
    }
    Ok(PreparedManager {
        user,
        manager,
        unchanged: target.manager == manager,
    })
}

/// Apply those current prepared operands, beginning with the native sequence write.
pub async fn apply_manager(
    conn: &mut Conn,
    act: &Acting<'_>,
    loaded: &mut Loaded,
    prepared: PreparedManager,
) -> Result<(), Error> {
    if prepared.unchanged {
        return Ok(());
    }
    let seq = take(conn, loaded.id()).await?;
    if !rows::set_manager(
        conn,
        loaded.id(),
        prepared.user,
        prepared.manager,
        seq,
        act.now,
    )
    .await?
    {
        return Err(Error::NotFound);
    }
    rows::stamp_state(conn, loaded.id(), seq).await?;
    audit_chat(
        conn,
        act,
        &loaded.row,
        orch_db::audit::action!(AuditAction::ChatManagerChanged),
        if prepared.manager {
            "made a chat member a manager"
        } else {
            "removed a chat member's manager role"
        },
        serde_json::json!({"user":prepared.user,"manager":prepared.manager}),
    )
    .await?;
    changed_people(conn, loaded.id(), seq, act.now, &[prepared.user]).await?;
    loaded.members = rows::effective_members(&rows::members(conn, loaded.id()).await?, act.now);
    Ok(())
}

/// What follows from a change of who is in a chat: the authorization epoch
/// moves, so that whoever follows the chat is looked at again, and the people
/// it concerns are told on their screens.
async fn changed_people(
    conn: &mut Conn,
    chat: Id,
    seq: Seq,
    at: DateTime<Utc>,
    concerned: &[Id],
) -> Result<(), Error> {
    let epoch = epoch::bump(conn).await?;
    sequences::notify_epoch(conn, epoch).await?;
    rows::notify(conn, chat, seq).await?;
    let present: Vec<Id> = rows::members(conn, chat)
        .await?
        .into_iter()
        .filter(MemberRow::is_in)
        .map(|row| row.user_id)
        .chain(concerned.iter().copied())
        .collect();
    tell_members(conn, chat, at, &present).await
}

// ------------------------------------------------------------------ lists

/// Which chats of a root org a list holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The caller's conversations and public groups of readable homes, unless hidden.
    Mine,
    /// The direct and group chats the caller is not in and may read through
    /// `directs.view`.
    Others {
        /// The org on which the caller holds it; the highest of the tree on
        /// which they hold it when none is given.
        of: Option<Id>,
    },
    /// The chats of the tree's nodes that the caller can read and that have
    /// messages.
    Nodes,
    /// The same readable node chats, including destinations before their first message.
    EmptyNodes,
}

/// A page of a list of chats.
#[derive(Debug, Clone)]
pub struct Listed {
    /// The chats, the most recently active first.
    pub chats: Vec<ChatRow>,
    /// The chat after which the next page begins; none at the end.
    pub next: Option<After>,
}

/// How many chats a list looks at in one step when it has to filter them by
/// what the caller may read: enough that a page of mostly readable chats is
/// one step.
pub const LIST_STEP: i64 = 100;

/// The chats of the root org `root` that the caller may list, `limit` of them
/// from `after`.
pub async fn list(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    scope: Scope,
    after: Option<After>,
    limit: i64,
) -> Result<Listed, Error> {
    list_matching(conn, act, root, scope, after, limit, None).await
}

/// Recheck the native list membership of an earlier selected response without substituting a newer page.
pub async fn list_selected(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    scope: Scope,
    participating: bool,
    selected: &[Id],
) -> Result<Listed, Error> {
    let limit = i64::try_from(selected.len()).unwrap_or(i64::MAX);
    if participating {
        list_participating_in(conn, act, root, scope, None, limit, Some(selected)).await
    } else {
        list_matching(conn, act, root, scope, None, limit, Some(selected)).await
    }
}

async fn list_matching(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    scope: Scope,
    after: Option<After>,
    limit: i64,
    selected: Option<&[Id]>,
) -> Result<Listed, Error> {
    if !rows::is_root_org(conn, root).await? {
        return Err(Error::NotFound);
    }
    let me = act.user();
    let in_tree = act.principal.is_in_tree(root);
    if let Some(closing) = act.principal.suspension().closing(&[root])
        && in_tree
    {
        return Err(Error::Suspended { org: closing.org() });
    }
    let mut cursor = after;
    let mut chats = Vec::new();
    loop {
        let page = match scope {
            Scope::Mine => {
                rows::mine_selected(conn, me, root, !in_tree, cursor, limit + 1, selected).await?
            }
            Scope::Others { of } => {
                let tree = rows::orgs_of_tree(conn, root).await?;
                let held = orch_authz::chats::inspection_orgs(conn, act.principal, &tree).await?;
                let orgs = match of {
                    Some(of) if !tree.contains(&of) => return Err(Error::NotFound),
                    Some(of) if !held.contains(&of) => {
                        return Err(Error::Lacks {
                            node: of,
                            permission: Permission::DirectsView,
                        });
                    }
                    Some(of) => vec![of],
                    None => held,
                };
                rows::others_among_selected(conn, me, root, &orgs, cursor, limit + 1, selected)
                    .await?
            }
            Scope::Nodes | Scope::EmptyNodes => {
                return list_nodes(
                    conn,
                    act,
                    root,
                    after,
                    limit,
                    selected,
                    matches!(scope, Scope::EmptyNodes),
                )
                .await;
            }
        };
        let next = page.last().map(|row| After {
            at: row.active_at(),
            id: row.id,
        });
        let exhausted = i64::try_from(page.len()).unwrap_or(i64::MAX) <= limit;
        let readable = orch_authz::chats::listed_access(conn, act.principal, &page).await?;
        chats.extend(
            page.into_iter()
                .filter(|row| readable.contains_key(&row.id)),
        );
        if i64::try_from(chats.len()).unwrap_or(i64::MAX) > limit || exhausted {
            break;
        }
        cursor = next;
    }

    let more = i64::try_from(chats.len()).unwrap_or(i64::MAX) > limit;
    chats.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let next = more.then(|| chats.last()).flatten().map(|last| After {
        at: last.active_at(),
        id: last.id,
    });
    Ok(Listed { chats, next })
}

/// The same list, focused by its ordinary Frame facts before the page fills.
/// Muting a chat does not affect whether it may be read.
pub async fn list_participating(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    scope: Scope,
    after: Option<After>,
    limit: i64,
) -> Result<Listed, Error> {
    list_participating_in(conn, act, root, scope, after, limit, None).await
}

async fn list_participating_in(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    scope: Scope,
    after: Option<After>,
    limit: i64,
    selected: Option<&[Id]>,
) -> Result<Listed, Error> {
    let wanted = usize::try_from(limit).unwrap_or(0);
    let mut kept = Vec::new();
    let mut cursor = after;
    loop {
        let page = list_matching(conn, act, root, scope, cursor, LIST_STEP, selected).await?;
        let access = orch_authz::chats::listed_access(conn, act.principal, &page.chats).await?;
        kept.extend(page.chats.into_iter().filter(|chat| {
            access
                .get(&chat.id)
                .is_some_and(|access| access.participating)
        }));
        if kept.len() > wanted || page.next.is_none() {
            break;
        }
        cursor = page.next;
    }
    let more = kept.len() > wanted;
    kept.truncate(wanted);
    let next = if more {
        kept.last().map(|last| After {
            at: last.active_at(),
            id: last.id,
        })
    } else {
        None
    };
    Ok(Listed { chats: kept, next })
}

async fn list_nodes(
    conn: &mut Conn,
    act: &Acting<'_>,
    root: Id,
    after: Option<After>,
    limit: i64,
    selected: Option<&[Id]>,
    include_empty: bool,
) -> Result<Listed, Error> {
    use orch_access_contract::permissions::PermissionName;
    use orch_authz::{Act, Policy, nodes};
    let wanted = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut kept: Vec<ChatRow> = Vec::new();
    let mut cursor = after;
    loop {
        let batch =
            rows::node_chats_selected(conn, root, cursor, LIST_STEP, selected, include_empty)
                .await?;
        let exhausted = i64::try_from(batch.len()).is_ok_and(|count| count < LIST_STEP);
        let Some(last) = batch.last() else { break };
        cursor = Some(After {
            at: last.active_at(),
            id: last.id,
        });
        let ids: Vec<Id> = batch.iter().filter_map(|chat| chat.node_id).collect();
        let readable: Vec<Id> = nodes::holding(
            conn,
            act.principal,
            &ids,
            PermissionName::Exact(Permission::ChatView),
            Act::Use,
            Policy::default(),
        )
        .await?
        .into_iter()
        .map(|listed| listed.id)
        .collect();
        kept.extend(
            batch
                .into_iter()
                .filter(|chat| chat.node_id.is_some_and(|node| readable.contains(&node))),
        );
        if kept.len() > wanted || exhausted {
            break;
        }
    }
    let more = kept.len() > wanted;
    kept.truncate(wanted);
    let next = more.then(|| kept.last()).flatten().map(|last| After {
        at: last.active_at(),
        id: last.id,
    });
    Ok(Listed { chats: kept, next })
}

/// Records overdue memberships as removals. Access checks already enforce the deadline before this sweep runs.
pub async fn expire_memberships(
    conn: &mut Conn,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<(), Error> {
    let due = rows::expired_group_memberships(conn, now, limit).await?;
    for (id, user) in due {
        let Some(chat) = rows::lock(conn, id).await? else {
            continue;
        };
        if !rows::members(conn, id).await?.iter().any(|m| {
            m.user_id == user && m.left_at.is_none() && m.expires_at.is_some_and(|end| end <= now)
        }) {
            continue;
        }
        let seq = take(conn, id).await?;
        if !rows::remove_member(conn, id, user, seq, now).await? {
            continue;
        }
        rows::stamp_state(conn, id, seq).await?;
        messages::system(
            conn,
            &chat,
            seq,
            &messages::Line {
                event: ChatSystemEvent::MemberExpired,
                by: None,
                user: Some(user),
                name: None,
            },
            now,
        )
        .await?;
        let mut entry = Entry::new(
            Actor::System,
            orch_db::audit::action!(AuditAction::ChatMemberRemoved).as_str(),
            "chat",
            Some(id),
            "a timed group membership ended",
        );
        entry.org_id = Some(chat.org_id);
        entry.details = serde_json::json!({"user":user,"reason":"expired"});
        audit::append(conn, &entry, &orch_db::audit::Origin::default(), now).await?;
        changed_people(conn, id, seq, now, &[user]).await?;
    }
    Ok(())
}

/// The native prerequisite of public self-join; it grants no manager or guest privileges.
pub async fn check_join(conn: &mut Conn, act: &Acting<'_>, row: &ChatRow) -> Result<(), Error> {
    if row.kind != rows::KIND_GROUP
        || row.visibility != "public"
        || !act.principal.is_in_tree(row.org_id)
    {
        return Err(Error::NotFound);
    }
    check_home(conn, act, row.org_id, row.home()).await?;
    if !direct_allowed(conn, row.org_id).await? {
        return Err(Error::NotAllowed(Why::DirectOff));
    }
    let members = rows::effective_members(&rows::members(conn, row.id).await?, act.now);
    if members
        .iter()
        .any(|member| member.user_id == act.user() && member.is_in())
    {
        return Ok(());
    }
    if i64::try_from(members.iter().filter(|member| member.is_in()).count()).unwrap_or(i64::MAX)
        >= group_max(conn).await?
    {
        return Err(Error::NotAllowed(Why::Full));
    }
    Ok(())
}
/// Native first effect is the shared sequence write; the caller checks its live deadline immediately before.
pub async fn join_public_before<E, F>(
    conn: &mut Conn,
    act: &Acting<'_>,
    row: &ChatRow,
    before: F,
) -> Result<(), orch_authz::pages::EffectFailure<Error, E>>
where
    F: FnOnce() -> Result<(), E> + Send,
    E: Send,
{
    let members = rows::effective_members(
        &rows::members(conn, row.id)
            .await
            .map_err(Error::from)
            .map_err(orch_authz::pages::EffectFailure::Native)?,
        act.now,
    );
    if members
        .iter()
        .any(|member| member.user_id == act.user() && member.is_in())
    {
        return Ok(());
    }
    before().map_err(orch_authz::pages::EffectFailure::BeforeEffect)?;
    join_public_with_members(conn, act, row, members)
        .await
        .map_err(orch_authz::pages::EffectFailure::Native)
}
async fn join_public_with_members(
    conn: &mut Conn,
    act: &Acting<'_>,
    row: &ChatRow,
    members: Vec<MemberRow>,
) -> Result<(), Error> {
    let seq = take(conn, row.id).await?;
    rows::add_member(
        conn,
        &NewMember {
            chat_id: row.id,
            user_id: act.user(),
            added_by: Some(act.user()),
            guest: false,
            seq,
            at: act.now,
            expires_at: None,
        },
    )
    .await?;
    rows::stamp_state(conn, row.id, seq).await?;
    messages::system(
        conn,
        row,
        seq,
        &messages::Line {
            event: ChatSystemEvent::MemberAdded,
            by: Some(act.user()),
            user: Some(act.user()),
            name: None,
        },
        act.now,
    )
    .await?;
    audit_chat(
        conn,
        act,
        row,
        orch_db::audit::action!(AuditAction::ChatMemberAdded),
        "joined a public group chat",
        serde_json::json!({"user_id":act.user()}),
    )
    .await?;
    rows::notify(conn, row.id, seq).await?;
    let mut everyone = members
        .into_iter()
        .filter(|member| member.is_in())
        .map(|member| member.user_id)
        .collect::<Vec<_>>();
    everyone.push(act.user());
    tell_members(conn, row.id, act.now, &everyone).await?;
    let epoch = epoch::bump(conn).await?;
    sequences::notify_epoch(conn, epoch).await?;
    Ok(())
}

/// Native ending exists only inside an actual cross-root Move and its freshly created copy.
/// Groups have no separate retained deletion lifecycle; callers preview this irreversible history ending.
pub async fn end_after_move(
    conn: &mut Conn,
    act: &Acting<'_>,
    prepared: &PreparedOpen,
    opened: &Opened,
) -> Result<(), Error> {
    let source = prepared
        .copy_source
        .ok_or_else(|| Error::invalid("source", "a group ending needs its original native copy"))?;
    if act.principal.caller().admitted_operation() != Some("ChatMoveOut")
        || act.principal.caller().admitted_required_roles().is_none()
        || prepared.actor != act.user()
        || !opened.created
        || opened.chat.id == source
        || opened.chat.kind != rows::KIND_GROUP
        || opened.chat.created_by != Some(act.user())
        || opened.chat.org_id != prepared.root
    {
        return Err(Error::ManagerRequired);
    }
    let source = rows::lock(conn, source).await?.ok_or(Error::NotFound)?;
    if source.kind != rows::KIND_GROUP
        || source.org_id == opened.chat.org_id
        || !rows::is_manager(conn, source.id, act.user(), act.now).await?
    {
        return Err(Error::ManagerRequired);
    }
    audit_chat(conn,act,&source,orch_db::audit::action!(AuditAction::ChatEnded),
        AuditAction::ChatEnded.as_str(),serde_json::json!({"chat":source.id,"name":source.name,"created":opened.chat.id,"history_ended":true})).await?;
    if !rows::end_moved_group(conn, source.id, act.user(), act.now).await? {
        return Err(Error::NotFound);
    }
    let epoch = epoch::bump(conn).await?;
    sequences::notify_epoch(conn, epoch).await?;
    orch_db::queries::hierarchy::stamp(conn, source.home()).await?;
    rows::notify(conn, source.id, source.next_seq).await?;
    Ok(())
}

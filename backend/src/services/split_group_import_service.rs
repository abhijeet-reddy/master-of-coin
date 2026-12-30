//! Creating a split group from a group that exists on a split provider (#326).
//!
//! Nobody is matched here: the request says what to do with every member of the provider
//! group, because a wrong match bills the wrong person. This module checks that the choices
//! still fit the group and the stored links, and saves everything or nothing.

use std::collections::{HashMap, HashSet};

use diesel::PgConnection;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::{ApiError, ApiResult},
    models::{
        NewPerson, NewPersonSplitConfig, NewSplitGroup, NewSplitGroupConfig, SplitGroup,
        split_group::{ImportMember, ImportSplitGroupRequest, MemberChoice},
    },
    repositories::{self, in_transaction},
    services::split_provider::{ExternalGroup, ExternalGroupMember},
};

const MAX_NAME_LENGTH: usize = 100;

/// The provider group as it is right now, and who the user is in it.
pub struct ImportSource {
    pub group: ExternalGroup,
    pub own_external_id: String,
}

/// Create the split group with its people, their provider links and its own link.
pub async fn import_group(
    pool: &DbPool,
    user_id: Uuid,
    source: ImportSource,
    request: ImportSplitGroupRequest,
) -> ApiResult<SplitGroup> {
    let name = valid_name(&request.name, "Name")?;
    let choices = choices_for_members(&source, request.members)?;
    let provider_id = request.split_provider_id;
    let external_group_id = source.group.external_group_id;

    in_transaction(pool, "import split group", move |conn| {
        let linked = repositories::split_group_config::find_group_by_external_id_conn(
            conn,
            provider_id,
            &external_group_id,
        )?;
        if let Some(group) = linked {
            return Err(ApiError::Conflict(format!(
                "“{}” is already linked to that group",
                group.name
            )));
        }

        let mut person_ids = Vec::with_capacity(choices.len());
        for (member, choice) in choices {
            let Some(person_id) = resolve_member(conn, user_id, provider_id, &member, choice)?
            else {
                continue;
            };
            if person_ids.contains(&person_id) {
                return Err(ApiError::Validation(
                    "The same person is picked for two members".to_string(),
                ));
            }
            person_ids.push(person_id);
        }

        let group = repositories::split_group::create_group_conn(
            conn,
            NewSplitGroup {
                user_id,
                name: name.clone(),
            },
        )
        .map_err(|e| match e {
            ApiError::Database(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::UniqueViolation,
                _,
            )) => ApiError::Conflict(format!(
                "You already have a group called “{}”. Choose another name.",
                name
            )),
            other => other,
        })?;
        repositories::split_group::set_members_conn(conn, group.id, person_ids)?;
        repositories::split_group_config::upsert_config_conn(
            conn,
            NewSplitGroupConfig {
                split_group_id: group.id,
                split_provider_id: provider_id,
                external_group_id,
            },
        )?;
        Ok(group)
    })
    .await
}

/// Pair every member of the provider group, except the user, with what to do with them.
///
/// The group may have changed since the user saw it. A member without a choice is refused
/// by name, never dropped: the group would silently split fewer ways.
fn choices_for_members(
    source: &ImportSource,
    members: Vec<ImportMember>,
) -> ApiResult<Vec<(ExternalGroupMember, MemberChoice)>> {
    let mut choices: HashMap<String, MemberChoice> = HashMap::with_capacity(members.len());
    for member in members {
        if choices
            .insert(member.external_user_id, member.choice)
            .is_some()
        {
            return Err(ApiError::Validation(
                "The same member is listed twice".to_string(),
            ));
        }
    }

    // A provider that lists someone twice must not make them two people.
    let mut seen = HashSet::new();
    let mut paired = Vec::new();
    let mut undecided = Vec::new();
    for member in &source.group.members {
        if member.external_user_id == source.own_external_id
            || !seen.insert(member.external_user_id.as_str())
        {
            continue;
        }
        match choices.remove(&member.external_user_id) {
            Some(choice) => paired.push((member.clone(), choice)),
            None => undecided.push(member.display_name()),
        }
    }
    if !undecided.is_empty() {
        return Err(ApiError::Validation(format!(
            "Choose who these members are, or leave them out: {}",
            undecided.join(", ")
        )));
    }
    if !choices.is_empty() {
        return Err(ApiError::Validation(
            "Someone you chose is not in that group any more. Pick the group again.".to_string(),
        ));
    }
    Ok(paired)
}

/// The person this member becomes, linked to them. `None` when they are left out.
///
/// A stored link is never moved: it decides who past and future expenses name.
fn resolve_member(
    conn: &mut PgConnection,
    user_id: Uuid,
    provider_id: Uuid,
    member: &ExternalGroupMember,
    choice: MemberChoice,
) -> ApiResult<Option<Uuid>> {
    let linked = repositories::person_split_config::find_by_external_user_id_conn(
        conn,
        &member.external_user_id,
        provider_id,
    )?;

    let person_id = match choice {
        MemberChoice::LeaveOut => return Ok(None),
        MemberChoice::Link { person_id } => {
            let person = repositories::person::find_by_id_conn(conn, person_id)?;
            if person.user_id != user_id {
                return Err(ApiError::Forbidden(
                    "Person does not belong to user".to_string(),
                ));
            }
            let own_link =
                repositories::person_split_config::find_by_person_id_conn(conn, person_id)?;
            match own_link {
                Some(link)
                    if link.split_provider_id == provider_id
                        && link.external_user_id == member.external_user_id =>
                {
                    return Ok(Some(person_id));
                }
                Some(_) => {
                    return Err(ApiError::Validation(format!(
                        "{} is already linked to someone else on a split provider",
                        person.name
                    )));
                }
                None => {}
            }
            person_id
        }
        MemberChoice::Create { ref name } => {
            let name = valid_name(name, "A person's name")?;
            if linked.is_some() {
                return Err(already_linked(member));
            }
            repositories::person::create_person_conn(
                conn,
                user_id,
                NewPerson {
                    user_id,
                    name,
                    email: None,
                    phone: None,
                    notes: None,
                },
            )?
            .id
        }
    };
    if linked.is_some() {
        return Err(already_linked(member));
    }

    repositories::person_split_config::upsert_config_conn(
        conn,
        NewPersonSplitConfig {
            person_id,
            split_provider_id: provider_id,
            external_user_id: member.external_user_id.clone(),
        },
    )?;
    Ok(Some(person_id))
}

fn already_linked(member: &ExternalGroupMember) -> ApiError {
    ApiError::Validation(format!(
        "{} is already linked to one of your people. Pick the group again.",
        member.display_name()
    ))
}

fn valid_name(name: &str, what: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH {
        return Err(ApiError::Validation(format!(
            "{} must be between 1 and {} characters",
            what, MAX_NAME_LENGTH
        )));
    }
    Ok(name.to_string())
}

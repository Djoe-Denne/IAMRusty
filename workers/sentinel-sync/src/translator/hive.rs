//! Hive event -> `OpenFGA` tuple translation.
//!
//! Maps organization lifecycle and membership events from `hive-events`
//! onto tuples for the `organization` `OpenFGA` type.
//!
//! `OrganizationDeleted` deletes every known organization relation for the
//! owner and each member listed on the event. The payload must carry those
//! IDs — translators never read domain state.

use anyhow::{anyhow, Result};
use hive_events::{HiveDomainEvent, Role};
use rustycog::permission::{PrincipalPolicy, PrincipalRef, Subject};

use super::{Translator, TupleDelta};
use crate::fga_client::Tuple;

pub struct HiveTranslator {
    policy: PrincipalPolicy,
}

impl HiveTranslator {
    #[must_use]
    pub const fn new(policy: PrincipalPolicy) -> Self {
        Self { policy }
    }

    fn subject(&self, issuer: Option<&str>, user_id: uuid::Uuid) -> Result<Subject> {
        let unresolved = || anyhow!("EVENT_PRINCIPAL_UNRESOLVED");
        let principal =
            PrincipalRef::new(issuer.ok_or_else(unresolved)?, user_id).map_err(|_| unresolved())?;
        Subject::from_principal(principal, &self.policy).map_err(|_| unresolved())
    }
}

const ORG_RELATIONS: [&str; 4] = ["owner", "admin", "member", "viewer"];

/// Map a Hive `Role.permission` string onto an index into [`ORG_RELATIONS`].
/// Returns `None` for unrecognized permission strings — the translator skips
/// them rather than failing the whole event.
const fn role_to_org_relation_idx(permission: &str) -> Option<usize> {
    if permission.eq_ignore_ascii_case("owner") {
        Some(0)
    } else if permission.eq_ignore_ascii_case("admin") {
        Some(1)
    } else if permission.eq_ignore_ascii_case("write") {
        Some(2)
    } else if permission.eq_ignore_ascii_case("read") {
        Some(3)
    } else {
        None
    }
}

/// Compute the desired [`ORG_RELATIONS`] presence mask for a member's roles.
/// Sub-resource roles (member, `external_link`, etc.) collapse to
/// organization-level relations because the old Casbin models treated them as
/// "unidentified resources". Every member receives at least the read-only
/// `viewer` floor (`index 3`); `member` maps to `write` in `ops/openfga/model.fga`
/// and must never be granted to read-only viewers.
fn role_relation_mask(roles: &[Role]) -> [bool; 4] {
    let mut present = [false, false, false, true];
    for role in roles {
        if let Some(idx) = role_to_org_relation_idx(&role.permission) {
            present[idx] = true;
        }
    }
    present
}

fn role_tuples_for_member(
    organization_id: uuid::Uuid,
    subject: &Subject,
    roles: &[Role],
) -> Result<Vec<Tuple>> {
    let present = role_relation_mask(roles);
    let count = present.iter().filter(|&&flag| flag).count();
    let mut out = Vec::with_capacity(count);
    for (idx, &relation) in ORG_RELATIONS.iter().enumerate() {
        if present[idx] {
            out.push(Tuple::for_subject(
                "organization",
                organization_id,
                relation,
                subject,
            )?);
        }
    }
    Ok(out)
}

/// Delete every known organization relation for one user.
fn delete_all_org_relations(
    mut delta: TupleDelta,
    organization_id: uuid::Uuid,
    subject: &Subject,
) -> Result<TupleDelta> {
    for relation in ORG_RELATIONS {
        delta = delta.delete(Tuple::for_subject(
            "organization",
            organization_id,
            relation,
            subject,
        )?);
    }
    Ok(delta)
}

impl HiveTranslator {
    fn translate_member_roles_updated(
        &self,
        evt: &hive_events::MemberRolesUpdatedEvent,
    ) -> Result<TupleDelta> {
        let subject = self.subject(evt.issuer.as_deref(), evt.user_id)?;
        let present = role_relation_mask(&evt.roles);
        let write_count = present.iter().filter(|&&flag| flag).count();
        let mut d = TupleDelta {
            writes: Vec::with_capacity(write_count),
            deletes: Vec::with_capacity(ORG_RELATIONS.len() - write_count),
        };
        for (idx, &relation) in ORG_RELATIONS.iter().enumerate() {
            let tuple =
                Tuple::for_subject("organization", evt.organization_id, relation, &subject)?;
            if present[idx] {
                d.writes.push(tuple);
            } else {
                d.deletes.push(tuple);
            }
        }
        Ok(d)
    }

    fn translate_org_deleted(
        &self,
        evt: hive_events::OrganizationDeletedEvent,
    ) -> Result<TupleDelta> {
        let owner_issuer = evt.owner_issuer.as_deref();
        let owner_subject = self.subject(owner_issuer, evt.owner_user_id)?;
        let principals = evt
            .member_principals
            .ok_or_else(|| anyhow!("EVENT_PRINCIPAL_UNRESOLVED"))?;
        let mut d = TupleDelta {
            writes: Vec::new(),
            deletes: Vec::with_capacity((principals.len() + 1) * ORG_RELATIONS.len()),
        };
        d = delete_all_org_relations(d, evt.organization_id, &owner_subject)?;
        for member in principals {
            if member.user_id == evt.owner_user_id && owner_issuer == Some(member.issuer.as_str()) {
                continue;
            }
            let subject = self.subject(Some(&member.issuer), member.user_id)?;
            d = delete_all_org_relations(d, evt.organization_id, &subject)?;
        }
        Ok(d)
    }

    fn translate_succession_accepted(
        &self,
        evt: &hive_events::OrganizationSuccessionTransferAcceptedEvent,
    ) -> Result<TupleDelta> {
        let new_subject = self.subject(Some(&evt.new_owner_issuer), evt.new_owner_user_id)?;
        let target_relation = match evt.target_role.as_str() {
            "admin" => "admin",
            "owner" => "owner",
            other => anyhow::bail!("Unsupported organization succession target_role: {other}"),
        };
        let mut d = TupleDelta::default()
            .write(Tuple::for_subject(
                "organization",
                evt.organization_id,
                target_relation,
                &new_subject,
            )?)
            .write(Tuple::for_subject(
                "organization",
                evt.organization_id,
                "viewer",
                &new_subject,
            )?);
        if target_relation == "owner" {
            if let (Some(prev_uid), Some(prev_iss)) = (
                evt.previous_owner_user_id,
                evt.previous_owner_issuer.as_deref(),
            ) {
                let prev_subject = self.subject(Some(prev_iss), prev_uid)?;
                d = d.delete(Tuple::for_subject(
                    "organization",
                    evt.organization_id,
                    "owner",
                    &prev_subject,
                )?);
            }
        }
        Ok(d)
    }
}

impl Translator for HiveTranslator {
    fn name(&self) -> &'static str {
        "hive"
    }

    fn translate(&self, raw_event: &serde_json::Value) -> Result<Option<TupleDelta>> {
        let Ok(event) = serde_json::from_value::<HiveDomainEvent>(raw_event.clone()) else {
            return Ok(None);
        };
        let delta = match event {
            HiveDomainEvent::OrganizationCreated(evt) => {
                TupleDelta::default().write(Tuple::for_subject(
                    "organization",
                    evt.organization_id,
                    "owner",
                    &self.subject(evt.owner_issuer.as_deref(), evt.owner_user_id)?,
                )?)
            }
            HiveDomainEvent::MemberJoined(evt) => {
                let subject = self.subject(evt.issuer.as_deref(), evt.user_id)?;
                let mut d = TupleDelta::default();
                for t in role_tuples_for_member(evt.organization_id, &subject, &evt.roles)? {
                    d = d.write(t);
                }
                d
            }
            HiveDomainEvent::MemberRemoved(evt) => {
                let subject = self.subject(evt.issuer.as_deref(), evt.user_id)?;
                delete_all_org_relations(TupleDelta::default(), evt.organization_id, &subject)?
            }
            HiveDomainEvent::MemberRolesUpdated(evt) => {
                self.translate_member_roles_updated(&evt)?
            }
            HiveDomainEvent::OrganizationDeleted(evt) => self.translate_org_deleted(evt)?,
            HiveDomainEvent::OrganizationSuccessionTransferAccepted(evt) => {
                self.translate_succession_accepted(&evt)?
            }
            HiveDomainEvent::OrganizationUpdated(_)
            | HiveDomainEvent::OrganizationArchived(_)
            | HiveDomainEvent::OrganizationUnarchived(_)
            | HiveDomainEvent::OrganizationSuccessionTransferInvited(_)
            | HiveDomainEvent::OrganizationSuccessionTransferCancelled(_)
            | HiveDomainEvent::OrganizationSuccessionTransferDeclined(_)
            | HiveDomainEvent::MemberInvited(_)
            | HiveDomainEvent::InvitationCreated(_)
            | HiveDomainEvent::InvitationAccepted(_)
            | HiveDomainEvent::InvitationExpired(_)
            | HiveDomainEvent::ExternalLinkCreated(_)
            | HiveDomainEvent::SyncJobStarted(_)
            | HiveDomainEvent::SyncJobCompleted(_) => TupleDelta::default(),
        };
        Ok(Some(delta))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use hive_events::{
        MemberJoinedEvent, MemberRolesUpdatedEvent, OrganizationCreatedEvent,
        OrganizationDeletedEvent, Role,
    };
    use uuid::Uuid;
    const PLATFORM: &str = "https://platform.example/iam";

    fn translator() -> HiveTranslator {
        HiveTranslator::new(PrincipalPolicy::new(PLATFORM, false).unwrap())
    }

    fn to_json<T: serde::Serialize>(value: T) -> serde_json::Value {
        // Wrap into the HiveDomainEvent tagged form by round-tripping.
        serde_json::to_value(value).unwrap()
    }

    #[test]
    fn organization_created_writes_owner_tuple() {
        let org_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut event = OrganizationCreatedEvent::new(
            org_id,
            "ACME".to_string(),
            "acme".to_string(),
            user_id,
            Utc::now(),
        );
        event.owner_issuer = Some(PLATFORM.into());
        let evt = HiveDomainEvent::OrganizationCreated(event);
        let translator = translator();
        let delta = translator.translate(&to_json(evt)).unwrap().unwrap();
        assert_eq!(delta.writes.len(), 1);
        assert_eq!(delta.writes[0].object_type, "organization");
        assert_eq!(delta.writes[0].relation, "owner");
        assert_eq!(delta.writes[0].user_id, user_id.to_string());
    }

    #[test]
    fn member_joined_emits_role_plus_base_viewer_without_granting_write_to_readers() {
        let org_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut admin_evt = MemberJoinedEvent::new(
            org_id,
            "ACME".to_string(),
            user_id,
            vec![Role::new("admin".to_string(), "organization".to_string())],
            Utc::now(),
        );
        admin_evt.issuer = Some(PLATFORM.into());
        let translator = translator();
        let delta = translator
            .translate(&to_json(HiveDomainEvent::MemberJoined(admin_evt)))
            .unwrap()
            .unwrap();
        let relations: Vec<_> = delta.writes.iter().map(|t| t.relation.as_str()).collect();
        assert_eq!(relations, vec!["admin", "viewer"]);

        let mut reader_evt = MemberJoinedEvent::new(
            org_id,
            "ACME".to_string(),
            user_id,
            vec![Role::new("read".to_string(), "organization".to_string())],
            Utc::now(),
        );
        reader_evt.issuer = Some(PLATFORM.into());
        let reader_delta = translator
            .translate(&to_json(HiveDomainEvent::MemberJoined(reader_evt)))
            .unwrap()
            .unwrap();
        let reader_relations: Vec<_> = reader_delta
            .writes
            .iter()
            .map(|t| t.relation.as_str())
            .collect();
        assert_eq!(
            reader_relations,
            vec!["viewer"],
            "read-only members must never receive the write-bearing member relation"
        );
    }

    #[test]
    fn organization_deleted_deletes_owner_and_member_tuples() {
        let org_id = Uuid::new_v4();
        let owner_id = Uuid::new_v4();
        let member_id = Uuid::new_v4();
        let mut event = OrganizationDeletedEvent::new(
            org_id,
            "ACME".to_string(),
            owner_id,
            vec![owner_id, member_id],
            owner_id,
            Utc::now(),
        );
        event.owner_issuer = Some(PLATFORM.into());
        event.member_principals = Some(vec![
            hive_events::MemberPrincipal {
                issuer: PLATFORM.into(),
                user_id: owner_id,
            },
            hive_events::MemberPrincipal {
                issuer: PLATFORM.into(),
                user_id: member_id,
            },
        ]);
        let evt = HiveDomainEvent::OrganizationDeleted(event);
        let delta = translator().translate(&to_json(evt)).unwrap().unwrap();
        assert_eq!(delta.writes, [] as [Tuple; 0]);
        assert_eq!(
            delta.deletes.len(),
            8,
            "owner listed in member_principals must not emit duplicate delete tuples"
        );
        let owner = owner_id.to_string();
        let member = member_id.to_string();
        let deleted_users: Vec<_> = delta.deletes.iter().map(|t| t.user_id.as_str()).collect();
        assert!(deleted_users.contains(&owner.as_str()));
        assert!(deleted_users.contains(&member.as_str()));
        assert!(delta
            .deletes
            .iter()
            .all(|t| t.object_type == "organization"));
    }

    #[test]
    fn member_roles_updated_replaces_role_tuples_and_survives_delta_normalization() {
        let org_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut event = MemberRolesUpdatedEvent::new(
            org_id,
            "ACME".to_string(),
            user_id,
            vec![Role::new("read".to_string(), "organization".to_string())],
            Utc::now(),
        );
        event.issuer = Some(PLATFORM.into());
        let evt = HiveDomainEvent::MemberRolesUpdated(event);
        let delta = translator().translate(&to_json(evt)).unwrap().unwrap();
        let (norm_writes, norm_deletes) =
            crate::fga_client::normalize_tuple_delta(&delta.writes, &delta.deletes);
        let deleted: Vec<_> = norm_deletes.iter().map(|t| t.relation.as_str()).collect();
        let written: Vec<_> = norm_writes.iter().map(|t| t.relation.as_str()).collect();
        assert!(deleted.contains(&"owner"));
        assert!(deleted.contains(&"admin"));
        assert!(deleted.contains(&"member"));
        assert!(!deleted.contains(&"viewer"));
        assert_eq!(written, vec!["viewer"]);

        let mut promote = MemberRolesUpdatedEvent::new(
            org_id,
            "ACME".to_string(),
            user_id,
            vec![Role::new("admin".to_string(), "organization".to_string())],
            Utc::now(),
        );
        promote.issuer = Some(PLATFORM.into());
        let promote_delta = translator()
            .translate(&to_json(HiveDomainEvent::MemberRolesUpdated(promote)))
            .unwrap()
            .unwrap();
        let (p_writes, p_deletes) =
            crate::fga_client::normalize_tuple_delta(&promote_delta.writes, &promote_delta.deletes);
        assert!(p_writes.iter().any(|t| t.relation == "admin"));
        assert!(p_writes.iter().any(|t| t.relation == "viewer"));
        assert!(p_deletes.iter().any(|t| t.relation == "owner"));
        assert!(p_deletes.iter().any(|t| t.relation == "member"));
    }

    #[test]
    fn hive_membership_and_projection_preserve_target_issuer() {
        let org_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut evt = MemberJoinedEvent::new(
            org_id,
            "ACME".to_string(),
            user_id,
            vec![Role::new("write".to_string(), "organization".to_string())],
            Utc::now(),
        );
        let target = "https://unrelated.example/iam";
        evt.issuer = Some(target.into());
        let expected = translator()
            .subject(Some(target), user_id)
            .unwrap()
            .to_string();
        let delta = translator()
            .translate(&to_json(HiveDomainEvent::MemberJoined(evt.clone())))
            .unwrap()
            .unwrap();
        assert!(delta
            .writes
            .iter()
            .all(|t| { format!("{}:{}", t.user_type, t.user_id) == expected }));
        assert_ne!(delta.writes, [] as [Tuple; 0]);
        evt.issuer = Some("https://another.example/iam".into());
        let other = translator()
            .translate(&to_json(HiveDomainEvent::MemberJoined(evt.clone())))
            .unwrap()
            .unwrap();
        assert_ne!(delta.writes[0].user_id, other.writes[0].user_id);
        evt.issuer = None;
        assert_eq!(
            translator()
                .translate(&to_json(HiveDomainEvent::MemberJoined(evt)))
                .unwrap_err()
                .to_string(),
            "EVENT_PRINCIPAL_UNRESOLVED"
        );
    }

    #[test]
    fn organization_deletion_keeps_same_sub_authorities_distinct_and_rejects_legacy() {
        let org = Uuid::new_v4();
        let same_sub = Uuid::new_v4();
        let mut event = OrganizationDeletedEvent::new(
            org,
            "ACME".into(),
            same_sub,
            vec![same_sub],
            same_sub,
            Utc::now(),
        );
        assert_eq!(
            translator()
                .translate(&to_json(HiveDomainEvent::OrganizationDeleted(
                    event.clone()
                )))
                .unwrap_err()
                .to_string(),
            "EVENT_PRINCIPAL_UNRESOLVED"
        );
        event.owner_issuer = Some(PLATFORM.into());
        event.member_principals = Some(vec![
            hive_events::MemberPrincipal {
                issuer: "https://org1.example/iam".into(),
                user_id: same_sub,
            },
            hive_events::MemberPrincipal {
                issuer: "https://org2.example/iam".into(),
                user_id: same_sub,
            },
        ]);
        let delta = translator()
            .translate(&to_json(HiveDomainEvent::OrganizationDeleted(
                event.clone(),
            )))
            .unwrap()
            .unwrap();
        let users: std::collections::HashSet<_> =
            delta.deletes.iter().map(|tuple| &tuple.user_id).collect();
        assert_eq!(users.len(), 3);
        assert_eq!(delta.deletes.len(), 12);
        assert_eq!(delta.writes, [] as [Tuple; 0]);
        event
            .member_principals
            .as_mut()
            .unwrap()
            .push(hive_events::MemberPrincipal {
                issuer: String::new(),
                user_id: Uuid::new_v4(),
            });
        assert_eq!(
            translator()
                .translate(&to_json(HiveDomainEvent::OrganizationDeleted(event)))
                .unwrap_err()
                .to_string(),
            "EVENT_PRINCIPAL_UNRESOLVED"
        );
    }

    #[test]
    fn succession_accepted_projects_owner_admin_and_rejects_unknown_role() {
        let org_id = Uuid::new_v4();
        let prev = Uuid::new_v4();
        let next = Uuid::new_v4();
        let owner_evt = hive_events::OrganizationSuccessionTransferAcceptedEvent::new(
            hive_events::SuccessionTransferAcceptedInput {
                transfer_id: Uuid::new_v4(),
                organization_id: org_id,
                new_owner_user_id: next,
                new_owner_issuer: PLATFORM.into(),
                previous_owner_user_id: Some(prev),
                previous_owner_issuer: Some(PLATFORM.into()),
                target_role: "owner".into(),
                accepted_at: Utc::now(),
            },
        );
        let delta = translator()
            .translate(&to_json(
                HiveDomainEvent::OrganizationSuccessionTransferAccepted(owner_evt),
            ))
            .unwrap()
            .unwrap();
        assert!(delta
            .writes
            .iter()
            .any(|t| t.relation == "owner" && t.user_id == next.to_string()));
        assert!(delta
            .writes
            .iter()
            .any(|t| t.relation == "viewer" && t.user_id == next.to_string()));
        assert!(delta
            .deletes
            .iter()
            .any(|t| t.relation == "owner" && t.user_id == prev.to_string()));

        let admin_evt = hive_events::OrganizationSuccessionTransferAcceptedEvent::new(
            hive_events::SuccessionTransferAcceptedInput {
                transfer_id: Uuid::new_v4(),
                organization_id: org_id,
                new_owner_user_id: next,
                new_owner_issuer: PLATFORM.into(),
                previous_owner_user_id: None,
                previous_owner_issuer: None,
                target_role: "admin".into(),
                accepted_at: Utc::now(),
            },
        );
        let admin_delta = translator()
            .translate(&to_json(
                HiveDomainEvent::OrganizationSuccessionTransferAccepted(admin_evt),
            ))
            .unwrap()
            .unwrap();
        assert!(admin_delta
            .writes
            .iter()
            .any(|t| t.relation == "admin" && t.user_id == next.to_string()));
        assert_eq!(admin_delta.deletes, []);

        let invalid_evt = hive_events::OrganizationSuccessionTransferAcceptedEvent::new(
            hive_events::SuccessionTransferAcceptedInput {
                transfer_id: Uuid::new_v4(),
                organization_id: org_id,
                new_owner_user_id: next,
                new_owner_issuer: PLATFORM.into(),
                previous_owner_user_id: None,
                previous_owner_issuer: None,
                target_role: "superadmin".into(),
                accepted_at: Utc::now(),
            },
        );
        assert!(translator()
            .translate(&to_json(
                HiveDomainEvent::OrganizationSuccessionTransferAccepted(invalid_evt),
            ))
            .is_err());
    }
}

use std::collections::BTreeMap;

use sqlx::{postgres::PgRow, PgConnection, Row};
use work_connect_domain::provisioning::{
    Facts, GroupKey, Input, Key, Mutation, PersonKey, Publication, Reason, ResourceOwner, Scope,
    TargetEvidence, MAX_RECORDS,
};

use super::{counter, read_counter, unavailable};

/// Missing permanent keys only. Stable registry IDs are allocated after the reducer accepts.
#[derive(Default)]
pub(super) struct Keys(BTreeMap<String, (bool, Option<String>)>);

impl Keys {
    // Both holds and immediate publications acquire the same provider-wide fence.
    // A matching owner may continue; a partial batch rolls back with the decision.
    pub(super) async fn reserve(&self, db: &mut PgConnection, scope: Scope) -> Result<(), Reason> {
        let (ids, people): (Vec<_>, Vec<_>) = self
            .0
            .values()
            .filter_map(|(person, id)| id.clone().map(|id| (id, *person)))
            .unzip();
        if ids.is_empty() {
            return Ok(());
        }
        let count = u64::try_from(ids.len()).map_err(unavailable)?;
        let result = sqlx::query(
            "INSERT INTO work_connect_scim_owners AS owner
             (scim_id, organization_id, population_id, source_id, is_person)
             SELECT t.id, $1, $2, $3, t.person FROM unnest($4::text[], $5::boolean[]) AS t(id,person)
             WHERE NOT EXISTS (SELECT 1 FROM work_connect_resources WHERE scim_id = t.id)
             ORDER BY t.id
             ON CONFLICT (scim_id) DO UPDATE SET scim_id = EXCLUDED.scim_id
             WHERE owner.organization_id = EXCLUDED.organization_id
               AND owner.population_id = EXCLUDED.population_id
               AND owner.source_id = EXCLUDED.source_id AND owner.is_person = EXCLUDED.is_person",
        )
        .bind(scope.organization)
        .bind(scope.population)
        .bind(scope.source)
        .bind(ids)
        .bind(people)
        .execute(db)
        .await
        .map_err(unavailable)?;
        if result.rows_affected() != count {
            return Err(Reason::Conflict);
        }
        Ok(())
    }

    fn add(&mut self, key: &Key, person: bool) -> Result<(), Reason> {
        let scim = match key {
            Key::Scim(id) => Some(id.as_str().to_owned()),
            _ => None,
        };
        self.0.insert(
            serde_json::to_string(key).map_err(unavailable)?,
            (person, scim),
        );
        Ok(())
    }

    fn relevant(facts: &Facts, input: &Input) -> Result<Self, Reason> {
        let mut keys = Self::default();
        let scope = facts.head.binding.scope;
        for key in facts.directory.people.keys().filter(|key| key.0 == scope) {
            keys.add(&key.1, true)?;
        }
        for key in facts.directory.groups.keys().filter(|key| key.0 == scope) {
            keys.add(&key.1, false)?;
        }
        match input {
            Input::FinishCut(cut) | Input::ConfirmCut(_, _, cut) => {
                for key in cut.snapshot.people.keys() {
                    keys.add(&key.1, true)?;
                }
                for key in cut.snapshot.groups.keys() {
                    keys.add(&key.1, false)?;
                }
            }
            Input::Delta(delta) | Input::Drain(delta) => {
                for change in &delta.changes {
                    match change {
                        Mutation::Person(key, _)
                        | Mutation::Status(key, _)
                        | Mutation::DeletePerson(key) => {
                            keys.add(&key.1, true)?;
                        }
                        Mutation::Group(key, _) | Mutation::DeleteGroup(key) => {
                            keys.add(&key.1, false)?;
                        }
                        Mutation::Add(edge) | Mutation::Remove(edge) => {
                            keys.add(&edge.0 .1, false)?;
                            keys.add(&edge.1 .1, true)?;
                        }
                        Mutation::Unresolved(_) => {}
                    }
                }
            }
            Input::ApproveRecovery(_, proof) => keys.add(&proof.person.1, true)?,
        }
        Ok(keys)
    }
}

pub(super) async fn read_view(db: &mut PgConnection, facts: &mut Facts) -> Result<(), Reason> {
    let scope = facts.head.binding.scope;
    if facts.head.revision.0 != 0 {
        let directory: String = sqlx::query_scalar(
            "SELECT directory FROM work_connect_directory
             WHERE organization_id = $1 AND population_id = $2 AND revision = $3",
        )
        .bind(scope.organization)
        .bind(scope.population)
        .bind(counter(facts.head.revision.0)?)
        .fetch_one(&mut *db)
        .await
        .map_err(unavailable)?;
        facts.directory = serde_json::from_str(&directory).map_err(unavailable)?;
        let view = &facts.directory;
        if view.people.len() + view.groups.len() + view.edges.len() > MAX_RECORDS {
            return Err(Reason::Unavailable);
        }
    }
    Ok(())
}

pub(super) async fn load(
    db: &mut PgConnection,
    facts: &mut Facts,
    input: &Input,
) -> Result<Keys, Reason> {
    let scope = facts.head.binding.scope;
    read_view(db, facts).await?;
    let mut keys = Keys::relevant(facts, input)?;
    let names: Vec<_> = keys.0.keys().cloned().collect();
    let rows = sqlx::query(
        "SELECT stable_key, is_person, target_reference, association_revision, confirmed, block
         FROM work_connect_resources WHERE organization_id = $1 AND population_id = $2
           AND source_id = $3 AND stable_key = ANY($4) FOR UPDATE",
    )
    .bind(scope.organization)
    .bind(scope.population)
    .bind(scope.source)
    .bind(names)
    .fetch_all(db)
    .await
    .map_err(unavailable)?;
    for row in rows {
        let name: &str = row.try_get("stable_key").map_err(unavailable)?;
        let (person, _) = keys.0.remove(name).ok_or(Reason::Unavailable)?;
        if row.try_get::<bool, _>("is_person").map_err(unavailable)? != person {
            return Err(Reason::Conflict);
        }
        let key: Key = serde_json::from_str(name).map_err(unavailable)?;
        if let Key::Scim(id) = &key {
            let owner = if person {
                ResourceOwner::Person(scope)
            } else {
                ResourceOwner::Group(scope)
            };
            facts.registered.insert(id.clone(), owner);
        }
        if person {
            load_person(facts, PersonKey(scope, key), &row)?;
        }
    }
    // Never reconstruct a missing permanent identity from a published profile.
    for (name, (person, _)) in &keys.0 {
        let key: Key = serde_json::from_str(name).map_err(unavailable)?;
        let exists = if *person {
            facts.directory.people.contains_key(&PersonKey(scope, key))
        } else {
            facts.directory.groups.contains_key(&GroupKey(scope, key))
        };
        if exists {
            return Err(Reason::Unavailable);
        }
    }
    Ok(keys)
}

fn load_person(facts: &mut Facts, key: PersonKey, row: &PgRow) -> Result<(), Reason> {
    let block: Option<&str> = row.try_get("block").map_err(unavailable)?;
    if let Some(payload) = block {
        facts.blocks.insert(
            key.clone(),
            serde_json::from_str(payload).map_err(unavailable)?,
        );
    }
    if let Some(reference) = row.try_get("target_reference").map_err(unavailable)? {
        let target = TargetEvidence {
            reference,
            association_revision: read_counter(row, "association_revision")?,
        };
        if row.try_get("confirmed").map_err(unavailable)? {
            facts.targets.insert(key, target);
        } else {
            facts.prior_targets.insert(key, target);
        }
    }
    Ok(())
}

async fn login_subjects(
    db: &mut PgConnection,
    scope: Scope,
    names: &[String],
    people: &[bool],
) -> Result<Vec<Option<String>>, Reason> {
    let issuer: Option<String> = sqlx::query_scalar(
        "SELECT login_issuer FROM work_connect_enrollments WHERE organization_id=$1",
    )
    .bind(scope.organization)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?
    .flatten();
    let Some(issuer) = issuer else {
        return Ok(vec![None; names.len()]);
    };
    names
        .iter()
        .zip(people)
        .map(|(name, person)| {
            if !person {
                return Ok(None);
            }
            let value = match serde_json::from_str::<Key>(name).map_err(unavailable)? {
                Key::Ldap(id) => id.to_string(),
                Key::Ad(id) => format!("ad_ds:{id}"),
                // A SCIM ID is assigned by this provider. Only an independently
                // verified, operator-approved correlation can select a login.
                Key::Scim(_) => return Ok(None),
            };
            let subject =
                work_connect_domain::provider_subject(scope.organization, &issuer, &value);
            Ok(Some(work_connect_domain::digest(&subject)))
        })
        .collect()
}

async fn register(db: &mut PgConnection, scope: Scope, keys: Keys) -> Result<(), Reason> {
    if keys.0.is_empty() {
        return Ok(());
    }
    let count = u64::try_from(keys.0.len()).map_err(unavailable)?;
    let (names, owners): (Vec<_>, Vec<_>) = keys.0.into_iter().unzip();
    let (people, scim): (Vec<_>, Vec<_>) = owners.into_iter().unzip();
    let subjects = login_subjects(db, scope, &names, &people).await?;
    let result = sqlx::query(
        "INSERT INTO work_connect_resources
         (organization_id, population_id, source_id, stable_key, is_person, scim_id,login_subject)
         SELECT $1,$2,$3,k,p,s,l FROM unnest($4::text[], $5::boolean[], $6::text[], $7::text[]) AS t(k,p,s,l)
         ON CONFLICT DO NOTHING",
    )
    .bind(scope.organization)
    .bind(scope.population)
    .bind(scope.source)
    .bind(names)
    .bind(people)
    .bind(scim)
    .bind(subjects)
    .execute(db)
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != count {
        return Err(Reason::Conflict);
    }
    Ok(())
}

async fn blocks(db: &mut PgConnection, plan: &Publication) -> Result<(), Reason> {
    let scope = plan.next.binding.scope;
    let mut keys = Vec::new();
    let mut payloads = Vec::new();
    for (key, block) in &plan.withdrawals {
        keys.push(serde_json::to_string(&key.1).map_err(unavailable)?);
        payloads.push(Some(serde_json::to_string(block).map_err(unavailable)?));
    }
    if let Some(key) = &plan.lift {
        keys.push(serde_json::to_string(&key.1).map_err(unavailable)?);
        payloads.push(None);
    }
    if keys.is_empty() {
        return Ok(());
    }
    let count = u64::try_from(keys.len()).map_err(unavailable)?;
    let result = sqlx::query(
        "UPDATE work_connect_resources r SET block = t.payload
         FROM unnest($4::text[], $5::text[]) AS t(k, payload)
         WHERE r.organization_id = $1 AND r.population_id = $2 AND r.source_id = $3
           AND r.is_person AND r.stable_key = t.k",
    )
    .bind(scope.organization)
    .bind(scope.population)
    .bind(scope.source)
    .bind(keys)
    .bind(payloads)
    .execute(db)
    .await
    .map_err(unavailable)?;
    if result.rows_affected() != count {
        return Err(Reason::Unavailable);
    }
    Ok(())
}

pub(super) async fn persist(
    db: &mut PgConnection,
    plan: &Publication,
    keys: Keys,
) -> Result<(), Reason> {
    let scope = plan.next.binding.scope;
    keys.reserve(db, scope).await?;
    register(db, scope, keys).await?;
    blocks(db, plan).await?;
    sqlx::query(
        "INSERT INTO work_connect_directory (organization_id, population_id, revision, directory)
         VALUES ($1,$2,$3,$4) ON CONFLICT (organization_id) DO UPDATE
         SET revision = EXCLUDED.revision, directory = EXCLUDED.directory",
    )
    .bind(scope.organization)
    .bind(scope.population)
    .bind(counter(plan.next.revision.0)?)
    .bind(serde_json::to_string(&plan.directory).map_err(unavailable)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    Ok(())
}

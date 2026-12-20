use super::{claims, unavailable, Source};
use sqlx::{PgConnection, Row as _};
use std::collections::BTreeMap;
use uuid::Uuid;
use work_connect_domain::{
    is_digest,
    provisioning::{
        administration::{Action, Group, Person, Reply},
        scim::{Collection, Kind, Record},
        Activity, Attributes, Facts, GroupKey, Key, PersonKey, Reason, Scope, TargetEvidence,
        MAX_RECORDS,
    },
};

struct Row {
    id: Uuid,
    is_person: bool,
    blocked: bool,
    subject: Option<String>,
    target: Option<Uuid>,
    revision: Option<i64>,
    confirmed: bool,
}

fn correlation(source: &Source, proof: Option<&str>) -> Option<String> {
    let subject = proof?;
    source
        .login
        .as_ref()?
        .correlations
        .iter()
        .find(|item| item.subject_digest == subject)
        .map(|item| item.key.to_string())
}

fn label(facts: &Facts, group: &GroupKey, attributes: &Attributes) -> Result<String, Reason> {
    if let Key::Scim(id) = &group.1 {
        let id = Uuid::parse_str(id.as_str()).map_err(unavailable)?;
        let collection = Collection::new(&facts.directory, group.0);
        let Record::Group { display, .. } = collection.get(Kind::Group, id).map_err(unavailable)?
        else {
            return Err(Reason::Unavailable);
        };
        Ok(display)
    } else {
        String::from_utf8(attributes.as_bytes().to_vec()).map_err(unavailable)
    }
}

async fn registry(
    db: &mut PgConnection,
    facts: &Facts,
    source: &Source,
    action: &Action,
) -> Result<BTreeMap<Key, Row>, Reason> {
    let scope = facts.head.binding.scope;
    let (proof, prior, reference) = match action {
        Action::Access {
            subject_digest,
            prior,
            target,
        } => (
            subject_digest.as_deref(),
            *prior,
            target.map(|t| t.reference),
        ),
        _ => (None, None, None),
    };
    if proof.is_some_and(|p| !is_digest(p)) {
        return Err(Reason::Denied);
    }
    let groups = facts
        .directory
        .groups
        .keys()
        .map(|g| serde_json::to_string(&g.1))
        .collect::<Result<Vec<_>, _>>()
        .map_err(unavailable)?;
    // Historical records remain addressable even when a sequence of replacements
    // has accumulated more tombstones than the live population limit.
    let rows = sqlx::query(
        "SELECT stable_key, resource_id, is_person, block IS NOT NULL AS blocked,
                login_subject,target_reference,association_revision,confirmed
         FROM work_connect_resources WHERE organization_id=$1 AND population_id=$2 AND source_id=$3
         AND ((NOT is_person AND stable_key=ANY($4)) OR
             (is_person AND (login_subject=$5 OR resource_id=$6 OR scim_id=$7 OR target_reference=$8)))
         LIMIT $9",
    )
    .bind(scope.organization)
    .bind(scope.population)
    .bind(scope.source)
    .bind(groups).bind(proof).bind(prior).bind(correlation(source, proof)).bind(reference)
    .bind(i64::try_from(MAX_RECORDS + 2).map_err(unavailable)?)
    .fetch_all(db)
    .await
    .map_err(unavailable)?;
    if rows.len() > MAX_RECORDS + 1 {
        return Err(Reason::Unavailable);
    }
    let mut keys = BTreeMap::new();
    for row in rows {
        let text: &str = row.try_get("stable_key").map_err(unavailable)?;
        let key = serde_json::from_str(text).map_err(unavailable)?;
        let row = Row {
            id: row.try_get("resource_id").map_err(unavailable)?,
            is_person: row.try_get("is_person").map_err(unavailable)?,
            blocked: row.try_get("blocked").map_err(unavailable)?,
            subject: row.try_get("login_subject").map_err(unavailable)?,
            target: row.try_get("target_reference").map_err(unavailable)?,
            revision: row.try_get("association_revision").map_err(unavailable)?,
            confirmed: row.try_get("confirmed").map_err(unavailable)?,
        };
        if keys.insert(key, row).is_some() {
            return Err(Reason::Unavailable);
        }
    }
    Ok(keys)
}

async fn person(
    db: &mut PgConnection,
    source: &Source,
    facts: &Facts,
    keys: &BTreeMap<Key, Row>,
    proof: Option<&str>,
    prior: Option<Uuid>,
    target: Option<TargetEvidence>,
) -> Result<Option<Person>, Reason> {
    let binding = source.binding;
    let scim = correlation(source, proof);
    let mut selected = None;
    for (key, row) in keys.iter().filter(|(_, row)| row.is_person) {
        let matched = match key {
            Key::Scim(id) => scim.as_deref() == Some(id.as_str()),
            _ => proof.is_some() && row.subject.as_deref() == proof,
        };
        if !matched && prior != Some(row.id) {
            return Err(Reason::Denied);
        }
        if selected.is_some() || prior.is_some_and(|id| id != row.id) {
            return Err(Reason::Denied);
        }
        let id = PersonKey(binding.scope, key.clone());
        let active = facts.directory.people.get(&id).is_some_and(
            |person| matches!(person.activity, Activity::Active(value) if value.binding == binding),
        );
        if !facts.directory.people.contains_key(&id) && !row.blocked {
            return Err(Reason::Denied);
        }
        let mut groups = Vec::new();
        if matched && active && !row.blocked {
            for edge in facts.directory.edges.iter().filter(|edge| edge.1 == id) {
                if edge.0 .0 != binding.scope || !facts.directory.groups.contains_key(&edge.0) {
                    return Err(Reason::Unavailable);
                }
                groups.push(keys.get(&edge.0 .1).ok_or(Reason::Unavailable)?.id);
            }
        }
        if let Some(target) = target {
            record_target(db, binding.scope, row, target, matched, proof).await?;
        } else if matched {
            return Err(Reason::Denied);
        }
        selected = Some(Person {
            id: row.id,
            matched,
            active,
            blocked: row.blocked,
            groups,
        });
    }
    if prior.is_some() && selected.is_none() {
        return Err(Reason::Unavailable);
    }
    Ok(selected)
}

async fn record_target(
    db: &mut PgConnection,
    scope: Scope,
    row: &Row,
    target: TargetEvidence,
    matched: bool,
    proof: Option<&str>,
) -> Result<(), Reason> {
    if target.reference.is_nil() || target.association_revision == 0 {
        return Err(Reason::Denied);
    }
    let revision = claims::counter(target.association_revision)?;
    if row.target.is_some_and(|id| id != target.reference)
        || row.revision.is_some_and(|old| old > revision)
        || (matched && row.subject.is_some() && row.subject.as_deref() != proof)
    {
        return Err(Reason::Denied);
    }
    if row.revision == Some(revision) && row.confirmed == matched {
        return Ok(());
    }
    let result: Option<bool> = sqlx::query_scalar(
        "UPDATE work_connect_resources SET target_reference=$5,association_revision=$6,confirmed=$7,
           login_subject=COALESCE(login_subject,$8)
         WHERE organization_id=$1 AND population_id=$2 AND source_id=$3 AND resource_id=$4 AND is_person
           AND ((target_reference IS NULL AND $7)
             OR (target_reference=$5 AND association_revision<=$6))
         RETURNING confirmed",
    )
    .bind(scope.organization).bind(scope.population).bind(scope.source).bind(row.id)
    .bind(target.reference).bind(revision).bind(matched)
    .bind(proof.filter(|_| matched))
    .fetch_optional(db).await.map_err(unavailable)?;
    if result != Some(matched) {
        return Err(Reason::Denied);
    }
    Ok(())
}

pub(super) async fn populate(
    db: &mut PgConnection,
    source: &Source,
    action: &Action,
    facts: &Facts,
    reply: &mut Reply,
) -> Result<(), Reason> {
    let keys = registry(db, facts, source, action).await?;
    if let Action::Access {
        subject_digest,
        prior,
        target,
    } = action
    {
        reply.person = person(
            db,
            source,
            facts,
            &keys,
            subject_digest.as_deref(),
            *prior,
            *target,
        )
        .await?;
        return Ok(());
    }
    if reply.revision > 0 {
        let report: String = sqlx::query_scalar(
            "SELECT report FROM work_connect_publication_intents
            WHERE organization_id=$1 AND population_id=$2 AND revision=$3",
        )
        .bind(source.binding.scope.organization)
        .bind(source.binding.scope.population)
        .bind(claims::counter(reply.revision)?)
        .fetch_one(db)
        .await
        .map_err(unavailable)?;
        reply.report = Some(serde_json::from_str(&report).map_err(unavailable)?);
    }
    for (key, profile) in &facts.directory.groups {
        if key.0 != source.binding.scope {
            return Err(Reason::Unavailable);
        }
        let row = keys.get(&key.1).ok_or(Reason::Unavailable)?;
        reply.groups.push(Group {
            id: row.id,
            label: label(facts, key, profile)?,
        });
    }
    Ok(())
}

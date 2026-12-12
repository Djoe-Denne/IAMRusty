use sqlx::PgConnection;
use work_connect_domain::provisioning::{
    Coverage, Cut, Facts, Issue, Reason, Snapshot, Stage, MAX_RECORDS,
};

use super::{counter, unavailable};

fn check(cut: &Cut) -> Result<(), Reason> {
    let data = &cut.snapshot;
    if data.people.len() + data.groups.len() + data.edges.len() > MAX_RECORDS {
        return Err(Reason::Unavailable);
    }
    let scope = cut.envelope.binding.scope;
    if data.people.keys().any(|key| key.0 != scope)
        || data.groups.keys().any(|key| key.0 != scope)
        || data
            .edges
            .iter()
            .any(|edge| edge.0 .0 != scope || edge.1 .0 != scope)
    {
        return Err(Reason::Conflict);
    }
    Ok(())
}

fn extends(next: &Snapshot, prior: &Snapshot) -> bool {
    prior
        .people
        .iter()
        .all(|(k, v)| next.people.get(k) == Some(v))
        && prior
            .groups
            .iter()
            .all(|(k, v)| next.groups.get(k) == Some(v))
        && prior.edges.is_subset(&next.edges)
}

async fn evidence(
    db: &mut PgConnection,
    cut: &Cut,
    prefer_complete: bool,
) -> Result<Option<(Stage, Snapshot)>, Reason> {
    check(cut)?;
    let binding = cut.envelope.binding;
    let stored: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT proof, snapshot, complete FROM work_connect_stages
         WHERE organization_id = $1 AND population_id = $2 AND epoch = $3 AND run = $4
         ORDER BY (complete = $5) DESC LIMIT 1",
    )
    .bind(binding.scope.organization)
    .bind(binding.scope.population)
    .bind(counter(binding.epoch.0)?)
    .bind(cut.run)
    .bind(prefer_complete)
    .fetch_optional(db)
    .await
    .map_err(unavailable)?;
    let Some((proof, snapshot, complete)) = stored else {
        return Ok(None);
    };
    let stage: Stage = serde_json::from_str(&proof).map_err(unavailable)?;
    if complete != (stage.coverage == Coverage::Complete) {
        return Err(Reason::Unavailable);
    }
    if stage.binding != binding
        || stage.run != cut.run
        || stage.base != cut.base
        || stage.position != cut.envelope.position
    {
        return Err(Reason::Conflict);
    }
    Ok(Some((
        stage,
        serde_json::from_str(&snapshot).map_err(unavailable)?,
    )))
}

pub(super) async fn retain(
    db: &mut PgConnection,
    facts: &Facts,
    cut: &Cut,
    coverage: Coverage,
) -> Result<(), Reason> {
    let complete = coverage == Coverage::Complete;
    if let Some((prior, snapshot)) = evidence(db, cut, complete).await? {
        if prior.coverage == coverage && snapshot == cut.snapshot {
            return Ok(());
        }
        // A cumulative completion may add records, never rewrite the saved partial evidence.
        if prior.coverage == Coverage::Complete || !complete || !extends(&cut.snapshot, &snapshot) {
            return Err(Reason::Conflict);
        }
    }
    if cut.base != facts.head.cursor {
        return Err(Reason::Stale);
    }
    if cut.envelope.position <= cut.base {
        return Err(Reason::Incomplete(Issue::Proof));
    }
    let proof = Stage {
        binding: facts.head.binding,
        run: cut.run,
        base: cut.base,
        position: cut.envelope.position,
        coverage,
    };
    sqlx::query(
        "INSERT INTO work_connect_stages
         (organization_id, population_id, epoch, run, complete, proof, snapshot)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(proof.binding.scope.organization)
    .bind(proof.binding.scope.population)
    .bind(counter(proof.binding.epoch.0)?)
    .bind(cut.run)
    .bind(complete)
    .bind(serde_json::to_string(&proof).map_err(unavailable)?)
    .bind(serde_json::to_string(&cut.snapshot).map_err(unavailable)?)
    .execute(db)
    .await
    .map_err(unavailable)?;
    Ok(())
}

pub(super) async fn verified(db: &mut PgConnection, cut: &Cut) -> Result<Option<Stage>, Reason> {
    let Some((stage, snapshot)) = evidence(db, cut, true).await? else {
        // The reducer must still classify occupied operations and positions before missing proof.
        return Ok(None);
    };
    if snapshot != cut.snapshot {
        return Err(Reason::Conflict);
    }
    Ok(Some(stage))
}

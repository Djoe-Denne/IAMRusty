//! Login attempts share only a bounded one-winner fence, never a proof key or identity.
use super::{
    hash, random_reference, statement, unavailable, valid_reference, BrowserChallenge,
    BrowserOperation as Operation, BrowserSessionError as Error, PostgresBrowserSessionStore,
    StateRow,
};
use chrono::{DateTime, Duration, Utc};
use iam_domain::port::browser_session::BrowserLoginBootstrap;
use sea_orm::{ConnectionTrait, DatabaseTransaction, FromQueryResult};

#[derive(FromQueryResult)]
struct Generation {
    generation_hash: String,
    expires_at: DateTime<Utc>,
    guided_existing: bool,
    claimed: bool,
}

impl PostgresBrowserSessionStore {
    pub(super) async fn issue_login_challenge(
        &self,
        input: BrowserLoginBootstrap<'_>,
    ) -> Result<BrowserChallenge, Error> {
        if !matches!(
            input.operation,
            Operation::Password | Operation::GithubStart | Operation::EnterpriseStart
        ) || input
            .generation
            .is_some_and(|value| !valid_reference(value))
            || input.pending.is_some_and(|value| !valid_reference(value))
        {
            return Err(Error::InvalidRequest);
        }
        self.cleanup().await?;
        let tx = self.transaction().await?;
        self.admission_limit(&tx).await?;
        let inherited = self.guided_session(&tx, input.session).await?;
        let enterprise = input.operation == Operation::EnterpriseStart;
        // Lock existing state before the generation, in the same order as issuance.
        let mut sibling = if enterprise {
            self.ordinary_sibling(&tx, input.pending).await?
        } else {
            None
        };
        let (mut row, reference) = if enterprise {
            let (row, reference) = self.create_flow(&tx, Some(input.public_jwk)).await?;
            (row, Some(reference))
        } else {
            self.start_flow(&tx, input.pending, Some(input.public_jwk), input.operation)
                .await?
        };
        let guided = input.guided_existing
            || inherited
            || row.guided_existing
            || sibling
                .as_ref()
                .is_some_and(|pending| pending.guided_existing);
        let new_generation = if row.login_generation.is_some() {
            // Same-key ordinary retry: never move the flow or extend its deadline.
            self.lock_login_generation(&tx, &row).await?;
            row = self.restrict_flow(&tx, row, guided).await?;
            None
        } else {
            let (generation, issued) = self.login_generation(&tx, input.generation, guided).await?;
            if let Some(previous) = &mut sibling {
                match &previous.login_generation {
                    Some(digest) if digest != &generation.generation_hash => {
                        return Err(Error::FlowUnavailable)
                    }
                    Some(_) => {}
                    None => bind(&tx, previous, &generation, false).await?,
                }
            }
            bind(&tx, &mut row, &generation, enterprise).await?;
            issued
        };
        self.check_state(&row, input.operation)?;
        let mut challenge = self
            .insert_challenge(&tx, &row, input.operation, reference)
            .await?;
        challenge.new_generation = new_generation;
        tx.commit().await.map_err(unavailable)?;
        Ok(challenge)
    }

    // Include an ordinary login already pending when enterprise becomes enabled.
    // Never adopt a session, a Signup or a work flow via this cookie.
    async fn ordinary_sibling(
        &self,
        tx: &DatabaseTransaction,
        pending: Option<&str>,
    ) -> Result<Option<StateRow>, Error> {
        let Some(reference) = pending else {
            return Ok(None);
        };
        StateRow::find_by_statement(statement(
            "SELECT s.* FROM iam_browser_states s WHERE s.reference_hash=$1 AND s.issuer=$2
             AND NOT s.work_bound AND NOT s.enterprise_login AND NOT s.terminated
             AND s.expires_at>clock_timestamp() AND s.idle_expires_at>clock_timestamp()
             AND (s.login_generation IS NULL OR EXISTS (
                 SELECT 1 FROM iam_browser_login_generations g
                 WHERE g.generation_hash=s.login_generation AND NOT g.claimed
                   AND g.expires_at>clock_timestamp()))
             AND (s.kind IN ('factor','provider_pending','provider_ready','provider_failed','provider_factor')
                  OR (s.kind='pending' AND (s.login_generation IS NOT NULL OR EXISTS (
                      SELECT 1 FROM iam_browser_challenges c WHERE c.reference_hash=s.reference_hash
                      AND c.operation IN ('password','github_start')))))
             FOR UPDATE OF s",
            vec![hash(reference).into(), self.issuer.clone().into()],
        ))
        .one(tx)
        .await
        .map_err(unavailable)
    }

    async fn login_generation(
        &self,
        tx: &DatabaseTransaction,
        cookie: Option<&str>,
        guided: bool,
    ) -> Result<(Generation, Option<String>), Error> {
        if let Some(cookie) = cookie {
            let current = Generation::find_by_statement(statement(
                "UPDATE iam_browser_login_generations SET guided_existing=guided_existing OR $3
                 WHERE generation_hash=$1 AND issuer=$2 AND expires_at>clock_timestamp()
                 RETURNING generation_hash,expires_at,guided_existing,claimed",
                vec![
                    hash(cookie).into(),
                    self.issuer.clone().into(),
                    guided.into(),
                ],
            ))
            .one(tx)
            .await
            .map_err(unavailable)?;
            if let Some(current) = current {
                if current.claimed {
                    return Err(Error::FlowUnavailable);
                }
                return Ok((current, None));
            }
        }
        // A missing/expired row gets a fresh secret. Never recreate the cookie's
        // old digest, nor reset its clock when a sibling tab opens.
        let fresh = random_reference()?;
        let generation = Generation {
            generation_hash: hash(&fresh),
            expires_at: Utc::now() + Duration::minutes(10),
            guided_existing: guided,
            claimed: false,
        };
        tx.execute_raw(statement(
            "INSERT INTO iam_browser_login_generations
                (generation_hash,issuer,guided_existing,expires_at) VALUES ($1,$2,$3,$4)",
            vec![
                generation.generation_hash.clone().into(),
                self.issuer.clone().into(),
                guided.into(),
                generation.expires_at.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
        Ok((generation, Some(fresh)))
    }

    // Called after the work policy locks, never across provider I/O. A loser
    // must not proceed to consume a TOTP step or mutate a recovery enrollment.
    pub(super) async fn lock_login_generation(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
    ) -> Result<(), Error> {
        let digest = row
            .login_generation
            .as_deref()
            .ok_or(Error::FlowUnavailable)?;
        tx.query_one_raw(statement(
            "SELECT 1 FROM iam_browser_login_generations
             WHERE generation_hash=$1 AND issuer=$2 AND NOT claimed
               AND expires_at>clock_timestamp() FOR UPDATE",
            vec![digest.into(), self.issuer.clone().into()],
        ))
        .await
        .map_err(unavailable)?
        .ok_or(Error::FlowUnavailable)?;
        Ok(())
    }

    pub(super) async fn claim_login_generation(
        &self,
        tx: &DatabaseTransaction,
        row: &StateRow,
    ) -> Result<(), Error> {
        let digest = row
            .login_generation
            .as_deref()
            .ok_or(Error::FlowUnavailable)?;
        let claimed = tx
            .execute_raw(statement(
                "UPDATE iam_browser_login_generations SET claimed=TRUE
                 WHERE generation_hash=$1 AND issuer=$2 AND NOT claimed
                   AND expires_at>clock_timestamp()",
                vec![digest.into(), self.issuer.clone().into()],
            ))
            .await
            .map_err(unavailable)?;
        if claimed.rows_affected() != 1 {
            return Err(Error::FlowUnavailable);
        }
        Ok(())
    }
}

async fn bind(
    tx: &DatabaseTransaction,
    row: &mut StateRow,
    generation: &Generation,
    enterprise: bool,
) -> Result<(), Error> {
    let restricted = generation.guided_existing || row.guided_existing;
    let bound = tx
        .execute_raw(statement(
            "UPDATE iam_browser_states SET login_generation=$2, guided_existing=$3,
                 enterprise_login=$5, expires_at=LEAST(expires_at,$6),
                 idle_expires_at=LEAST(idle_expires_at,$6)
             WHERE reference_hash=$1 AND login_generation IS NULL AND NOT EXISTS (
                 SELECT 1 FROM iam_browser_states WHERE login_generation=$2 AND public_jwk=$4)",
            vec![
                row.reference_hash.clone().into(),
                generation.generation_hash.clone().into(),
                restricted.into(),
                row.public_jwk.clone().into(),
                enterprise.into(),
                generation.expires_at.into(),
            ],
        ))
        .await
        .map_err(unavailable)?;
    if bound.rows_affected() != 1 {
        return Err(Error::FlowUnavailable);
    }
    row.login_generation = Some(generation.generation_hash.clone());
    row.enterprise_login = enterprise;
    row.guided_existing = restricted;
    row.expires_at = row.expires_at.min(generation.expires_at);
    row.idle_expires_at = row.idle_expires_at.min(generation.expires_at);
    Ok(())
}

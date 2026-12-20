use super::{sealed, Lab};
use anyhow::{anyhow, ensure, Context, Result};
use std::sync::Arc;
use uuid::Uuid;
use work_connect_configuration::LoginBinding;
use work_connect_domain::{
    digest,
    provisioning::{
        administration::{Action, DirectoryOperations, Intent, Proposal, Reply, Request, Reviewer},
        Binding, ConfigRevision, Epoch, Key, Position, Scope, Snapshot, SourceKind,
    },
};
use work_connect_infra::{
    repository::{administration::DirectoryWriter, Store},
    RegistrationSecrets,
};

const ISSUER: &str = "https://work.example/work-connect/archive";

#[tokio::test]
#[serial_test::serial]
async fn managed_pulls_review_only_the_sealed_empty_generation_and_keep_prior_blocks() -> Result<()>
{
    let mut lab = Lab::new();
    let result = Box::pin(exercise(&mut lab)).await;
    lab.close().await?;
    result
}

fn binding() -> Binding {
    Binding {
        scope: Scope {
            organization: Uuid::new_v4(),
            population: Uuid::new_v4(),
            source: Uuid::new_v4(),
        },
        kind: SourceKind::Ldap,
        epoch: Epoch(1),
        config: ConfigRevision(1),
        fingerprint: [23; 32],
        enabled: true,
    }
}

struct Deployment {
    store: Arc<Store>,
    binding: Binding,
    connection: Uuid,
    actor: Uuid,
}

impl Deployment {
    fn reviewer(&self) -> Reviewer {
        Reviewer {
            issuer: "https://platform.example/iam".into(),
            subject: self.actor,
            person: None,
        }
    }

    async fn execute(&self, writer: &DirectoryWriter, action: Action) -> Result<Reply> {
        let scope = self.binding.scope;
        writer
            .execute(Request {
                organization: scope.organization,
                profile: scope.source,
                population: scope.population,
                action,
            })
            .await
            .map_err(|reason| anyhow!("managed operation: {reason:?}"))
    }

    async fn open(
        &self,
        peer: &sealed::Peer,
        directory: &std::path::Path,
        position: u64,
        view: &work_connect_domain::provisioning::Snapshot,
    ) -> Result<DirectoryWriter> {
        let login = LoginBinding {
            connection: self.connection,
            issuer: ISSUER.into(),
            correlations: vec![],
        };
        let export = peer
            .registration(directory, self.binding, Position(position), view, login)
            .await?;
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            DirectoryWriter::new(
                store,
                vec![],
                vec![export],
                &mut RegistrationSecrets::new().map_err(|_| anyhow!("registration secrets"))?,
            )
            .map_err(|reason| anyhow!("register export: {reason:?}"))
        })
        .await?
    }
}

async fn exercise(lab: &mut Lab) -> Result<()> {
    let store = Arc::new(Store::connect(&lab.writer().await?).await?);
    let deployment = Deployment {
        store,
        binding: binding(),
        connection: Uuid::new_v4(),
        actor: Uuid::new_v4(),
    };
    let first = sealed::start(lab).await?;
    let view = first.expected(deployment.binding).await?;
    let key = view
        .people
        .iter()
        .find(|(_, value)| value.active == Some(true))
        .map(|(key, _)| &key.1)
        .context("active directory entry")?;
    let Key::Ldap(id) = key else {
        return Err(anyhow!("expected LDAP entry"));
    };
    let org = deployment.binding.scope.organization;
    let proof = digest(&digest(&format!("{org}:{}:{id}", digest(ISSUER))));
    let files = tempfile::tempdir()?;
    let writer = deployment.open(&first, files.path(), 1, &view).await?;
    let action = Action::Enroll {
        intent: Intent {
            enrollment_id: Uuid::new_v4(),
            intent_fingerprint: [9; 32],
        },
        issuer: deployment.reviewer().issuer,
        subject: deployment.actor,
    };
    let receipt = deployment.execute(&writer, action).await?;
    ensure!(receipt.enrollment.is_some() && receipt.revision == 0);
    let published = deployment.execute(&writer, Action::Pull).await?;
    ensure!(
        published.state == "complete" && published.groups.len() == 1 && published.revision == 1
    );
    let target = Some(work_connect_domain::provisioning::TargetEvidence {
        reference: Uuid::new_v4(),
        association_revision: 1,
    });
    let access = Action::Access {
        subject_digest: Some(proof),
        prior: None,
        target,
    };
    let person = deployment
        .execute(&writer, access)
        .await?
        .person
        .context("verified match")?;
    ensure!(person.matched && person.active && !person.blocked);
    let empty = sealed::start_empty(lab).await?;
    empty.verify_empty().await?;
    let writer = deployment
        .open(&empty, files.path(), 2, &Snapshot::default())
        .await?;
    let review = deployment.execute(&writer, Action::Pull).await?;
    ensure!(review.state == "review" && review.revision == 1 && review.cursor == 1);
    let prior = || Action::Access {
        subject_digest: None,
        prior: Some(person.id),
        target,
    };
    ensure!(deployment
        .execute(&writer, prior())
        .await?
        .person
        .is_some_and(|p| !p.blocked && !p.matched));
    let preview = deployment
        .execute(
            &writer,
            Action::Review {
                reviewer: deployment.reviewer(),
                proposal: Proposal::Empty,
            },
        )
        .await?
        .preview
        .context("empty review")?;
    ensure!(preview.affected == u64::try_from(view.people.len())? && preview.revision == 1);
    let permit = Uuid::new_v4();
    let approve = || Action::Approve {
        reviewer: deployment.reviewer(),
        review_id: preview.id,
        permit,
    };
    for _ in 0..2 {
        let reply = deployment.execute(&writer, approve()).await?;
        ensure!(reply.applied == Some(2) && reply.permit == Some(permit));
    }
    let after = deployment.execute(&writer, Action::Report).await?;
    ensure!(after.state == "complete" && after.cursor == 2 && after.revision == 2);
    ensure!(deployment
        .execute(&writer, prior())
        .await?
        .person
        .is_some_and(|p| p.blocked && !p.active));
    Ok(())
}

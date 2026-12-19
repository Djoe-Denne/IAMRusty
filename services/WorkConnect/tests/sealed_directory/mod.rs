use super::fixtures::{openldap::sealed, Lab};
use anyhow::{anyhow, ensure, Result};
use uuid::Uuid;
use work_connect_domain::provisioning::{
    export_fingerprint, Binding, ConfigRevision, DirectoryRevision, Epoch, Head, Issue, Position,
    Scope, SourceKind,
};
use work_connect_infra::SealedExport;

#[tokio::test]
#[serial_test::serial]
async fn sealed_export_matches_independent_manifest_and_rejects_acl_hidden_person() -> Result<()> {
    let mut lab = Lab::new();
    let result = verify_export(&mut lab).await;
    lab.close().await?;
    result
}

async fn verify_export(lab: &mut Lab) -> Result<()> {
    let peer = sealed::start(lab).await?;
    let head = head();
    let expected = peer.expected(head.binding).await?;
    let manifest = SealedExport {
        binding: head.binding,
        export_id: peer.export_id,
        position: Position(1),
        projection: export_fingerprint(head.binding, Position(1), &expected),
    };
    let reader = peer.reader(head.binding, false)?;
    let cut = reader
        .read(head, &manifest)
        .await
        .map_err(|issue| anyhow!("full sealed export rejected: {issue:?}"))?;
    ensure!(cut.snapshot == expected);
    ensure!(cut.envelope.binding == head.binding && cut.envelope.position == manifest.position);
    ensure!(cut.run == manifest.export_id && cut.base == head.cursor);
    let incorrect_marker = SealedExport {
        export_id: Uuid::new_v4(),
        ..manifest
    };
    ensure!(reader.read(head, &incorrect_marker).await == Err(Issue::Proof));

    // Both binds can perform successful searches, but the restricted bind cannot
    // attest the full cut, even though no membership refers to the hidden person.
    peer.verify_restricted_search().await?;
    let restricted = peer.reader(head.binding, true)?;
    ensure!(restricted.read(head, &manifest).await == Err(Issue::Visibility));
    Ok(())
}

fn head() -> Head {
    Head {
        binding: Binding {
            scope: Scope {
                organization: Uuid::new_v4(),
                population: Uuid::new_v4(),
                source: Uuid::new_v4(),
            },
            fingerprint: [2; 32],
            kind: SourceKind::Ldap,
            epoch: Epoch(1),
            config: ConfigRevision(1),
            enabled: true,
        },
        cursor: Position(0),
        revision: DirectoryRevision(0),
        needs_cut: false,
    }
}

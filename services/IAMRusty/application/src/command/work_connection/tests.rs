use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use iam_configuration::{
    AppConfig, IdpConnectorConfig, WorkConnectionConfig, WorkConnectionVersion, WorkProtocol,
};
use iam_domain::{
    entity::work_connection::{
        view::{ConnectionDetail, ConnectionSummary},
        Administration, ApprovedSlot, Audit, Change, Operation, Receipt, Registration,
        WriterSnapshot,
    },
    port::repository::work_connection::{Mutation, WorkConnectionRepository, WriteError},
};
use rustycog::{
    command::{CommandError, GenericCommandService},
    permission::PrincipalRef,
};
use uuid::Uuid;

use super::{
    apply_work_connection, get_work_connection, list_work_connections, work_connection_receipt,
    WorkConnectionChange,
};
use crate::{
    command::CommandRegistryFactory,
    usecase::work_connection::{
        WorkConnectionCatalogue, WorkConnectionFact, WorkConnectionTarget,
        WorkConnectionUseCaseImpl,
    },
};

const ORIGIN: &str = "https://platform.example";

fn config() -> AppConfig {
    let mut config = AppConfig::default();
    config.jwt.public_base_url = ORIGIN.into();
    config.idp.connectors.push(IdpConnectorConfig {
        id: "research".into(),
        base_url: "https://connect.example/oauth-connect/research".into(),
        hmac_secret: "test-only-fixture".into(),
        pkce_supported: true,
        redirect_uris: ["callback", "signup-callback", "test-callback"]
            .map(|path| format!("{ORIGIN}/iam/api/auth/research/{path}"))
            .into(),
    });
    config.work_connections.push(WorkConnectionConfig {
        organization_id: Uuid::new_v4(),
        registration_id: Uuid::new_v4(),
        authority_id: Uuid::new_v4(),
        connection_id: Uuid::new_v4(),
        slug: "research".into(),
        protocol: WorkProtocol::Oidc,
        issuer: "https://issuer.example/research".into(),
        namespace: "directory-a".into(),
        client_id: "iam-research".into(),
        default_version: 7,
        versions: vec![WorkConnectionVersion {
            version: 7,
            approved_fingerprint: [7; 32],
            deployed_fingerprint: [7; 32],
        }],
    });
    config
}

#[test]
fn directory_profiles_share_the_callback_contract_but_never_the_authority() {
    let mut profile = config();
    let target = target(&profile);
    let registration = |profile: &AppConfig| {
        let catalogue = WorkConnectionCatalogue::from_config(profile).unwrap();
        let (slot, provider) = catalogue
            .browser_slot(target.organization_id, target.connection_id)
            .unwrap();
        assert!(catalogue.work_provider(provider));
        assert!(catalogue.signup_provider(provider));
        slot.registration
    };
    profile.work_connections[0].protocol = WorkProtocol::Ldap;
    let ldap = registration(&profile);
    profile.work_connections[0].protocol = WorkProtocol::ActiveDirectory;
    let ad = registration(&profile);
    assert_ne!(ldap.authority_fingerprint, ad.authority_fingerprint);
    profile.idp.connectors[0].redirect_uris.remove(1);
    let catalogue = WorkConnectionCatalogue::from_config(&profile).unwrap();
    let (slot, provider) = catalogue
        .browser_slot(target.organization_id, target.connection_id)
        .unwrap();
    assert!(!catalogue.signup_provider(provider));
    assert_eq!(
        slot.registration.authority_fingerprint,
        ad.authority_fingerprint
    );
}

#[test]
fn enterprise_browser_selection_is_scoped_and_protocol_bound() {
    let mut profile = config();
    let target = target(&profile);
    let mut fingerprints = std::collections::HashSet::new();
    for protocol in [
        WorkProtocol::Oidc,
        WorkProtocol::Saml,
        WorkProtocol::Ldap,
        WorkProtocol::ActiveDirectory,
    ] {
        profile.work_connections[0].protocol = protocol;
        let catalogue = WorkConnectionCatalogue::from_config(&profile).unwrap();
        let (slot, provider) = catalogue
            .browser_slot(target.organization_id, target.connection_id)
            .expect("approved work registration");
        assert!(fingerprints.insert(slot.registration.authority_fingerprint));
        assert!(catalogue.work_provider(provider));
        assert!(catalogue.signup_provider(provider));
        assert!(catalogue
            .browser_slot(Uuid::new_v4(), target.connection_id)
            .is_err());
        assert!(catalogue
            .browser_slot(target.organization_id, Uuid::new_v4())
            .is_err());
    }
}

#[test]
fn signup_requires_exact_third_callback_without_changing_login_only_profiles() {
    let mut profile = config();
    let provider = iam_domain::entity::provider::Provider::parse_slug("research").unwrap();
    let enabled = |config: &AppConfig| {
        WorkConnectionCatalogue::from_config(config)
            .unwrap()
            .signup_provider(&provider)
    };
    assert!(enabled(&profile));
    profile.work_connections[0].protocol = WorkProtocol::Ldap;
    assert!(enabled(&profile));
    let callbacks = &mut profile.idp.connectors[0].redirect_uris;
    let signup = callbacks.remove(1);
    assert!(!enabled(&profile));
    for invalid in [
        format!("{signup}/"),
        format!("{signup}?extra=1"),
        signup.replace("research", "other"),
        signup.replace("signup-callback", "callback"),
    ] {
        let mut bad = profile.clone();
        bad.idp.connectors[0].redirect_uris.push(invalid);
        assert!(WorkConnectionCatalogue::from_config(&bad).is_err());
    }
}

#[derive(Clone, Copy)]
struct Target {
    organization_id: Uuid,
    registration: Uuid,
    connection_id: Uuid,
}

impl Target {
    const fn registration(self) -> WorkConnectionTarget {
        WorkConnectionTarget::Registration(self.registration)
    }

    const fn connection(self) -> WorkConnectionTarget {
        WorkConnectionTarget::Connection(self.connection_id)
    }
}

fn target(config: &AppConfig) -> Target {
    let entry = &config.work_connections[0];
    Target {
        organization_id: entry.organization_id,
        registration: entry.registration_id,
        connection_id: entry.connection_id,
    }
}

fn operation(expected_version: Option<u64>) -> Operation {
    Operation {
        id: Uuid::new_v4(),
        correlation_id: Uuid::new_v4(),
        expected_version,
    }
}

const fn admin(principal: &PrincipalRef, target: Target) -> Administration<'_> {
    Administration::Current {
        organization_id: target.organization_id,
        principal,
    }
}

#[test]
fn malformed_catalogue_never_admits_a_partial_registration() {
    let invalid: &[fn(&mut AppConfig)] = &[
        |c| c.work_connections[0].authority_id = Uuid::nil(),
        |c| c.work_connections[0].namespace.clear(),
        |c| c.work_connections[0].client_id.clear(),
        |c| c.work_connections[0].slug = "Research".into(),
        |c| c.work_connections[0].issuer = "http://issuer.example".into(),
        |c| c.work_connections[0].issuer = "https://issuer.example?secret=x".into(),
        |c| c.work_connections[0].default_version = 8,
        |c| c.work_connections[0].versions.clear(),
        |c| c.work_connections[0].versions[0].version = 0,
        |c| c.work_connections[0].versions[0].deployed_fingerprint = [8; 32],
        |c| {
            let version = c.work_connections[0].versions[0].clone();
            c.work_connections[0].versions.push(version);
        },
        |c| c.idp.connectors.clear(),
        |c| c.idp.connectors[0].pkce_supported = false,
        |c| c.idp.connectors[0].base_url = "https://connect.example/oauth-connect/other".into(),
        |c| c.idp.connectors[0].redirect_uris[2] = "https://other.example/test-callback".into(),
        |c| c.idp.connectors[0].redirect_uris.push("*".into()),
    ];
    for invalidate in invalid {
        let mut candidate = config();
        invalidate(&mut candidate);
        assert!(WorkConnectionCatalogue::from_config(&candidate).is_err());
    }
}

#[test]
fn operator_configuration_rejects_inline_transport_and_authorization_overrides() {
    let input = config();
    let entry = &input.work_connections[0];
    let original = serde_json::to_value(entry).unwrap();
    for key in ["endpoint", "hmac_secret", "admin", "test_result"] {
        let mut edited = original.clone();
        edited[key] = serde_json::Value::String("untrusted".into());
        assert!(serde_json::from_value::<WorkConnectionConfig>(edited).is_err());
    }
    let debug = format!("{entry:?}");
    for field in [&entry.issuer, &entry.client_id, &entry.namespace] {
        assert!(!debug.contains(field.as_str()));
    }
}

fn add_slot(config: &mut AppConfig, slug: &str) {
    let mut connector = config.idp.connectors[0].clone();
    connector.id = slug.to_owned();
    connector.base_url = connector.base_url.replace("research", slug);
    for callback in &mut connector.redirect_uris {
        *callback = callback.replace("research", slug);
    }
    config.idp.connectors.push(connector);
    let mut entry = config.work_connections[0].clone();
    entry.slug = slug.to_owned();
    entry.issuer = format!("https://issuer.example/{slug}");
    entry.organization_id = Uuid::new_v4();
    entry.registration_id = Uuid::new_v4();
    entry.authority_id = Uuid::new_v4();
    entry.connection_id = Uuid::new_v4();
    config.work_connections.push(entry);
}

#[test]
fn collisions_across_organizations_and_reserved_aliases_fail_the_whole_catalogue() {
    let mut valid = config();
    add_slot(&mut valid, "science");
    assert!(WorkConnectionCatalogue::from_config(&valid).is_ok());
    let collide: &[fn(&mut WorkConnectionConfig, &WorkConnectionConfig)] = &[
        |b, a| b.connection_id = a.connection_id,
        |b, a| b.authority_id = a.authority_id,
        |b, a| b.registration_id = a.registration_id,
        |b, a| b.slug.clone_from(&a.slug),
        |b, a| b.issuer.clone_from(&a.issuer),
    ];
    for duplicate in collide {
        let mut candidate = valid.clone();
        duplicate(
            &mut candidate.work_connections[1],
            &valid.work_connections[0],
        );
        assert!(WorkConnectionCatalogue::from_config(&candidate).is_err());
    }
    let mut reserved = config();
    add_slot(&mut reserved, "github");
    assert!(WorkConnectionCatalogue::from_config(&reserved).is_err());
}

#[derive(Default)]
struct Writer {
    writes: AtomicUsize,
    reads: AtomicUsize,
    registration: Mutex<Option<Registration>>,
    recorded: Mutex<Option<Receipt>>,
}

#[async_trait]
impl WorkConnectionRepository for Writer {
    async fn visible_entry_connections(
        &self,
        _organization: Uuid,
        _digest: [u8; 32],
        _slots: &[ApprovedSlot<'_>],
    ) -> Result<Vec<iam_domain::port::repository::work_connection::VisibleWorkConnection>, WriteError>
    {
        Err(WriteError::Unavailable)
    }

    async fn issue_entry_reference(
        &self,
        _authorization: Administration<'_>,
        _organization: Uuid,
        _reference: Uuid,
        _digest: [u8; 32],
        _expires_at: i64,
    ) -> Result<bool, WriteError> {
        Err(WriteError::Unavailable)
    }

    async fn revoke_entry_reference(
        &self,
        _authorization: Administration<'_>,
        _organization: Uuid,
        _reference: Uuid,
    ) -> Result<(), WriteError> {
        Err(WriteError::Unavailable)
    }

    async fn organization_for_entry_reference(
        &self,
        _digest: [u8; 32],
    ) -> Result<Option<Uuid>, WriteError> {
        Err(WriteError::Unavailable)
    }

    async fn list(
        &self,
        _authorization: Administration<'_>,
        _approved: &BTreeMap<Uuid, Registration>,
    ) -> Result<Vec<ConnectionSummary>, WriteError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    async fn get(
        &self,
        _authorization: Administration<'_>,
        _registration: Registration,
    ) -> Result<Option<ConnectionDetail>, WriteError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }

    async fn connection_for_operation(
        &self,
        _authorization: Administration<'_>,
        _operation_id: Uuid,
    ) -> Result<Option<Uuid>, WriteError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.registration.lock().unwrap().map(|r| r.connection_id))
    }

    async fn apply(
        &self,
        slot: ApprovedSlot<'_>,
        authorization: Administration<'_>,
        operation: Operation,
        mutation: Mutation<'_>,
    ) -> Result<Receipt, WriteError> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        *self.registration.lock().unwrap() = Some(slot.registration);
        assert_eq!(slot.default_version, 7);
        assert_eq!(slot.versions.get(&7), Some(&[7; 32]));
        let label = match mutation {
            Mutation::Create { label } => label,
            Mutation::Test { revision: 1 } => return Err(WriteError::Unavailable),
            _ => panic!("unexpected writer mutation"),
        };
        let decision = WriterSnapshot {
            slot,
            authorization,
            now: 1_800_000_000,
            current: None,
            receipt: None,
        }
        .decide(operation, Change::Create { label })?;
        *self.recorded.lock().unwrap() = Some(decision.receipt);
        Ok(decision.receipt)
    }

    async fn receipt(
        &self,
        _registration: Registration,
        _authorization: Administration<'_>,
        _operation_id: Uuid,
    ) -> Result<Option<Receipt>, WriteError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        // Deliberately bypass repository filtering to exercise the use case's
        // own response checks, including a mismatched operation ID.
        Ok(*self.recorded.lock().unwrap())
    }
}

fn service(config: &AppConfig, writer: Arc<Writer>) -> GenericCommandService {
    let catalogue = WorkConnectionCatalogue::from_config(config).unwrap();
    let use_case = Arc::new(WorkConnectionUseCaseImpl::new(Arc::new(catalogue), writer));
    let registry = CommandRegistryFactory::register_work_connections(
        CommandRegistryFactory::create_empty_builder(),
        use_case,
    )
    .build();
    GenericCommandService::new(Arc::new(registry))
}

fn create() -> WorkConnectionChange {
    WorkConnectionChange::Create {
        label: "Research".into(),
    }
}

async fn selected(config: &AppConfig) -> Registration {
    let target = target(config);
    let principal = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let writer = Arc::new(Writer::default());
    let commands = service(config, writer.clone());
    apply_work_connection(
        &commands,
        admin(&principal, target),
        target.organization_id,
        target.registration(),
        operation(None),
        create(),
    )
    .await
    .unwrap();
    let registration = *writer.registration.lock().unwrap();
    registration.expect("writer received the selected registration")
}

#[tokio::test]
async fn material_rotation_preserves_authority_but_namespace_client_and_protocol_do_not() {
    let mut config = config();
    let original = selected(&config).await;
    config.work_connections[0]
        .versions
        .push(WorkConnectionVersion {
            version: 8,
            approved_fingerprint: [8; 32],
            deployed_fingerprint: [8; 32],
        });
    assert!(selected(&config).await == original);
    let changes: &[fn(&mut WorkConnectionConfig)] = &[
        |entry| entry.namespace.push('b'),
        |entry| entry.client_id.push('b'),
        |entry| entry.protocol = WorkProtocol::Ldap,
        |entry| entry.issuer.push('/'),
    ];
    for change in changes {
        let mut next = config.clone();
        change(&mut next.work_connections[0]);
        if next.work_connections[0].protocol == WorkProtocol::Ldap {
            next.idp.connectors[0]
                .redirect_uris
                .retain(|uri| !uri.ends_with("/signup-callback"));
        }
        let candidate = selected(&next).await;
        assert_ne!(
            candidate.authority_fingerprint,
            original.authority_fingerprint
        );
    }
}

#[tokio::test]
async fn registered_commands_preserve_actor_and_operation_and_never_retry_uncertain_writes() {
    let config = config();
    let target = target(&config);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, target);
    let writer = Arc::new(Writer::default());
    let commands = service(&config, writer.clone());
    let op = operation(None);
    let org = target.organization_id;
    let fact = apply_work_connection(&commands, auth, org, target.registration(), op, create())
        .await
        .unwrap();
    assert_eq!(fact.fact, WorkConnectionFact::Created);
    assert_eq!(fact.operation_id, op.id);
    let stored = writer.recorded.lock().unwrap().unwrap().audit;
    assert_eq!(stored.correlation_id, op.correlation_id);
    assert_eq!(stored.authority_id, config.work_connections[0].authority_id);
    assert_eq!(
        work_connection_receipt(&commands, auth, org, op.id)
            .await
            .unwrap(),
        fact
    );
    let foreign = PrincipalRef::new("https://other.example", actor.subject).unwrap();
    let result = work_connection_receipt(&commands, admin(&foreign, target), org, op.id).await;
    assert_eq!(result.unwrap_err().code(), "work_connection_unavailable");
    assert_eq!(writer.reads.load(Ordering::SeqCst), 4);
    let error = apply_work_connection(
        &commands,
        auth,
        org,
        target.connection(),
        operation(Some(1)),
        WorkConnectionChange::Test { revision: 1 },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "work_connection_unavailable");
    assert_eq!(writer.writes.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn each_mismatched_receipt_coordinate_withholds_the_audit() {
    let config = config();
    let target = target(&config);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, target);
    let writer = Arc::new(Writer::default());
    let commands = service(&config, writer.clone());
    let op = operation(None);
    let org = target.organization_id;
    let original = apply_work_connection(&commands, auth, org, target.registration(), op, create())
        .await
        .unwrap();
    let committed = writer.recorded.lock().unwrap().unwrap();
    let faults: &[fn(&mut Audit)] = &[
        |a| a.organization_id = Uuid::new_v4(),
        |a| a.connection_id = Uuid::new_v4(),
        |a| a.authority_id = Uuid::new_v4(),
        |a| a.operation_id = Uuid::new_v4(),
    ];
    for corrupt in faults {
        let mut wrong = committed;
        corrupt(&mut wrong.audit);
        *writer.recorded.lock().unwrap() = Some(wrong);
        let error = work_connection_receipt(&commands, auth, org, op.id)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "work_connection_unavailable");
        assert!(matches!(error, CommandError::Infrastructure { .. }));
    }
    *writer.recorded.lock().unwrap() = Some(committed);
    assert_eq!(
        work_connection_receipt(&commands, auth, org, op.id)
            .await
            .unwrap(),
        original
    );
    assert_eq!(writer.writes.load(Ordering::SeqCst), 1);
}

fn assert_class(error: &CommandError, expected: &str) {
    assert_eq!(error.code(), expected);
    match expected {
        "work_connection_forbidden" => {
            assert!(matches!(error, CommandError::Authentication { .. }));
        }
        "work_connection_invalid" => assert!(matches!(error, CommandError::Validation { .. })),
        "work_connection_not_found" | "work_connection_conflict" => {
            assert!(matches!(error, CommandError::Business { .. }));
        }
        _ => panic!("unexpected failure class"),
    }
}

#[tokio::test]
async fn disabled_denied_foreign_and_malformed_targets_never_reach_the_writer() {
    let config = config();
    let target = target(&config);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, target);
    let writer = Arc::new(Writer::default());
    let disabled = service(&AppConfig::default(), writer.clone());
    let commands = service(&config, writer.clone());
    let foreign = Target {
        organization_id: Uuid::new_v4(),
        ..target
    };
    let unknown = Target {
        connection_id: Uuid::new_v4(),
        registration: Uuid::new_v4(),
        ..target
    };
    let malformed = Target {
        connection_id: Uuid::nil(),
        registration: Uuid::nil(),
        ..target
    };
    let mut invalid_actor = actor.clone();
    invalid_actor.subject = Uuid::nil();
    let forbidden = "work_connection_forbidden";
    let missing = "work_connection_not_found";
    for (service, permission, scope, expected) in [
        (&disabled, auth, target, missing),
        (&commands, Administration::Denied, target, forbidden),
        (&commands, admin(&invalid_actor, target), target, forbidden),
        (&commands, auth, foreign, forbidden),
        (&commands, admin(&actor, foreign), foreign, missing),
        (&commands, auth, unknown, missing),
        (&commands, auth, malformed, "work_connection_invalid"),
    ] {
        let op = operation(None);
        let org = scope.organization_id;
        let write =
            apply_work_connection(service, permission, org, scope.registration(), op, create())
                .await
                .unwrap_err();
        let read = get_work_connection(service, permission, org, scope.connection_id)
            .await
            .unwrap_err();
        assert_class(&write, expected);
        assert_class(&read, expected);
        if expected == forbidden {
            let list = list_work_connections(service, permission, org)
                .await
                .unwrap_err();
            let receipt = work_connection_receipt(service, permission, org, op.id)
                .await
                .unwrap_err();
            assert_class(&list, forbidden);
            assert_class(&receipt, forbidden);
        }
    }
    assert_eq!(writer.writes.load(Ordering::SeqCst), 0);
    assert_eq!(writer.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn selector_kind_and_organization_are_bound_before_dispatch_to_storage() {
    let config = config();
    let target = target(&config);
    let org = target.organization_id;
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, target);
    let writer = Arc::new(Writer::default());
    let commands = service(&config, writer.clone());
    for (selector, op, change) in [
        (target.connection(), operation(None), create()),
        (
            target.registration(),
            operation(Some(1)),
            WorkConnectionChange::Revoke,
        ),
    ] {
        let error = apply_work_connection(&commands, auth, org, selector, op, change)
            .await
            .unwrap_err();
        assert_class(&error, "work_connection_invalid");
    }
    assert_eq!(writer.reads.load(Ordering::SeqCst), 0);
    let disabled = service(&AppConfig::default(), writer.clone());
    let empty = list_work_connections(&disabled, auth, org).await.unwrap();
    assert!(empty.connections.is_empty() && empty.registrations.is_empty());
    assert_eq!(writer.reads.load(Ordering::SeqCst), 1);
    let missing = work_connection_receipt(&disabled, auth, org, Uuid::new_v4())
        .await
        .unwrap_err();
    assert_class(&missing, "work_connection_not_found");
    assert_eq!(writer.reads.load(Ordering::SeqCst), 1);
    assert_eq!(writer.writes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn malformed_mutations_and_invalid_preconditions_fail_before_writer_access() {
    let config = config();
    let target = target(&config);
    let actor = PrincipalRef::new(config.jwt.platform_issuer(), Uuid::new_v4()).unwrap();
    let auth = admin(&actor, target);
    let writer = Arc::new(Writer::default());
    let commands = service(&config, writer.clone());
    let draft = |configuration_version| WorkConnectionChange::Draft {
        label: "Research".into(),
        configuration_version,
    };
    let invalid = "work_connection_invalid";
    let conflict = "work_connection_conflict";
    let blank = WorkConnectionChange::Create { label: " ".into() };
    let missing_test = WorkConnectionChange::Finish {
        test_id: Uuid::nil(),
    };
    for (version, change, expected) in [
        (Some(1), draft(0), invalid),
        (Some(1), draft(u64::MAX), invalid),
        (Some(1), create(), conflict),
        (None, WorkConnectionChange::Revoke, conflict),
        (None, blank, invalid),
        (Some(1), missing_test, conflict),
    ] {
        let selector = if matches!(change, WorkConnectionChange::Create { .. }) {
            target.registration()
        } else {
            target.connection()
        };
        let error = apply_work_connection(
            &commands,
            auth,
            target.organization_id,
            selector,
            operation(version),
            change,
        )
        .await
        .unwrap_err();
        assert_class(&error, expected);
    }
    for op in [
        Operation {
            id: Uuid::nil(),
            ..operation(None)
        },
        Operation {
            correlation_id: Uuid::nil(),
            ..operation(None)
        },
    ] {
        let error = apply_work_connection(
            &commands,
            auth,
            target.organization_id,
            target.registration(),
            op,
            create(),
        )
        .await
        .unwrap_err();
        assert_class(&error, invalid);
    }
    let error = work_connection_receipt(&commands, auth, target.organization_id, Uuid::nil())
        .await
        .unwrap_err();
    assert_class(&error, invalid);
    assert_eq!(writer.writes.load(Ordering::SeqCst), 0);
    assert_eq!(writer.reads.load(Ordering::SeqCst), 0);
}

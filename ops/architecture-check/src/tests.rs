use crate::{check, Findings};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const DOMAIN: &str = "services/Sample/domain";
const APP: &str = "services/Sample/application";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("oodhive-arch-{}-{unique}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let fixture = Self(path);
        fixture.write(
            "Cargo.toml",
            "[workspace.dependencies]\nhttp-client = { package = 'reqwest', version = '0.12' }",
        );
        fixture.write(
            format!("{DOMAIN}/Cargo.toml"),
            "[package]\nname = 'sample-domain'",
        );
        fixture.write(
            format!("{DOMAIN}/src/lib.rs"),
            "pub mod port { pub mod repository; }",
        );
        fixture.write(
            format!("{DOMAIN}/src/port/repository.rs"),
            r#"
            pub trait Reader {}
            pub trait Store: Reader {}
            impl<T: Reader> Store for T {}
        "#,
        );
        fixture.write(
            format!("{APP}/Cargo.toml"),
            r#"
            [package]
            name = 'sample-application'
            [dependencies]
            domain = { package = 'sample-domain', path = '../domain' }
            framework = { package = 'rustycog-framework', version = '0.1.1' }
        "#,
        );
        fixture.write(format!("{APP}/src/lib.rs"), "mod command;");
        fixture.write(
            format!("{APP}/src/command.rs"),
            r#"
            use framework::command::Command;
            struct List;
            impl Command for List {}
        "#,
        );
        fixture
    }

    fn write(&self, file: impl AsRef<Path>, content: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn check(&self) -> Findings {
        check(&self.0).unwrap().1
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn finds_moved_declarations_and_respects_test_code_and_unrelated_traits() {
    let fixture = Fixture::new();
    fixture.write(format!("{APP}/src/lib.rs"), "mod command;\nmod misplaced;");
    fixture.write(
        format!("{APP}/src/command.rs"),
        r#"
        use crate::misplaced::Moved;
        mod facade { pub use framework::command::{self, Command as Action}; }
        impl facade::Action for Moved {}
        impl facade::command::CommandHandler<Moved> for crate::misplaced::Handler {}
    "#,
    );
    fixture.write(
        format!("{APP}/src/misplaced.rs"),
        r#"
        pub(crate) struct Moved;
        pub(crate) struct Handler;

        use domain::port::repository::*;
        struct Sql;
        impl Reader for Sql {}

        trait Command {}
        struct Local;
        impl Command for Local {}
        #[cfg(all(test, feature = "extra"))]
        mod tests {
            struct Fake;
            impl super::Reader for Fake {}
        }
    "#,
    );
    let findings = fixture.check();
    assert_eq!(findings.len(), 3, "{findings:?}");
    for (rule, symbol) in [
        ("ARCH002", "Moved"),
        ("ARCH002", "Handler"),
        ("ARCH003", "Sql"),
    ] {
        assert!(
            findings
                .iter()
                .any(|finding| finding.contains("misplaced.rs:")
                    && finding.contains(rule)
                    && finding.contains(symbol)),
            "{findings:?}"
        );
    }
}

#[test]
fn finds_a_renamed_target_dependency_but_allows_dev_dependencies() {
    let fixture = Fixture::new();
    fixture.write(
        format!("{DOMAIN}/Cargo.toml"),
        r#"
        [package]
        name = 'sample-domain'
        [dev-dependencies]
        axum = '0.8'
        [target.'cfg(windows)'.dependencies]
        http-client.workspace = true
    "#,
    );
    let findings = fixture.check();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0].contains("ARCH001")
            && findings[0].contains("reqwest")
            && findings[0].contains("cfg(windows)")
    );
}

#[test]
fn finds_a_port_loaded_from_outside_its_directory() {
    let fixture = Fixture::new();
    fixture.write(
        format!("{DOMAIN}/src/lib.rs"),
        r#"
        pub mod port {
            #[path = "../wrong.rs"]
            pub mod repository;
        }
    "#,
    );
    fixture.write(
        format!("{DOMAIN}/src/wrong.rs"),
        "pub trait MisplacedPort {}",
    );
    let findings = fixture.check();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].contains("wrong.rs:1: ARCH004") && findings[0].contains("MisplacedPort"));
}

#[test]
fn finds_a_repository_port_moved_out_of_its_module() {
    let fixture = Fixture::new();
    fixture.write(
        format!("{DOMAIN}/src/lib.rs"),
        "mod other; pub use other::EmailRepository;",
    );
    fixture.write(
        format!("{DOMAIN}/src/other.rs"),
        "pub trait EmailRepository {}",
    );
    fixture.write(
        format!("{APP}/src/lib.rs"),
        "use domain::EmailRepository; struct Adapter; impl EmailRepository for Adapter {}",
    );
    let findings = fixture.check();
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(findings
        .iter()
        .any(|finding| finding.contains("ARCH004") && finding.contains("EmailRepository")));
    assert!(findings
        .iter()
        .any(|finding| finding.contains("ARCH003") && finding.contains("Adapter")));
}

#[test]
fn rejects_direct_dependencies_on_adapters_and_foreign_service_layers() {
    let fixture = Fixture::new();
    fixture.write(
        format!("{APP}/Cargo.toml"),
        r#"
        [package]
        name = 'sample-application'
        [dependencies]
        local = { package = 'sample-infra', path = '../infra' }
        foreign = { package = 'foreign-domain', path = '../../Foreign/domain' }
        "#,
    );
    fixture.write(
        "services/Sample/infra/Cargo.toml",
        "[package]\nname = 'sample-infra'",
    );
    fixture.write("services/Sample/infra/src/lib.rs", "");
    fixture.write(
        "services/Foreign/domain/Cargo.toml",
        "[package]\nname = 'foreign-domain'",
    );
    fixture.write("services/Foreign/domain/src/lib.rs", "");
    fixture.write(
        "services/Foreign/application/Cargo.toml",
        "[package]\nname = 'foreign-application'",
    );
    fixture.write("services/Foreign/application/src/lib.rs", "");
    let findings = fixture.check();
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(findings
        .iter()
        .any(|finding| finding.contains("ARCH001") && finding.contains("sample-infra")));
    assert!(findings
        .iter()
        .any(|finding| finding.contains("ARCH001") && finding.contains("foreign-domain")));
}

#[test]
fn rejects_legacy_runtime_profile_declarations_in_compose_and_kind() {
    let fixture = Fixture::new();
    fixture.write(
        "docker-compose.yml",
        "services:\n  sample:\n    environment:\n      - 'RUST_ENVIRONMENT=development'\n      - RUN_ENV=development\n      - RUST_ENVIRONMENT_HINT=local\n",
    );
    fixture.write(
        "ops/deploy/overlay.yaml",
        "env:\n  # - name: RUST_ENVIRONMENT\n  - {name: \"RUST_ENVIRONMENT\", value: development}\n  - name: RUN_ENV\n",
    );
    let findings = fixture.check();
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(findings
        .iter()
        .all(|finding| finding.contains("ARCH005") && finding.contains("RUN_ENV")));
}

#[test]
fn checks_producer_profiles_and_their_explicit_sqs_opt_in() {
    let fixture = Fixture::new();
    let service = fixture.0.join("services/Hive");
    fixture.write(
        "services/Hive/config/test.toml",
        "[queue]\nenabled = false\n[openfga]\ncache_ttl_seconds = 0",
    );
    fixture.write(
        "services/Hive/tests/common.rs",
        r#"
        impl ServiceTestDescriptor<TestFixture> for HiveTestDescriptor {
            fn has_db(&self) -> bool { true }
            fn has_sqs(&self) -> bool { false }
            fn has_openfga(&self) -> bool { true }
        }
    "#,
    );
    let sqs = r#"
        fn enable() { std::env::set_var("HIVE_QUEUE__ENABLED", "true"); }
        impl ServiceTestDescriptor<TestFixture> for HiveSqsTestDescriptor {
            fn has_db(&self) -> bool { true }
            fn has_sqs(&self) -> bool { true }
        }
    "#;
    let path = "services/Hive/tests/sqs_event_routing_tests.rs";
    fixture.write(path, sqs);
    let mut findings = Vec::new();
    crate::test_profiles::check(&fixture.0, &service, &mut findings).unwrap();
    assert!(findings.is_empty(), "{findings:?}");

    fixture.write(
        "services/Hive/config/test.toml",
        "[queue]\nenabled = true\n[openfga]\ncache_ttl_seconds = 7",
    );
    fixture.write(path, &sqs.replace("HIVE_QUEUE", "IAM_QUEUE"));
    crate::test_profiles::check(&fixture.0, &service, &mut findings).unwrap();
    assert_eq!(findings.len(), 3, "{findings:?}");
    for requirement in [
        "[queue].enabled",
        "cache_ttl_seconds",
        "HIVE_QUEUE__ENABLED=true",
    ] {
        assert!(
            findings.iter().any(|finding| finding.contains(requirement)),
            "{findings:?}"
        );
    }
}

#[test]
fn checks_literal_authorization_against_the_model_and_the_same_route_chain() {
    let fixture = Fixture::new();
    fixture.write("ops/openfga/model.fga", "type project\n  relations\n    define admin: [user]\n    define administer: admin\n    define read: admin\n");
    fixture.write(
        "services/Sample/http/Cargo.toml",
        "[package]\nname = 'sample-http'",
    );
    fixture.write(
        "services/Sample/http/src/lib.rs",
        r#"
        fn routes(builder: RouteBuilder) {
            builder.get("/projects/{project_id}", read)
                .authenticated()
                .with_permission_on_param(Permission::Admin, "project", "project_id")
                .delete("/projects/{other_id}", delete)
                .authenticated()
                .with_permission_on_param(Permission::Owner, "project", "project_id")
                .put("/projects/{project_id}", put)
                .authenticated()
                .with_permission_on(Permission::Write, "projects");
        }
        #[cfg(test)]
        mod tests {
            fn isolated() { builder.get("/", read).with_permission_on(Permission::Read, "fake"); }
        }
    "#,
    );
    let findings = fixture.check();
    assert_eq!(findings.len(), 3, "{findings:?}");
    for requirement in [
        "no `own` relation",
        "does not bind",
        "`projects` is not defined",
    ] {
        assert!(
            findings
                .iter()
                .any(|finding| finding.contains("ARCH007") && finding.contains(requirement)),
            "{findings:?}"
        );
    }
}

#[test]
fn iam_browser_sqs_fixture_requires_the_typed_override() {
    let fixture = Fixture::new();
    let service = fixture.0.join("services/IAMRusty");
    fixture.write(
        "services/IAMRusty/config/test.toml",
        "[queue]\nenabled = false\n",
    );
    fixture.write(
        "services/IAMRusty/tests/common.rs",
        r#"
        impl ServiceTestDescriptor<TestFixture> for IAMRustyTestDescriptor {
            fn has_db(&self) -> bool { true }
            fn has_sqs(&self) -> bool { false }
            fn has_openfga(&self) -> bool { false }
        }
    "#,
    );
    let sqs = r#"
        impl ServiceTestDescriptor<TestFixture> for IamSqsTestDescriptor {
            fn has_db(&self) -> bool { true }
            fn has_sqs(&self) -> bool { true }
        }
        fn setup() {
            browser_tls::setup_test_server_browser_tls_with_queue(Arc::new(IamSqsTestDescriptor), |config| {
                let QueueConfig::Sqs(queue) = &mut config.queue else { panic!("requires SQS"); };
                queue.enabled = true;
            });
        }
    "#;
    let path = "services/IAMRusty/tests/sqs_event_routing_tests.rs";
    fixture.write(path, sqs);
    let mut findings = Vec::new();
    crate::test_profiles::check(&fixture.0, &service, &mut findings).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    for (before, after) in [
        ("queue.enabled = true", "queue.enabled = false"),
        (
            "Arc::new(IamSqsTestDescriptor)",
            "Arc::new(IAMRustyTestDescriptor)",
        ),
    ] {
        fixture.write(path, &sqs.replace(before, after));
        findings.clear();
        crate::test_profiles::check(&fixture.0, &service, &mut findings).unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].contains("ARCH006") && findings[0].contains("typed config"));
    }
}

#[test]
fn checks_orphaned_and_duplicate_migrations() {
    let fixture = Fixture::new();
    let path = "services/Sample/migration/src";
    fixture.write(
        "services/Sample/migration/Cargo.toml",
        "[package]\nname = 'sample-migration'",
    );
    fixture.write(format!("{path}/m20261001_000001_first.rs"), "");
    fixture.write(format!("{path}/m20261001_000001_duplicate.rs"), "");
    fixture.write(
        format!("{path}/lib.rs"),
        r#"
        mod m20261001_000001_first;
        impl MigratorTrait for Migrator {
            fn migrations() -> Vec<Box<dyn MigrationTrait>> {
                vec![
                    Box::new(m20261001_000001_first::Migration),
                    Box::new(m20261001_000001_first::Migration),
                ]
            }
        }
    "#,
    );
    let findings = fixture.check();
    assert_eq!(findings.len(), 3, "{findings:?}");
    for requirement in [
        "same migration identifier",
        "0 registration(s)",
        "2 registration(s)",
    ] {
        assert!(
            findings
                .iter()
                .any(|finding| finding.contains("ARCH008") && finding.contains(requirement)),
            "{findings:?}"
        );
    }
}

#[test]
fn arch013_and_arch014_flag_unauthenticated_and_underprivileged_tenant_routes() {
    let fixture = Fixture::new();
    fixture.write(
        "ops/openfga/model.fga",
        "type organization\n  relations\n    define read: [user]\n    define write: [user]\n    define administer: [user]\n",
    );
    fixture.write(
        "services/Sample/http/Cargo.toml",
        "[package]\nname = 'sample-http'",
    );
    fixture.write(
        "services/Sample/http/src/lib.rs",
        r#"
        fn routes(builder: RouteBuilder) -> RouteBuilder {
            builder
                .get("/api/open", open_handler)
                .post("/api/organizations/{organization_id}/members", add_member)
                .authenticated()
                .with_permission_on(Permission::Read, "organization")
                .route(
                    "/api/organizations/{organization_id}/settings",
                    scoped(patch(update_settings)),
                )
                .authenticated()
                .route(
                    "/api/organizations/{organization_id}/ok",
                    scoped(post(ok_handler)),
                )
                .authenticated()
                .with_permission_on(Permission::Admin, "organization")
        }
        "#,
    );
    let findings = fixture.check();
    assert!(
        findings
            .iter()
            .any(|f| f.contains("ARCH013") && f.contains("/api/open")),
        "{findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.contains("ARCH014") && f.contains("Permission::Read")),
        "{findings:?}"
    );
    assert!(
        findings.iter().any(|f| f.contains("ARCH014")
            && f.contains("/api/organizations/{organization_id}/settings")),
        "{findings:?}"
    );
    assert!(
        !findings.iter().any(|f| f.contains("/ok")),
        "properly guarded route must pass: {findings:?}"
    );
}

#[test]
fn arch013_and_arch014_close_impl_const_var_mtls_spoof_overwrite_and_verb_bypasses() {
    let fixture = Fixture::new();
    fixture.write(
        "ops/openfga/model.fga",
        "type organization\n  relations\n    define read: [user]\n    define administer: [user]\n",
    );
    fixture.write(
        "services/Sample/http/Cargo.toml",
        "[package]\nname = 'sample-http'",
    );
    fixture.write(
        "services/Sample/http/src/lib.rs",
        r#"
        const BASE: &str = "/api/organizations/{organization_id}/work";
        struct S;
        impl S {
            fn routes(builder: RouteBuilder) -> Result<RouteBuilder, ()> {
                let mutating = post(add_member);
                let fake_mtls = post(h).route_layer(mtls_only_guard);
                Ok(builder
                    .route("/api/spoof-mtls", fake_mtls)
                    .route(&format!("{BASE}/items"), mutating)
                    .authenticated()
                    .route("/api/organizations/{org_id}/any", any(h))
                    .authenticated()
                    .post("/api/organizations/{organization_id}/downgrade", h)
                    .authenticated()
                    .might_be_authenticated()
                    .with_permission_on(Permission::Admin, "organization"))
            }
        }
        "#,
    );
    let findings = fixture.check();
    for needle in [
        "/api/spoof-mtls",
        "/api/organizations/{organization_id}/work/items",
        "/api/organizations/{org_id}/any",
        "/api/organizations/{organization_id}/downgrade",
    ] {
        assert!(
            findings.iter().any(|f| f.contains(needle)),
            "missing expected finding for `{needle}` in {findings:?}"
        );
    }
}

#[test]
fn arch013_and_arch014_catch_try_assign_positional_format_split_downgrade_and_mutation_verb() {
    let fixture = Fixture::new();
    fixture.write(
        "ops/openfga/model.fga",
        "type organization\n  relations\n    define administer: [user]\n",
    );
    fixture.write(
        "services/Sample/http/Cargo.toml",
        "[package]\nname = 'sample-http'",
    );
    fixture.write(
        "services/Sample/http/src/lib.rs",
        r#"
        const BASE: &str = "/api/organizations/{organization_id}";
        fn routes(builder: RouteBuilder) -> Result<RouteBuilder, ()> {
            let mut h = get(read);
            h = post(write);
            let mut r = post(a).route_layer(PeerSanGuard::new(&["hive"]));
            r = post(open);
            let b = finish(builder.get("/api/in-try", a))?
                .route(&format!("{}/reassigned", BASE), h)
                .authenticated()
                .route("/api/reassigned-open", r)
                .post("/api/organizations/{organization_id}/split", write)
                .authenticated()
                .with_permission_on(Permission::Admin, "organization");
            Ok(b.might_be_authenticated())
        }
        "#,
    );
    let findings = fixture.check();
    for needle in [
        "/api/in-try",
        "/api/organizations/{organization_id}/reassigned",
        "/api/reassigned-open",
        "split-statement `.might_be_authenticated()`",
    ] {
        assert!(
            findings.iter().any(|f| f.contains(needle)),
            "missing `{needle}` in {findings:?}"
        );
    }
}

#[test]
fn stale_allowlists_fail_when_exempted_files_are_absent() {
    let fixture = Fixture::new();
    fixture.write("ops/architecture-check/Cargo.toml", "[package]\nname='x'\n");
    fixture.write(
        "services/IAMRusty/config/test.toml",
        "[queue]\nenabled = false\n",
    );
    fixture.write("services/IAMRusty/tests/common.rs", "");
    fixture.write("services/IAMRusty/tests/sqs_event_routing_tests.rs", "");
    fixture.write(
        "services/IAMRusty/domain/Cargo.toml",
        "[package]\nname = 'iam-domain'",
    );
    fixture.write("services/IAMRusty/domain/src/lib.rs", "");
    fixture.write(
        "services/IAMRusty/application/Cargo.toml",
        "[package]\nname = 'iam-application'",
    );
    fixture.write("services/IAMRusty/application/src/lib.rs", "");
    fixture.write(
        "services/IAMRusty/http/Cargo.toml",
        "[package]\nname = 'iam-http'",
    );
    fixture.write(
        "services/IAMRusty/http/src/lib.rs",
        r#"
        fn routes(builder: RouteBuilder) -> RouteBuilder {
            builder.post("/.well-known/jwks.json", bad_post)
        }
        "#,
    );
    fixture.write(
        "services/Manifesto/config/test.toml",
        "[queue]\nenabled = false\n[openfga]\ncache_ttl_seconds = 0\n",
    );
    fixture.write("services/Manifesto/tests/common.rs", "");
    fixture.write("services/Manifesto/tests/sqs_event_routing_tests.rs", "");
    fixture.write(
        "services/Manifesto/domain/Cargo.toml",
        "[package]\nname = 'manifesto-domain'",
    );
    fixture.write("services/Manifesto/domain/src/lib.rs", "");
    fixture.write(
        "services/Manifesto/application/Cargo.toml",
        "[package]\nname = 'manifesto-application'",
    );
    fixture.write("services/Manifesto/application/src/lib.rs", "");
    fixture.write(
        "services/Manifesto/http/Cargo.toml",
        "[package]\nname = 'manifesto-http'",
    );
    fixture.write(
        "services/Manifesto/http/src/lib.rs",
        r#"
        fn routes(builder: RouteBuilder) -> RouteBuilder {
            builder.delete("/api/projects/{project_id}/join", bad_del).authenticated()
        }
        "#,
    );
    let findings = fixture.check();
    assert!(
        findings.iter().any(|f| f.contains("ARCH013")
            && f.contains("has no explicit auth posture")
            && f.contains("/.well-known/jwks.json")),
        "POST on GET-only public path must fail ARCH013: {findings:?}"
    );
    assert!(
        findings.iter().any(|f| f.contains("ARCH014")
            && f.contains("must declare `.authenticated()` and `.with_permission_on*")
            && f.contains("/api/projects/{project_id}/join")),
        "DELETE on POST-only audited mutation path must fail ARCH014: {findings:?}"
    );
    for stale_rule in ["ARCH013", "ARCH014", "ARCH015", "ARCH016"] {
        assert!(
            findings
                .iter()
                .any(|f| f.contains(stale_rule) && f.contains("stale")),
            "expected stale-allowlist failure for `{stale_rule}` in {findings:?}"
        );
    }
}

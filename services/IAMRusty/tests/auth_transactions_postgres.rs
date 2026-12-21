//! OAuth and registration transactions: real PostgreSQL, causal locks, and migrations.
mod common;
#[path = "support/fixture_cleanup.rs"]
mod fixture_cleanup;
#[path = "fixtures/mod.rs"]
mod fixtures;
#[path = "../../../crates/delivery-envelope/tests/support/legacy_outbox.rs"]
mod legacy_outbox;
#[path = "support/owned_task.rs"]
mod owned_task;
mod utils;
#[path = "support/writer_barrier.rs"]
mod writer_barrier;

use fixtures::DbFixtures;
use iam_domain::{
    entity::{
        oauth_transaction::{
            ConsumeOAuthTransaction, ConsumedOAuthTransaction, OAuthOperation, OAuthTransaction,
            OAuthTransactionError,
        },
        provider::Provider,
    },
    port::repository::{AuthenticationSessionWriter, OAuthTransactionWriteRepository},
};
use iam_infra::repository::{
    authentication_session::SeaOrmAuthenticationSessionWriter,
    oauth_transaction_write::SeaOrmOAuthTransactionWriteRepository,
};
use iammigration as delivery_migration;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use serial_test::serial;
use std::sync::Arc;
use uuid::Uuid;

// G-2/G-3: canonical base64url encoding of 32 zero octets, not a live secret.
const AUTHENTICATION_NONCE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

const DELIVERY_STEPS: &[&str] = &[
    "m20220101_000001_initial_schema",
    "m20261123_000008_profile_email_verifications",
    "m20261221_000001_email_delivery",
];

// G-3: reuse RustyCog's DB/container ownership without starting an IAM app or
// resetting the shared database. The test migrates a fresh owned schema below.
struct UpgradeDatabaseDescriptor;

#[async_trait::async_trait]
impl common::ServiceTestDescriptor<common::TestFixture> for UpgradeDatabaseDescriptor {
    type Config = iam_configuration::AppConfig;

    async fn build_app(
        &self,
        _config: Self::Config,
        _server: iam_configuration::ServerConfig,
    ) -> anyhow::Result<()> {
        anyhow::bail!("upgrade fixture must not build the service app")
    }

    async fn run_app(
        &self,
        _config: Self::Config,
        _server: iam_configuration::ServerConfig,
    ) -> anyhow::Result<()> {
        anyhow::bail!("upgrade fixture must not start the service app")
    }

    async fn run_migrations_up(&self, _db: &sea_orm::DatabaseConnection) -> anyhow::Result<()> {
        // The test invokes the real registered Migrator inside its fresh schema.
        Ok(())
    }

    async fn run_migrations_down(&self, _db: &sea_orm::DatabaseConnection) -> anyhow::Result<()> {
        // TestDatabase calls this unconditionally: never reset to fake a preimage.
        Ok(())
    }

    fn has_db(&self) -> bool {
        true
    }
    fn has_sqs(&self) -> bool {
        false
    }
    fn has_openfga(&self) -> bool {
        false
    }
}

async fn upgrade_snapshot(db: &impl ConnectionTrait, remove_nonce: bool) -> String {
    let transaction_projection = if remove_nonce {
        "to_jsonb(t)-'authentication_nonce'"
    } else {
        "to_jsonb(t)"
    };
    let sql = format!(
        "SELECT jsonb_build_object(
            'transactions',(SELECT jsonb_agg({transaction_projection} ORDER BY id) FROM oauth_transactions t),
            'users',(SELECT jsonb_agg(to_jsonb(u) ORDER BY id) FROM users u),
            'tokens',(SELECT jsonb_agg(to_jsonb(p) ORDER BY id) FROM provider_tokens p),
            'emails',(SELECT jsonb_agg(to_jsonb(e) ORDER BY id) FROM user_emails e)
        )::text AS snapshot"
    );
    db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await
        .expect("G-3: snapshot fixture-owned rows")
        .expect("snapshot row")
        .try_get("", "snapshot")
        .expect("snapshot text")
}

async fn schema_integrity_snapshot(db: &impl ConnectionTrait) -> String {
    let row = db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
        "SELECT jsonb_build_object(
            'indexes',(SELECT jsonb_agg(indexdef ORDER BY tablename,indexname) FROM pg_indexes WHERE schemaname=current_schema()),
            'constraints',(SELECT jsonb_agg(jsonb_build_array(c.relname,k.conname,pg_get_constraintdef(k.oid)) ORDER BY c.relname,k.conname)
                FROM pg_constraint k JOIN pg_class c ON c.oid=k.conrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=current_schema())
        )::text AS snapshot".to_owned()))
        .await.expect("G-3: schema integrity snapshot").expect("schema snapshot row");
    row.try_get("", "snapshot").expect("schema snapshot text")
}

async fn applied_migrations(db: &impl ConnectionTrait) -> Vec<String> {
    db.query_all_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT version FROM seaql_migrations ORDER BY version".to_owned(),
    ))
    .await
    .expect("real migration history")
    .iter()
    .map(|row| {
        row.try_get("", "version")
            .expect("registered migration name")
    })
    .collect()
}

async fn assert_registered_username_upgrade(
    tx: &sea_orm::DatabaseTransaction,
    schema: &str,
    [initial, oauth_nonce]: [&str; 2],
) {
    use iammigration::{Migrator, MigratorTrait};
    const USERNAME: &str = "m20261123_000001_unique_username";

    let registered = Migrator::migrations();
    assert_eq!(
        registered
            .get(2)
            .expect("registered username migration")
            .name(),
        USERNAME,
        "pin the third migration as the username uniqueness boundary"
    );
    let prior: serde_json::Value = serde_json::from_str(&schema_integrity_snapshot(tx).await)
        .expect("schema snapshot before username migration");
    Migrator::up(tx, Some(1))
        .await
        .expect("apply only the registered username migration");
    assert_eq!(
        applied_migrations(tx).await,
        [initial, oauth_nonce, USERNAME],
        "later migrations must not enter the username snapshot"
    );
    let mut upgraded: serde_json::Value =
        serde_json::from_str(&schema_integrity_snapshot(tx).await)
            .expect("upgraded schema snapshot JSON");
    let indexes = upgraded["indexes"]
        .as_array_mut()
        .expect("upgraded indexes");
    let expected_index = serde_json::Value::String(format!(
        "CREATE UNIQUE INDEX users_username_unique ON {schema}.users USING btree (username)"
    ));
    let position = indexes
        .iter()
        .position(|index| index == &expected_index)
        .expect("upgrade adds the exact username uniqueness index on this schema's users table");
    indexes.remove(position);
    assert_eq!(
        prior, upgraded,
        "after accounting for that one index, all existing indexes and constraints must be unchanged"
    );
}

// G-3: compare the historical OAuth nonce upgrade before checking username uniqueness separately.
#[tokio::test]
#[serial]
async fn registered_upgrade_preserves_legacy_transactions_accounts_and_constraints() {
    use iammigration::{Migrator, MigratorTrait};
    const INITIAL: &str = "m20220101_000001_initial_schema";
    const OAUTH_NONCE: &str = "m20261108_000001_oauth_authentication_nonce";
    let registered = Migrator::migrations();
    assert_eq!(
        registered
            .first()
            .expect("registered initial migration")
            .name(),
        INITIAL,
        "G-3: pin the registered preimage migration"
    );
    assert_eq!(
        registered
            .get(1)
            .expect("registered OAuth nonce migration")
            .name(),
        OAUTH_NONCE,
        "G-3: pin the second migration as the OAuth nonce boundary"
    );
    let fixture = common::TestFixture::new(Arc::new(UpgradeDatabaseDescriptor))
        .await
        .expect("owned DB fixture without service app or automatic reset");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let tx = db.begin().await.expect("owned upgrade schema transaction");
        let schema = format!("test_nonce_upgrade_{}", Uuid::new_v4().simple());
        tx.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"))
            .await.expect("fresh schema, not a reset of an existing database");
        Migrator::up(&tx, Some(1)).await.expect("registered initial migration only");
        let before_column = tx.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS total FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='oauth_transactions' AND column_name='authentication_nonce'".to_owned()))
            .await.expect("pre-upgrade column query").expect("column count row");
        assert_eq!(before_column.try_get::<i64>("", "total").expect("column count"), 0,
            "G-3: initial migration must remain the real preimage without the nonce column");
        let user = Uuid::new_v4();
        tx.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            "INSERT INTO users(id,username) VALUES ($1,'upgrade-fixture-user')", [user.into()]))
            .await.expect("legacy user sentinel");
        tx.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            "INSERT INTO provider_tokens(user_id,provider,provider_user_id,access_token,refresh_token) VALUES ($1,'github','000042','upgrade-fixture-access','upgrade-fixture-refresh')", [user.into()]))
            .await.expect("legacy identity/token sentinel");
        tx.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            "INSERT INTO user_emails(id,user_id,email,is_primary,is_verified) VALUES ($1,$2,'upgrade-fixture@example.test',true,true)", [Uuid::new_v4().into(), user.into()]))
            .await.expect("legacy email sentinel");
        tx.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
            "INSERT INTO oauth_transactions(id,nonce_hash,state_hash,browser_nonce_hash,provider,operation,target_user_id,redirect_uri,pkce_verifier,expires_at,consumed_at)
             SELECT gen_random_uuid(),decode(repeat(lpad(to_hex(n),2,'0'),32),'hex'),decode(repeat(lpad(to_hex(n+32),2,'0'),32),'hex'),decode(repeat(lpad(to_hex(n+64),2,'0'),32),'hex'),
                'github',CASE n%3 WHEN 1 THEN 'login' WHEN 2 THEN 'link' ELSE 'relink' END,
                CASE WHEN n%3=1 THEN NULL ELSE $1::uuid END,'https://iam.example.test/callback',
                CASE WHEN n>3 THEN NULL ELSE 'upgrade-fixture-verifier' END,
                NOW()+CASE WHEN n%2=0 THEN INTERVAL '-1 minute' ELSE INTERVAL '5 minutes' END,
                CASE WHEN n>3 THEN NOW() ELSE NULL END FROM generate_series(1,6) n", [user.into()]))
            .await.expect("legacy login/link/relink active/expired/consumed rows");
        let before = upgrade_snapshot(&tx, false).await;
        let integrity = schema_integrity_snapshot(&tx).await;
        Migrator::up(&tx, Some(1)).await.expect("apply only the registered OAuth nonce migration");
        assert!(before == upgrade_snapshot(&tx, true).await,
            "G-3: upgrade must preserve UUIDs, links, tokens, emails and all legacy transaction values");
        assert!(integrity == schema_integrity_snapshot(&tx).await,
            "G-3: upgrade must preserve existing indexes and constraints");
        let column = tx.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT data_type,is_nullable,column_default FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='oauth_transactions' AND column_name='authentication_nonce'".to_owned()))
            .await.expect("upgraded column metadata").expect("G-3: registered migration added nonce");
        assert_eq!(column.try_get::<String>("", "data_type").expect("type"), "text");
        assert_eq!(column.try_get::<String>("", "is_nullable").expect("nullable"), "YES");
        assert!(column.try_get::<Option<String>>("", "column_default").expect("default").is_none());
        let rows = tx.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS total,COUNT(*) FILTER (WHERE authentication_nonce IS NULL) AS legacy_null FROM oauth_transactions".to_owned()))
            .await.expect("upgrade rows").expect("count row");
        assert_eq!(rows.try_get::<i64>("", "total").expect("rows"), 6);
        assert_eq!(rows.try_get::<i64>("", "legacy_null").expect("NULL rows"), 6);
        assert_eq!(applied_migrations(&tx).await, [INITIAL, OAUTH_NONCE],
            "G-3: later migrations must not enter the nonce snapshot");
        assert_registered_username_upgrade(&tx, &schema, [INITIAL, OAUTH_NONCE]).await;
        tx.rollback().await.expect("remove only this fixture-owned transactional schema");
    }).await;
}

fn transaction() -> OAuthTransaction {
    let nonce = Uuid::new_v4().to_string();
    let hash = iam_domain::entity::oauth_transaction::hash_oauth_bytes(nonce.as_bytes());
    OAuthTransaction {
        id: Uuid::new_v4(),
        nonce_hash: hash,
        state_hash: hash,
        browser_nonce_hash: hash,
        browser_flow_hash: None,
        provider: Provider::parse_slug("github").expect("provider slug"),
        operation: OAuthOperation::Login,
        redirect_uri: "http://127.0.0.1:8081/iam/api/auth/github/callback".into(),
        expires_at: chrono::Utc::now().timestamp() + 600,
        consumed_at: None,
        pkce_verifier: Some("fixed-test-verifier-not-a-live-credential".into()),
        authentication_nonce: Some(AUTHENTICATION_NONCE.into()),
    }
}
fn consume(record: &OAuthTransaction) -> ConsumeOAuthTransaction {
    ConsumeOAuthTransaction {
        nonce_hash: record.nonce_hash,
        state_hash: record.state_hash,
        browser_nonce_hash: record.browser_nonce_hash,
        provider: record.provider.clone(),
        operation: record.operation.clone(),
        redirect_uri: record.redirect_uri.clone(),
        expires_at: record.expires_at,
    }
}

#[tokio::test]
#[serial]
async fn e3_consume_uses_writer_lock_one_committed_capability_and_erases_db_verifier() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    let writer = Arc::new(SeaOrmOAuthTransactionWriteRepository::new(db.clone()));
    let record = transaction();
    writer.create(&record).await.expect("real transaction");
    let separate = writer_barrier::independent_writer(db.as_ref()).await;
    let persisted = separate.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT authentication_nonce=$2 AS nonce_matches, pkce_verifier=$3 AS verifier_matches FROM oauth_transactions WHERE id=$1",
        [record.id.into(), AUTHENTICATION_NONCE.into(), record.pkce_verifier.clone().into()]))
        .await.expect("G-2: independent durable BEGIN read").expect("persisted transaction");
    assert!(persisted.try_get::<bool>("", "nonce_matches").expect("durable nonce"));
    assert!(persisted.try_get::<bool>("", "verifier_matches").expect("durable verifier"));
    let (held, holder) = writer_barrier::hold(&separate, "oauth_transactions", record.id).await;
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let writer = writer.clone();
        let input = consume(&record);
        tasks.push(owned_task::spawn(async move { writer.consume(&input).await }));
    }
    writer_barrier::wait_for_blocked(db.as_ref(), holder, 2).await;
    held.commit().await.expect("release consume barrier");
    let first = tasks
        .remove(0)
        .await
        .expect("consumer one")
        .expect("writer one");
    let second = tasks
        .remove(0)
        .await
        .expect("consumer two")
        .expect("writer two");
    assert_eq!(
        usize::from(first.is_some()) + usize::from(second.is_some()),
        1
    );
    let winner = first.or(second).expect("G-2: exactly one writer result");
    assert_eq!(winner.id, record.id, "G-2: capability comes from the locked row");
    assert!(winner.authentication_nonce == record.authentication_nonce,
        "G-2: winner retains the exact original nonce, not a generated replacement");
    assert!(winner.pkce_verifier == record.pkce_verifier,
        "G-2: winner retains the original verifier");
    let row = separate.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT consumed_at IS NOT NULL AS consumed, pkce_verifier IS NULL AS erased, authentication_nonce IS NULL AS nonce_erased FROM oauth_transactions WHERE id=$1", [record.id.into()]))
        .await.expect("committed consume").expect("transaction row");
    assert!(row.try_get::<bool>("", "consumed").expect("consumed"));
    assert!(row.try_get::<bool>("", "erased").expect("erased"));
    assert!(row.try_get::<bool>("", "nonce_erased").expect("G-2: nonce erased before return"));
    assert!(writer
        .consume(&consume(&record))
        .await
        .expect("replay")
        .is_none());
    let mut expired = transaction();
    writer
        .create(&expired)
        .await
        .expect("transaction before expiry");
    expired.expires_at = chrono::Utc::now().timestamp() - 60;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE oauth_transactions SET expires_at=to_timestamp($2) WHERE id=$1",
        [
            expired.id.into(),
            f64::from(
                i32::try_from(expired.expires_at).expect("unix seconds fit i32"),
            )
            .into(),
        ],
    ))
    .await
    .expect("expire real row");
    assert!(writer
        .consume(&consume(&expired))
        .await
        .expect("expired consume")
        .is_none());
    let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT consumed_at IS NULL AS untouched, pkce_verifier IS NOT NULL AS retained, authentication_nonce=$2 AS nonce_retained FROM oauth_transactions WHERE id=$1", [expired.id.into(), AUTHENTICATION_NONCE.into()]))
        .await.expect("expired state").expect("expired row remains");
    assert!(row.try_get::<bool>("", "untouched").expect("untouched"));
    assert!(row
        .try_get::<bool>("", "retained")
        .expect("retained until purge"));
    assert!(row.try_get::<bool>("", "nonce_retained").expect("G-2: expired nonce retained until cleanup"));
    }).await;
}

// G-2: each mismatch must preserve BOTH secrets and leave a later authentic
// consume possible. A false-positive WHERE predicate would burn the valid row.
#[tokio::test]
#[serial]
async fn mismatched_bindings_preserve_nonce_and_verifier_until_authentic_consume() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let writer = SeaOrmOAuthTransactionWriteRepository::new(db.clone());
        let record = transaction();
        writer.create(&record).await.expect("valid BEGIN row");
        let separate = writer_barrier::independent_writer(db.as_ref()).await;
        for binding in ["nonce", "state", "browser", "provider", "operation", "redirect", "expiry"] {
            let mut input = consume(&record);
            match binding {
                "nonce" => input.nonce_hash[0] ^= 1,
                "state" => input.state_hash[0] ^= 1,
                "browser" => input.browser_nonce_hash[0] ^= 1,
                "provider" => input.provider = Provider::parse_slug("gitlab").expect("provider"),
                "operation" => input.operation = OAuthOperation::Link { user_id: Uuid::new_v4() },
                "redirect" => input.redirect_uri.push_str("?untrusted=1"),
                "expiry" => input.expires_at -= 1,
                _ => unreachable!("fixed binding cases"),
            }
            assert!(writer.consume(&input).await.expect("mismatched consume").is_none(),
                "G-2: mismatched {binding} must not consume");
            let row = separate.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "SELECT consumed_at IS NULL AS untouched, authentication_nonce=$2 AS nonce_retained, pkce_verifier=$3 AS verifier_retained FROM oauth_transactions WHERE id=$1",
                [record.id.into(), AUTHENTICATION_NONCE.into(), record.pkce_verifier.clone().into()]))
                .await.expect("independent mismatch read").expect("row retained");
            for column in ["untouched", "nonce_retained", "verifier_retained"] {
                assert!(row.try_get::<bool>("", column).expect("binding invariant"),
                    "G-2: {binding} mismatch violated {column}");
            }
        }
        assert!(ConsumedOAuthTransaction::consume(&writer, consume(&record)).await.is_ok(),
            "G-2: authentic callback still obtains a capability after all mismatches");
    }).await;
}

// G-3 / contract §4 Q-2: refuse only AFTER committed consume/purge, never
// synthesize a nonce or retain the verifier for another callback.
#[tokio::test]
#[serial]
async fn legacy_and_corrupt_nonce_are_committed_and_purged_before_capability_refusal() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let writer = SeaOrmOAuthTransactionWriteRepository::new(db.clone());
        let separate = writer_barrier::independent_writer(db.as_ref()).await;
        let cases = [
            ("legacy NULL", None),
            ("empty", Some("")),
            ("short", Some("not-a-32-byte-nonce")),
            ("wrong alphabet", Some("+AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")),
            ("padding", Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")),
            ("noncanonical trailing bits", Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB")),
        ];
        for (case, nonce) in cases {
            let record = transaction();
            writer.create(&record).await.expect("valid BEGIN before fixture corruption");
            // Explicit fixture corruption also supports writers that require a
            // nonce for new BEGINs; legacy NULL is not a new production default.
            db.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "UPDATE oauth_transactions SET authentication_nonce=$2 WHERE id=$1",
                [record.id.into(), nonce.map(str::to_owned).into()]))
                .await.expect("arrange legacy/corrupt fixture row");
            let result = ConsumedOAuthTransaction::consume(&writer, consume(&record)).await;
            assert!(matches!(result, Err(OAuthTransactionError::InvalidTransaction)),
                "G-3: {case} must not grant a callback capability");
            let row = separate.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
                "SELECT consumed_at IS NOT NULL AS consumed, authentication_nonce IS NULL AS nonce_erased, pkce_verifier IS NULL AS verifier_erased FROM oauth_transactions WHERE id=$1",
                [record.id.into()])).await.expect("independent post-refusal read").expect("replay marker retained");
            for column in ["consumed", "nonce_erased", "verifier_erased"] {
                assert!(row.try_get::<bool>("", column).expect("legacy invariant"),
                    "G-3: {case} violated committed {column}");
            }
            assert!(matches!(
                ConsumedOAuthTransaction::consume(&writer, consume(&record)).await,
                Err(OAuthTransactionError::InvalidTransaction)
            ), "G-3: {case} replay must remain denied");
            assert!(writer.consume(&consume(&record)).await.expect("writer replay").is_none(),
                "G-3: {case} leaves no consumable writer row");
        }
    }).await;
}

#[tokio::test]
#[serial]
async fn e4_initial_schema_refuses_two_active_platform_keys() {
    use iammigration::{MigratorTrait, SchemaManager};
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
    let tx = fixture
        .db()
        .begin()
        .await
        .expect("fixture schema transaction");
    let schema = format!("test_auth_migration_{}", Uuid::new_v4().simple());
    tx.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"))
        .await.expect("isolated initial schema");
    let migration = iammigration::Migrator::migrations()
        .into_iter()
        .find(|m| m.name() == "m20220101_000001_initial_schema")
        .expect("actual migration registered");
    migration.up(&SchemaManager::new(&tx)).await.expect("actual initial schema");
    let result = tx.execute_unprepared("INSERT INTO signing_keys(id,kid,algorithm,trust_scope,issuer,provider_type,provider_key_ref,public_key,status) SELECT gen_random_uuid(), 'test-platform-' || n::text, 'RS256', 'platform', 'https://iam.example.test/iam', 'pem_file', 'test-ref', 'test-public-key', 'active' FROM generate_series(1,2) AS n").await;
    let correct_failure = result
        .as_ref()
        .err()
        .is_some_and(|e| e.to_string().contains("signing_keys_one_active_platform"));
    tx.rollback()
        .await
        .expect("remove fixture-owned schema even on failed migration");
    assert!(
        correct_failure,
        "initial schema must enforce one active platform key, not fail on an unrelated constraint"
    );
    }).await;
}

#[tokio::test]
#[serial]
async fn e4_login_target_check_rejects_real_existing_user_target() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    let user = DbFixtures::user()
        .arthur()
        .commit(db.clone())
        .await
        .expect("existing target");
    let tx = db.begin().await.expect("CHECK transaction");
    let result = tx.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "INSERT INTO oauth_transactions(id,nonce_hash,state_hash,browser_nonce_hash,provider,operation,target_user_id,redirect_uri,expires_at) VALUES ($1,$2,$3,$4,'github','login',$5,'http://127.0.0.1/callback',NOW()+INTERVAL '10 minutes')",
        [Uuid::new_v4().into(), vec![1u8;32].into(), vec![2u8;32].into(), vec![3u8;32].into(), user.id().into()])).await;
    let check_failure = result
        .as_ref()
        .err()
        .is_some_and(|e| e.to_string().contains("check constraint"));
    tx.rollback().await.expect("rollback invalid fixture row");
    assert!(
        check_failure,
        "Login with target must fail CHECK, not FK or missing schema"
    );
    }).await;
}

#[tokio::test]
#[serial]
async fn e5_stale_registration_password_cannot_write_username() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
    let db = fixture.db();
    let user = DbFixtures::user()
        .password_hash("current-writer-password-proof")
        .commit(db.clone())
        .await
        .expect("incomplete account");
    assert!(user.username().is_none());
    let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
    let result = writer
        .complete_registration(
            user.id(),
            Some("pre-reset-stale-proof".into()),
            "mustnotpersist".into(),
            0,
        )
        .await;
    assert!(matches!(
        result,
        Err(iam_domain::error::DomainError::InvalidToken)
    ));
    let row = db.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT username IS NULL AS unchanged, (SELECT COUNT(*) FROM iam_browser_session_admission WHERE user_id=$1) AS sessions FROM users WHERE id=$1", [user.id().into()]))
        .await.expect("registration effects").expect("user row");
    assert!(row.try_get::<bool>("", "unchanged").expect("username"));
    assert_eq!(row.try_get::<i64>("", "sessions").expect("sessions"), 0);
    }).await;
}

#[tokio::test]
#[serial]
async fn registration_writer_maps_username_collision_without_changing_account_or_issuing_session() {
    use iam_domain::error::DomainError;
    use iam_infra::repository::entity::users::Entity as Users;
    use sea_orm::EntityTrait;

    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let claimed = "claimed-registration-name";
        let owner = DbFixtures::user()
            .username(claimed)
            .commit(db.clone())
            .await
            .expect("username owner");
        let applicant = DbFixtures::user()
            .password_hash("registration-writer-fixture-hash")
            .commit(db.clone())
            .await
            .expect("incomplete account");
        DbFixtures::user_email()
            .primary_verified(applicant.id())
            .with_verified(false)
            .commit(db.clone())
            .await
            .expect("primary address");
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone())
            .with_delivery(Some(delivery_envelope::fixture_key().public_key()));
        // Bypass the availability probe: the same collision can occur after a successful probe.
        let result = writer
            .complete_registration(
                applicant.id(),
                applicant.model().password_hash.clone(),
                claimed.into(),
                0,
            )
            .await;
        assert!(matches!(result, Err(DomainError::UsernameTaken)));
        for account in [&owner, &applicant] {
            let saved = Users::find_by_id(account.id())
                .one(db.as_ref())
                .await
                .expect("read persisted user after refusal")
                .expect("user still exists");
            assert!(&saved == account.model(), "refusal changed an account");
        }
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT COUNT(*) AS total FROM iam_browser_session_admission WHERE user_id=$1",
                [applicant.id().into()],
            ))
            .await
            .expect("read sessions after refusal")
            .expect("session count row");
        assert_eq!(row.try_get::<i64>("", "total").expect("session count"), 0);

        // The same writer and account succeed when only the requested name changes.
        let recovered = writer
            .complete_registration(
                applicant.id(),
                applicant.model().password_hash.clone(),
                "available-registration-name".into(),
                0,
            )
            .await
            .expect("complete registration with a free username");
        assert_eq!(
            recovered.username.as_deref(),
            Some("available-registration-name")
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn unavailable_sealing_rolls_back_registration_and_preserves_the_previous_digest() {
    let (fixture, _, _) = Box::pin(common::setup_test_server())
        .await
        .expect("Postgres harness");
    fixture_cleanup::run(&fixture, async {
        let db = fixture.db();
        let user = DbFixtures::user()
            .password_hash("synthetic-draft-proof")
            .commit(db.clone())
            .await
            .unwrap();
        let address = DbFixtures::user_email()
            .primary_verified(user.id())
            .with_verified(false)
            .commit(db.clone())
            .await
            .unwrap();
        let before = DbFixtures::email_verification()
            .email(address.email())
            .verification_token("synthetic-previous-proof")
            .commit(db.clone())
            .await
            .unwrap();
        let writer = SeaOrmAuthenticationSessionWriter::new(db.clone());
        let refused = writer
            .complete_registration(
                user.id(),
                user.model().password_hash.clone(),
                "unsealedregistration".into(),
                0,
            )
            .await;
        assert!(matches!(
            refused,
            Err(iam_domain::error::DomainError::RepositoryError(_))
        ));
        assert!(before.check(db.clone()).await.unwrap());
        assert!(user.check(db.clone()).await.unwrap());
        let state = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT count(*) AS total FROM rustycog_outbox_events
              WHERE event_type='user_signed_up' AND aggregate_id=$1",
                [user.id().into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.try_get::<i64>("", "total").unwrap(), 0);
    })
    .await;
}

struct LegacyEmail {
    user: Uuid,
    address: Uuid,
    occurred: chrono::DateTime<chrono::Utc>,
    expiry: chrono::DateTime<chrono::Utc>,
    signup: String,
    reset: String,
    profile: String,
}

impl LegacyEmail {
    async fn prepare(tx: &sea_orm::DatabaseTransaction) -> Result<Self, sea_orm::DbErr> {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        use chrono::{Duration, Timelike, Utc};
        use sha2::{Digest, Sha256};

        legacy_outbox::prepare(tx).await?;
        let occurred = Utc::now().with_nanosecond(0).unwrap() - Duration::minutes(1);
        // The verifier was saved before the event. Reconstructing the expiry
        // from the event timestamp would silently extend the link lifetime.
        let expiry = occurred + Duration::hours(24) - Duration::seconds(11);
        let user = Uuid::new_v4();
        let address = Uuid::new_v4();
        let signup = Uuid::new_v4().to_string();
        let reset = "4sYNtheTic7tOkEn".repeat(2);
        let fragment = URL_SAFE_NO_PAD.encode([17_u8; 32]);
        let profile = format!("https://app.example.test/profile/verify-email#{fragment}");
        for (sql, params) in [
            (
                "INSERT INTO users (id,username) VALUES ($1,'original')",
                vec![user.into()],
            ),
            (
                "INSERT INTO user_emails (id,user_id,email,is_primary)
                 VALUES ($1,$2,'Original@example.test',true)",
                vec![address.into(), user.into()],
            ),
            (
                "INSERT INTO user_email_verification (id,email,verification_token,expires_at)
                 VALUES (gen_random_uuid(),'Original@example.test',$1,$2)",
                vec![signup.as_str().into(), expiry.into()],
            ),
            (
                "INSERT INTO password_reset_tokens (id,user_id,token_hash,expires_at)
                 VALUES (gen_random_uuid(),$1,$2,$3)",
                vec![
                    user.into(),
                    format!("{:x}", Sha256::digest(reset.as_bytes())).into(),
                    expiry.into(),
                ],
            ),
            (
                "INSERT INTO profile_email_verifications
                   (address_id,user_id,email,token_digest,issued_at,expires_at)
                 VALUES ($1,$2,'Original@example.test',$3,$4,$5)",
                vec![
                    address.into(),
                    user.into(),
                    Sha256::digest(fragment.as_bytes()).to_vec().into(),
                    (expiry - Duration::hours(24)).into(),
                    expiry.into(),
                ],
            ),
        ] {
            tx.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                params,
            ))
            .await?;
        }
        Ok(Self {
            user,
            address,
            occurred,
            expiry,
            signup,
            reset,
            profile,
        })
    }

    fn events(&self) -> Vec<legacy_outbox::Event> {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
        use legacy_outbox::Event;
        use serde_json::json;

        let mut events = Vec::new();
        let other_profile = format!(
            "https://app.example.test/profile/verify-email#{}",
            URL_SAFE_NO_PAD.encode([18_u8; 32])
        );
        for (kind, field, proof, replaced) in [
            (
                "user_signed_up",
                "verification_token",
                &self.signup,
                Uuid::new_v4().to_string(),
            ),
            (
                "password_reset_requested",
                "reset_token",
                &self.reset,
                "aB1x".repeat(8),
            ),
            (
                "profile_email_verification_requested",
                "verification_url",
                &self.profile,
                other_profile,
            ),
        ] {
            for (status, token) in [
                ("pending", proof),
                ("pending", &replaced),
                ("published", proof),
            ] {
                let mut fields = json!({"email": "Original@example.test", "user_id": self.user});
                fields[field] = json!(token);
                if kind == "user_signed_up" {
                    fields["username"] = json!("original");
                    fields["email_verified"] = json!(false);
                    fields["verification_url"] = json!("/verify-email");
                } else if kind == "password_reset_requested" {
                    fields["expires_at"] = json!(self.expiry);
                }
                events.push(Event {
                    kind,
                    aggregate: self.user,
                    status,
                    occurred_at: self.occurred,
                    fields,
                });
            }
        }
        // Verified signups have neither a proof nor a link expiry. The last
        // record is deliberately on the next page for the rollback control.
        while events.len() < 129 {
            let user = Uuid::new_v4();
            events.push(Event {
                kind: "user_signed_up",
                aggregate: user,
                occurred_at: self.occurred,
                status: "pending",
                fields: json!({
                    "user_id": user, "email": format!("{user}@example.test"),
                    "username": "verified", "email_verified": true,
                    "verification_token": null, "verification_url": null,
                }),
            });
        }
        events
    }

    fn assert_deliveries(&self, payloads: &[serde_json::Value]) {
        use delivery_envelope::{open_fixture, Purpose};
        use serde_json::json;

        assert_eq!(payloads.len(), 129);
        let (triples, _) = payloads[..9].as_chunks::<3>();
        for (triple, (purpose, proof)) in triples.iter().zip([
            (Purpose::SignUp, &self.signup),
            (Purpose::PasswordReset, &self.reset),
            (Purpose::ProfileVerification, &self.profile),
        ]) {
            for (index, payload) in triple.iter().enumerate() {
                let data = payload.get("data").unwrap_or(payload);
                assert_eq!(data["delivery"]["issued_at"], self.occurred.timestamp());
                let result = open_fixture(payload, purpose);
                if index == 0 {
                    assert_eq!(result.unwrap().as_str(), proof);
                    assert_eq!(
                        data["delivery"]["not_after"],
                        self.occurred.timestamp() + 900
                    );
                } else {
                    assert!(result.is_err());
                    assert_eq!(data["delivery"]["not_after"], self.occurred.timestamp());
                }
                if index != 1 || purpose == Purpose::PasswordReset {
                    assert_eq!(data["expires_at"], json!(self.expiry));
                }
            }
        }
        for payload in &payloads[9..] {
            let data = &payload["data"];
            assert_eq!(data["email_verified"], true);
            assert!(data.get("delivery").is_none() && data.get("expires_at").is_none());
        }
    }
}

#[tokio::test]
#[serial]
async fn legacy_verification_link_still_matches_once_and_cannot_follow_a_replaced_address() {
    use iam_domain::entity::email_verification::EmailVerification;
    use sha2::{Digest, Sha256};

    let fixture = common::TestFixture::new(Arc::new(UpgradeDatabaseDescriptor))
        .await
        .unwrap();
    fixture_cleanup::run(&fixture, async {
        let tx = fixture.db().begin().await.unwrap();
        let old = LegacyEmail::prepare(&tx).await.unwrap();
        legacy_outbox::seed(&tx, old.events()).await.unwrap();
        let payloads = legacy_outbox::upgrade_twice(&tx).await.unwrap();
        old.assert_deliveries(&payloads);
        let fragment = old.profile.split_once('#').unwrap().1;
        let unchanged = tx.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS intact FROM password_reset_tokens t
              JOIN profile_email_verifications p ON p.user_id=t.user_id
             WHERE t.user_id=$1 AND p.address_id=$2 AND t.token_hash=$3 AND p.token_digest=$4
               AND t.expires_at=$5 AND p.expires_at=$5 AND t.used_at IS NULL AND p.confirmed_at IS NULL",
            [old.user.into(), old.address.into(), format!("{:x}", Sha256::digest(old.reset.as_bytes())).into(),
             Sha256::digest(fragment.as_bytes()).to_vec().into(), old.expiry.into()],
        )).await.unwrap().unwrap();
        assert_eq!(unchanged.try_get::<i64>("", "intact").unwrap(), 1);
        let live = || Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT count(*) AS live FROM user_email_verification v
               JOIN user_emails e ON e.id=v.address_id AND e.user_id=v.user_id
                AND e.email=v.email WHERE token_digest=$1 AND consumed_at IS NULL AND expires_at>now()
                AND v.user_id=$2 AND v.address_id=$3 AND expires_at=$4",
            [EmailVerification::digest(&old.signup).into(), old.user.into(), old.address.into(),
             old.expiry.into()],
        );
        let before = tx.query_one_raw(live()).await.unwrap().unwrap();
        assert_eq!(before.try_get::<i64>("", "live").unwrap(), 1);
        tx.execute_unprepared("UPDATE user_emails SET email='Changed@example.test';
            UPDATE user_emails SET email='Original@example.test';").await.unwrap();
        let after = tx.query_one_raw(live()).await.unwrap().unwrap();
        assert_eq!(after.try_get::<i64>("", "live").unwrap(), 0);
        tx.rollback().await.unwrap();
    }).await;
}

#[tokio::test]
#[serial]
async fn unverified_signup_without_proof_rolls_back_the_whole_upgrade() {
    let fixture = common::TestFixture::new(Arc::new(UpgradeDatabaseDescriptor))
        .await
        .unwrap();
    fixture_cleanup::run(&fixture, async {
        let tx = fixture.db().begin().await.unwrap();
        let old = LegacyEmail::prepare(&tx).await.unwrap();
        let mut events = old.events();
        let invalid = events.last_mut().unwrap();
        invalid.fields["email_verified"] = serde_json::json!(false);
        invalid.fields["email"] = serde_json::json!("missing-proof@example.test");
        legacy_outbox::seed(&tx, events).await.unwrap();
        let before = legacy_outbox::snapshot(&tx).await.unwrap();
        let migrations = applied_migrations(&tx).await;
        let error = legacy_outbox::upgrade(&tx).await.expect_err("missing signup proof");
        assert!(matches!(error, sea_orm::DbErr::Custom(ref message)
            if message == "Cannot seal v1 delivery; verify IAM_DELIVERY_PUBLIC_KEY and the historical event schema"));
        // The registered migrator owns the nested transaction. No manual
        // rollback between its failure and these observations.
        assert_eq!(before, legacy_outbox::snapshot(&tx).await.unwrap());
        assert_eq!(applied_migrations(&tx).await, migrations);
        let row = tx.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
            "SELECT verification_token,expires_at FROM user_email_verification
             WHERE email='Original@example.test'")).await.unwrap().unwrap();
        assert_eq!(row.try_get::<String>("", "verification_token").unwrap(), old.signup);
        assert_eq!(row.try_get::<chrono::DateTime<chrono::Utc>>("", "expires_at").unwrap(), old.expiry);
        tx.rollback().await.unwrap();
    }).await;
}

#[tokio::test]
#[serial]
async fn cleanup_cap_skip_locked_and_two_replicas_preserve_valid_transactions() {
    // Only the purgers invoked below should compete for these expired rows.
    // The full IAM listener also starts a periodic purge worker.
    let fixture = Box::pin(common::TestFixture::new(Arc::new(
        common::IAMRustyTestDescriptor,
    )))
    .await
    .expect("migrated PostgreSQL fixture");
    let db = fixture.db();
    let writer = Arc::new(SeaOrmOAuthTransactionWriteRepository::new(db.clone()));
    let mut expired_ids = Vec::new();
    for consumed in [false, true, false] {
        let record = transaction();
        writer.create(&record).await.expect("real BEGIN row");
        if consumed {
            assert!(writer
                .consume(&consume(&record))
                .await
                .expect("consume")
                .is_some());
        }
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE oauth_transactions SET expires_at=NOW()-INTERVAL '1 minute' WHERE id=$1",
            [record.id.into()],
        ))
        .await
        .expect("expire fixture row");
        expired_ids.push(record.id);
    }
    let valid = transaction();
    writer.create(&valid).await.expect("valid BEGIN");
    let valid_consumed = transaction();
    writer
        .create(&valid_consumed)
        .await
        .expect("valid consumed BEGIN");
    writer
        .consume(&consume(&valid_consumed))
        .await
        .expect("valid consume");
    for cap in [0, 1001, u32::MAX] {
        assert!(matches!(
            writer.purge_expired(cap).await,
            Err(OAuthTransactionError::InvalidTransaction)
        ));
    }
    let separate = writer_barrier::independent_writer(db.as_ref()).await;
    let (held, _) = writer_barrier::hold(&separate, "oauth_transactions", expired_ids[0]).await;
    let (one, two) = tokio::join!(writer.purge_expired(1), writer.purge_expired(1));
    assert_eq!(
        one.expect("purger one") + two.expect("purger two"),
        2,
        "cooperating bounded purgers must skip the locked expired row"
    );
    held.commit().await.expect("release expired row");
    assert_eq!(writer.purge_expired(1).await.expect("remaining batch"), 1);
    let row = db.query_one_raw(Statement::from_string(DatabaseBackend::Postgres,
        "SELECT COUNT(*) AS total, COUNT(*) FILTER (WHERE expires_at<=clock_timestamp()) AS expired FROM oauth_transactions".to_owned()))
        .await.expect("purge effects").expect("count row");
    assert_eq!(row.try_get::<i64>("", "total").expect("valid rows"), 2);
    assert_eq!(
        row.try_get::<i64>("", "expired")
            .expect("expired rows/verifiers"),
        0
    );
    // G-3: bounded cleanup removes whole expired rows, but neither strips the
    // valid BEGIN's secrets nor restores the valid consumed row's secrets.
    let row = separate.query_one_raw(Statement::from_sql_and_values(DatabaseBackend::Postgres,
        "SELECT (SELECT authentication_nonce=$3 AND pkce_verifier IS NOT NULL AND consumed_at IS NULL FROM oauth_transactions WHERE id=$1) AS valid_retained,
                (SELECT authentication_nonce IS NULL AND pkce_verifier IS NULL AND consumed_at IS NOT NULL FROM oauth_transactions WHERE id=$2) AS consumed_purged",
        [valid.id.into(), valid_consumed.id.into(), AUTHENTICATION_NONCE.into()]))
        .await.expect("G-3: independent post-cleanup secrets read").expect("valid row states");
    assert!(row
        .try_get::<bool>("", "valid_retained")
        .expect("G-3: valid secrets retained"));
    assert!(row
        .try_get::<bool>("", "consumed_purged")
        .expect("G-3: consumed secrets stay erased"));
    assert!(writer
        .consume(&consume(&valid))
        .await
        .expect("valid preserved")
        .is_some());
    assert!(writer
        .consume(&consume(&valid_consumed))
        .await
        .expect("valid consumed replay")
        .is_none());
}

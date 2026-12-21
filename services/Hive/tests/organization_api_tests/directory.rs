//! Browser authorization through real Hive, PostgreSQL and `OpenFGA`.
//! Independent IAM and `WorkConnect` peers are scripted in this test.
use super::{common, create_scoped_role_test_organization, with_organization_oracle_cleanup};
use async_trait::async_trait;
use common::{
    browser_subject, BrowserRequest as _, Permission, ResourceRef, TestOpenFga, PLATFORM_ISSUER,
};
use hive_domain::port::{
    directory::{
        Action, Binding, DirectoryClient, Group, Intent, LinkEvidence, LinkLookup, Person, Preview,
        Proposal, Reply, Request, Scope, SourceKind,
    },
    repository::directory_enrollment::{EnrollmentError as Error, IamFenceAcknowledgement},
    service::directory_enrollment::IamEnrollmentFence,
};
use reqwest::{Client, StatusCode};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;
use std::sync::{
    atomic::{AtomicBool, AtomicI32, Ordering},
    Arc, OnceLock,
};
use uuid::Uuid;

struct Peers {
    target: Uuid,
    manual: Uuid,
    manual_person: Uuid,
    group: Uuid,
    person: Uuid,
    connection: Uuid,
    claimed: OnceLock<Intent>,
    unavailable: AtomicBool,
    linked: AtomicBool,
    revision: AtomicI32,
    blocked: AtomicBool,
    member: AtomicBool,
    unresolved: AtomicBool,
    approved: OnceLock<Uuid>,
}

impl Peers {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            target: Uuid::new_v4(),
            manual: Uuid::new_v4(),
            manual_person: Uuid::new_v4(),
            group: Uuid::new_v4(),
            person: Uuid::new_v4(),
            connection: Uuid::new_v4(),
            claimed: OnceLock::new(),
            unavailable: AtomicBool::new(false),
            linked: AtomicBool::new(true),
            revision: AtomicI32::new(1),
            blocked: AtomicBool::new(false),
            member: AtomicBool::new(true),
            unresolved: AtomicBool::new(false),
            approved: OnceLock::new(),
        })
    }
}

#[async_trait]
impl IamEnrollmentFence for Peers {
    async fn close_s01(
        &self,
        intent: IamFenceAcknowledgement,
    ) -> Result<IamFenceAcknowledgement, Error> {
        Ok(intent)
    }

    async fn confirmed_link(&self, query: LinkLookup) -> Result<Option<LinkEvidence>, Error> {
        if query.connection_id != self.connection {
            return Err(Error::Denied);
        }
        Ok(([self.target, self.manual].contains(&query.subject)
            && query.issuer == PLATFORM_ISSUER
            && self.linked.load(Ordering::SeqCst))
        .then(|| LinkEvidence {
            subject_digest: if query.subject == self.target {
                "a"
            } else {
                "b"
            }
            .repeat(43),
            revision: self.revision.load(Ordering::SeqCst),
        }))
    }
}

#[async_trait]
impl DirectoryClient for Peers {
    async fn execute(&self, request: &Request) -> Result<Reply, Error> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(Error::Unavailable);
        }
        let mut person = None;
        let mut preview = None;
        let mut permit = None;
        let mut applied = None;
        match &request.action {
            Action::Enroll { intent, .. } => {
                if self.claimed.get_or_init(|| *intent) != intent {
                    return Err(Error::Conflict);
                }
            }
            Action::Access {
                subject_digest,
                prior,
                target,
            } if subject_digest.is_some() || prior.is_some() => {
                assert!(target.is_some_and(|t| t.association_revision > 0 && !t.reference.is_nil()));
                let manual = prior == &Some(self.manual_person)
                    || subject_digest
                        .as_deref()
                        .is_some_and(|s| s.starts_with('b'));
                person = Some(Person {
                    id: if manual {
                        self.manual_person
                    } else {
                        self.person
                    },
                    active: true,
                    matched: subject_digest.is_some(),
                    blocked: self.blocked.load(Ordering::SeqCst),
                    groups: if self.member.load(Ordering::SeqCst) {
                        [self.group].into()
                    } else {
                        std::collections::BTreeSet::new()
                    },
                });
            }
            Action::Review {
                proposal: Proposal::Recovery { person },
                ..
            } => {
                assert_eq!(*person, self.manual_person);
                preview = Some(Preview {
                    id: Uuid::new_v4(),
                    revision: 9,
                    affected: 1,
                });
            }
            Action::Approve { permit, .. } => {
                self.approved.set(*permit).expect("one approval");
                self.unresolved.store(true, Ordering::SeqCst);
                return Err(Error::Unavailable);
            }
            Action::Retire { permit: id } => {
                if self.unresolved.load(Ordering::SeqCst) {
                    return Err(Error::Unavailable);
                }
                assert_eq!(self.approved.get(), Some(id));
                permit = Some(*id);
                applied = Some(10);
            }
            _ => {}
        }
        let scope = Scope {
            organization: request.organization,
            population: request.population,
            source: request.profile,
        };
        Ok(Reply {
            binding: Binding {
                scope,
                kind: SourceKind::Scim,
                enabled: true,
                epoch: 1,
                config: 1,
                fingerprint: [2; 32],
            },
            connection: Some(self.connection),
            login_issuer: Some("https://work.example/orion".into()),
            enrollment: self.claimed.get().copied(),
            cursor: 9,
            revision: applied.unwrap_or(9),
            state: "complete".into(),
            report: None,
            groups: vec![Group {
                id: self.group,
                label: "Administrators".into(),
            }],
            person,
            preview,
            permit,
            applied,
        })
    }
}

#[tokio::test]
#[serial]
async fn fresh_admin_decision_precedes_one_shared_organization_read_budget() {
    let (mut fixture, _, _, fga) = common::setup_direct_test_server().await.unwrap();
    let peers = Peers::new();
    let adapters = hive_setup::HiveOutboundOverrides {
        iam_enrollment_fence: Some(peers.clone()),
        directory: Some(peers),
        ..Default::default()
    };
    let budget = hive_infra::organization_admission::Client::fixture(1, 1);
    let (url, client) = common::with_directory_budget(&mut fixture, adapters, budget)
        .await
        .unwrap();
    with_organization_oracle_cleanup(&fixture, async {
        let owner = Uuid::new_v4();
        let first = create_scoped_role_test_organization(&client, &url, &owner, "first").await;
        let other = create_scoped_role_test_organization(&client, &url, &owner, "second").await;
        let base = format!("{url}/api/organizations/{}", first.id);
        let read = |suffix: &str| client.get(format!("{base}/{suffix}")).browser_as(owner);
        let before = read("directory-provisioning").send().await.unwrap();
        assert_eq!(before.status(), StatusCode::FORBIDDEN);
        grant(&fga, owner, first.id, Permission::Admin).await;
        grant(&fga, owner, other.id, Permission::Read).await;
        let report = read("directory-provisioning").send().await.unwrap();
        assert_eq!(report.status(), StatusCode::OK);
        for suffix in ["members", "roles", "work-connections", "protection"] {
            let reply = read(suffix).send().await.unwrap();
            assert_eq!(reply.status(), StatusCode::TOO_MANY_REQUESTS, "{suffix}");
            let delay: u32 = reply.headers()["retry-after"]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!((1..=60).contains(&delay));
        }
        for path in [format!("/{}", other.id), String::new()] {
            let response = client
                .get(format!("{url}/api/organizations{path}"))
                .browser_as(owner)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn explicit_rules_and_withdrawals_override_a_live_cached_grant_only_in_the_selected_org() {
    let (mut fixture, _, _, fga) = common::setup_direct_test_server()
        .await
        .expect("Hive fixture");
    let peers = Peers::new();
    let adapters = hive_setup::HiveOutboundOverrides {
        iam_enrollment_fence: Some(peers.clone()),
        directory: Some(peers.clone()),
        ..Default::default()
    };
    let (url, client) = common::with_directory_peers(&mut fixture, adapters)
        .await
        .expect("directory listener");
    with_organization_oracle_cleanup(&fixture, async {
        let owner = Uuid::new_v4();
        let org = create_scoped_role_test_organization(&client, &url, &owner, "managed").await;
        let other = create_scoped_role_test_organization(&client, &url, &owner, "unrelated").await;
        let base = format!("{url}/api/organizations/{}", org.id);
        let endpoint = format!("{base}/directory-provisioning");
        let admin = |body: Value| client.post(&endpoint).browser_as(owner).json(&body);
        let enrollment = json!({"action":"enroll","enrollment_id":Uuid::new_v4(),
            "profile_id":Uuid::new_v4(),"binding_id":Uuid::new_v4()});
        assert_eq!(admin(enrollment.clone()).send().await.unwrap().status(), StatusCode::FORBIDDEN);
        grant(&fga, owner, org.id, Permission::Admin).await;
        let report = || client.get(&endpoint).browser_as(owner);
        assert_eq!(report().send().await.unwrap().json::<Value>().await.unwrap(),
            json!({"result":"enrollment","pending":null}));
        for _ in 0..2 {
            let reply = admin(enrollment.clone()).send().await.unwrap();
            assert_eq!(reply.status(), StatusCode::OK);
            assert_eq!(reply.json::<Value>().await.unwrap()["result"], "managed");
        }
        let current = report().send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(current["result"], "status");
        assert_eq!(current["kind"], "Scim");
        assert_eq!(current["profile_id"], enrollment["profile_id"]);
        assert_eq!(current["binding_id"], enrollment["binding_id"]);
        assert_eq!(current["pending_approval"], false);
        let preview = json!({"action":"preview","mapping":{"group_id":peers.group,"project_id":null,"access":"read"}});
        let response = client.post(&endpoint).browser_as(peers.target).json(&preview).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let pending = admin(preview).send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(pending["rule"]["confirmed"], false);
        read(&client, &base, peers.target, StatusCode::FORBIDDEN).await;
        let confirm = json!({"action":"confirm","preview_id":pending["rule"]["id"]});
        assert_eq!(admin(confirm).send().await.unwrap().status(), StatusCode::OK);
        read(&client, &base, peers.target, StatusCode::OK).await;
        peers.member.store(false, Ordering::SeqCst);
        read(&client, &base, peers.target, StatusCode::FORBIDDEN).await;
        // A separate principal warms an actual allow, independently of the
        // previous target's cached negative decision.
        grant(&fga, peers.manual, org.id, Permission::Read).await;
        grant(&fga, peers.manual, other.id, Permission::Read).await;
        for id in [org.id, other.id] {
            super::insert_qualified_oracle_member(fixture.db().as_ref(), id, peers.manual, PLATFORM_ISSUER, "active").await;
        }
        visible_memberships(&client, &url, peers.manual, &[org.id, other.id]).await;
        read(&client, &base, peers.manual, StatusCode::OK).await;
        peers.unavailable.store(true, Ordering::SeqCst);
        read(&client, &base, peers.manual, StatusCode::FORBIDDEN).await;
        peers.unavailable.store(false, Ordering::SeqCst);
        peers.blocked.store(true, Ordering::SeqCst);
        peers.member.store(true, Ordering::SeqCst);
        read(&client, &base, peers.target, StatusCode::FORBIDDEN).await;
        read(&client, &base, peers.manual, StatusCode::FORBIDDEN).await;
        peers.linked.store(false, Ordering::SeqCst);
        read(&client, &base, peers.manual, StatusCode::FORBIDDEN).await;
        read(&client, &format!("{url}/api/organizations/{}",other.id), peers.manual, StatusCode::OK).await;
        visible_memberships(&client, &url, peers.manual, &[other.id]).await;
        let target = json!({"action":"check_withdrawal","issuer":PLATFORM_ISSUER,"subject":peers.manual});
        let status = admin(target.clone())
            .send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(status["effective"], true);
        assert_eq!(status["associated"], false);
        // A previous positive report cannot stand in for live withdrawal evidence.
        peers.unavailable.store(true, Ordering::SeqCst);
        let unknown = admin(target.clone()).send().await.unwrap();
        assert_eq!(unknown.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(unknown.bytes().await.unwrap().is_empty());
        peers.unavailable.store(false, Ordering::SeqCst);
        let restored = admin(target).send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(restored["effective"], true);
        uncertain_approval(&fixture, &client, &endpoint, org.id, owner, &peers).await;
    }).await;
}

async fn visible_memberships(client: &Client, url: &str, user: Uuid, expected: &[Uuid]) {
    let expected = expected
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    for path in [
        "?page_size=100",
        "/search?query=Scoped%20roles&page_size=100",
    ] {
        let response = client
            .get(format!("{url}/api/organizations{path}"))
            .browser_as(user)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let listed = response
            .json::<super::OrganizationListResponse>()
            .await
            .unwrap();
        assert_eq!(
            listed.pagination.total_items,
            Some(i64::try_from(expected.len()).unwrap())
        );
        assert!(!listed.pagination.has_next);
        assert!(listed.pagination.next_cursor.is_none());
        assert_eq!(listed.organizations.len(), expected.len());
        let ids = listed
            .organizations
            .into_iter()
            .map(|o| o.id)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ids, expected);
        let first = client
            .get(format!(
                "{url}/api/organizations{}",
                path.replace("size=100", "size=1")
            ))
            .browser_as(user)
            .send()
            .await
            .unwrap()
            .json::<super::OrganizationListResponse>()
            .await
            .unwrap();
        assert_eq!(first.organizations.len(), 1);
        assert!(expected.contains(&first.organizations[0].id));
        assert_eq!(first.pagination.has_next, expected.len() > 1);
        assert_eq!(
            first.pagination.next_cursor.as_deref(),
            (expected.len() > 1).then_some("1")
        );
        if expected.len() == 1 {
            assert_eq!(first.pagination.total_items, Some(1));
        }
    }
}

async fn uncertain_approval(
    fixture: &common::HiveTestFixture,
    client: &Client,
    endpoint: &str,
    org: Uuid,
    owner: Uuid,
    peers: &Peers,
) {
    let admin = |body: Value| client.post(endpoint).browser_as(owner).json(&body);
    let target =
        json!({"action":"review_recovery","issuer":PLATFORM_ISSUER,"subject":peers.manual});
    assert_eq!(
        admin(target.clone()).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    peers.linked.store(true, Ordering::SeqCst);
    let review = admin(target.clone())
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(review["preview"]["affected"], 1);
    let approve = json!({"action":"approve","review_id":review["preview"]["id"]});
    peers.linked.store(false, Ordering::SeqCst);
    assert_eq!(
        admin(approve.clone()).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert!(peers.approved.get().is_none());
    peers.linked.store(true, Ordering::SeqCst);
    peers.revision.store(2, Ordering::SeqCst);
    assert_eq!(
        admin(approve).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert!(peers.approved.get().is_none());
    let review = admin(target)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let approve = json!({"action":"approve","review_id":review["preview"]["id"]});
    assert_eq!(
        admin(approve.clone()).send().await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        admin(approve).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let db = fixture.db();
    let pending = || {
        db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT assignment_id FROM hive_directory_permits WHERE organization_id=$1",
            [org.into()],
        ))
    };
    let id: Uuid = pending()
        .await
        .unwrap()
        .expect("pinned grant")
        .try_get("", "assignment_id")
        .unwrap();
    let revoke = || {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM organization_member_role_permissions WHERE id=$1",
            [id.into()],
        ))
    };
    assert!(revoke().await.is_err());
    peers.unresolved.store(false, Ordering::SeqCst);
    let settled = admin(json!({"action":"settle"}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(settled["applied_revision"], 10);
    assert!(pending().await.unwrap().is_none());
    assert_eq!(revoke().await.unwrap().rows_affected(), 1);
}

async fn grant(fga: &TestOpenFga, id: Uuid, org: Uuid, permission: Permission) {
    fga.allow(
        browser_subject(id),
        permission,
        ResourceRef::new("organization", org),
    )
    .await
    .unwrap();
}

async fn read(client: &Client, url: &str, id: Uuid, expected: StatusCode) {
    let response = client.get(url).browser_as(id).send().await.unwrap();
    assert_eq!(response.status(), expected);
}

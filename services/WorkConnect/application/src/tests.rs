use super::{
    digest, Arc, Authenticator, Authorization, Bridge, Connection, Evidence, Failure, Signer,
    Transaction, TransactionRepository,
};
use async_trait::async_trait;
use std::{collections::HashMap, sync::Mutex};
use uuid::Uuid;
use work_connect_domain::port::Redirect as Upstream;

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CALLBACK: &str = "https://app.example.org/callback";

#[derive(Default)]
struct Pending(Mutex<HashMap<String, Transaction>>);

#[async_trait]
impl TransactionRepository for Pending {
    async fn insert(&self, key: &str, value: Transaction) -> Result<(), Failure> {
        let previous = self
            .0
            .lock()
            .map_err(|_| Failure::Unavailable)?
            .insert(key.into(), value);
        assert!(previous.is_none());
        Ok(())
    }

    async fn take(&self, key: &str) -> Result<Transaction, Failure> {
        self.0
            .lock()
            .map_err(|_| Failure::Unavailable)?
            .remove(key)
            .ok_or(Failure::Denied)
    }
}

struct TestPeer;

#[async_trait]
impl Authenticator for TestPeer {
    async fn start(&self) -> Result<Option<Upstream>, Failure> {
        Ok(None)
    }
    async fn authenticate(&self, _: Option<String>, evidence: Evidence) -> Result<String, Failure> {
        match evidence {
            Evidence::Directory(_, password) if password == "valid" => Ok("fixed-id".into()),
            _ => Err(Failure::Denied),
        }
    }
}

#[async_trait]
impl Signer for TestPeer {
    fn jwks(&self) -> &'static str {
        "{}"
    }
    async fn sign(
        &self,
        _: &Connection,
        subject: String,
        nonce: String,
        _: String,
    ) -> Result<String, Failure> {
        assert_eq!(nonce, digest("nonce"));
        Ok(subject)
    }
}

fn bridge(store: Arc<Pending>, org: u128) -> Bridge {
    Bridge::new(
        Connection {
            organization: Uuid::from_u128(org),
            issuer: "https://work.example.org/test".into(),
            client_id: "client".into(),
            redirect_uri: CALLBACK.into(),
        },
        "synthetic",
        Arc::new(TestPeer),
        store,
        Arc::new(TestPeer),
    )
}

fn request() -> Authorization {
    Authorization {
        client_id: "client".into(),
        redirect_uri: CALLBACK.into(),
        response_type: "code".into(),
        scope: "openid".into(),
        nonce: digest("nonce"),
        state: "opaque=1&extra".into(),
        code_challenge: digest(VERIFIER),
        code_challenge_method: "S256".into(),
    }
}

fn proof(user: &str) -> Evidence {
    Evidence::Directory(user.into(), "valid".into())
}

async fn code(client: &Bridge, user: &str) -> Result<String, Failure> {
    let start = client.begin(request()).await?;
    let url = client.finish(&start.handle, Some(proof(user))).await?;
    assert!(client
        .finish(&start.handle, Some(proof(user)))
        .await
        .is_err());
    let fields = url.query_pairs().collect::<HashMap<_, _>>();
    assert_eq!(fields["state"], "opaque=1&extra");
    assert_eq!(fields.len(), 2);
    Ok(fields["code"].to_string())
}

#[tokio::test]
async fn only_the_bound_client_can_obtain_one_result_even_with_shared_storage(
) -> Result<(), Failure> {
    let store = Arc::new(Pending::default());
    let a = bridge(store.clone(), 1);
    let b = bridge(store, 2);
    let login = code(&a, "alex").await?;
    assert!(b
        .redeem("client", "synthetic", CALLBACK, &login, VERIFIER)
        .await
        .is_err());
    assert!(a
        .redeem("client", "wrong", CALLBACK, &login, VERIFIER)
        .await
        .is_err());
    let redeem = || a.redeem("client", "synthetic", CALLBACK, &login, VERIFIER);
    let (left, right) = tokio::join!(redeem(), redeem());
    assert_ne!(left.is_ok(), right.is_ok());
    let first = left.or(right)?;
    let renamed = code(&a, "sam").await?;
    let second = a
        .redeem("client", "synthetic", CALLBACK, &renamed, VERIFIER)
        .await?;
    assert_eq!(first.id_token, second.id_token);
    assert_ne!(first.access_token, second.access_token);
    Ok(())
}

#[tokio::test]
async fn mismatched_proof_and_reused_verifier_never_issue_tokens() -> Result<(), Failure> {
    let a = bridge(Arc::default(), 1);
    let start = a.begin(request()).await?;
    assert!(a
        .finish(&start.handle, Some(Evidence::Assertion(String::new())))
        .await
        .is_err());
    let login = code(&a, "alex").await?;
    for verifier in ["wrong", VERIFIER] {
        assert!(a
            .redeem("client", "synthetic", CALLBACK, &login, verifier)
            .await
            .is_err());
    }
    Ok(())
}

#[tokio::test]
async fn refusal_and_cancel_return_only_state_and_error() -> Result<(), Failure> {
    let a = bridge(Arc::default(), 1);
    for proof in [
        None,
        Some(Evidence::Directory("alex".into(), "refused".into())),
    ] {
        let start = a.begin(request()).await?;
        let response = a.finish(&start.handle, proof).await?;
        assert_eq!(
            response.as_str(),
            "https://app.example.org/callback?state=opaque%3D1%26extra&error=access_denied"
        );
    }
    Ok(())
}

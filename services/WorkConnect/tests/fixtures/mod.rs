//! Service-local real peers. Only the SDK owns testcontainer handles.

use anyhow::{anyhow, Result};
use rand_10::{rngs::StdRng, SeedableRng};
use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use rsa::{
    pkcs8::{EncodePrivateKey, LineEnding},
    PrivateKey,
};
use rustycog::testing::{
    common::{start_service_testcontainer, OwnedTestContainer},
    testcontainers::{
        self, core::ContainerPort::Tcp, runners::AsyncRunner, GenericImage, ImageExt,
    },
};
use std::{net::TcpListener, time::Duration};
use uuid::Uuid;

pub mod oidc;
pub mod openldap;
pub mod saml_idp;

pub struct Lab {
    owned: Vec<OwnedTestContainer>,
}

impl Lab {
    pub const fn new() -> Self {
        Self { owned: Vec::new() }
    }

    pub async fn start(
        &mut self,
        role: &str,
        port: u16,
        image: testcontainers::ContainerRequest<GenericImage>,
        internal: u16,
    ) -> Result<()> {
        let name = format!("work_test-{role}-{}", Uuid::new_v4().simple());
        let request = image
            .with_container_name(&name)
            .with_mapped_port(port, Tcp(internal));
        let owned = start_service_testcontainer(request.start(), role, &name, port)
            .await
            .map_err(|_| anyhow!("fixture creation failed: {role}"))?;
        self.owned.push(owned);
        Ok(())
    }

    pub fn ready(&self) -> Result<()> {
        self.owned
            .last()
            .ok_or_else(|| anyhow!("missing fixture"))?
            .ready()
            .map_err(|_| anyhow!("fixture ledger failed"))
    }

    pub async fn writer(&mut self) -> Result<String> {
        let port = free_port()?;
        let password = Uuid::new_v4().simple().to_string();
        let image =
            GenericImage::new("postgres", "15-alpine").with_env_var("POSTGRES_PASSWORD", &password);
        self.start("postgres", port, image, 5432).await?;
        let url = format!("postgres://postgres:{password}@127.0.0.1:{port}/postgres");
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if let Ok(pool) = sqlx::PgPool::connect(&url).await {
                    if sqlx::query("SELECT 1").execute(&pool).await.is_ok() {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .map_err(|_| anyhow!("PostgreSQL readiness timeout"))?;
        self.ready()?;
        Ok(url)
    }

    pub async fn close(self) -> Result<()> {
        let mut complete = true;
        for handle in self.owned.into_iter().rev() {
            complete &= handle.stop().await.is_ok() && handle.rm().await.is_ok();
        }
        anyhow::ensure!(complete, "incomplete owned fixture cleanup");
        Ok(())
    }
}

pub fn free_port() -> Result<u16> {
    // The supervised SDK requires a nonzero port before creation. Keep it
    // outside the Windows outbound range (49152–65535): an outbound socket
    // can otherwise take the released port while the SDK inventories peers.
    for _ in 0..32 {
        let port = rand_10::random_range(20_000_u16..30_000);
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
            return Ok(listener.local_addr()?.port());
        }
    }
    Err(anyhow!("no available local fixture port"))
}

pub fn synthetic_key(seed: u64) -> Result<String> {
    let key = PrivateKey::new(&mut StdRng::seed_from_u64(seed), 2048)?;
    Ok(key.to_pkcs8_pem(LineEnding::LF)?.to_string())
}

pub struct Certificates {
    pub ca: String,
    pub leaf: String,
    pub key: String,
}

pub fn certificates(seed: u64) -> Result<Certificates> {
    let mut params = CertificateParams::new(Vec::new())?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = KeyPair::generate()?;
    let ca = params.self_signed(&root)?;
    let key = synthetic_key(seed)?;
    let pair = KeyPair::from_pem(&key)?;
    let params = CertificateParams::new(vec!["127.0.0.1".into(), "localhost".into()])?;
    let leaf = params.signed_by(&pair, &ca, &root)?;
    Ok(Certificates {
        ca: ca.pem(),
        leaf: leaf.pem(),
        key,
    })
}

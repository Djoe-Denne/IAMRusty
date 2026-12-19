use super::super::{certificates, free_port, Certificates, GenericImage, ImageExt, Lab};
use anyhow::{anyhow, Result};
use std::time::Duration;
use work_connect_domain::port::{Authenticator, Evidence};
use work_connect_infra::Directory;

pub async fn start(lab: &mut Lab, password: &str) -> Result<(String, String)> {
    let tls = certificates(101)?;
    let port = free_port()?;
    let entry = include_str!("resources/user.ldif").replace("{{password}}", password);
    let image = image(&tls)
        // The image joins files within a numbered decade into a single entry.
        // Append the self-read ACL before 69-close and keep the user separate from 00-organization.
        .with_copy_to(
            "/container/services/openldap-bootstrap/assets/ldif/config/custom/66-self.ldif",
            b"olcAccess: to attrs=entryUUID by self read by * break\n".to_vec(),
        )
        .with_copy_to(
            "/container/services/openldap-bootstrap/assets/ldif/data/custom/90-user.ldif",
            entry.into_bytes(),
        );
    lab.start("openldap", port, image, 6360).await?;
    let endpoint = format!("ldaps://127.0.0.1:{port}");
    let client = Directory::new(
        endpoint.clone(),
        "dc=example,dc=org".into(),
        tls.ca.as_bytes(),
    )?;
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let evidence = Evidence::Directory("alex".into(), password.into());
            if client.authenticate(None, evidence).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    })
    .await
    .map_err(|_| anyhow!("LDAPS bind and entryUUID readiness timeout"))?;
    lab.ready()?;
    Ok((endpoint, tls.ca))
}

pub(super) fn image(
    tls: &Certificates,
) -> rustycog::testing::testcontainers::ContainerRequest<GenericImage> {
    GenericImage::new(
        "osixia/openldap",
        "2.6.15@sha256:b804ae8b3f3e50be7315916e929ad7b21897a2f7eb3a482096967f509c61d264",
    )
    .with_env_var("OPENLDAP_BOOTSTRAP_SUFFIX", "dc=example,dc=org")
    .with_env_var("OPENLDAP_BOOTSTRAP_ORGANIZATION", "WorkConnect test")
    .with_env_var("OPENLDAP_BOOTSTRAP_TLS", "true")
    .with_copy_to(
        "/container/services/openldap/assets/certs/tls.crt",
        tls.leaf.as_bytes().to_vec(),
    )
    .with_copy_to(
        "/container/services/openldap/assets/certs/tls.key",
        tls.key.as_bytes().to_vec(),
    )
    .with_copy_to(
        "/container/services/openldap/assets/certs/ca.crt",
        tls.ca.as_bytes().to_vec(),
    )
}

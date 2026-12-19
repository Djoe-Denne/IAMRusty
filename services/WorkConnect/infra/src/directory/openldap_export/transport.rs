mod frame;

use super::wire::{bind_response, search_response, Record, SearchResponse};
use frame::{read_frame, Budget};
use ldap_client_proto::{
    BindAuthentication, BindRequest, Control, LdapMessage, LdapOperation, MessageId,
    PagedResultsControl, SearchRequest,
};
use rustls::{pki_types::ServerName, ClientConfig};
use std::{sync::Arc, time::Duration};
use tokio::{io::AsyncWriteExt, net::TcpStream};
use tokio_rustls::{client::TlsStream, TlsConnector};
use work_connect_domain::provisioning::Issue;
use zeroize::Zeroizing;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// One verified connection and one outstanding request. No driver, buffering
/// codec or queue sits between the caller and the bounded LDAP frame reader.
pub(super) struct Session {
    stream: TlsStream<TcpStream>,
    next_id: MessageId,
    budget: Budget,
}

impl Session {
    pub(super) async fn connect(
        endpoint: &url::Url,
        tls: Arc<ClientConfig>,
    ) -> Result<Self, Issue> {
        let host = match endpoint.host().ok_or(Issue::Interrupted)? {
            url::Host::Domain(name) => name.to_owned(),
            url::Host::Ipv4(ip) => ip.to_string(),
            url::Host::Ipv6(ip) => ip.to_string(),
        };
        let name = ServerName::try_from(host.clone()).map_err(|_| Issue::Interrupted)?;
        let port = endpoint.port().unwrap_or(636);
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, async {
            let tcp = TcpStream::connect((host.as_str(), port)).await?;
            TlsConnector::from(tls).connect(name, tcp).await
        })
        .await
        .map_err(|_| Issue::Interrupted)?
        .map_err(|_| Issue::Interrupted)?;
        Ok(Self {
            stream,
            next_id: MessageId::FIRST,
            budget: Budget::default(),
        })
    }

    pub(super) async fn bind(&mut self, dn: &str, secret: &[u8]) -> Result<(), Issue> {
        let id = self
            .send(
                LdapOperation::BindRequest(BindRequest {
                    version: 3,
                    name: dn.to_owned(),
                    authentication: BindAuthentication::Simple(Zeroizing::new(secret.to_vec())),
                }),
                Vec::new(),
            )
            .await?;
        let frame = read_frame(&mut self.stream, &mut self.budget).await?;
        bind_response(&frame, id)
    }

    pub(super) async fn search(
        &mut self,
        request: SearchRequest,
        attrs: &[&'static str],
        page: Option<PagedResultsControl>,
        mut collect: impl FnMut(Record<'_>) -> Result<(), Issue>,
    ) -> Result<Vec<u8>, Issue> {
        let paged = page.is_some();
        let controls = page
            .map(|page| vec![Control::new(&page, true)])
            .unwrap_or_default();
        let id = self
            .send(LdapOperation::SearchRequest(request), controls)
            .await?;
        loop {
            let frame = read_frame(&mut self.stream, &mut self.budget).await?;
            match search_response(&frame, id, attrs, paged)? {
                SearchResponse::Entry(record) => collect(record)?,
                SearchResponse::Done(cookie) => return Ok(cookie.to_vec()),
            }
        }
    }

    async fn send(
        &mut self,
        operation: LdapOperation,
        controls: Vec<Control>,
    ) -> Result<MessageId, Issue> {
        let id = self.next_id;
        self.next_id = id.next();
        let encoded = Zeroizing::new(
            LdapMessage {
                message_id: id,
                operation,
                controls,
            }
            .encode(),
        );
        self.stream
            .write_all(&encoded)
            .await
            .map_err(|_| Issue::Interrupted)?;
        self.stream.flush().await.map_err(|_| Issue::Interrupted)?;
        Ok(id)
    }
}

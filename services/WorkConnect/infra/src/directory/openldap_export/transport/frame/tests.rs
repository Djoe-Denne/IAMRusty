use super::{read_frame, Budget};
use crate::directory::openldap_export::wire::bind_response;
use ldap_client_proto::{
    BindResponse, LdapMessage, LdapOperation, LdapResult, MessageId, ResultCode,
};
use work_connect_domain::provisioning::Issue;

fn bind_frame(diagnostic_bytes: usize) -> Vec<u8> {
    LdapMessage {
        message_id: MessageId::FIRST,
        operation: LdapOperation::BindResponse(BindResponse {
            result: LdapResult {
                code: ResultCode::Success,
                matched_dn: String::new(),
                diagnostic_message: "a".repeat(diagnostic_bytes),
                referral: Vec::new(),
            },
            server_sasl_creds: None,
        }),
        controls: Vec::new(),
    }
    .encode()
}

#[tokio::test]
async fn frame_limit_counts_header_and_refuses_before_reading_body() {
    let frame = bind_frame(128);
    let mut source = frame.as_slice();
    let mut budget = Budget {
        frame_limit: frame.len(),
        remaining: frame.len(),
    };
    let received = read_frame(&mut source, &mut budget).await;
    assert_eq!(received.as_deref(), Ok(frame.as_slice()));
    assert_eq!(
        received.and_then(|bytes| bind_response(&bytes, MessageId::FIRST)),
        Ok(())
    );
    assert_eq!(source, &frame[frame.len()..]);
    assert_eq!(budget.remaining, 0);

    let mut source = frame.as_slice();
    let mut budget = Budget {
        frame_limit: frame.len() - 1,
        remaining: frame.len(),
    };
    assert_eq!(
        read_frame(&mut source, &mut budget).await,
        Err(Issue::Pages)
    );
    assert_eq!(source, &frame[3..]); // Sequence tag and long-form length only.
    assert_eq!(budget.remaining, frame.len());
}

#[tokio::test]
async fn run_limit_counts_each_pulled_frame_and_refuses_before_reading_next_body() {
    let frame = bind_frame(0);
    let stream = [frame.as_slice(), frame.as_slice()].concat();
    let mut source = stream.as_slice();
    let mut budget = Budget {
        frame_limit: frame.len(),
        remaining: stream.len() - 1,
    };
    assert_eq!(
        read_frame(&mut source, &mut budget).await,
        Ok(frame.clone())
    );
    assert_eq!(source, frame.as_slice());
    assert_eq!(
        read_frame(&mut source, &mut budget).await,
        Err(Issue::Pages)
    );
    assert_eq!(source, &frame[2..]);
    assert_eq!(budget.remaining, frame.len() - 1);
}

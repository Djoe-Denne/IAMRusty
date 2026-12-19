use ldap_client_ber::length::decode_length;
use tokio::io::{AsyncRead, AsyncReadExt};
use work_connect_domain::provisioning::Issue;

use super::super::wire::{MAX_FRAME_BYTES, SEQUENCE};

const MAX_RUN_BYTES: usize = 32 * 1024 * 1024;
const MAX_LENGTH_OCTETS: usize = 4;

pub(super) struct Budget {
    frame_limit: usize,
    remaining: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            frame_limit: MAX_FRAME_BYTES,
            remaining: MAX_RUN_BYTES,
        }
    }
}

impl Budget {
    const fn check(&self, len: usize) -> Result<(), Issue> {
        if len > self.frame_limit || len > self.remaining {
            return Err(Issue::Pages);
        }
        Ok(())
    }

    fn admit(&mut self, header_len: usize, body_len: usize) -> Result<usize, Issue> {
        let total = header_len.checked_add(body_len).ok_or(Issue::Pages)?;
        self.check(total)?;
        self.remaining -= total;
        Ok(total)
    }
}

pub(super) async fn read_frame(
    stream: &mut (impl AsyncRead + Unpin),
    budget: &mut Budget,
) -> Result<Vec<u8>, Issue> {
    let mut header = [0; 2 + MAX_LENGTH_OCTETS];
    budget.check(2)?;
    read_exact(stream, &mut header[..2]).await?;
    if header[0] != SEQUENCE {
        return Err(Issue::Proof);
    }
    let extra = if header[1] < 0x80 {
        0
    } else {
        usize::from(header[1] & 0x7f)
    };
    if extra > MAX_LENGTH_OCTETS {
        return Err(Issue::Proof);
    }
    let header_len = 2 + extra;
    budget.check(header_len)?;
    if extra != 0 {
        read_exact(stream, &mut header[2..header_len]).await?;
    }
    let (_, body_len) = decode_length(&header[1..header_len])
        .map_err(|_| Issue::Proof)?
        .ok_or(Issue::Proof)?;
    let total = budget.admit(header_len, body_len)?;
    let mut frame = Vec::new();
    frame.try_reserve_exact(total).map_err(|_| Issue::Pages)?;
    frame.extend_from_slice(&header[..header_len]);
    frame.resize(total, 0);
    read_exact(stream, &mut frame[header_len..]).await?;
    Ok(frame)
}

async fn read_exact(stream: &mut (impl AsyncRead + Unpin), bytes: &mut [u8]) -> Result<(), Issue> {
    stream
        .read_exact(bytes)
        .await
        .map(|_| ())
        .map_err(|_| Issue::Interrupted)
}

#[cfg(test)]
mod tests;

use super::{
    invalid, unavailable, ApplicationError, Attachment, Batch, Kind, MaterialReference, Materials,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize as _, Zeroizing};

const CHUNK: usize = 1024;
const MAX_CHUNKS: usize = 4;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: String,
    encoded_len: usize,
    chunks: Vec<Uuid>,
}

impl Drop for Manifest {
    fn drop(&mut self) {
        self.name.zeroize();
    }
}

fn valid(input: &Attachment) -> bool {
    let name = &input.name;
    if name.trim() != name
        || name.is_empty()
        || name.len() > 96
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
        || !(1..=CHUNK * MAX_CHUNKS).contains(&input.data.len())
    {
        return false;
    }
    STANDARD.decode(&input.data).is_ok_and(|bytes| {
        let decoded = Zeroizing::new(bytes);
        let canonical = Zeroizing::new(STANDARD.encode(&*decoded));
        *canonical == input.data
    })
}

pub(super) fn stage(batch: &mut Batch, data: &Attachment) -> Result<Uuid, ApplicationError> {
    if !valid(data) {
        return Err(invalid());
    }
    let mut chunks = Vec::new();
    for bytes in data.data.as_bytes().chunks(CHUNK) {
        let part = std::str::from_utf8(bytes).map_err(|_| invalid())?;
        chunks.push(batch.push(Kind::AttachmentChunk, &part)?);
    }
    batch.push(
        Kind::AttachmentManifest,
        &Manifest {
            name: data.name.clone(),
            encoded_len: data.data.len(),
            chunks,
        },
    )
}

pub(super) async fn open(
    materials: &Materials<'_>,
    reference: MaterialReference,
) -> Result<Attachment, ApplicationError> {
    let mut manifest: Manifest = materials.read(reference, Kind::AttachmentManifest).await?;
    if !(1..=CHUNK * MAX_CHUNKS).contains(&manifest.encoded_len)
        || manifest.chunks.len() != manifest.encoded_len.div_ceil(CHUNK)
    {
        return Err(unavailable());
    }
    let mut data = Attachment {
        name: std::mem::take(&mut manifest.name),
        data: String::with_capacity(manifest.encoded_len),
    };
    for (index, &record) in manifest.chunks.iter().enumerate() {
        if manifest.chunks[..index].contains(&record) {
            return Err(unavailable());
        }
        let part = Zeroizing::new(
            materials
                .read::<String>(
                    MaterialReference {
                        record,
                        ..reference
                    },
                    Kind::AttachmentChunk,
                )
                .await?,
        );
        if part.len() != (manifest.encoded_len - data.data.len()).min(CHUNK) {
            return Err(unavailable());
        }
        data.data.push_str(&part);
    }
    if !valid(&data) {
        return Err(unavailable());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::{stage, Attachment, Batch, CHUNK, MAX_CHUNKS};

    #[test]
    fn attachment_limits_are_checked_before_staging_any_chunk() {
        let mut input = Attachment {
            name: "note.txt".into(),
            data: "A".repeat(CHUNK * MAX_CHUNKS),
        };
        let mut batch = Batch::default();
        assert!(stage(&mut batch, &input).is_ok());
        assert_eq!(batch.0.len(), MAX_CHUNKS + 1);
        input.data.push_str("AAAA");
        assert!(stage(&mut batch, &input).is_err());
        for data in ["", "AA", "Zg=", "!!!!", "Zg==\n"] {
            input.data = data.into();
            assert!(stage(&mut batch, &input).is_err());
        }
        input.data = "Zg==".into();
        for name in ["..", "../name", "a\\b", "c:name", " name", "name\n"] {
            input.name = name.into();
            assert!(stage(&mut batch, &input).is_err());
        }
        assert_eq!(batch.0.len(), MAX_CHUNKS + 1);
    }
}

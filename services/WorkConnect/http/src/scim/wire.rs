use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use uuid::Uuid;
use work_connect_domain::provisioning::{
    scim::{Change, Kind, Problem, Record},
    MAX_CHANGES,
};

const USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const PATCH: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct UserDocument {
    schemas: Vec<String>,
    user_name: String,
    display_name: Option<String>,
    external_id: Option<String>,
    active: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Group {
    schemas: Vec<String>,
    display_name: String,
    external_id: Option<String>,
    #[serde(default)]
    members: Vec<Member>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    value: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

pub(super) fn uuid(text: &str) -> Result<Uuid, Problem> {
    let id = Uuid::parse_str(text).map_err(|_| Problem::Invalid)?;
    if id.is_nil() || id.to_string() != text {
        return Err(Problem::Invalid);
    }
    Ok(id)
}

fn members(values: Vec<Member>) -> Result<BTreeSet<Uuid>, Problem> {
    let mut ids = BTreeSet::new();
    for member in values {
        if member.kind.is_some_and(|kind| kind != "User") || !ids.insert(uuid(&member.value)?) {
            return Err(Problem::Invalid);
        }
    }
    Ok(ids)
}

pub(super) fn record(kind: Kind, body: &[u8]) -> Result<Record, Problem> {
    match kind {
        Kind::User => {
            let user: UserDocument = serde_json::from_slice(body).map_err(|_| Problem::Invalid)?;
            if user.schemas != [USER] {
                return Err(Problem::Invalid);
            }
            Ok(Record::User {
                name: user.user_name,
                display: user.display_name,
                external: user.external_id,
                active: user.active,
            })
        }
        Kind::Group => {
            let group: Group = serde_json::from_slice(body).map_err(|_| Problem::Invalid)?;
            if group.schemas != [GROUP] {
                return Err(Problem::Invalid);
            }
            Ok(Record::Group {
                display: group.display_name,
                external: group.external_id,
                members: members(group.members)?,
            })
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    schemas: Vec<String>,
    #[serde(rename = "Operations")]
    operations: Vec<Operation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    op: String,
    path: String,
    value: Option<Operand>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Operand {
    Text(String),
    Boolean(bool),
    Members(Vec<Member>),
}

impl Operation {
    fn change(self) -> Result<Change, Problem> {
        let op = self.op.to_ascii_lowercase();
        match (op.as_str(), self.path.as_str(), self.value) {
            ("replace", "active", Some(Operand::Boolean(active))) => Ok(Change::Active(active)),
            ("replace", "userName", Some(Operand::Text(name))) => Ok(Change::Name(name)),
            ("add" | "replace", "displayName", Some(Operand::Text(name))) => {
                Ok(Change::Display(name))
            }
            ("add" | "replace", "externalId", Some(Operand::Text(id))) => {
                Ok(Change::External(Some(id)))
            }
            ("remove", "externalId", None) => Ok(Change::External(None)),
            ("add", "members", Some(Operand::Members(list))) => Ok(Change::Add(members(list)?)),
            ("replace", "members", Some(Operand::Members(list))) => {
                Ok(Change::Members(members(list)?))
            }
            ("remove", "members", None) => Ok(Change::Members(BTreeSet::new())),
            ("remove", path, None) => {
                let id = path
                    .strip_prefix("members[value eq \"")
                    .and_then(|value| value.strip_suffix("\"]"))
                    .ok_or(Problem::Invalid)?;
                Ok(Change::Remove(uuid(id)?))
            }
            _ => Err(Problem::Invalid),
        }
    }
}

pub(super) fn changes(body: &[u8]) -> Result<Vec<Change>, Problem> {
    let patch: Patch = serde_json::from_slice(body).map_err(|_| Problem::Invalid)?;
    if patch.schemas != [PATCH] || !(1..=MAX_CHANGES).contains(&patch.operations.len()) {
        return Err(Problem::Invalid);
    }
    patch
        .operations
        .into_iter()
        .map(Operation::change)
        .collect()
}

pub(super) fn resource(id: Uuid, record: Record, location: &str, version: &str) -> Value {
    let (mut value, kind, external) = match record {
        Record::User {
            name,
            display,
            external,
            active,
        } => {
            let mut value = json!({"schemas":[USER], "userName":name, "active":active});
            if let Some(name) = display {
                value["displayName"] = name.into();
            }
            (value, "User", external)
        }
        Record::Group {
            display,
            external,
            members,
        } => {
            let members: Vec<_> = members
                .iter()
                .map(|id| json!({"value":id, "type":"User"}))
                .collect();
            (
                json!({"schemas":[GROUP], "displayName":display, "members":members}),
                "Group",
                external,
            )
        }
    };
    if let Some(external) = external {
        value["externalId"] = external.into();
    }
    value["id"] = id.to_string().into();
    value["meta"] = json!({"resourceType":kind,"location":location,"version":version});
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_ids_credentials_and_ambiguous_payloads_are_never_imported() {
        let good = json!({"schemas":[USER], "userName":"p", "active":true});
        assert!(record(Kind::User, good.to_string().as_bytes()).is_ok());
        for field in ["id", "password", "roles", "organization_id", "groups"] {
            let mut bad = good.clone();
            bad[field] = "forbidden".into();
            assert!(record(Kind::User, bad.to_string().as_bytes()).is_err());
        }
        let duplicate =
            format!(r#"{{"schemas":["{USER}"],"userName":"a","active":false,"active":true}}"#);
        assert!(record(Kind::User, duplicate.as_bytes()).is_err());
        assert!(record(Kind::Group, good.to_string().as_bytes()).is_err());
    }

    #[test]
    fn edits_are_typed_and_nested_or_duplicate_members_are_rejected() {
        let id = Uuid::new_v4();
        for bad in [
            json!({"op":"replace","path":"active","value":"false"}),
            json!({"op":"add","path":"members","value":[{"value": id,"type":"Group"}]}),
            json!({"op":"add","path":"members","value":[{"value": id},{"value": id}]}),
            json!({"op":"remove","path":"members[display eq \"Pat\"]"}),
        ] {
            let body = json!({"schemas":[PATCH],"Operations":[bad]});
            assert!(changes(body.to_string().as_bytes()).is_err());
        }
    }
}

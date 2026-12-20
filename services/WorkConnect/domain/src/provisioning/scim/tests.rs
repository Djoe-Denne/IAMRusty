use super::*;
use crate::provisioning::{Binding, ConfigRevision, Epoch, Person, SourceKind};

fn binding() -> Binding {
    Binding {
        scope: Scope {
            organization: Uuid::new_v4(),
            population: Uuid::new_v4(),
            source: Uuid::new_v4(),
        },
        kind: SourceKind::Scim,
        fingerprint: [9; 32],
        epoch: Epoch(1),
        config: ConfigRevision(1),
        enabled: true,
    }
}

fn user(name: &str) -> Record {
    Record::User {
        name: name.into(),
        display: None,
        external: Some("common@example.org".into()),
        active: true,
    }
}

#[test]
fn identity_is_server_assigned_and_never_derived_from_a_label() {
    let b = binding();
    let first = Uuid::new_v4();
    let mut view = Directory::default();
    let users = Collection::new(&view, b.scope);
    let row = user("Alice");
    let changes = users.create(first, &row).unwrap();
    let [Mutation::Person(person, entry)] = changes.as_slice() else {
        panic!("expected user")
    };
    assert_eq!(person.1, key(first).unwrap());
    view.people.insert(
        person.clone(),
        Person {
            attributes: entry.attributes.clone(),
            activity: Activity::Inactive,
        },
    );
    let users = Collection::new(&view, b.scope);
    assert!(matches!(
        users.create(Uuid::new_v4(), &user("ALICE")),
        Err(Problem::Conflict)
    ));
    assert!(users.create(Uuid::new_v4(), &user("Bob")).is_ok());
    let other = Collection::new(&view, binding().scope);
    assert!(matches!(
        other.get(Kind::User, first),
        Err(Problem::Missing)
    ));
    let renamed = users
        .edit(
            Kind::User,
            first,
            &Edit::Patch(vec![Change::Name("Carol".into())]),
        )
        .unwrap();
    assert!(
        matches!(&renamed[..], [Mutation::Person(id, e)] if id == person && e.active.is_none())
    );
}

#[test]
fn an_invalid_member_rejects_the_entire_edit_and_privileged_names_grant_nothing() {
    let b = binding();
    let id = Uuid::new_v4();
    let mut view = Directory::default();
    let group = Record::Group {
        display: "Administrators".into(),
        external: None,
        members: BTreeSet::new(),
    };
    let changes = Collection::new(&view, b.scope).create(id, &group).unwrap();
    let [Mutation::Group(key, attrs)] = changes.as_slice() else {
        panic!("unexpected grant")
    };
    view.groups.insert(key.clone(), attrs.clone());
    let users = Collection::new(&view, b.scope);
    let failed = users.edit(
        Kind::Group,
        id,
        &Edit::Patch(vec![
            Change::Display("Research".into()),
            Change::Add(BTreeSet::from([Uuid::new_v4()])),
        ]),
    );
    assert!(matches!(failed, Err(Problem::Invalid)));
    assert!(users.get(Kind::Group, id).unwrap() == group);
}

#[test]
fn deactivation_cannot_disappear_inside_an_atomic_patch() {
    let mut row = user("Pat");
    let changes = [Change::Active(false), Change::Active(true)];
    assert!(matches!(row.patch(&changes), Err(Problem::Invalid)));
}

#[test]
fn each_text_change_must_be_valid_even_if_overwritten() {
    let b = binding();
    let mut directory = Directory::default();
    let id = Uuid::new_v4();
    for (subject, login) in [(id, "alice"), (Uuid::new_v4(), "bob")] {
        let mutations = Collection::new(&directory, b.scope)
            .create(subject, &user(login))
            .unwrap();
        let [Mutation::Person(person, entry)] = mutations.as_slice() else {
            panic!("expected user")
        };
        directory.people.insert(
            person.clone(),
            Person {
                attributes: entry.attributes.clone(),
                activity: Activity::Inactive,
            },
        );
    }
    let people = Collection::new(&directory, b.scope);
    for (invalid, replacement) in [
        (Change::Name(String::new()), Change::Name("carol".into())),
        (Change::Name("alîce".into()), Change::Name("carol".into())),
        (
            Change::Display(" leading".into()),
            Change::Display("Alice".into()),
        ),
        (
            Change::External(Some("x".repeat(513))),
            Change::External(None),
        ),
    ] {
        let patch = Edit::Patch(vec![invalid, replacement]);
        assert!(matches!(
            people.edit(Kind::User, id, &patch),
            Err(Problem::Invalid)
        ));
    }
    let collision = Edit::Patch(vec![
        Change::Name("BOB".into()),
        Change::Name("carol".into()),
    ]);
    assert!(matches!(
        people.edit(Kind::User, id, &collision),
        Err(Problem::Conflict)
    ));
    let allowed = Edit::Patch(vec![
        Change::Name("ALICE".into()),
        Change::Name("carol".into()),
    ]);
    assert!(people.edit(Kind::User, id, &allowed).is_ok());
    assert!(matches!(people.get(Kind::User, id), Ok(Record::User { name, .. }) if name == "alice"));
}

#[test]
fn invalid_group_label_cannot_be_repaired_later_in_the_same_patch() {
    let mut group = Record::Group {
        display: "Research".into(),
        external: None,
        members: BTreeSet::new(),
    };
    let changes = [
        Change::Display("line\nbreak".into()),
        Change::Display("Valid".into()),
    ];
    assert_eq!(group.patch(&changes), Err(Problem::Invalid));
}

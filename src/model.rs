//! Strict JSON input types. Unknown fields and duplicate keys are errors.
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor, value::MapAccessDeserializer};
use std::{fmt, marker::PhantomData, num::NonZeroU64, ops::Deref};

/// Serde struct visitors also accept positional sequences. Require a JSON
/// object at every record boundary without first losing duplicate fields.
#[derive(Eq, Hash, PartialEq)]
pub(crate) struct Object<T>(T);

impl<T> Deref for Object<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        de.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub context: Object<Context>,
    pub rules: Vec<Object<Rule>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Context {
    pub tenant: String,
    pub project: String,
    pub principal: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rule {
    pub principal: String,
    pub decision: String,
    pub delivery: Object<Delivery>,
}

#[derive(serde::Deserialize, Eq, Hash, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Delivery {
    operation: String,
    pub source: Object<Source>,
    target: Object<Target>,
}

#[derive(serde::Deserialize, Eq, Hash, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub tenant: String,
    pub project: String,
    alias: String,
    revision: NonZeroU64,
}

#[derive(serde::Deserialize, Eq, Hash, PartialEq)]
#[serde(deny_unknown_fields)]
struct Target {
    repository_id: NonZeroU64,
    repository: String,
    scope: String,
    #[serde(default, deserialize_with = "environment_if_present")]
    environment: Option<String>,
    name: String,
}

// Only omission means no environment. An explicit null is ambiguous.
fn environment_if_present<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

/// Use a conservative ASCII subset. Never repair or case-fold a request.
pub(crate) fn identifier(value: &str) -> bool {
    value.len() <= 63 && value.starts_with(|c: char| c.is_ascii_lowercase()) && slug(value)
}

fn slug(value: &str) -> bool {
    value.split('-').all(|word| {
        !word.is_empty()
            && word
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

fn repository(value: &str) -> bool {
    let Some((owner, name)) = value.split_once('/') else {
        return false;
    };
    let alphanumeric = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    owner.len() <= 39
        && slug(owner)
        && name.len() <= 100
        && name.starts_with(alphanumeric)
        && name.ends_with(alphanumeric)
        && !name.contains("..")
        && name
            .chars()
            .all(|c| alphanumeric(c) || matches!(c, '.' | '-' | '_'))
}

fn secret_name(value: &str) -> bool {
    value.len() <= 64
        && value.starts_with(|c: char| c.is_ascii_uppercase())
        && !value.starts_with("GITHUB_")
        && value
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

impl Delivery {
    pub fn valid(&self) -> bool {
        let target = &self.target;
        self.operation == "github.actions.set_secret"
            && identifier(&self.source.tenant)
            && identifier(&self.source.project)
            && identifier(&self.source.alias)
            && repository(&target.repository)
            && secret_name(&target.name)
            && match (target.scope.as_str(), target.environment.as_deref()) {
                ("repository", None) => true,
                ("environment", Some(name)) => identifier(name),
                _ => false,
            }
    }
}

#[cfg(test)]
impl Delivery {
    // Compare fixed, validated GitHub fixtures. The source and its owner
    // cannot change where a write would land. Treat an overlapping repository
    // ID or path conservatively. There is no live identity resolution here.
    pub(crate) fn overlaps_location(&self, other: &Self) -> bool {
        let (a, b) = (&self.target, &other.target);
        (a.repository_id == b.repository_id || a.repository == b.repository)
            && a.scope == b.scope
            && a.environment == b.environment
            && a.name == b.name
    }
}

//! Each supplemental credential must be bound to one backend.
//! An exact model list further narrows that backend; an empty list never grants access.
use std::collections::HashSet;

#[derive(Debug, PartialEq, Eq)]
pub enum PolicyError {
    InvalidGrant,
    InvalidCredential,
    DuplicateCredential,
}

pub enum Models<'a> {
    Backend,
    Only(Vec<&'a str>),
}

pub struct Grant<'a> {
    name: &'a str,
    backend: &'a str,
    models: Models<'a>,
}

fn identifier(value: &str, allowed: &[u8], limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || allowed.contains(&b))
}

impl<'a> Grant<'a> {
    pub fn name(&self) -> &str {
        self.name
    }
    pub fn backend(&self) -> &str {
        self.backend
    }
    pub fn models(&self) -> &Models<'a> {
        &self.models
    }

    fn parse(line: &'a str) -> Result<Self, PolicyError> {
        let mut fields = line.split_ascii_whitespace();
        let name = fields.next().ok_or(PolicyError::InvalidGrant)?;
        let backend = fields.next().ok_or(PolicyError::InvalidGrant)?;
        if !identifier(name, b"_", 32) || !identifier(backend, b"._-", 128) {
            return Err(PolicyError::InvalidGrant);
        }
        let names: Vec<_> = fields.collect();
        let models = if names.as_slice() == ["*"] {
            Models::Backend
        } else if !names.is_empty() && names.iter().all(|s| identifier(s, b"./:_@+-", 256)) {
            Models::Only(names)
        } else {
            return Err(PolicyError::InvalidGrant);
        };
        Ok(Self {
            name,
            backend,
            models,
        })
    }
}

/// An empty policy revokes all supplemental credentials. Existing AI:GO keys are independent.
pub fn grants(policy: &str) -> Result<Vec<Grant<'_>>, PolicyError> {
    let mut names = HashSet::new();
    policy
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let grant = Grant::parse(line)?;
            if !names.insert(grant.name) || names.len() > 128 {
                return Err(PolicyError::InvalidGrant);
            }
            Ok(grant)
        })
        .collect()
}

pub struct Credential<'a> {
    id: &'a str,
    token: &'a str,
}

fn hex(value: &str, prefix: &str, size: usize) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|s| s.len() == size && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl<'a> Credential<'a> {
    pub fn id(&self) -> &str {
        self.id
    }
    pub fn token(&self) -> &str {
        self.token
    }

    fn parse(data: &'a str) -> Result<Self, PolicyError> {
        let mut parts = data.lines();
        let id = parts.next().ok_or(PolicyError::InvalidCredential)?;
        let token = parts.next().ok_or(PolicyError::InvalidCredential)?;
        if parts.next().is_some() || !hex(id, "ck_", 24) || !hex(token, "sk-", 64) {
            return Err(PolicyError::InvalidCredential);
        }
        Ok(Self { id, token })
    }
}

/// Reject conflicting assignments before publishing any policy or starting a child.
pub fn credentials(files: &[String]) -> Result<Vec<Credential<'_>>, PolicyError> {
    let mut ids = HashSet::new();
    let mut tokens = HashSet::new();
    files
        .iter()
        .map(|data| {
            let credential = Credential::parse(data)?;
            if !ids.insert(credential.id) || !tokens.insert(credential.token) {
                return Err(PolicyError::DuplicateCredential);
            }
            Ok(credential)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_backend_or_an_explicit_subset() {
        let list = grants("# policy\nA local *\nB cloud test/model-1 sample.v2").unwrap();
        assert_eq!(list.len(), 2);
        assert!(matches!(list[0].models(), Models::Backend));
        assert!(matches!(list[1].models(), Models::Only(ms) if ms==&["test/model-1","sample.v2"]));
        assert!(grants("# retired").unwrap().is_empty());
    }

    #[test]
    fn invalid_grants_never_mean_all_models() {
        for line in [
            "A",
            "A local",
            "../A local *",
            "A * *",
            "A local * example",
            "A local x\"",
            "A local ${INJECT}",
            "A local []",
            "A local other#",
            "A x *\nA y *",
        ] {
            assert!(grants(line).is_err());
        }
    }

    #[test]
    fn reject_duplicate_ids_or_tokens() {
        let key = |id: &str, val: &str| format!("ck_{}\nsk-{}\n", id.repeat(12), val.repeat(32));
        assert!(credentials(&[key("aa", "ab"), key("ab", "ab")]).is_err());
        assert!(credentials(&[key("aa", "ab"), key("aa", "ff")]).is_err());
        assert!(credentials(&[key("aa", "ab") + "extra"]).is_err());
        assert!(credentials(&[key("aa", "gg")]).is_err());
    }
}

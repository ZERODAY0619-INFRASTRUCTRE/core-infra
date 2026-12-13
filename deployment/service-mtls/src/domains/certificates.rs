//! Define which namespace owns each private key and which peers receive its public certificate.
use crate::access::Link;

pub const SERVER_NAME: &str = "receiver.internal";
pub const VALIDITY_DAYS: u32 = 397;
pub const KEY_EXCHANGE: &str = "X25519MLKEM768:secp521r1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Client,
    Server,
}

pub struct Certificate<'a> {
    pub name: String,
    pub owner: &'a str,
    pub trusted_by: Vec<&'a str>,
    pub purpose: Purpose,
}

impl Link {
    pub fn server_identity(&self) -> String {
        format!("{}-receiver", self.name)
    }
    pub fn client_identity(&self, client: &str) -> String {
        format!("{}.from.{client}", self.name)
    }
    pub fn certificates(&self) -> impl Iterator<Item = Certificate<'_>> {
        let receiver = Certificate {
            name: self.server_identity(),
            owner: &self.server,
            trusted_by: self.clients.iter().map(String::as_str).collect(),
            purpose: Purpose::Server,
        };
        std::iter::once(receiver).chain(self.clients.iter().map(|client| Certificate {
            name: self.client_identity(client),
            owner: client,
            trusted_by: vec![&self.server],
            purpose: Purpose::Client,
        }))
    }
}
